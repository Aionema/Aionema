"use strict";

// Drafts exist only for the lifetime of the authorized maintenance session.
(() => {
  const t = uiText;
  const field = (name) => $("research-prompts-" + name);
  const launch = field("open"), dialog = field("dialog"), form = field("form");
  const groups = [
    [t("规划与回复", "Planning and replies"), {
      planner: t("规划 · Planner", "Planner"), planner_protocol: t("规划输出协议", "Planner output contract"),
      replyer: t("回复 · Replyer", "Replyer"), replyer_protocol: t("回复输出协议", "Replyer output contract"),
      plan: t("交给回复模型的草稿", "Draft for Replyer"), required_retry: t("必回复重试", "Required reply retry"),
      writer_privacy: t("跨会话回复边界", "Cross-chat replies"), writer_search: t("搜索结果与引用", "Writing with web results"),
      writer_text: t("OpenAI 回复字段说明", "OpenAI reply field"), writer_citations: t("OpenAI 引用字段说明", "OpenAI citation field"),
    }],
    [t("参与与理解", "Participation"), {
      group_review: t("群聊短读", "Group review"), interpretation: t("意图与隐私判断", "Intent and privacy"),
      addressing: t("称呼与提及判断", "Names and mentions"), group_open: t("自主参与", "Open participation"),
      group_silent: t("只观察", "Observe only"), group_addressed: t("只在被提及时自主决定", "Decide when addressed"),
      group_required: t("提及必回", "Always reply to mentions"), group_required_only: t("只回提及且必回", "Only reply to mentions"),
      backlog: t("积压消息", "Backlog"), thread: t("引用上下文", "Reply threads"), reply_target: t("选择引用对象", "Reply target"),
      topic: t("话题归属", "Topic selection"), room: t("会话专属提示词的用法", "Using chat instructions"),
    }],
    [t("图片与表情包", "Images and stickers"), {
      vision: t("图片理解 · 系统指令", "Vision instructions"), vision_query: t("图片理解 · 提问", "Vision question"),
      pictures: t("规划时使用图文记录", "Using pictures in plans"),
      image_embedding: t("图片向量 · 兼容接口", "Compatible image embeddings"),
    }],
    [t("学习与人格", "Learning and personality"), {
      learner: t("学习整理 · Learner", "Learner"), language_review: t("黑话释义与表达用法", "Slang meanings and expression usage"), separate_learner: t("独立学习分工", "Separate learner"),
      preferences: t("喜好与厌恶演变", "Preference updates"), personality: t("Ethos5M 人格状态", "Ethos5M state"),
      reflection: t("反思与整理", "Reflection"),
    }],
    [t("记忆与跨会话", "Memory and sharing"), {
      recollections: t("回忆证据与引用", "Recollection evidence"), memory: t("记忆查询工具", "Memory queries"),
      memory_result: t("记忆查询结果", "Memory results"), shared: t("共享知识", "Shared knowledge"),
      people: t("跨会话人物查询", "Cross-chat lookup"), people_result: t("人物查询结果", "Cross-chat results"),
    }],
    [t("搜索与插件", "Web search and plugins"), {
      search: t("发起搜索", "Search requests"), search_result: t("搜索后再规划", "Plan after search"),
      tool: t("调用插件工具", "Plugin tools"), tool_result: t("工具结果", "Tool results"),
      plugin_hints: t("插件建议", "Plugin suggestions"), plugin_system: t("插件生成 · 系统指令", "Plugin generation · System"),
      plugin_user: t("插件生成 · 最后提问", "Plugin generation · Final user message"),
    }],
    [t("主动发言与约定", "Proactive messages"), {
      initiative: t("主动发言规则", "Proactive planning"), opening: t("主动开场", "Open a conversation"),
      wait: t("等待时机", "Waiting"), follow_up: t("后续跟进", "Follow-up"), commitments: t("管理约定", "Track commitments"),
      reminder: t("到期提醒", "Commitment reminder"),
    }],
    [t("研究与回放", "Research and replay"), {
      native: t("原生行动选择", "Native choice"), invitation: t("邀请选择", "Invitation choice"),
      continuity: t("检查点延续", "Checkpoint continuity"),
    }],
    [t("服务试测", "Service tests"), {
      probe_planner: t("规划试测指令", "Planner probe"), probe_replyer: t("回复试测指令", "Replyer probe"),
      probe_learner: t("学习试测指令", "Learner probe"), chat_probe: t("对话连通性指令", "Connectivity test"),
      planner_sample_reply: t("规划示例回复", "Sample plan"), replyer_sample_reply: t("回复示例", "Sample reply"),
      chat_sample: t("模拟对话输入", "Sample conversation"), learner_sample: t("模拟学习输入", "Sample learning input"),
      embedding_sample: t("文字向量试测短句", "Text embedding sample"), search_sample: t("搜索试测词", "Search sample"),
    }],
  ];
  const names = Object.assign({}, ...groups.map(([, items]) => items));
  const roles = Object.keys(names);
  const editor = field("editor"), group = field("group"), picker = field("template");
  const category = key => groups.findIndex(([, entries]) => Object.hasOwn(entries, key));
  const hints = {
    wait: t("{{seconds}} 代表本次等待秒数。", "{{seconds}} is the wait time for this turn."),
    chat_probe: t("{{sample_reply}} 会替换为对应角色的示例回复。", "{{sample_reply}} inserts the selected role’s sample reply."),
    plugin_system: t("{{system}} 代表插件原有的系统指令。省略它会替换原指令。",
      "{{system}} inserts the plugin’s original instructions. Omit it to replace them."),
    plugin_user: t("{{message}} 代表插件发给模型的最后一条用户消息。", "{{message}} inserts the plugin’s final user message."),
    image_embedding: t("适用于兼容接口。修改后须重新授权图片向量，已有图片向量会清除。",
      "For compatible services. Changes clear image vectors and require fresh authorization."),
    group_review: t("群聊合批时使用。如已自定义 Planner 正文，它会放在短读指令前。",
      "Used for group batches. A custom Planner prompt precedes this instruction."),
  };
  const max = 12000;
  let session;

  function eligible() {
    return store.dailyReady && store.lifecycle === "active" && !store.continuity &&
      !store.research && !$("workspace").hidden && !!store.room &&
      store.maintenance?.mode === "maintenance" && !!store.maintenance.branch &&
      Date.now() < store.maintenance.expires_at;
  }
  function valid(s) {
    return !!s && session === s && dialog.open && eligible() &&
      s.access === store.maintenance && s.branch === store.maintenance.branch &&
      s.life === $("life-id").textContent && s.operator === $("operator").textContent &&
      s.room === store.room && !s.controller.signal.aborted;
  }
  function reset() {
    const s = session;
    session = null;
    if (s) {
      clearTimeout(s.timer);
      s.controller.abort();
      s.data = null;
    }
    editor.value = "";
    editor.removeAttribute("aria-invalid");
    editor.readOnly = true;
    picker.replaceChildren();
    group.replaceChildren();
    for (const id of ["scope", "role", "preview", "edits", "count", "error", "note", "message", "record"])
      field(id).textContent = "";
    for (const id of ["body", "discard", "stay", "reload"]) field(id).hidden = true;
    form.removeAttribute("aria-busy");
    field("save").disabled = true;
    if (dialog.open) dialog.close();
    launch.hidden = !eligible();
  }
  function sync() {
    if (session && !valid(session)) reset();
    launch.hidden = !eligible();
  }
  function message(text, error = false) {
    field("message").textContent = text;
    field("message").classList.toggle("feedback", error);
  }
  function problem(text, key) {
    if (key === "embedding_sample" && new TextEncoder().encode(text).length > 8192)
      return t("文字向量试测短句最多 8192 字节。", "Use up to 8192 bytes for the embedding sample.");
    if (!text) return t("请填写提示词或恢复默认值。", "Enter instructions or restore the default text.");
    if (Array.from(text).length > max)
      return t("每项最多 12,000 个字符。", "Each prompt allows up to 12,000 characters.");
    if (/\p{Cc}/u.test(text.replace(/[\n\t]/g, "")))
      return t("请去掉换行和制表符以外的控制字符。", "Remove control characters other than line breaks and tabs.");
    return "";
  }
  const value = key => session.drafts[key].trim();
  const changed = (s, key) => value(key) !== s.data.templates[key];
  const dirty = s => !!s.data && roles.some(key => changed(s, key));
  const invalidKey = () => roles.find(key => problem(value(key), key));
  function options(s) {
    group.replaceChildren(...groups.map(([name, entries], i) => {
      const n = Object.keys(entries).filter(k => changed(s, k)).length;
      return new Option(name + (n ? " · " + n + " *" : ""), i);
    }));
    group.value = String(category(s.role));
    const entries = groups[group.selectedIndex][1];
    picker.replaceChildren(...Object.entries(entries).map(([key, name]) =>
      new Option(name + (changed(s,key) ? " *" : value(key) !== s.data.defaults[key] ? " •" : ""), key)));
    picker.value = s.role;
  }
  function preview(s) {
    const key = s.role;
    if (s.defaults) return s.data.defaults[key];
    if (key === "planner" || key === "planner_protocol")
      return [value("planner"), value("planner_protocol")].join("\n\n");
    if (key === "replyer" || key === "replyer_protocol")
      return [value("replyer"), value("replyer_protocol")].join("\n\n");
    if (key === "group_review" && value("planner") !== s.data.defaults.planner)
      return [value("planner"), value(key)].join("\n\n");
    if (key === "vision" || key === "vision_query")
      return [value("vision"), value("vision_query")].join("\n\n");
    return value(key);
  }

  function render(s) {
    const { data, role } = s;
    const locked = s.busy || !!s.stale;
    form.setAttribute("aria-busy", String(s.busy));
    field("body").hidden = !data;
    field("reload").hidden = s.confirm || s.busy || (!!data && !s.stale);
    field("reload").textContent = s.stale
      ? t("放弃草稿并重新读取", "Discard draft and reload") : t("重新读取", "Reload");
    field("stay").hidden = field("discard").hidden = !s.confirm;
    field("save").hidden = s.confirm || !data;
    if (!data) return;
    const invalid = invalidKey();
    const modified = roles.filter(key => changed(s, key));
    const text = value(role);
    options(s);
    group.disabled = picker.disabled = !!s.busy;
    editor.readOnly = locked;
    editor.setAttribute("aria-invalid", String(!!problem(text, role)));
    field("label").textContent = names[role];
    field("role").textContent = hints[role] || (
      role === "replyer" && !data.split
        ? t("启用独立 Replyer 后使用。", "Used with a separate Replyer.")
        : category(role) === groups.length - 1
        ? t("试测时发送给所选服务，请使用合成内容。", "Sent to the selected test service. Use synthetic content.")
        : t("按照本次调用的用途发送。消息、记忆和工具结果仍按当前权限提供。", "Used when this part of a request applies. Current access rules govern messages, memories and tool results."));
    const atDefault = text === data.defaults[role];
    field("reset").disabled = locked || atDefault;
    field("edits").textContent = (atDefault ? t("默认正文", "Default") : t("自定义", "Custom")) +
      (changed(s, role) ? t(" · 未保存", " · Unsaved") : "");
    field("count").textContent = Array.from(text).length + " / " + max;
    field("error").textContent = problem(text, role) ||
      (invalid ? t("请检查 ", "Check ") + names[invalid] + t(" 的正文。", " instructions.") : "");
    field("live").setAttribute("aria-pressed", String(!s.defaults));
    field("default").setAttribute("aria-pressed", String(s.defaults));
    field("preview").setAttribute("aria-labelledby", field(s.defaults ? "default" : "live").id);
    field("preview").textContent = preview(s);
    field("note").textContent = s.defaults
      ? t("恢复默认只修改当前项的草稿。保存后生效。", "Restore affects only the selected draft. Save to apply.")
      : t("预览不含真实聊天内容。输出格式仍由宿主校验。", "Preview excludes live chat data. The host still validates responses.");
    field("save").disabled = locked || !modified.length || !!invalid;
    if (s.confirm) message(t("放弃未保存的更改并关闭？", "Discard unsaved changes and close?"));
    else if (s.stale && !s.busy)
      message(s.stale, true);
    else if (!s.busy && !s.result) {
      message(modified.length ? t("已修改 " + modified.length + " 项。保存后将取消待发送的旧回复。",
        "Changed prompts · " + modified.length + ". Saving cancels pending replies.") : "");
    }
  }

  function projection(data, s) {
    if (data?.life !== s.life || !Number.isSafeInteger(data.version) || data.version < 0 ||
        typeof data.split !== "boolean" ||
        !roles.every(key => typeof data.templates?.[key] === "string" && !problem(data.templates[key], key) &&
          typeof data.defaults?.[key] === "string" && !problem(data.defaults[key], key)))
      throw new Error("Invalid prompt view");
    return data;
  }

  async function exchange(s, update) {
    if (!valid(s) || s.busy || (update && s.stale)) return;
    s.busy = true;
    s.confirm = false;
    s.result = false;
    message(update ? t("正在保存…", "Saving…") : t("正在读取…", "Loading…"));
    render(s);
    try {
      const response = await request(researchPath("/prompts"), update ? "POST" : "GET",
        update, s.controller.signal);
      if (!valid(s)) return;
      const data = await response.json();
      if (!valid(s)) return;
      if (data?.life !== s.life || (update && data.version < update.version)) {
        reset();
        status(t("主体或设定版本已变化，请重新打开研究模式。", "The Life or settings version changed. Reopen research mode."));
        return;
      }
      s.data = projection(data, s);
      s.stale = false;
      s.drafts = { ...data.templates };
      editor.value = s.drafts[s.role];
      const stamps = [t("版本 ", "Version ") + data.version];
      if (data.updated_at != null)
        stamps.push(new Date(data.updated_at).toLocaleString(uiLocale(), { dateStyle: "medium", timeStyle: "short" }));
      if (data.operator) stamps.push(data.operator);
      field("record").textContent = stamps.join(" · ");
      store.systemPromptsCustom = roles.some((key) => data.templates[key] !== data.defaults[key]);
      window.lifePersona.syncPrompts();
      if (update) {
        s.result = true;
        message(t("已保存，适用于本主体的所有会话。", "Saved for all chats with this Life."));
      }
    } catch (error) {
      if (!valid(s)) return;
      if ([401, 403, 404, 410].includes(error.status) || (!update && error.status === 409)) {
        reset();
        status(t("请重新进入研究模式。", "Reopen research mode to continue."));
        return;
      }
      s.result = true;
      if (error.status === 409) s.stale = t(
        "版本或权限已变化。请先复制要保留的内容，再重新读取。",
        "The version or access changed. Copy any edits you want to keep before reloading.");
      else if (update && error.status !== 400) s.stale = t(
        "无法确认保存结果。请先复制要保留的内容，再重新读取。",
        "Could not confirm the save. Copy any edits you want to keep before reloading.");
      message(update ? t("请检查提示词后重新保存。", "Check the prompts and try saving again.")
        : t("暂时无法读取系统 Prompt。", "Could not load system prompts."), true);
    } finally {
      if (valid(s)) {
        s.busy = false;
        render(s);
      }
    }
  }

  function open() {
    if (!eligible() || session) return;
    const s = session = {
      access: store.maintenance, branch: store.maintenance.branch, room: store.room,
      life: $("life-id").textContent, operator: $("operator").textContent,
      controller: new AbortController(), role: "planner", defaults: false, data: null,
      stale: false, busy: false, confirm: false,
    };
    s.timer = setTimeout(reset, Math.max(0, s.access.expires_at - Date.now()));
    field("scope").textContent = lifeName() + t(" · 适用于本主体的所有会话。", " · Applies to all chats with this Life.");
    dialog.showModal();
    field("title").focus();
    void exchange(s);
  }

  function select(role, defaults) {
    const s = session;
    if (!valid(s) || !s.data) return;
    if (!Object.hasOwn(names, role)) return;
    if (s.role !== role) editor.value = s.drafts[role];
    s.role = role;
    s.defaults = defaults;
    s.confirm = false;
    field("preview").scrollTop = 0;
    render(s);
  }
  function askClose() {
    const s = session;
    if (!valid(s) || !dirty(s) || s.busy) return reset();
    s.confirm = true;
    render(s);
    field("stay").focus();
  }
  launch.onclick = open;
  field("close").onclick = askClose;
  field("discard").onclick = reset;
  field("stay").onclick = () => {
    const s = session;
    if (!valid(s)) return reset();
    s.confirm = s.result = false;
    render(s);
    editor.focus();
  };
  field("reload").onclick = () => exchange(session);
  field("live").onclick = () => select(session?.role, false);
  field("default").onclick = () => select(session?.role, true);
  field("reset").onclick = () => {
    const s = session;
    if (!valid(s) || !s.data || s.busy || s.stale) return;
    editor.value = s.drafts[s.role] = s.data.defaults[s.role];
    s.result = false;
    select(s.role, false);
    editor.focus();
  };
  group.onchange = () => select(Object.keys(groups[group.selectedIndex][1])[0], false);
  picker.onchange = () => select(picker.value, false);
  editor.oninput = () => {
    const s = session;
    if (!valid(s) || !s.data || s.busy || s.stale) return;
    s.drafts[s.role] = editor.value;
    s.result = s.confirm = false;
    render(s);
  };
  form.onsubmit = (event) => {
    event.preventDefault();
    const s = session;
    if (!valid(s) || !s.data || s.confirm || s.busy || s.stale || !dirty(s)) return;
    const invalid = invalidKey();
    if (invalid) {
      select(invalid, false);
      editor.focus();
      return;
    }
    return exchange(s, {
      life: s.life, version: s.data.version,
      planner: value("planner"), replyer: value("replyer"),
      templates: Object.fromEntries(roles.filter(k => k !== "planner" && k !== "replyer" && changed(s,k))
        .map(k => [k, value(k)])),
    });
  };
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    askClose();
  });
  dialog.addEventListener("close", () => { if (!dialog.open) reset(); });
  document.addEventListener("aionema-inspection-reset", reset);
  document.addEventListener("aionema-session-ended", reset);
  document.addEventListener("aionema-participation-context", sync);
  document.addEventListener("visibilitychange", sync);
  window.addEventListener("pagehide", reset);
  sync();
})();
