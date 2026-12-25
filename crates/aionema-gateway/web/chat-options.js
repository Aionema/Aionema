"use strict";

window.chatOptions = (() => {
  const t = window.uiText;
  const page = document.getElementById("chat-options");
  const names = {
    overview: t("概览", "Overview"),
    planning: t("送审与合批", "Group review"),
    replies: t("回复节奏", "Replies"),
    learning: t("自动学习", "Learning"),
  };
  const platforms = { onebot: "QQ", telegram: "Telegram", console: t("管理台", "Console"), bridge: t("适配器", "Bridge") };
  const modes = {
    open: t("自主参与", "Join at discretion"),
    addressed: t("只在被提及时自主决定", "Decide only when mentioned"),
    required: t("提及必回，平时自主参与", "Always reply to mentions, otherwise decide"),
    required_only: t("只回提及，提及必回", "Always reply to mentions only"),
    silent: t("只观察", "Observe only"),
  };
  const blank = () => ({
    alias: "", pinned: false, prompt: "", history_limit: null, mode: null, interval_seconds: null,
    burst_wait_ms: null, group_daily_limit: null, quiet_mode: "inherit", quiet: null, pause_learning: false,
  });
  const stamp = (value) => String(value).padStart(2, "0");
  const clock = (minute) => stamp(Math.floor(minute / 60)) + ":" + stamp(minute % 60);
  const zone = (minutes) => minutes === 0 ? "UTC" : "UTC" + (minutes < 0 ? "−" : "+") + clock(Math.abs(minutes));
  const minutes = (input) => input.valueAsNumber / 60000;
  const localOffset = () => Math.min(840, Math.max(-720, -new Date().getTimezoneOffset()));
  const zero = t("关闭", "Off");
  const seconds = (value) => value ? value + " s" : zero;
  const milliseconds = (value) => value ? value + " ms" : zero;
  const quota = (value) => value ? String(value) : t("不限", "Unlimited");
  const historySize = (value) => value ? value + t(" 条", value === 1 ? " line" : " lines") : zero;
  function quietText(quiet) {
    if (!quiet) return zero;
    const { start_minute: start, end_minute: end, offset_minutes: offset } = quiet;
    if (!Number.isInteger(start) || !Number.isInteger(end) || start === end)
      return t("请核对时间", "Check times");
    return clock(start) + " – " + clock(end) + (end < start ? t(" 次日", " next day") : "") + " · " + zone(offset);
  }
  let current = null;
  function active(s) {
    return current === s && store.view === "chat-options" && !page.hidden && !$("workspace").hidden &&
      s.life === $("life-id").textContent && s.operator === $("operator").textContent &&
      store.room === s.room.id && store.rooms.includes(s.room) && !s.controller.signal.aborted;
  }
  function editable(s) {
    return active(s) && !s.stale && !store.continuity && store.research?.mode !== "experiment" &&
      store.lifecycle === "active" && store.dailyReady && s.room.mode !== "disabled" && !s.room.updatingAccess;
  }
  function close() {
    current?.controller.abort();
    current = null;
    page.removeAttribute("aria-busy");
    page.replaceChildren();
  }
  function open(id) {
    if (id && store.room === id) navigate("chat-options");
  }
  function note(s, text = "", error = false) {
    s.notice.textContent = text;
    s.notice.hidden = !text;
    s.notice.classList.toggle("feedback", error);
    if (error) s.notice.focus();
  }
  function action(s, id, label, run, cls) {
    const node = button(label, () => {
      if (active(s) && !s.saving && !node.disabled && node.isConnected) return run();
    }, cls);
    node.id = "chat-options-" + id;
    return node;
  }
  function heading(s) {
    const room = s.room, scope = room.scope;
    const header = el("header", undefined, "chat-options-heading");
    const nav = el("div", undefined, "chat-options-actions");
    s.back = action(s, "back", t("← 返回对话", "← Back to chat"), async () => {
      const room = s.room.id;
      navigate("chat");
      if (store.room !== room || store.view !== "chat") return;
      $("main").focus();
      if (s.saved) {
        try { await reload(); }
        catch (error) {
          if (store.room === room && store.view === "chat" && !$("workspace").hidden)
            status(uiError(error.message));
        }
      }
    }, "quiet");
    nav.append(s.back);
    if (!store.continuity && store.research?.mode !== "experiment") {
      s.access = action(s, "access", t("来源权限", "Source access"), () => {
        store.restoredSource = room.id;
        navigate("source-access");
      }, "quiet");
      nav.append(s.access);
    }
    const identity = [
      platforms[scope.platform] || scope.platform, scope.account,
      s.group ? t("群聊", "Group") : t("私聊", "Direct"), scope.conversation,
      scope.topic ? t("话题 ", "Topic ") + scope.topic : "",
    ].filter(Boolean);
    s.title = el("h1");
    s.title.id = "chat-options-title";
    s.title.tabIndex = -1;
    s.title.textContent = window.chatRail.label(room);
    header.append(nav, s.title, el("p", identity.join(" · "), "small"), processingControl(s));
    page.setAttribute("aria-labelledby", s.title.id);
    return header;
  }

  // Source access is applied immediately. It never becomes a draft option,
  // so undoing a prompt or restoring pacing defaults cannot reopen a source.
  function processingControl(s) {
    const row = el("div", undefined, "chat-processing");
    const text = el("div");
    const label = t("处理新消息", "Process new messages");
    s.flag = el("span", undefined, "chat-options-access");
    s.processingHint = el("p", undefined, "small");
    s.processingHint.id = "chat-options-processing-hint";
    const caption = el("label", label);
    caption.htmlFor = "chat-options-processing";
    text.append(caption, s.flag, s.processingHint);
    const control = el("label", undefined, "learning-switch");
    const input = s.processing = el("input", undefined, "sr");
    input.id = caption.htmlFor;
    input.type = "checkbox";
    input.autocomplete = "off";
    input.setAttribute("role", "switch");
    input.setAttribute("aria-label", label);
    input.setAttribute("aria-describedby", s.processingHint.id);
    input.onchange = () => setProcessing(s, input.checked);
    const track = el("span", undefined, "learning-track");
    track.setAttribute("aria-hidden", "true");
    control.append(input, track);
    row.append(text, control);
    syncProcessing(s);
    return row;
  }

  function syncProcessing(s) {
    const { mode, scope } = s.room;
    s.processing.checked = mode === "active";
    s.processing.disabled = !editable(s) || !!s.saving || !s.data || s.room.version !== s.data.source_version;
    if (s.flag.dataset.mode === mode) return;
    s.flag.dataset.mode = mode;
    s.flag.textContent = sourceModeLabel(mode);
    const local = scope.platform === "console";
    if (mode === "disabled") {
      s.processingHint.textContent = t("请先在「来源权限」恢复收件。", "Restore receiving in Source access first.");
    } else if (mode === "receive_only") {
      s.processingHint.textContent = local
        ? t("开启后可在本会话输入新消息。", "Turn on to use the composer in this chat.")
        : t("当前只收存消息和附件。开启后按本会话的设置处理新消息，模型调用可能产生费用。",
          "Messages and attachments are stored locally. Turning this on applies the chat settings to new messages. Model charges may apply.");
    } else {
      s.processingHint.textContent = (local
        ? t("关闭后停用本会话的输入框。", "Turning this off disables the composer in this chat. ")
        : t("关闭后只收消息，暂停规划、回复、学习和插件。", "Turn off to receive messages without planning, replies, learning or plugins. ")) +
        t("待发回复和约定会立即取消，主动发言需重新授权。",
          "Pending replies and commitments are canceled immediately. Proactive messages will need fresh permission.");
    }
  }

  async function setProcessing(s, enabled) {
    if (!active(s) || s.processing.disabled || !editable(s) || s.saving) return;
    const focused = document.activeElement === s.processing;
    s.cleanupReset?.();
    busy(s, true);
    note(s, t("正在同步来源权限…", "Updating source access…"));
    try {
      await window.sourceAccess.setProcessing(s.room, enabled, s.data.source_version);
      if (!active(s)) return;
      note(s, enabled ? t("已启用消息处理。", "Message processing enabled.")
        : t("已关闭消息处理。", "Message processing disabled."));
    } catch (error) {
      if (!active(s)) return;
      s.stale = true;
      failure(s, error);
    } finally {
      if (active(s)) {
        busy(s, false);
        if (focused && document.activeElement === document.body) s.processing.focus({ preventScroll: true });
      }
    }
  }

  function sourceChanged(room) {
    const s = current;
    if (!s || s.room !== room || !active(s) || s.data?.source_version === room.version) return;
    if (!s.data || room.mode === "disabled") return render();
    // One active/receive-only transition leaves the saved options intact.
    // A version gap could also represent a cleared or reopened conversation.
    if (s.data.source_mode !== room.mode && s.data.source_version + 1 === room.version) {
      s.data.source_mode = room.mode;
      s.data.source_version = room.version;
      s.saved = true;
      s.cleanupReset?.();
      if (!s.saving) note(s, t("来源权限已同步。", "Source access updated."));
    } else if (s.dirty || s.saving) {
      failure(s, { status: 409 });
    } else return render();
    update(s);
  }
  function field(s, section, key, title, type = "text", hint = "") {
    const row = el("div", undefined, "chat-option-field");
    const label = el("label", title);
    const input = el(["select", "textarea"].includes(type) ? type : "input");
    input.id = "chat-options-" + key.replaceAll("_", "-");
    input.autocomplete = "off";
    label.htmlFor = input.id;
    if (type !== "select" && type !== "textarea") input.type = type;
    if (type === "checkbox") {
      input.setAttribute("role", "switch");
      label.prepend(input);
      row.classList.add("chat-option-switch");
      row.append(label);
    } else row.append(label, input);
    if (hint) {
      const help = el("p", hint, "small");
      help.id = input.id + "-hint";
      input.setAttribute("aria-describedby", help.id);
      row.append(help);
    }
    s.fields[key] = input;
    section.append(row);
    return input;
  }
  function numberField(s, section, key, label, max, format) {
    const value = format(s.data.defaults[key]);
    const input = field(s, section, key, label, "number",
      t("主体默认 · ", "Life default · ") + value + "   ·   0 – " + max);
    input.min = 0;
    input.max = max;
    input.step = 1;
    input.inputMode = "numeric";
    input.placeholder = t("跟随主体 · ", "Inherit · ") + value;
    return input;
  }
  function overview(s, section) {
    const scope = s.room.scope;
    const alias = field(s, section, "alias", t("会话标题", "Chat title"), "text",
      t("只在管理台显示，最多 64 个字符。", "Shown only in the console. Up to 64 characters."));
    alias.placeholder = [scope.conversation, scope.topic].filter(Boolean).join(" / ");
    field(s, section, "pinned", t("置顶此会话", "Pin this chat"), "checkbox");
    const prompt = field(s, section, "prompt", t("专属提示词", "Chat instructions"), "textarea",
      t("按本会话的授权发送给模型，用于调整表达和互动方式。所有会话共用同一个人格。",
        "Sent to the model under this chat’s permissions to guide style and interaction. All chats share one personality."));
    prompt.rows = 5;
    prompt.spellcheck = false;
    prompt.placeholder = t("例如，讨论项目时先给出结论，再列出下一步。", "For project discussions, start with the conclusion and list the next steps.");
    s.count = el("span", undefined, "chat-options-count small");
    prompt.parentElement.querySelector("label").append(s.count);
    numberField(s, section, "history_limit", t("近期上下文（条）", "Recent context (lines)"), 128, historySize);
    section.append(el("p", t(
      "留空跟随主体。填 0 可在规划时省略近期消息和引用链，原有记录仍保留。",
      "Leave blank to follow the Life. Zero omits recent messages and quoted threads during planning. Existing records stay intact.",
    ), "small"));
  }
  const planningFields = [
    ["min_probability", t("送审概率下限（%）", "Minimum probability (%)"), 0, 100],
    ["max_probability", t("送审概率上限（%）", "Maximum probability (%)"), 0, 100],
    ["min_messages", t("每批最少目标条数", "Minimum batch target"), 1, 16],
    ["max_messages", t("每批最多目标条数", "Maximum batch target"), 1, 16],
    ["wait_ms", t("最长等待（毫秒）", "Maximum wait (ms)"), 0, 5000],
    ["recent_messages", t("短读近期消息（条）", "Recent messages for review"), 0, 128],
    ["preview_chars", t("每条预览字符数", "Preview characters per message"), 0, 4096],
  ];
  function planning(s, section) {
    section.append(el("p", t(
      "留空跟随主体。概率或条数只填一端时，使用该固定值。两端都填时使用区间。",
      "Leave blank to inherit. Enter one endpoint for a fixed value or both for a range.",
    ), "small"));
    const grid = el("div", undefined, "chat-option-pair");
    for (const [key, title, min, max] of planningFields) {
      const hint = key === "preview_chars"
        ? t("填 0 保留全文，或填 64–4096。", "Enter 0 for full text or 64–4096.")
        : min + " – " + max;
      const input = field(s, grid, key, title, "number", hint);
      Object.assign(input, { min, max, step: 1, inputMode: "numeric",
        placeholder: t("跟随主体 · ", "Inherit · ") + s.data.defaults.group_planning[key] });
    }
    const actions = el("div", undefined, "chat-options-actions");
    const fill = (values) => {
      s.cleanupReset?.();
      for (const [key] of planningFields) s.fields[key].value = values[key] ?? "";
      update(s);
    };
    actions.append(action(s, "plan-inherit", t("全部跟随主体", "Inherit all"), () => fill({})),
      action(s, "plan-now", t("逐条即时", "Review every message"), () =>
        fill({ min_probability: 100, max_probability: 100, min_messages: 1, max_messages: 1, wait_ms: 0 })));
    section.append(grid, actions, el("p", t(
      "平台 @、直接引用主体和已开启的互动事件优先处理。开启提及必回时，Planner 会检查每批中的名字或别名。",
      "Platform mentions, direct quotes and enabled events take priority. With mandatory replies, the planner checks each batch for name or alias mentions.",
    ), "small"));
  }
  function planningPreview(s, options, add) {
    const defaults = s.data.defaults.group_planning;
    const o = options.group_planning;
    const range = (low, high, label, unit) => {
      const a = o[low] ?? o[high] ?? defaults[low];
      const b = o[high] ?? o[low] ?? defaults[high];
      const invalid = a > b;
      s.fields[high].setCustomValidity(invalid ? t("上限不能低于下限。", "Maximum must be at least the minimum.") : "");
      const text = invalid ? t("检查范围", "Check range") : (a === b ? a : a + "–" + b) + unit;
      add(label, text, o[low] == null && o[high] == null);
    };
    range("min_probability", "max_probability", t("送审概率", "Review probability"), "%");
    range("min_messages", "max_messages", t("每批目标", "Batch target"), t(" 条", ""));
    add(t("合批等待", "Batch wait"), milliseconds(o.wait_ms ?? defaults.wait_ms), o.wait_ms == null);
    const preview = o.preview_chars ?? defaults.preview_chars;
    s.fields.preview_chars.setCustomValidity(preview > 0 && preview < 64
      ? t("填 0 或 64–4096。", "Enter 0 or 64–4096.") : "");
  }
  function replies(s, section) {
    const mode = field(s, section, "mode", t("参与方式", "Participation"), "select",
      s.group ? $("participation-mentions-note").textContent : "");
    mode.append(new Option(t("跟随主体 · ", "Inherit · ") + modes[s.data.defaults.mode], ""));
    for (const [value, label] of Object.entries(modes))
      if (s.group || value === "open" || value === "silent") mode.append(new Option(label, value));
    const grid = el("div", undefined, "chat-option-pair");
    numberField(s, grid, "burst_wait_ms", t("等待后续消息（毫秒）", "Follow-up wait (ms)"), 3000, milliseconds);
    numberField(s, grid, "interval_seconds", s.group
      ? t("主动接话间隔（秒）", "Unprompted reply interval (s)")
      : t("回复间隔（秒）", "Reply interval (s)"), 3600, seconds);
    section.append(grid);
    if (s.group)
      numberField(s, section, "group_daily_limit", t("每日主动接话上限", "Daily unprompted reply limit"), 10000, quota);
    section.append(el("p", s.group ? t(
      "留空跟随主体，填 0 关闭该限制。被提及时跳过间隔和次数上限。各话题合计，按 UTC 日期计数。",
      "Leave blank to inherit. Zero removes that limit. Mentions bypass the interval and daily cap. Counts span topics and reset at midnight UTC.",
    ) : t("留空跟随主体，填 0 关闭等待或间隔。", "Leave blank to inherit. Zero turns off the wait or interval."), "small"));
    const quiet = field(s, section, "quiet_mode", t("安静时段", "Quiet hours"), "select");
    quiet.append(new Option(t("跟随主体 · ", "Inherit · ") + quietText(s.data.defaults.quiet), "inherit"),
      new Option(t("关闭安静时段", "Off"), "off"), new Option(t("自定义时段", "Custom hours"), "custom"));
    const custom = s.custom = el("div", undefined, "chat-options-custom");
    const times = el("div", undefined, "chat-option-pair");
    for (const [name, title] of [["start", t("开始", "Start")], ["end", t("结束", "End")]]) {
      const input = field(s, times, name, title, "time");
      input.required = true;
      input.step = 60;
    }
    custom.append(times);
    field(s, custom, "offset", t("固定时区", "Fixed UTC offset"), "select",
      t("按固定时差计算，不随夏令时变化。", "This UTC offset stays fixed through daylight saving changes."));
    if (s.group) field(s, custom, "mentions", t("安静时段内允许回复提及", "Allow replies to mentions during quiet hours"), "checkbox");
    s.chart = el("div", undefined, "chat-options-timeline");
    section.append(custom, s.chart, el("p", t(
      "节奏限制自动发言。模型仍可规划并产生费用，显式命令另行处理。",
      "Pacing limits automatic replies. Planning can still incur charges. Explicit commands are handled separately.",
    ), "small"));
  }
  function learning(s, section) {
    field(s, section, "pause_learning", t("暂停本会话的自动学习", "Pause automatic learning in this chat"), "checkbox",
      t("暂停后，新消息不再自动生成表达、黑话、表情包、人物或记忆条目。收件和已有资料仍按来源权限处理。",
        "New messages stop creating expression, slang, sticker, person and memory entries automatically. Source permissions still govern incoming messages and existing records."));
    section.append(el("h3", t("主体学习设置", "Life-wide learning settings")),
      el("p", t("取消暂停后继续使用主体规则。此处的开关不会改变回复推荐。",
        "Resuming uses the Life’s rules. Pausing here leaves suggestions for replies unchanged."), "small"));
    const global = s.learning = el("div", undefined, "chat-options-learning");
    global.setAttribute("role", "status");
    section.append(global);
    global.textContent = t("正在读取主体设置…", "Loading Life-wide settings…");
    request("/api/learning-settings", "GET", undefined, s.controller.signal)
      .then((response) => response.json())
      .then((data) => {
        if (!active(s) || s.learning !== global) return;
        if (data.life !== s.life) throw new Error();
        const table = el("table");
        const headers = el("tr");
        for (const label of [t("类别", "Category"), t("自动学习", "Auto-learn"), t("回复推荐", "Suggest")]) {
          const th = el("th", label);
          th.scope = "col";
          headers.append(th);
        }
        const head = el("thead"), body = el("tbody");
        head.append(headers);
        for (const [kind, label] of [["expression", t("表达", "Expressions")], ["jargon", t("黑话", "Slang")],
            ["sticker", t("表情包", "Stickers")], ["person", t("人物", "People")], ["memory", t("记忆", "Memories")]]) {
          const row = el("tr");
          const name = el("th", label);
          name.scope = "row";
          row.append(name);
          for (const key of ["learn", "use"]) row.append(el("td", data.settings[kind][key] ? t("开启", "On") : zero));
          body.append(row);
        }
        table.append(head, body);
        global.replaceChildren(table);
        const { planning_round_limit: rounds, interpretation_threshold: uses } = data.settings;
        if (Number.isInteger(rounds) && Number.isInteger(uses)) global.append(el("p", t(
          "思考轮数上限 " + rounds + " 轮 · 黑话与表达的推断门槛 " + uses + " 条用例",
          "Up to " + rounds + (rounds === 1 ? " Planner round" : " Planner rounds") +
            " · Slang and expression threshold of " + uses + (uses === 1 ? " use" : " uses"),
        ), "small"));
      })
      .catch(() => {
        if (active(s) && s.learning === global)
          global.textContent = t("暂时无法读取主体学习设置。", "Life-wide learning settings are unavailable.");
      });
  }
  function timeline(s, quiet) {
    const box = s.chart;
    box.replaceChildren();
    box.hidden = !quiet;
    if (!quiet) return;
    const { start_minute: start, end_minute: end } = quiet;
    box.append(el("strong", quietText(quiet)));
    if (!Number.isInteger(start) || !Number.isInteger(end) || start === end) return;
    const track = el("div", undefined, "chat-options-track");
    track.setAttribute("aria-hidden", "true");
    for (const [a, b] of start < end ? [[start, end]] : [[0, end], [start, 1440]]) {
      if (a === b) continue;
      const span = el("span");
      span.style.left = a / 1440 * 100 + "%";
      span.style.width = (b - a) / 1440 * 100 + "%";
      track.append(span);
    }
    const ticks = el("div", undefined, "chat-options-ticks");
    ticks.setAttribute("aria-hidden", "true");
    for (const label of ["00", "06", "12", "18", "24"]) ticks.append(el("span", label));
    box.append(track, ticks);
    if (s.group && quiet.allow_mentions)
      box.append(el("p", t("提及不受此时段限制。", "Mentions bypass this time window."), "small"));
  }
  function populate(s, options) {
    const f = s.fields;
    for (const key of ["alias", "prompt", "history_limit", "mode", "interval_seconds", "burst_wait_ms", "group_daily_limit"])
      if (f[key]) f[key].value = options[key] ?? "";
    if (s.group) for (const [key] of planningFields) f[key].value = options.group_planning?.[key] ?? "";
    f.pinned.checked = options.pinned;
    f.pause_learning.checked = options.pause_learning;
    f.quiet_mode.value = options.quiet_mode;
    const quiet = options.quiet || s.data.defaults.quiet;
    f.start.value = clock(quiet?.start_minute ?? 1320);
    f.end.value = clock(quiet?.end_minute ?? 480);
    const offset = quiet?.offset_minutes ?? localOffset();
    const offsets = Array.from({ length: 105 }, (_, index) => index * 15 - 720);
    if (!offsets.includes(offset)) offsets.push(offset);
    f.offset.replaceChildren(...offsets.sort((a, b) => a - b).map((value) => new Option(zone(value), String(value))));
    f.offset.value = String(offset);
    if (s.group) f.mentions.checked = quiet?.allow_mentions ?? true;
    update(s);
  }
  function draft(s) {
    const f = s.fields;
    const numeric = (key) => f[key]?.value ? f[key].valueAsNumber : null;
    const prior = s.data.options.quiet;
    return {
      alias: f.alias.value, pinned: f.pinned.checked, prompt: f.prompt.value,
      history_limit: numeric("history_limit"), mode: f.mode.value || null,
      interval_seconds: numeric("interval_seconds"), burst_wait_ms: numeric("burst_wait_ms"),
      group_daily_limit: s.group ? numeric("group_daily_limit") : null,
      ...(s.group && { group_planning: Object.fromEntries(planningFields.map(([key]) => [key, numeric(key)])) }),
      quiet_mode: f.quiet_mode.value,
      quiet: f.quiet_mode.value === "custom" ? {
        start_minute: minutes(f.start), end_minute: minutes(f.end), offset_minutes: Number(f.offset.value),
        groups_only: s.group && (prior?.groups_only ?? true),
        allow_mentions: s.group ? f.mentions.checked : (prior?.allow_mentions ?? false),
      } : null,
      pause_learning: f.pause_learning.checked,
    };
  }
  function differs(candidate, saved, key) {
    const a = candidate[key], b = saved[key];
    if (key === "group_planning") return planningFields.some(([k]) => (a?.[k] ?? null) !== (b?.[k] ?? null));
    return key === "quiet" && a && b ? Object.keys(a).some((k) => a[k] !== b[k]) : a !== b;
  }
  function preview(s, options, changed) {
    const defaults = s.data.defaults;
    const current = changed ? Object.fromEntries(Object.keys(defaults).map((key) =>
      [key, options[key] ?? defaults[key]])) : s.data.effective;
    const quiet = options.quiet_mode === "inherit" ? defaults.quiet : options.quiet;
    const rows = el("dl");
    const add = (name, value, inherited) => {
      const row = el("div");
      const title = el("dt", name);
      title.append(el("small", inherited ? t("跟随主体", "Inherited") : t("本会话", "This chat")));
      row.append(title, el("dd", value));
      rows.append(row);
    };
    add(t("上下文", "Context"), historySize(current.history_limit), options.history_limit == null);
    if (options.history_limit != null)
      add(t("全局默认上下文", "Default context"), historySize(defaults.history_limit), true);
    add(t("参与方式", "Participation"), modes[current.mode], !options.mode);
    if (s.group) planningPreview(s, options, add);
    add(t("回复前等待", "Reply wait"), milliseconds(current.burst_wait_ms), options.burst_wait_ms == null);
    add(t("间隔", "Interval"), seconds(current.interval_seconds), options.interval_seconds == null);
    if (s.group) add(t("每日上限", "Daily cap"), quota(current.group_daily_limit), options.group_daily_limit == null);
    add(t("安静时段", "Quiet hours"), quietText(quiet), options.quiet_mode === "inherit");
    add(t("自动学习", "Automatic learning"), options.pause_learning ? t("已暂停", "Paused")
      : t("按主体设置", "Life settings"), !options.pause_learning);
    const title = s.room.mode === "receive_only" ? t("恢复处理后", "When processing resumes")
      : changed ? t("保存后", "After saving") : t("当前生效", "In effect");
    s.summary.replaceChildren(el("h2", title), rows);
    if (s.data.updated_at != null)
      s.summary.append(el("p", [s.data.operator, new Date(s.data.updated_at).toLocaleString(uiLocale())]
        .filter(Boolean).join(" · "), "small"));
    timeline(s, quiet);
  }
  function update(s) {
    syncProcessing(s);
    const f = s.fields;
    const options = draft(s);
    const changed = Object.keys(options).filter((key) => differs(options, s.data.options, key));
    const defaults = blank();
    s.dirty = !!changed.length;
    const length = Array.from(options.prompt).length;
    s.count.textContent = length + " / 2000";
    f.alias.setCustomValidity(Array.from(options.alias).length > 64 || /\p{Cc}/u.test(options.alias)
      ? t("标题最多 64 个字符，不能包含控制字符。", "Use up to 64 characters without control characters.") : "");
    f.prompt.setCustomValidity(length > 2000 || /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(options.prompt)
      ? t("提示词最多 2000 个字符，控制字符只允许制表符和换行。",
        "Use up to 2,000 characters. Only tabs and line breaks are allowed as control characters.") : "");
    const custom = options.quiet_mode === "custom";
    s.custom.hidden = !custom;
    for (const input of [f.start, f.end, f.offset, f.mentions]) if (input) input.disabled = !custom;
    f.end.setCustomValidity(custom && minutes(f.start) === minutes(f.end)
      ? t("开始和结束时间需要不同。", "Choose different start and end times.") : "");
    const locked = !editable(s) || s.saving;
    s.controls.disabled = locked;
    s.save.disabled = s.undo.disabled = locked || !s.dirty;
    s.reset.disabled = locked || !Object.keys(options).some((key) => differs(options, defaults, key));
    s.impact.hidden = !changed.some((key) => key !== "alias" && key !== "pinned");
    preview(s, options, s.dirty);
  }
  function show(s, key) {
    for (const [name, tab] of Object.entries(s.tabs)) {
      tab.setAttribute("aria-pressed", String(key === name));
      s.sections[name].hidden = key !== name;
    }
  }
  function editor(s) {
    const form = el("form", undefined, "chat-options-form");
    form.autocomplete = "off";
    form.noValidate = true;
    const nav = el("div", undefined, "chat-options-nav");
    nav.setAttribute("role", "group");
    nav.setAttribute("aria-label", t("对话设置", "Chat settings"));
    const grid = el("div", undefined, "chat-options-layout");
    s.controls = el("fieldset", undefined, "chat-options-controls");
    s.controls.append(el("legend", t("本会话设置", "Settings for this chat"), "sr"));
    s.sections = {};
    s.tabs = {};
    s.fields = {};
    for (const [key, build] of Object.entries({ overview, ...(s.group && { planning }), replies, learning })) {
      const section = s.sections[key] = el("section", undefined, "chat-options-section");
      section.id = "chat-options-" + key;
      section.dataset.section = key;
      const tab = s.tabs[key] = action(s, "tab-" + key, names[key], () => show(s, key));
      tab.setAttribute("aria-controls", section.id);
      section.setAttribute("aria-labelledby", tab.id);
      nav.append(tab);
      build(s, section);
      s.controls.append(section);
    }
    s.summary = el("aside", undefined, "chat-options-summary");
    grid.append(s.controls, s.summary);
    const footer = el("footer", undefined, "chat-options-footer");
    s.impact = el("p", t(
      "保存行为设置会取消本会话尚未发送的普通回复草稿。",
      "Saving behavior changes discards pending automatic replies in this chat.",
    ), "small");
    const actions = el("div", undefined, "chat-options-actions");
    s.reset = action(s, "defaults", t("恢复默认", "Restore defaults"), () => {
      s.cleanupReset?.();
      populate(s, blank());
      note(s, t("已选默认值。保存将清除本会话标题、置顶、专属提示词和其他覆盖设置。",
        "Defaults selected. Saving removes this chat’s custom title, pin, instructions and overrides."));
    }, "quiet");
    s.undo = action(s, "undo", t("撤销修改", "Undo changes"), () => {
      populate(s, s.data.options);
      note(s, t("已还原上次保存的内容。", "Restored the saved settings."));
    });
    s.save = el("button", t("保存设置", "Save changes"), "primary");
    s.save.id = "chat-options-save";
    s.save.type = "submit";
    actions.append(s.reset, s.undo, s.save);
    footer.append(s.impact, actions);
    footer.hidden = !editable(s);
    form.append(nav, grid, footer);
    form.oninput = form.onchange = () => {
      if (!active(s) || s.saving || s.stale) return;
      note(s);
      s.cleanupReset?.();
      update(s);
    };
    form.onsubmit = (event) => {
      event.preventDefault();
      if (!editable(s) || s.saving || !s.dirty) return;
      for (const input of Object.values(s.fields)) {
        if (input.disabled || input.checkValidity()) continue;
        show(s, input.closest("[data-section]").dataset.section);
        input.focus();
        input.reportValidity();
        return;
      }
      return save(s);
    };
    s.body.replaceChildren(form);
    show(s, "overview");
    populate(s, s.data.options);
  }
  function accept(s, data) {
    if (data.life !== s.life || data.room !== s.room.id || !["active", "receive_only"].includes(data.source_mode) ||
        !Number.isSafeInteger(data.source_version) || data.source_version < s.room.version ||
        (data.source_version === s.room.version && data.source_mode !== s.room.mode) ||
        !Number.isSafeInteger(data.version) || data.version < (s.data?.version ?? 0))
      throw Object.assign(new Error(), { status: 409 });
    s.data = data;
    if (data.source_version > s.room.version) {
      updateRoomAccess(s.room, { mode: data.source_mode, version: data.source_version, can_send: data.source_mode === "active" });
      s.saved = true;
    }
    const { alias, pinned } = data.options;
    if (alias !== s.room.alias || pinned !== s.room.pinned) {
      Object.assign(s.room, { alias, pinned });
      renderRoomOptions();
    }
    s.title.textContent = window.chatRail.label(s.room);
    $("room-title").textContent = s.title.textContent;
  }
  function failure(s, error) {
    if (!active(s)) return;
    if (s.readOnly && (error.status === 403 || error.status === 409)) {
      note(s, t("当前实验无法读取主线设置。退出实验后可重新读取。",
        "Mainline settings are unavailable during this experiment. Refresh after exiting it."), true);
    } else if (error.status === 409) {
      s.stale = true;
      note(s, t("会话设置或来源权限已变化。请重新读取后再修改。",
        "Chat settings or source access changed. Refresh before editing."), true);
    } else {
      const invalid = error.message === "invalid conversation options";
      note(s, invalid ? t("请核对提示词、时间和数值范围。", "Check the instructions, times and numeric limits.")
        : uiError(error.message), true);
    }
    if (!s.data || error.status === 403 || error.status === 404) {
      s.stale = true;
      s.body.replaceChildren();
    }
    s.refresh.hidden = !s.stale;
  }
  function busy(s, saving) {
    s.saving = s.back.disabled = saving;
    if (s.access) s.access.disabled = saving;
    if (saving) page.setAttribute("aria-busy", "true");
    else page.removeAttribute("aria-busy");
    update(s);
  }
  async function save(s) {
    if (!editable(s) || !s.data || s.saving) return;
    if (s.room.version !== s.data.source_version) {
      failure(s, { status: 409 });
      update(s);
      return;
    }
    const body = { life: s.life, version: s.data.version, source_version: s.data.source_version, options: draft(s) };
    busy(s, true);
    note(s, t("正在保存…", "Saving…"));
    try {
      const response = await request(s.path, "POST", body, s.controller.signal);
      const data = await response.json();
      if (!active(s)) return;
      accept(s, data);
      s.saved = true;
      if (store.burstWaitMs !== data.effective.burst_wait_ms)
        applyBurstSetting(data.effective.burst_wait_ms);
      populate(s, data.options);
      note(s, t("已保存本会话的设置。", "Chat settings saved."));
    } catch (error) {
      failure(s, error);
    } finally {
      if (active(s)) {
        busy(s, false);
        if (!s.stale) s.notice.focus();
      }
    }
  }
  async function load(s) {
    note(s, t("正在读取对话设置…", "Loading chat settings…"));
    s.refresh.hidden = true;
    page.setAttribute("aria-busy", "true");
    try {
      const response = await request(s.path, "GET", undefined, s.controller.signal);
      const data = await response.json();
      if (!active(s)) return;
      accept(s, data);
      editor(s);
      note(s);
    } catch (error) {
      failure(s, error);
    } finally {
      if (active(s)) page.removeAttribute("aria-busy");
    }
  }
  function management(s) {
    const box = el("section", undefined, "chat-cleanup");
    const path = "/api/rooms/" + encodeURIComponent(s.room.id) + "/cleanup";
    const tasks = el("div", undefined, "chat-options-actions");
    const detail = el("div", undefined, "chat-cleanup-review");
    detail.hidden = true;
    detail.setAttribute("role", "status");
    detail.tabIndex = -1;
    let pending = null;
    function reset() {
      detail.replaceChildren();
      detail.hidden = true;
      tasks.hidden = false;
      pending = null;
    }
    function warn(error) {
      if (!active(s)) return;
      reset();
      note(s, error.status === 409
        ? t("会话已变化，请刷新后重新确认。", "This chat has changed. Refresh and review it again.")
        : uiError(error.message), true);
      s.refresh.hidden = false;
    }
    async function perform(intent, preview) {
      if (s.saving || s.dirty || !active(s)) return;
      s.saving = true;
      s.back.disabled = true;
      if (s.access) s.access.disabled = true;
      if (s.controls) update(s);
      detail.replaceChildren(el("p", t("正在清理本机资料…", "Clearing local records…")));
      try {
        const result = await api(path, "POST", { action: intent, preview });
        if (s.life !== $("life-id").textContent || s.operator !== $("operator").textContent) return;
        forgetSubmitted(s.room.id);
        roomDrafts.delete(s.room.id);
        if (!active(s)) {
          if (store.room === s.room.id && !store.research) await initialize();
          return;
        }
        const deleted = result.deleted;
        if (deleted) sessionStorage.removeItem("aionema.room");
        resetComposer();
        store.items = [];
        store.messages = [];
        replace("timeline");
        replace("detail-body");
        window.turnTrace.reset();
        navigate("chat");
        await initialize();
        status(deleted
          ? t("会话已删除，来源已停收。", "Chat deleted. Its source is paused.")
          : t("已清空本会话的消息和记忆。", "Messages and memories cleared for this chat."));
      } catch (error) {
        if (active(s)) {
          s.saving = false;
          s.back.disabled = false;
          if (s.access) s.access.disabled = false;
          if (s.controls) update(s);
          warn(error);
        } else status(uiError(error.message));
      }
    }
    async function review(intent) {
      if (s.dirty) {
        note(s, t("请先保存或撤销正在编辑的设置。", "Save or undo your pending edits first."), true);
        return;
      }
      if (pending) return;
      const requestId = pending = Symbol();
      tasks.hidden = true;
      detail.hidden = false;
      detail.replaceChildren(el("p", t("正在核对本会话资料…", "Checking this chat’s records…")));
      try {
        const r = await request(path, "GET", undefined, s.controller.signal);
        const preview = await r.json();
        if (!active(s) || pending !== requestId || s.dirty) return;
        if (preview.life !== s.life || preview.source_version !== s.room.version) return warn({status:409});
        const deleting = intent === "delete";
        const title = deleting ? t("删除会话", "Delete chat") : t("清空消息和记忆", "Clear messages and memories");
        const counts = [
          [preview.messages, t("条消息", " messages")],
          [preview.learned, t("条学习记录", " learned items")],
          [preview.archived, t("条存档", " archived items")],
          [preview.media, t("份媒体", " media files")],
        ].map(([value, name]) => value.toLocaleString(uiLocale()) + name).join(" · ");
        const buttons = el("div", undefined, "chat-options-actions");
        const accept = action(s, "confirm-" + intent, t("确认", "Confirm ") + title,
          () => perform(intent, preview), "chat-cleanup-confirm");
        const cancel = action(s, "cleanup-cancel", t("取消", "Cancel"), () => {
          reset();
          (deleting ? remove : clear).focus();
        });
        buttons.append(cancel, accept);
        detail.replaceChildren(
          el("strong", title + " · " + window.chatRail.label(s.room)),
          el("p", counts),
          el("p", t("同时清除依赖这些资料的记忆、索引和回复。此操作无法撤销，外部备份保留。",
            "Dependent memories, indexes and replies will also be cleared. This cannot be undone. External backups remain."), "small"),
          el("p", deleting ? t("本会话将从侧栏移除，设置一并删除。恢复收件请前往「来源与用量」。",
            "The chat and its settings will leave the sidebar. Resume it in Sources & usage.")
            : t("保留会话设置和当前收发权限。", "Keep this chat’s settings and access mode."), "small"),
          buttons,
        );
        detail.focus();
      } catch (error) {
        if (pending === requestId) warn(error);
      }
    }
    const clear = action(s, "clear", t("清空消息和记忆", "Clear messages and memories"), () => review("clear"));
    const remove = action(s, "delete", t("删除会话", "Delete chat"), () => review("delete"), "chat-cleanup-delete");
    tasks.append(clear, remove);
    box.append(el("h2", t("会话数据", "Chat data")),tasks,detail);
    s.cleanupReset = reset;
    page.append(box);
  }
  function render() {
    if (store.view !== "chat-options" || page.hidden || $("workspace").hidden) return close();
    const room = store.rooms.find((value) => value.id === store.room);
    if (current && active(current) && current.room === room && current.data?.source_version === room.version &&
        current.readOnly === !editable(current) && !current.stale) return;
    close();
    if (!room) {
      page.append(el("p", t("请先选择会话。", "Select a chat first.")),
        button(t("返回对话", "Back to chat"), () => navigate("chat")));
      return;
    }
    const s = current = {
      room, group: room.scope.audience === "group",
      life: $("life-id").textContent, operator: $("operator").textContent,
      path: "/api/rooms/" + encodeURIComponent(room.id) + "/options",
      body: el("div"), notice: el("p", undefined, "chat-options-notice"),
      controller: new AbortController(),
    };
    s.notice.setAttribute("role", "status");
    s.notice.tabIndex = -1;
    s.refresh = action(s, "refresh", t("重新读取", "Refresh"), async () => {
      s.refresh.disabled = true;
      try {
        await reload();
        if (active(s)) {
          close();
          render();
        }
      } catch (error) {
        if (active(s)) {
          s.refresh.disabled = false;
          note(s, uiError(error.message), true);
        }
      }
    });
    s.refresh.hidden = true;
    s.readOnly = !editable(s);
    page.append(heading(s), s.notice, s.refresh, s.body);
    if (store.owner && canManageLife() && !store.maintenance) management(s);
    s.title.focus();
    if (store.continuity || room.mode === "disabled" || store.lifecycle !== "active" || !store.dailyReady) {
      note(s, store.continuity ? t("离线影子仅供查阅。", "Offline shadows are read-only.")
        : room.mode === "disabled" ? ""
        : t("主体运行时可设置对话。", "Chat settings are available when the Life is active."));
      return;
    }
    if (s.readOnly) s.notice.before(el("p", t("实验期间仅供查阅。", "Settings are read-only during an experiment."), "small"));
    return load(s);
  }
  document.addEventListener("aionema-session-ended", close);
  window.addEventListener("pagehide", close);
  return { open, render, close, sourceChanged };
})();
