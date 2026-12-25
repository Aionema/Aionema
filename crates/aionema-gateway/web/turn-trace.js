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
    group_review: t("群聊短读", "Group review"),
    learner: t("学习整理", "Learner"),
    search: t("联网搜索", "Web search"), memory: t("记忆检索", "Memory retrieval"),
    plugin: t("插件", "Plugin"), host: t("宿主", "Host"),
  };
  const states = {
    withdrawn: t("此消息已撤回。", "This message was withdrawn."),
    erased: t("此消息已擦除。", "This message was erased."),
    revoked: t("此轮记录已不可查看。", "This turn is no longer available."),
  };
  const statuses = {
    planning_round_limit: t("已达到思考轮数上限", "Planning round limit reached"),
    requested: t("已请求", "Requested"), completed: t("已完成", "Completed"),
    reply_invalid: t("回复未通过校验，旧记录未保存具体原因", "Reply validation failed. This earlier record has no further details."),
    reply_json: t("回复模型返回的 JSON 无法解析", "The reply model returned malformed JSON"),
    reply_fields: t("回复模型返回的动作或字段不符合格式", "The reply model returned an unsupported action or fields"),
    reply_empty: t("回复模型未提供正文", "The reply model returned no message text"),
    reply_length: t("回复正文超过 16 KiB", "Reply text exceeds 16 KiB"),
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
    receive_only: t("收到消息时仅允许接收，未调用模型", "Receive-only at arrival. No model was called."),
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
  const reviewResults = {
    focus: t("进入完整规划", "Selected for full planning"),
    listen: t("保持倾听", "Listening"),
    hold: t("已保密", "Kept private"),
    invalid: t("短读结果无效", "Invalid review result"),
    stale: t("依据已变化", "Evidence changed"),
    unavailable: t("短读不可用", "Review unavailable"),
    budget: t("额度不足", "Insufficient budget"),
  };
  function samplingSummary(sample) {
    if (!sample || !number(sample.size) || sample.size < 1 || sample.size > 16 ||
        !number(sample.probability) || sample.probability > 100 || typeof sample.selected !== "boolean") return "";
    const size = t("本批 " + sample.size + " 条", sample.size === 1 ? "Single message" : "Batch of " + sample.size);
    if (sample.priority) return size + " · " + t("优先送审，跳过抽样", "Priority review, no draw");
    const rate = (sample.suggested
      ? t("按上轮建议送审 ", "Planner-guided probability ")
      : t("送审概率 ", "Review probability ")) + sample.probability + "%";
    const outcome = sample.selected ? t("已抽中", "Selected") : t("未抽中，未调用模型", "Skipped without a model call");
    return [size, rate, outcome].join(" · ");
  }
  function reviewSummary(review) {
    if (!review || !number(review.position) || !number(review.size) ||
        review.position < 1 || review.position > review.size) return "";
    const result = lookup(reviewResults, review.result);
    if (!result) return "";
    return [
      t("合批短读 ", "Batch review ") + review.position + "/" + review.size,
      result,
      review.metered_here === true ? t("本批短读用量记在此条", "Batch usage recorded here") : "",
    ].filter(Boolean).join(" · ");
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
    if (!step.review || step.review.metered_here === true) {
      if (tokens.length) facts(row, [step.review ? t("整批短读 Tokens", "Batch review tokens") : "Tokens", ...tokens]);
      else if (step.attempted !== false && step.status !== "requested")
        facts(row, [t("未报告用量", "Token usage not reported")]);
    }

    if (step.role === "learner") {
      if (step.operation === "language.review") facts(row,[t("根据用例推断黑话和表达方式", "Interpreting usage examples")]);
      if (step.status === "completed" && number(step.saved))
        facts(row, [t("已保存 " + step.saved + " 条学习记录", step.saved === 1 ? "1 item saved" : step.saved + " items saved")]);
      return;
    }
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
    if (step.role === "search") {
      const names = { tavily: "Tavily", keenable: "Keenable", deepseek: "DeepSeek" };
      facts(row, [
        lookup(names, result.provider),
        number(result.round) && t("第 " + result.round + " 轮", "Round " + result.round),
        result.status === "unavailable" ? t("搜索暂不可用", "Search unavailable") :
          number(result.hits) && t(result.hits + " 条结果", result.hits === 1 ? "1 result" : result.hits + " results"),
      ]);
      return;
    }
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
    const review = reviewSummary(step.review);
    const result = step.sampling?.selected === false && step.status === "gated"
      ? t("未送审", "Not sampled")
      : review ? lookup(reviewResults, step.review.result) : lookup(statuses, step.status);
    head.append(el("strong", review ? t("群聊短读", "Group review") : kinds[step.kind]));
    if (result) {
      const badge = el("span", result, "turn-step-state");
      const state = review ? step.review.result : step.status;
      if (["delivered", "completed", "focus"].includes(state)) badge.classList.add("done");
      if (["failed", "rejected", "budget", "invalid", "stale", "unavailable", "discarded"].includes(state))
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
      number(step.planning_rounds) && number(step.planning_round_limit)
        ? t("规划轮数 ", "Planning rounds ") + step.planning_rounds + "/" + step.planning_round_limit : "",
      step.signal === "STOP" && "STOP",
    ]);
    facts(body, [samplingSummary(step.sampling)]);
    if (review) facts(body, [
      t("批次位置 ", "Position in batch ") + step.review.position + "/" + step.review.size,
      step.review.metered_here ? t("本批短读用量记在此条", "Batch usage recorded here") : "",
    ]);
    if (step.kind === "model" && !review && step.attempted === false)
      facts(body, [t("未发起模型请求", "No model request sent")]);
    facts(body, [string(step.plugin), string(step.component)], "turn-step-service");
    if (step.kind === "model") modelInfo(body, step);
    if (["tool", "plugin", "history"].includes(step.kind)) toolInfo(body, step);
    row.append(mark, body);
    return row;
  }

  // Recall queries have their own order, independent of the model and
  // delivery steps. Only render the bounded operator projection.
  const recallModes = {
    automatic: t("自动回忆", "Automatic recall"), tool: t("主动查询", "Tool query"),
  };
  const recallTriggers = {
    explicit: t("明确请求", "Direct request"), implicit: t("上下文线索", "Context cue"),
    spontaneous: t("自发回忆", "Spontaneous recall"),
  };
  const recallOperations = {
    search: t("综合检索", "Search"), timeline: t("时间线", "Timeline"),
    episode: t("经历", "Episode"), person: t("人物", "Person"),
    relations: t("关系", "Relationships"), evidence: t("证据复核", "Evidence check"),
    self_history: t("主体自传", "Life history"), commitments: t("承诺", "Commitments"),
  };
  const memoryKinds = {
    episodic: t("情景", "Episode"), semantic: t("事实", "Fact"),
    social: t("人物与关系", "People & relationships"), expressive: t("表达", "Expression"),
    autobiographical: t("主体自传", "Life history"), prospective: t("目标与承诺", "Goals & commitments"),
  };
  const emptyReasons = {
    model_stop: t("4M 判断无需继续回忆", "4M stopped retrieval"),
    no_evidence: t("没有匹配证据", "No matching evidence"),
    budget: t("预算不足", "Insufficient budget"),
    uncertain_identity: t("人物身份不明确", "Unclear identity"),
    unrelated: t("相关性不足", "Low relevance"),
    already_mentioned: t("近期已提及", "Recently mentioned"),
    declined: t("已按要求跳过", "Skipped on request"),
    unavailable: t("资料不可用", "Material unavailable"),
  };
  const exclusions = {
    unrelated: emptyReasons.unrelated, budget: emptyReasons.budget,
    cooling: emptyReasons.already_mentioned, unavailable: emptyReasons.unavailable,
    withheld: t("不可披露", "Withheld"), archived: t("已冷存", "Archived"),
    not_selected: t("未被 4M 选入", "Not selected by 4M"),
    duplicate: t("与其他候选重复", "Duplicate candidate"),
    conflict: t("冲突证据不全", "Incomplete counterevidence"),
  };
  const channels = [
    t("精确", "Exact"), t("关键词", "Keyword"), t("向量", "Vector"),
    t("情景", "Episode"), t("图谱", "Graph"), t("时间", "Time"), t("多模态", "Multimodal"),
  ];
  const validScore = (value) => number(value) && value <= 10000;
  const validChannels = (values) => Array.isArray(values) && values.length === channels.length &&
    values.every((v) => v === null || number(v));
  const setStops = {
    stop: t("模型选择停止", "Model chose STOP"),
    budget: t("达到上下文预算", "Context budget reached"),
    limit: t("达到条数上限", "Selection limit reached"),
    empty: t("没有候选", "No candidates"),
    protected: t("保留必要证据", "Required evidence protected"),
    fallback: t("回到基础排序", "Base ranking used"),
    complete: t("选择完成", "Selection complete"),
  };
  const setFallbacks = {
    timeout: t("超过时限", "Time limit exceeded"),
    missing_vector: t("缺少向量", "Missing vector"),
    incomplete: t("证据不全", "Incomplete evidence"),
    model: t("模型不可用", "Model unavailable"),
    stale: t("版本或授权已变化", "Version or permission changed"),
    capacity: t("超出处理容量", "Capacity exceeded"),
    not_applicable: t("本次不适用", "Not applicable"),
  };
  function validSetRanker(r) {
    return r == null || (["observe", "apply"].includes(r.mode) &&
      [r.candidates, r.selected, r.steps, r.pattern].every(number) && r.pattern <= 63 &&
      typeof r.personal === "boolean" && lookup(setStops, r.stopped) &&
      (r.fallback == null || lookup(setFallbacks, r.fallback)));
  }
  function rankerFacts(body, r) {
    const observe = r.mode === "observe";
    const count = r.pattern.toString(2).split("1").length - 1;
    facts(body, [
      observe ? t("4M 只读观察 · 沿用基础排序", "4M observation · Base ranking retained")
        : t("4M 集合选择", "4M selection"),
      t("候选 ", "Candidates ") + format.format(r.candidates),
      (observe ? t("预计选中 ", "Predicted picks ") : t("选中 ", "Selected ")) + format.format(r.selected),
      t("步骤 ", "Steps ") + format.format(r.steps),
      setStops[r.stopped],
    ]);
    facts(body, [
      r.personal ? t("使用个体偏好", "Personal adjustment used") : t("未使用个体偏好", "No personal adjustment"),
      t("有效状态 ", "State signals ") + count + " / 6",
      r.fallback == null ? "" : t("回退 · ", "Fallback · ") + setFallbacks[r.fallback],
    ]);
  }
  function validCandidate(c) {
    return lookup(memoryKinds, c?.kind) && typeof c.title === "string" &&
      number(c.version) && c.version > 0 && validScore(c.base) && validScore(c.score) &&
      Number.isSafeInteger(c.personality_delta) && Math.abs(c.personality_delta) <= 10000 &&
      typeof c.injected === "boolean" && typeof c.cited === "boolean" &&
      number(c.paths) && validChannels(c.ranks) &&
      (c.set_position == null || (number(c.set_position) && c.set_position > 0)) &&
      (c.excluded == null || lookup(exclusions, c.excluded));
  }
  function validRecall(q) {
    return lookup(recallModes, q?.mode) && lookup(recallTriggers, q.trigger) &&
      lookup(recallOperations, q.operation) && validScore(q.recall) &&
      Array.isArray(q.topics) && q.topics.every((v) => typeof v === "string") &&
      validSetRanker(q.set_ranker) && validChannels(q.channels) && Array.isArray(q.candidates) && q.candidates.every(validCandidate) &&
      (q.empty == null || lookup(emptyReasons, q.empty)) &&
      [q.tokens, q.filtered, q.duplicates].every(number) && Number.isFinite(q.elapsed_ms) && q.elapsed_ms >= 0;
  }
  function channelValues(values, ranks = false) {
    const box = el("div", undefined, "turn-recall-metrics");
    const title = ranks ? t("各路名次", "Rank by channel") : t("各路命中", "Hits by channel");
    const grid = el("dl");
    values.forEach((value, i) => {
      const field = el("div");
      const display = value === null ? t("未执行", "Not run") :
        ranks && value === 0 ? t("未命中", "No hit") :
        (ranks ? "#" : "") + format.format(value);
      field.append(el("dt", channels[i]), el("dd", display));
      grid.append(field);
    });
    box.append(el("strong", title), grid);
    return box;
  }
  function disclosure(s, summary, draw, cls) {
    const details = el("details", undefined, cls);
    const content = el("div", undefined, "turn-recall-body");
    details.append(summary, content);
    details.ontoggle = () => {
      content.replaceChildren();
      if (!details.open || !details.isConnected || !opened.has(s)) return;
      if (!available(s)) return collapse(s);
      draw(content);
    };
    return details;
  }
  function candidateRow(s, item, candidates, ranker) {
    const summary = el("summary");
    const title = el("bdi", string(item.title) || memoryKinds[item.kind]);
    summary.append(title);
    const note = el("span", [
      "v" + item.version,
      ranker && item.set_position != null
        ? (ranker.mode === "observe" || ranker.fallback != null
          ? t("4M 预估位次 ", "4M predicted ") : t("4M 选择位次 ", "4M selection ")) + "#" + item.set_position
        : "",
      item.injected ? t("已注入", "Injected") : t("未注入", "Not injected"),
      item.cited ? t("已明确引用", "Explicitly cited") : t("无明确引用", "No explicit citation"),
      lookup(exclusions, item.excluded),
    ].filter(Boolean).join(" · "), "turn-step-meta");
    summary.append(note);
    const li = el("li");
    li.append(disclosure(s, summary, (body) => {
      const delta = item.personality_delta;
      facts(body, [memoryKinds[item.kind], t("证据路径 ", "Evidence paths ") + format.format(item.paths)]);
      facts(body, [
        t("基础分 ", "Base ") + format.format(item.base),
        t("人格增量 ", "Personality adjustment ") + (delta > 0 ? "+" : "") + format.format(delta),
        t("排序分 ", "Final score ") + format.format(item.score),
      ], "turn-recall-score");
      // The visible score order can differ from selection priority. Count
      // strictly higher scores so tied candidates share the same position.
      const rank = (field) => 1 + candidates.filter((other) => other[field] > item[field]).length;
      facts(body, [t("按分数排名 ", "Rank by score ") + "#" + rank("base") + " → #" + rank("score")]);
      body.append(channelValues(item.ranks, true));
    }, "turn-recall-candidate"));
    return li;
  }
  function queryRow(s, q, i) {
    const summary = el("summary");
    summary.append(el("strong", (i + 1) + ". " + recallModes[q.mode] + " · " + recallOperations[q.operation]));
    const counts = [
      t("候选 ", "Candidates ") + format.format(q.candidates.length),
      t("已注入 ", "Injected ") + format.format(q.candidates.filter((c) => c.injected).length),
      t("明确引用 ", "Explicit citations ") + format.format(q.candidates.filter((c) => c.cited).length),
    ];
    summary.append(el("span", counts.join(" · "), "turn-step-meta"));
    if (q.empty != null)
      summary.append(el("span", t("未召回 · ", "No recall · ") + emptyReasons[q.empty], "turn-recall-empty"));
    return disclosure(s, summary, (body) => {
      facts(body, [recallTriggers[q.trigger],
        t("触发分 ", "Recall score ") + format.format(q.recall) + " / " + format.format(10000),
        format.format(q.elapsed_ms) + " ms"]);
      if (q.topics.length) {
        const topics = el("p", t("话题", "Topics"), "turn-recall-topics");
        let prior = 0;
        for (const topic of q.topics) {
          const caption = topic === "current" ? t("当前消息", "Current message")
            : topic === "prior" ? t("历史线索 ", "Earlier cue ") + ++prior : topic;
          topics.append(el("bdi", caption));
        }
        body.append(topics);
      }
      body.append(channelValues(q.channels));
      if (number(q.personality_adjusted) && q.personality_adjusted > 0)
        facts(body, [t("规则调整候选 ", "Rule adjustments ") + format.format(q.personality_adjusted)]);
      if (q.set_ranker) rankerFacts(body, q.set_ranker);
      facts(body, [
        t("已过滤 ", "Filtered ") + format.format(q.filtered),
        t("已去重 ", "Duplicates removed ") + format.format(q.duplicates),
      ]);
      facts(body, [t("额外上下文估算 ", "Estimated extra context ") + format.format(q.tokens) + " tokens"]);
      if (!q.candidates.length) return;
      const list = el("ol", undefined, "turn-recall-candidates");
      list.setAttribute("role", "list");
      list.setAttribute("aria-label", t("候选记忆", "Candidate memories"));
      list.append(...q.candidates.map((item) => candidateRow(s, item, q.candidates, q.set_ranker)));
      body.append(list);
    }, "turn-recall-query");
  }
  function appendRecall(s, queries) {
    const group = el("section", undefined, "turn-recalls");
    const heading = el("h3", t("回忆过程", "Memory recall"));
    heading.id = s.panel.id + "-recall";
    group.setAttribute("aria-labelledby", heading.id);
    group.append(heading, ...queries.map((q, i) => queryRow(s, q, i)));
    s.panel.append(group);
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
    s.projection = null;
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

  // A write in another room advances the Life cursor too. Recheck each
  // expanded turn without rebuilding unchanged disclosures or moving focus.
  function refresh(revision) {
    for (const s of opened) void load(s, revision);
  }

  async function load(s, revision = null) {
    if (!available(s)) return collapse(s);
    const background = revision !== null;
    opened.add(s);
    expanded(s, true);
    s.controller?.abort();
    const controller = s.controller = new AbortController();
    const valid = () => opened.has(s) && s.controller === controller && !controller.signal.aborted;
    const state = el("p", t("正在读取过程…", "Loading steps…"), "turn-trace-status");
    state.setAttribute("role", "status");
    if (!background) s.panel.replaceChildren(state);
    s.panel.setAttribute("aria-busy", "true");
    const draw = (message) => {
      s.projection = null;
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
      const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(15000)]);
      const response = await request(path, "GET", undefined, signal);
      const data = await response.json();
      if (!valid()) return;
      if (!available(s) || data.life !== s.life || data.room !== s.room || data.event !== s.question ||
          !number(data.revision) || (background && data.revision < revision)) return collapse(s);
      if (data.state !== "available") return withhold(lookup(states, data.state) || states.revoked);
      const steps = Array.isArray(data.steps) ? data.steps.filter((step) => lookup(kinds, step?.kind)) : [];
      const queries = Array.isArray(data.recall) ? data.recall.filter(validRecall) : [];
      if (!steps.length && !queries.length)
        return draw(t("本轮暂无可显示的步骤。", "No steps available for this turn."));
      const projection = JSON.stringify([steps, queries, data.cross_chat]);
      if (background && projection === s.projection) return;
      s.projection = projection;
      s.panel.replaceChildren(state);
      if (steps.length) {
        const timeline = el("ol", undefined, "turn-trace-list");
        timeline.setAttribute("role", "list");
        timeline.append(...steps.map(stepRow));
        state.textContent = steps.length + t(" 个步骤", steps.length === 1 ? " step" : " steps");
        s.panel.append(timeline);
      } else {
        state.textContent = queries.length + t(" 次查询", queries.length === 1 ? " query" : " queries");
      }
      if (data.cross_chat) s.panel.append(el("p", t(
        "本轮查阅了其他会话。这里显示调用步骤和用量，原文与相关思考仅限本轮规划。",
        "This turn consulted other chats. Steps and usage are visible here. Source excerpts and related reasoning stay private.",
      ), "small"));
      if (queries.length) appendRecall(s, queries);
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
        if (!background) reveal(s);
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
  return { attach, reset, refresh, reviewSummary, samplingSummary };
})();
