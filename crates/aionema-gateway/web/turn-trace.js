"use strict";

// Fetch only the requested turn. Closing the disclosure removes the projected
// text and cancels outstanding reads, including a refresh of an open turn.
window.turnTrace = (() => {
  const t = window.uiText;
  const kinds = {
    model: t("模型调用", "Model call"),
    tool: t("工具调用", "Tool call"),
    plugin: t("插件命令", "Plugin command"),
    history: t("读取会话历史", "History lookup"),
    decision: t("决定", "Decision"),
    delivery: t("投递", "Delivery"),
  };
  const roles = {
    planner: t("规划", "Planner"), replyer: t("回复", "Replyer"),
    plugin: t("插件", "Plugin"), host: t("宿主", "Host"),
  };
  const states = {
    withdrawn: t("此消息已撤回。", "This message was withdrawn."),
    erased: t("此消息已擦除。", "This message was erased."),
    revoked: t("此轮记录已不可查看。", "This turn is no longer available."),
  };
  const statuses = {
    requested: t("已请求", "Requested"), completed: t("已完成", "Completed"),
    invalid: t("参数无效", "Invalid input"), failed: t("失败", "Failed"),
    budget: t("额度不足", "Insufficient budget"), stale: t("依据已变化", "Evidence changed"),
    repeated: t("重复调用", "Repeated call"), unavailable: t("不可用", "Unavailable"),
    stopped: t("已停止", "Stopped"), discarded: t("结果已丢弃", "Result discarded"),
    reply: t("选择回复", "Reply chosen"), image: t("选择图片", "Image chosen"),
    sticker: t("选择表情", "Sticker chosen"), decline: t("婉拒", "Declined"),
    silence: t("保持沉默", "Stayed silent"), wait: t("等待", "Wait"),
    rest: t("休息", "Rest"), dispatching: t("开始发送", "Sending started"),
    delivered: t("已送达", "Delivered"), rejected: t("已拒收", "Rejected"),
    unknown: t("结果未知", "Outcome unknown"), suppressed: t("跳过发送", "Send suppressed"),
    held: t("已拦下", "Held"), gated: t("未获准回应", "Reply not permitted"),
    cancelled: t("已取消", "Cancelled"), expired: t("已过期", "Expired"),
  };
  const types = {
    text: t("文本", "Text"), integer: t("整数", "Integer"),
    number: t("数值", "Number"), boolean: t("布尔值", "Boolean"),
  };
  const providers = {
    openai: "OpenAI", openai_compatible: t("OpenAI 兼容", "OpenAI compatible"),
    gemini: "Gemini", deepseek: "DeepSeek", qwen: t("通义千问", "Qwen"),
  };
  const format = new Intl.NumberFormat(uiLocale());
  const clock = new Intl.DateTimeFormat(uiLocale(), {
    hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 3, hour12: false,
  });
  const opened = new Set();
  let nextId = 0;
  const string = (value) => typeof value === "string" ? value.trim() : "";
  const number = (value) => Number.isSafeInteger(value) && value >= 0;
  const lookup = (table, key) => typeof key === "string" && Object.hasOwn(table, key) ? table[key] : "";
  function facts(row, values, cls = "turn-step-meta") {
    const text = values.filter(Boolean).join(" · ");
    if (text) row.append(el("p", text, cls));
  }
  function modelInfo(row, step) {
    facts(row, [lookup(providers, step.provider) || string(step.provider), string(step.model), string(step.profile)],
      "turn-step-service");
    const tokens = [];
    for (const [field, label] of [
      ["input", t("输入", "Input")], ["cached_input", t("其中缓存", "Cached input")],
      ["output", t("输出", "Output")], ["total", t("合计", "Total")],
    ]) {
      const value = step.usage?.[field];
      if (number(value)) tokens.push(label + " " + format.format(value));
    }
    if (tokens.length) facts(row, ["Tokens", ...tokens]);
    else if (step.attempted !== false && step.status !== "requested")
      facts(row, [t("未报告用量", "Token usage not reported")]);

    // Never consult a reply, raw provider object, signature or tool payload.
    const note = step.reasoning;
    if (note?.state === "available" && (note.kind === "summary" || note.kind === "content") && string(note.text)) {
      const caption = note.kind === "summary"
        ? t("服务返回的思考摘要", "Reasoning summary from the provider")
        : t("服务公开的思考内容", "Reasoning text from the provider");
      const heading = el("p", caption, "turn-note-label");
      if (note.truncated === true) heading.append(t(" · 已截断", " · Truncated"));
      const text = el("div", note.text, "turn-note");
      text.setAttribute("dir", "auto");
      text.setAttribute("role", "region");
      text.setAttribute("aria-label", caption);
      text.tabIndex = 0;
      row.append(heading, text);
    } else if (note?.state === "not_provided") {
      facts(row, [t("服务未提供公开思考内容。", "The provider supplied no public reasoning text.")]);
    } else if (note?.state === "not_retained" && step.attempted !== false && step.status !== "requested") {
      facts(row, [t("本次未保留思考内容。", "No reasoning text was retained for this call.")]);
    }
  }
  function toolInfo(row, step) {
    if (step.kind === "tool" && Array.isArray(step.arguments)) {
      const params = step.arguments.flatMap((arg) => {
        const name = string(arg?.name), type = lookup(types, arg?.type);
        return name && type ? [name + " (" + type + ")"] : [];
      });
      if (params.length) facts(row, [t("参数类型", "Argument types"), ...params]);
      else if (!step.arguments.length) facts(row, [t("无参数", "No arguments")]);
    }
    const result = step.result;
    if (!result) return;
    if (step.kind === "history") {
      facts(row, [
        number(result.messages) && t("消息 ", "Messages ") + format.format(result.messages),
        number(result.replies) && t("其中主体回复 ", "Replies included ") + format.format(result.replies),
      ]);
      return;
    }
    const size = [];
    if (number(result.characters)) size.push(format.format(result.characters) + t(" 个字符", " characters"));
    if (number(result.bytes)) size.push(format.format(result.bytes) + t(" 字节", " bytes"));
    if (size.length) facts(row, [t("结果规模", "Result size"), ...size]);
  }
  function stepRow(step, position) {
    const row = el("li", undefined, "turn-step");
    const index = number(step.index) && step.index > 0 ? step.index : position + 1;
    const mark = el("span", String(index), "turn-step-index");
    mark.setAttribute("aria-hidden", "true");
    const body = el("div", undefined, "turn-step-body");
    const head = el("div", undefined, "turn-step-head");
    const result = lookup(statuses, step.status);
    head.append(el("strong", kinds[step.kind]));
    if (result) {
      const badge = el("span", result, "turn-step-state");
      if (["delivered", "completed"].includes(step.status)) badge.classList.add("done");
      if (["failed", "rejected", "budget", "invalid", "stale", "unavailable"].includes(step.status))
        badge.classList.add("issue");
      head.append(badge);
    }
    body.append(head);
    const time = Number.isSafeInteger(step.at_ms) && Math.abs(step.at_ms) <= 8640000000000000;
    const elapsed = time && Number.isSafeInteger(step.finished_at_ms) && step.finished_at_ms >= step.at_ms;
    facts(body, [
      lookup(roles, step.role), time && clock.format(step.at_ms),
      elapsed && format.format(step.finished_at_ms - step.at_ms) + " ms",
      lookup(statuses, step.reason),
    ]);
    if (step.kind === "model" && step.attempted === false)
      facts(body, [t("未发起模型请求", "No model request sent")]);
    facts(body, [string(step.plugin), string(step.component)], "turn-step-service");
    if (step.kind === "model") modelInfo(body, step);
    if (["tool", "plugin", "history"].includes(step.kind)) toolInfo(body, step);
    row.append(mark, body);
    return row;
  }

  function access(room) {
    const source = store.rooms.find((entry) => entry.id === room);
    return store.dailyReady && !store.continuity && !store.research && !$("workspace").hidden &&
      store.room === room && source?.mode === "active" && source.can_send === true &&
      !source.updatingAccess && source.version === store.dialogueVersion ? source : null;
  }
  function sameScope(line, scope) {
    return !line.quote_unavailable && ["platform", "account", "audience", "conversation", "topic"]
      .every((field) => (line.scope?.[field] ?? null) === (scope[field] ?? null));
  }
  function available(s) {
    const source = access(s.room);
    return source && store.view === "chat" && !document.hidden && s.control.isConnected &&
      s.life === $("life-id").textContent && s.operator === $("operator").textContent &&
      s.generation === store.request && s.version === source.version &&
      store.messages.some((line) => line.event === s.question &&
        (s.side == null || s.side === line.from_subject) && sameScope(line, source.scope));
  }
  function expanded(s, value) {
    s.control.setAttribute("aria-expanded", String(value));
    s.control.textContent = value ? t("收起过程", "Hide steps") : t("查看过程", "View steps");
    s.panel.hidden = !value;
  }
  function collapse(s) {
    opened.delete(s);
    s.controller?.abort();
    s.controller = null;
    s.panel.replaceChildren();
    s.panel.removeAttribute("aria-busy");
    expanded(s, false);
  }
  function reset() {
    for (const s of opened) collapse(s);
  }
  function reveal(s) {
    // Keep the disclosure control in view. Only move the chat's own scroller,
    // and never jump back to a turn the reader has scrolled past.
    const timeline = s.panel.closest(".timeline");
    if (!timeline) return;
    const bounds = timeline.getBoundingClientRect();
    const top = s.control.getBoundingClientRect().top;
    if (top < bounds.top || top >= bounds.bottom) return;
    const overflow = s.panel.getBoundingClientRect().bottom - bounds.bottom + 12;
    if (overflow > 0) timeline.scrollTop += Math.min(overflow, top - bounds.top);
  }

  async function load(s) {
    if (!available(s)) return collapse(s);
    opened.add(s);
    expanded(s, true);
    s.controller?.abort();
    const controller = s.controller = new AbortController();
    const valid = () => opened.has(s) && s.controller === controller && !controller.signal.aborted;
    const state = el("p", t("正在读取过程…", "Loading steps…"), "turn-trace-status");
    state.setAttribute("role", "status");
    s.panel.replaceChildren(state);
    s.panel.setAttribute("aria-busy", "true");
    const draw = (message) => {
      state.textContent = message;
      s.panel.replaceChildren(state);
    };
    const withhold = (message) => {
      // The question and reply can both be expanded for the same event.
      for (const other of opened)
        if (other !== s && other.room === s.room && other.question === s.question) collapse(other);
      draw(message);
    };
    try {
      const path = "/api/rooms/" + encodeURIComponent(s.room) + "/turn-trace?event=" + encodeURIComponent(s.question);
      const response = await request(path, "GET", undefined, controller.signal);
      const data = await response.json();
      if (!valid()) return;
      if (!available(s) || data.life !== s.life || data.room !== s.room || data.event !== s.question ||
          !number(data.revision)) return collapse(s);
      if (data.state !== "available") return withhold(lookup(states, data.state) || states.revoked);
      const steps = Array.isArray(data.steps) ? data.steps.filter((step) => lookup(kinds, step?.kind)) : [];
      if (!steps.length) return draw(t("本轮暂无可显示的步骤。", "No steps available for this turn."));
      const timeline = el("ol", undefined, "turn-trace-list");
      timeline.setAttribute("role", "list");
      timeline.append(...steps.map(stepRow));
      state.textContent = steps.length + t(" 个步骤", steps.length === 1 ? " step" : " steps");
      s.panel.append(timeline);
    } catch (error) {
      if (!valid()) return;
      if (!available(s) || error.status === 401) return collapse(s);
      if ([403, 404, 409].includes(error.status)) return withhold(states.revoked);
      draw(t("过程读取失败。", "Couldn’t load the steps."));
      s.panel.append(button(t("重试", "Retry"), () => {
        if (opened.has(s)) load(s);
      }, "quiet"));
    } finally {
      if (valid()) {
        s.panel.removeAttribute("aria-busy");
        s.controller = null;
        reveal(s);
      }
    }
  }

  function attach(container, { question, room, actions, line }) {
    const source = access(room);
    if (!source || !string(question) || (line && (line.event !== question || !sameScope(line, source.scope)))) return;
    const panel = el("section", undefined, "turn-trace");
    panel.id = "turn-trace-" + ++nextId;
    panel.setAttribute("aria-label", t("本轮处理过程", "Steps for this turn"));
    panel.setAttribute("aria-live", "off");
    const control = button("", () => {
      if (opened.has(s)) collapse(s);
      else load(s);
    }, "source-link turn-trace-toggle");
    const s = {
      room, question, panel, control, side: line?.from_subject,
      life: $("life-id").textContent, operator: $("operator").textContent,
      version: source.version, generation: store.request,
    };
    control.setAttribute("aria-controls", panel.id);
    expanded(s, false);
    const bar = actions || container.querySelector(".thread-actions") || el("div", undefined, "thread-actions");
    bar.append(control);
    if (!container.contains(bar)) container.append(bar);
    container.append(panel);
  }
  document.addEventListener("aionema-session-ended", reset);
  document.addEventListener("visibilitychange", () => { if (document.hidden) reset(); });
  window.addEventListener("pagehide", reset);
  return { attach, reset };
})();
