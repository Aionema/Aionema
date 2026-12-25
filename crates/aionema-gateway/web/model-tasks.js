"use strict";

window.modelTasks = (() => {
  const path = "/api/model-tasks";
  const labels = {
    replyer: uiText("回复 · Replyer", "Replyer"),
    planner: uiText("规划 · Planner", "Planner"),
    learner: uiText("学习整理 · Learner", "Learner"),
    vision: uiText("图片理解", "Image understanding"),
    text_embedding: uiText("文字向量", "Text embeddings"),
    image_embedding: uiText("图片向量", "Image embeddings"),
  };
  const descriptions = {
    replyer: uiText("把规划草稿或工具结果写成最终回复，也可以保持沉默。",
      "Writes the final reply from a draft or tool result and can stay silent."),
    planner: uiText("理解消息，决定是否回应、等待或使用工具。", "Interprets messages and decides whether to reply, wait or use a tool."),
    learner: uiText("学习表达和黑话，整理长期记忆、人物和表情包。用例达到学习设置中的门槛后，在后台结合上下文推断含义或用法。",
      "Learns expressions and slang, and organizes lasting memories, people and stickers. At the usage threshold in Learning settings, the Learner infers meaning or usage from context in the background."),
    vision: uiText("为获准使用的图片生成文字描述。", "Describes images approved for processing."),
    text_embedding: uiText("将文字转为向量，按语义检索记忆。", "Encodes text for semantic memory search."),
    image_embedding: uiText("将图片转为向量，查找相似图片。", "Encodes images to find visually similar ones."),
  };
  const chatRole = (task) => ["planner", "replyer", "learner"].includes(task);
  const tuningKey = (task) => task === "planner" ? "chat" : task;
  const number = new Intl.NumberFormat(uiLocale(), { maximumFractionDigits: 8 });
  let current = null;

  function authorized() {
    return store.view === "models" && canManageLife();
  }
  function active(s) {
    return s && s === current && authorized() && !s.controller.signal.aborted &&
      !s.panel.hidden && s.life === $("life-id").textContent && s.operator === $("operator").textContent;
  }
  function reset() {
    current?.controller.abort();
    if (current) for (const task of current.tickets.keys()) forget(current, task);
    current = null;
    const panel = $("model-tasks");
    panel.hidden = true;
    panel.inert = false;
    panel.removeAttribute("aria-busy");
    panel.replaceChildren();
  }
  function matches(profile, record) {
    return (
      !!profile &&
      !!record &&
      profile.name === record.name &&
      profile.generation === record.generation
    );
  }
  function applied(profile, binding, probe) {
    return (
      binding?.valid &&
      matches(profile, binding) &&
      binding.probe.fingerprint === probe.fingerprint &&
      binding.probe.returned_model === probe.returned_model &&
      binding.probe.dimensions === probe.dimensions
    );
  }
  function usage(counts = {}) {
    const values = [
      [uiText("输入", "Input"), counts.input],
      [uiText("输出", "Output"), counts.output],
      [uiText("合计", "Total"), counts.total],
    ].filter(([, value]) => value != null);
    if (!values.length)
      return uiText("服务未返回用量", "The service did not report token usage.");
    return (
      uiText("用量（tokens） · ", "Tokens · ") + values.map(([k, n]) => k + " " + n).join(" · ")
    );
  }
  function latest(last, profiles) {
    const result = el("div", undefined, "model-task-result");
    result.tabIndex = -1;
    const { probe } = last;
    const title = [
      last.name,
      profiles.some((p) => matches(p, last)) ? "" : uiText("旧配置", "Previous settings"),
      date(last.at),
    ].filter(Boolean);
    if (last.error) {
      result.append(
        el("strong", uiText("试测失败 · ", "Test failed · ") + title.join(" · "), "feedback"),
        el("p", uiError(last.error)),
      );
      return result;
    }
    if (!probe) {
      result.append(
        el("strong", uiText("试测尚无结果 · ", "Test pending · ") + title.join(" · ")),
        el(
          "p",
          uiText(
            "可稍后重新读取。再次试测会发起新请求。",
            "Refresh for the result. Running another test sends a new request.",
          ),
          "small",
        ),
      );
      return result;
    }
    title.push(probe.latency_ms + " ms");
    if (probe.dimensions != null) title.push(probe.dimensions + uiText(" 维", " dimensions"));
    result.append(el("strong", uiText("试测成功 · ", "Test passed · ") + title.join(" · ")));
    if (probe.preview) result.append(el("p", probe.preview, "detail-text"));
    if (!last.generation.startsWith("local-e5/"))
      result.append(el("p", usage(probe.usage), "small"));
    const details = el("details");
    details.append(
      el("summary", uiText("模型信息", "Model details")),
      el(
        "p",
        uiText("返回模型 · ", "Reported model · ") +
          (probe.returned_model || uiText("未提供", "Not provided")),
      ),
      el("p", uiText("任务指纹", "Task fingerprint")),
      el("code", probe.fingerprint),
    );
    result.append(details);
    return result;
  }
  function taskState(s, task) {
    if (chatRole(task)) {
      const role = s.chat[task];
      const follows = task === "replyer" && role.mode === "inherit";
      const profiles = s.chat.profiles.filter((p) => p.provider !== "local");
      const state = task === "learner" && role.mode === "planner"
        ? uiText("由规划模型整理", "Handled by Planner")
        : follows
        ? role.valid ? uiText("跟随规划", "Follows Planner") : uiText("等待规划模型", "Needs Planner")
        : role.valid ? task === "replyer" ? uiText("独立回复", "Separate") : uiText("已应用", "Active")
        : role.target ? uiText("需重新核对", "Needs review") : uiText("未配置", "Not configured");
      return { task, profiles, state, follows, target: role.target, valid: role.valid, version: role.version };
    }
    const item = s.media.items.find((row) => row.task === task);
    const profiles = s.media.profiles.filter((p) => p.tasks.includes(task));
    const valid = !!item.binding?.valid;
    const state = !item.binding ? uiText("未配置", "Not configured")
      : valid ? uiText("已应用", "Active") : uiText("需重新试测", "Retest required");
    return { ...item, profiles, state, target: item.binding, valid };
  }
  function parameters(s, task, profile) {
    if (profile?.provider === "local_e5")
      return uiText("使用「本机推理」的设备设置", "Uses the device selected under Local inference");
    const key = tuningKey(task);
    const pin = s.tuning.profiles.find((p) => matches(p, profile));
    const effective = pin?.effective[key];
    const values = effective || {
      ...(["replyer", "learner"].includes(key) ? s.tuning.defaults.chat : {}),
      ...s.tuning.defaults[key],
    };
    const text = [];
    if (!effective) text.push(uiText("任务默认", "Task defaults"));
    if (!task.endsWith("_embedding")) {
      text.push(uiText("温度 ", "Temp ") + (values.temperature == null ? uiText("默认", "default") : number.format(values.temperature)));
      if (values.top_p != null) text.push("Top P " + number.format(values.top_p));
      const visionBudget = task === "vision" ? s.tuning.vision_output_tokens : null;
      text.push(number.format(visionBudget ?? values.max_output_tokens ?? 1024) + " tokens");
      if (values.reasoning_effort) text.push(uiText("思考 ", "Effort ") + values.reasoning_effort);
      if (values.reasoning_summary && chatRole(task)) text.push(uiText("请求摘要", "Summary requested"));
    }
    text.push(uiText("超时 ", "Timeout ") + number.format(values.timeout_seconds ?? 60) + " s");
    return text.join(" · ");
  }
  function control(s, task, kind, label, run, cls) {
    const node = button(label, () => {
      if (active(s) && node.isConnected && !s.busy) return run();
    }, cls);
    node.id = "model-task-" + task + "-" + kind;
    node.setAttribute("aria-label", labels[task] ? label + " · " + labels[task] : label);
    return node;
  }
  function summary(s, info) {
    const { task, target, profiles, valid, state, follows } = info;
    const box = el("section", undefined, "model-task");
    box.id = "model-task-" + task;
    const heading = el("div", undefined, "rowhead");
    const title = el("h3", labels[task]);
    title.id = box.id + "-title";
    box.setAttribute("aria-labelledby", title.id);
    const badge = el("span", state, "model-task-badge");
    if (valid) badge.classList.add("active");
    else if (target) badge.classList.add("invalid");
    heading.append(title, badge);
    const assigned = profiles.find((p) => matches(p, target));
    const pin = assigned || target;
    const model = el("strong", (task === "learner" && !pin ? uiText("按原有分工学习", "Standard learning") : pin?.name) || uiText("未指定模型", "No model assigned"), "model-task-name");
    const extra = [window.modelWorkspace.protocolLabel(pin?.provider), pin?.model];
    if (info.binding?.probe?.dimensions != null)
      extra.push(info.binding.probe.dimensions + uiText(" 维", " dimensions"));
    const description = follows
      ? uiText("由规划模型直接回复。也可指定模型单独撰写。", "The Planner replies directly. Choose a separate model to write the final text.")
      : descriptions[task];
    box.append(heading, el("p", description, "small"), model);
    if (extra.some(Boolean)) box.append(el("span", extra.filter(Boolean).join(" · "), "small"));
    const params = parameters(s, follows ? "planner" : task, valid ? assigned : null);
    if (task !== "learner" || pin) box.append(el("p", params, "model-task-values"));
    if (task === "learner") {
      const { calls, failed, saved, tokens, unreported } = s.chat.learner.today;
      const stats = uiText(
        '今日（UTC）调用 ' + calls + ' 次，保存 ' + saved + ' 条，失败或失效 ' + failed + ' 次',
        'Today (UTC) · ' + calls + ' calls · ' + saved + ' saved · ' + failed + ' failed or stale');
      box.append(el("p", stats + " · " + tokens + " tokens" +
        (unreported ? uiText("（" + unreported + " 次用量未知）", " (" + unreported + " unreported)") : ""), "small"));
    }
    const footer = el("div", undefined, "model-task-footer");
    const edit = control(s, task, "settings", uiText("设置", "Settings"), () => {
      s.editing = task;
      display(s);
      const select = $("model-task-" + task + "-service");
      (select.disabled ? $("model-task-" + task + "-library") : select).focus();
    });
    if (task === "vision" && store.owner && canManageLife()) {
      footer.append(control(s, task, "output-tokens", uiText("输出 Token 上限", "Output token limit"),
        () => window.modelWorkspace.visionOutputTokens()));
    }
    footer.append(edit);
    box.append(footer);
    return box;
  }
  function sampleNote(task) {
    const sample = chatRole(task) ? uiText("模拟对话", "a sample conversation")
      : task === "text_embedding" ? uiText("试测短句", "a sample sentence")
      : uiText("蓝底红圆 PNG", "a PNG of a red circle on a blue background");
    return uiText("试测会向所选服务发送" + sample + "和对应的试测指令，可能产生费用。可在研究模式中核对。",
      "Testing sends " + sample + " and the configured test instructions to this service. Review them in Research mode. Charges may apply.");
  }
  function chatResult(ticket) {
    const result = el("div", undefined, "model-task-result");
    result.tabIndex = -1;
    const data = ticket.result;
    result.append(el("strong", [uiText("试测成功", "Test passed"), ticket.profile.name,
      data.latency_ms + " ms"].join(" · ")));
    if (data.preview) result.append(el("p", data.preview, "detail-text"));
    if (data.returned_model)
      result.append(el("p", uiText("返回模型 · ", "Reported model · ") + data.returned_model, "small"));
    result.append(el("p", usage(data.usage), "small"));
    return result;
  }

  function editor(s, info) {
    const { task, profiles, binding, last, target } = info;
    const chat = chatRole(task), replyer = task === "replyer", planner = task === "planner";
    const key = tuningKey(task);
    const id = "model-task-" + task;
    const row = el("section", undefined, "model-task-editor");
    row.id = id;
    const header = el("div", undefined, "rowhead");
    const back = control(s, task, "back", uiText("← 返回分工", "← Back to tasks"), () => {
      s.editing = null;
      display(s);
      $(id + "-settings").focus();
    }, "quiet");
    header.append(el("h3", labels[task]), back);
    const activeName = [info.state, target?.name, target?.model].filter(Boolean).join(" · ");
    row.append(header, el("p", activeName, "model-task-active"));
    const select = el("select");
    select.id = id + "-service";
    select.autocomplete = "off";
    const label = el("label", uiText("选择模型", "Choose model"));
    label.htmlFor = select.id;
    select.append(new Option(profiles.length
      ? uiText("选择模型", "Choose a model") : uiText("暂无可用模型", "No eligible models"), ""));
    for (const p of profiles)
      select.append(new Option([p.name, window.modelWorkspace.protocolLabel(p.provider), p.model].join(" · "), p.name));
    select.disabled = !profiles.length;
    const chosen = s.choices.has(task) ? s.choices.get(task) : (last ?? target);
    select.value = profiles.find((p) => matches(p, chosen))?.name ?? "";
    const profile = () => profiles.find((p) => p.name === select.value);
    const defaults = control(s, task, "tuning", uiText("任务默认参数", "Task defaults"),
      () => window.modelTuning.task(key, defaults, profile()?.name ?? null), "quiet");
    defaults.setAttribute("aria-haspopup", "dialog");
    const override = control(s, task, "override", chat
      ? uiText("此模型的角色参数", "Role overrides") : uiText("通用模型参数", "Model parameters"), () => {
      if (!profile()) return;
      if (chat) return window.modelTuning.role(key, profile(), override);
      return window.modelTuning.profile(profile(), override);
    }, "quiet");
    override.setAttribute("aria-haspopup", "dialog");
    const params = el("p", undefined, "model-task-values");
    const tools = el("div", undefined, "model-task-controls");
    tools.append(defaults, override);
    row.append(label, select, params, tools);
    if (!profiles.length)
      row.append(control(s, task, "library", uiText("打开模型库", "Open model library"), () => window.modelWorkspace.library()));
    const sample = el("p", sampleNote(task), "small");
    sample.id = id + "-sample";
    sample.hidden = !profiles.length;
    const note = el("p", undefined, "model-task-notice");
    note.id = id + "-effect";
    if (replyer) {
      note.textContent = uiText(
        "独立回复服务根据获准的上下文和规划草稿撰写最终消息。每次规划和撰写分别计入用量。",
        "A separate Replyer writes the final message from authorized context and the Planner’s draft. Each planning and writing call is metered separately.",
      );
      if (!s.chat.planner.valid)
        note.append(el("strong", uiText("先设置规划模型，再应用独立回复。", "Set up the Planner before applying a separate Replyer.")));
    } else if (task === "learner") {
      note.textContent = uiText(
        "先设置规划模型。启用后，整理模型在沉默等决定或回复送达后单独调用，接收本会话获准的来信、同一发言人的近期原文或已授权的表情包描述。高频用语按学习设置的门槛在后台推断。未绑定时沿用规划模型。每次调用单独计费。",
        "Set up the Planner first. After a non-sending decision or a delivered reply, the Learner processes the authorized message, recent messages from that sender in this chat or a sticker description. Authorize sticker descriptions separately in visual memory. Learning settings apply. Calls are billed separately. Without a separate Learner, the Planner model handles learning and background interpretation.");
    } else if (planner) {
      note.textContent = uiText("应用后，所有获准会话共用此规划模型。切换会取消旧模型尚未发出的回复。",
        "This Planner applies to all authorized chats. Switching cancels unsent replies from the previous model.");
    } else if (task === "text_embedding") {
      note.textContent = uiText(
        "文字语义记忆按会话授权，图文记忆另行授权。切换模型会清除依赖原模型的授权和索引。",
        "Authorize semantic text memory per chat and visual memory separately. Switching models clears the previous model’s grants and indexes.",
      );
    } else {
      note.textContent = uiText("图文记忆的访问权限由部署者另行授权。",
        "The deployer authorizes access to visual memory separately.");
    }
    const feedback = el("div", undefined, "model-task-feedback");
    feedback.id = id + "-feedback";
    feedback.setAttribute("role", "status");
    feedback.tabIndex = -1;
    const probe = control(s, task, "probe", uiText("试测", "Test"), () => {
      const p = profile();
      if (p) return submit(s, info, "probe", { name: p.name, generation: p.generation }, p);
    });
    probe.setAttribute("aria-describedby", sample.id);
    const bind = (probe_id) => submit(s, info, "bind", { probe_id });
    const canApply = () => {
      const p = profile();
      if (!p) return false;
      if (!chat) return matches(p, last) && !!last.id && !last.error &&
        last.probe?.task === task && !applied(p, binding, last.probe);
      return (planner || s.chat.planner.valid) &&
        !(info.valid && !info.follows && matches(p, target));
    };
    const apply = control(s, task, "apply", replyer
      ? uiText("应用独立回复", "Apply separate Replyer") : uiText("应用", "Apply"),
      () => {
        if (!canApply()) return;
        if (!chat) return bind(last.id);
        const { name, generation } = profile();
        return submit(s, info, "bind", {
          name, generation, planner_version: s.chat.planner.version, tuning_version: s.chat.tuning_version,
        });
      });
    apply.setAttribute("aria-describedby", note.id);
    const actions = el("div", undefined, "model-task-controls model-task-actions");
    actions.append(probe, apply);
    if (replyer && !info.follows)
      actions.append(control(s, task, "inherit", uiText("恢复跟随规划", "Follow Planner"), () => bind(null)));
    if ((!chat && binding) || (task === "learner" && target))
      actions.append(control(s, task, "disable", uiText("停用", "Disable"), () => bind(null)));
    const output = el("div");
    function sync() {
      const p = profile();
      const local = p?.provider === "local_e5";
      tools.hidden = local;
      sample.textContent = local ? uiText(
        "试测会在本机将同一条合成短句分别编码为查询和文档，输出 384 维向量。停用 Ethos5M 后需重新试测、应用并授权。",
        "The local test encodes one sample sentence as both a query and a passage, each with 384 dimensions. After disabling Ethos5M, retest, reapply and authorize again.",
      ) : sampleNote(task);
      params.textContent = (replyer ? uiText("独立回复 · ", "Separate Replyer · ") : "") + parameters(s, task, p);
      probe.disabled = !p;
      override.disabled = !p || local;
      apply.disabled = !canApply();
      apply.classList.toggle("primary", !apply.disabled);
      output.replaceChildren();
      const ticket = s.tickets.get(task);
      if (ticket && matches(p, ticket.profile)) output.append(chatResult(ticket));
      if (last) output.append(latest(last, profiles));
    }
    select.onchange = () => {
      s.choices.set(task, profile() || null);
      feedback.textContent = "";
      sync();
    };
    sync();
    row.append(sample, note, actions, feedback, output);
    if (planner && info.target) {
      const detach = el("details", undefined, "model-task-detach");
      detach.append(el("summary", uiText("解绑规划模型", "Unassign Planner")),
        el("p", uiText(
          "解绑后，所有会话的外部规划和回复会暂停。",
          "Unassigning pauses external planning and replies in all chats.",
        ), "small"),
        control(s, task, "disable", uiText("确认解绑", "Confirm unassignment"), () => bind(null)));
      row.append(detach);
    }
    return row;
  }
  function display(s) {
    if (s.editing) {
      s.content.replaceChildren(editor(s, taskState(s, s.editing)));
      return;
    }
    const grid = el("div", undefined, "model-task-grid");
    for (const task of Object.keys(labels)) grid.append(summary(s, taskState(s, task)));
    if (store.owner) grid.append(window.searchService.card(s));
    s.content.replaceChildren(grid);
    if (!s.chat.profiles.length && store.owner) {
      const first=el("div",undefined,"model-task-setup");
      first.append(el("span",uiText("先设置供应商，再添加模型并分配工作。","Connect a provider, add a model and assign its tasks.")),
        button(uiText("设置供应商","Set up provider"),()=>window.modelWorkspace.provider(),"primary"));
      s.content.prepend(first);
    }
  }
  function forget(s, task) {
    clearTimeout(s.tickets.get(task)?.timer);
    s.tickets.delete(task);
  }
  function chatTicket(s, info, profile, result, start) {
    if (result.role !== info.task || result.version !== info.version ||
        typeof result.probe_id !== "string" || !result.probe_id)
      throw Object.assign(new Error(), { status: 409 });
    const expires = start + 15 * 60 * 1000;
    const ticket = { profile, result, expires };
    s.tickets.set(info.task, ticket);
    ticket.timer = setTimeout(() => {
      if (!active(s) || s.tickets.get(info.task) !== ticket) return;
      forget(s, info.task);
      if (s.editing !== info.task || s.busy) return;
      display(s);
    }, Math.max(0, expires - Date.now()));
  }
  function busy(s, flag) {
    s.busy = flag;
    s.panel.inert = flag;
    s.panel.setAttribute("aria-busy", String(flag));
  }
  async function read(s, endpoint, body) {
    const response = await request(endpoint, body ? "POST" : "GET", body, s.controller.signal);
    const data = await response.json();
    if (data.life !== s.life) throw Object.assign(new Error(), { status: 409 });
    return data;
  }
  function failure(s, error) {
    if (!active(s)) return;
    const stale = error.status === 409;
    const failed = "模型试测失败。请检查服务、凭据和 JSON 回复格式。";
    const text = stale ? uiText("模型、参数或试测结果已变化。请重新读取后再试。",
      "Models, parameters or test results changed. Refresh before trying again.")
      : error.message === failed ? uiText(failed, "The model test failed. Check the service, credentials and JSON reply format.")
        : uiError(error.message);
    const alert = el("p", text, "feedback");
    alert.tabIndex = -1;
    alert.setAttribute("role", "alert");
    if (s.editing && s.chat && error.status === 400) {
      display(s);
      $("model-task-" + s.editing + "-feedback").append(alert);
    } else {
      s.choices.clear();
      s.editing = null;
      for (const task of s.tickets.keys()) forget(s, task);
      s.content.replaceChildren(alert);
    }
    alert.focus();
  }
  function finish(s) {
    if (s !== current) return;
    if (!active(s)) return reset();
    busy(s, false);
    if (s.refresh) render();
  }
  async function submit(s, info, operation, fields, profile) {
    if (!active(s) || s.busy || info.task !== s.editing) return;
    const task = info.task;
    const chat = chatRole(task), bind = operation === "bind";
    const id = "model-task-" + task;
    const body = { life: s.life, version: info.version, ...fields };
    if (chat) body.role = task;
    else body.task = task;
    const started = Date.now();
    let notice;
    if (chat) forget(s, task);
    busy(s, true);
    $(id + "-feedback").textContent = bind ? uiText("正在保存…", "Saving…") : uiText("正在试测…", "Testing…");
    try {
      const data = await read(s, path + (chat ? "/chat/" : "/") + operation, body);
      if (!active(s)) return;
      if (!chat) s.media = data;
      else if (!bind) chatTicket(s, info, profile, data, started);
      else {
        s.chat = data;
        acceptProfiles({
          ...store.profiles,
          global_model: data.planner.target?.name ?? null,
          global_version: data.planner.version,
        });
        for (const role of s.tickets.keys()) forget(s, role);
      }
      busy(s, false);
      if (bind) {
        s.refresh = false;
        s.choices.delete(task);
        s.editing = null;
        display(s);
        const message = fields.probe_id || fields.name ? uiText("已应用", "Applied")
          : task === "replyer" ? uiText("已恢复跟随规划", "Following Planner")
          : uiText("已停用", "Disabled");
        notice = labels[task] + " · " + message;
        $(id + "-settings").focus();
      } else {
        display(s);
        $(id).querySelector(".model-task-result")?.focus();
      }
    } catch (error) {
      if (!active(s)) return;
      busy(s, false);
      failure(s, error);
      return;
    } finally {
      finish(s);
    }
    if (bind && active(s)) {
      const sameSession = () => authorized() && s.life === $("life-id").textContent &&
        s.operator === $("operator").textContent;
      try {
        await window.modelWorkspace.changed(notice);
        if (sameSession() && !current?.editing) $(id + "-settings")?.focus({ preventScroll: true });
      } catch (error) {
        if (sameSession()) status(uiError(error.message));
      }
    }
  }
  async function load(s) {
    busy(s, true);
    try {
      const [chat, media, tuning] = await Promise.all([
        read(s, path + "/chat"), read(s, path), read(s, "/api/model-tuning"),
      ]);
      if (!active(s)) return;
      const remote = media.profiles.filter((p) => p.provider !== "local_e5");
      if (chat.tuning_version !== tuning.version ||
          chat.profiles.length !== tuning.profiles.length ||
          remote.length !== tuning.profiles.length ||
          !tuning.profiles.every((p) => chat.profiles.some((v) => matches(v, p)) &&
            remote.some((v) => matches(v, p))))
        throw Object.assign(new Error(), { status: 409 });
      Object.assign(s, { chat, media, tuning });
      display(s);
    } catch (error) {
      if (!active(s)) return;
      busy(s, false);
      failure(s, error);
    } finally {
      finish(s);
    }
  }
  function render(selection) {
    if (!authorized()) return reset();
    if (active(current) && current.busy) {
      current.refresh = true;
      return;
    }
    const previous = active(current) ? current : null;
    reset();
    const panel = $("model-tasks");
    const s = current = {
      panel, life: $("life-id").textContent, operator: $("operator").textContent,
      choices: previous?.choices || new Map(), tickets: new Map(),
      editing: previous?.editing ?? null, content: el("div"), controller: new AbortController(),
    };
    if (selection?.task && Object.hasOwn(labels, selection.task)) {
      s.editing = selection.task;
      if (selection.model) s.choices.set(selection.task, selection.model);
    }
    const heading = el("div", undefined, "rowhead model-tasks-heading");
    const title = el("h2", uiText("模型分工", "Model tasks"));
    title.id = "model-tasks-title";
    title.tabIndex = -1;
    panel.setAttribute("aria-labelledby", title.id);
    const actions = el("div", undefined, "model-task-controls");
    actions.append(control(s, "all", "refresh", uiText("重新读取", "Refresh"), () => render(), "quiet"));
    heading.append(title, actions);
    const hint = el("p", uiText("所有会话共用这些分工。试测使用合成样本，图文记忆需另行授权。",
      "These assignments apply across chats. Tests use synthetic samples. Visual memory requires separate permission."), "small");
    s.content.append(el("p", uiText("正在读取分工和参数…", "Loading tasks and parameters…"), "small"));
    panel.replaceChildren(heading, hint, s.content);
    panel.hidden = false;
    return load(s);
  }
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);
  return { render, reset };
})();
