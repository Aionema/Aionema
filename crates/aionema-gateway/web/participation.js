"use strict";

(() => {
  const field = (name) => $("participation-" + name);
  const dialog = field("dialog");
  const form = field("policy-form");
  const input = form.elements;
  const refresh = field("refresh");
  const save = field("save");
  const defaults = field("defaults");
  const pause = field("pause");
  const resume = field("resume");
  const feedback = field("feedback");
  const entry = {
    settings: $("chat-participation-settings"),
    records: $("chat-participation-records"),
  };
  const defaultsPolicy = {
    group_mode: "open",
    group_interval_seconds: 0,
    direct_interval_seconds: 0,
    group_daily_limit: 0,
    burst_wait_ms: 0,
    quiet: null,
  };
  const quietFields = [input.quietStart, input.quietEnd, input.quietOffset, input.quietGroups, input.quietMentions];
  const count = new Intl.NumberFormat(uiLocale());
  const timestamp = new Intl.DateTimeFormat(uiLocale(), {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", timeZoneName: "short",
  });
  const reasons = {
    paused: uiText("本会话已暂停", "Paused for this chat"),
    group_silent: uiText("群聊自动回复已暂停", "Group auto-replies muted"),
    mentions_only: uiText("仅被点名时回复", "Replies when addressed"),
    quiet_hours: uiText("免打扰时段", "Quiet hours"),
    cooldown: uiText("等待回复间隔", "Waiting for reply interval"),
    daily_limit: uiText("已达群聊每日上限", "Group daily limit reached"),
    settings_changed: uiText("节奏设置已更新", "Pacing settings updated"),
    send_denied: uiText("当前会话无发送权限", "Sending is disabled in this chat"),
    continued: uiText("同一人接着说了下一句", "The same speaker continued"),
  };
  const outcomes = {
    observed: uiText("已收件", "Received"),
    planning: uiText("规划结果待确认", "Plan pending"),
    no_decision: uiText("无需投递", "No message"),
    unavailable: uiText("规划不可用", "Planner unavailable"),
    gated: uiText("未获准回复", "Reply ineligible"),
    expired: uiText("回复时机已过", "Reply opportunity expired"),
    answered: uiText("问题已被回答", "Already answered"),
    changed: uiText("会话状态已变化", "Chat state changed"),
    cancelled: uiText("已取消", "Cancelled"),
    budget: uiText("已达预算", "Budget reached"),
    queued: uiText("等待投递", "Awaiting delivery"),
    held: uiText("已拦下回复", "Reply held"),
    delivered: uiText("已投递", "Delivered"),
    rejected: uiText("投递被拒", "Delivery rejected"),
    uncertain: uiText("投递待确认", "Delivery uncertain"),
    suppressed: uiText("已跳过回复", "Reply suppressed"),
  };
  const decisions = {
    reply: uiText("回复", "Reply"),
    sticker: uiText("发送表情", "Send sticker"),
    decline: uiText("婉拒", "Decline"),
    silence: uiText("保持沉默", "Stay silent"),
    wait: uiText("等待", "Wait"),
    rest: uiText("休息", "Rest"),
  };
  const kinds = {
    plugin: uiText("插件命令", "Plugin command"),
    control: uiText("系统命令", "System command"),
  };
  const planners = {
    external: uiText("外部规划", "External planning"),
    local: uiText("本地规划", "Local planning"),
  };
  const totals = {
    messages: uiText("收件", "Messages"),
    planning: uiText("外部规划次数", "External planning attempts"),
    delivered: uiText("已投递", "Delivered"),
    held: uiText("已拦下回复", "Replies held"),
    uncertain: uiText("投递待确认", "Delivery uncertain"),
    known_tokens: uiText("已知 tokens", "Known tokens"),
    unmetered: uiText("用量不完整的调用", "Calls with incomplete usage"),
  };
  let current = null;
  const offsets = Array.from({ length: 105 }, (_, index) => index * 15 - 720);

  function canRead() {
    return store.dailyReady && !store.continuity && !store.research &&
      !!store.room && !$("workspace").hidden;
  }

  function isCurrent(session) {
    return !!session && current === session && dialog.open && canRead() &&
      store.room === session.room.id && $("life-id").textContent === session.life;
  }

  function setFeedback(message, error = false) {
    feedback.textContent = message;
    feedback.classList.toggle("feedback", error);
  }

  function show(panel) {
    current.panel = panel;
    for (const name of Object.keys(entry)) {
      field("open-" + name).setAttribute("aria-pressed", String(name === panel));
      field(name).hidden = current.saved === null || name !== panel;
    }
  }

  function time(minute) {
    return [Math.floor(minute / 60), minute % 60].map((n) => String(n).padStart(2, "0")).join(":");
  }

  function offsetLabel(minute) {
    return minute === 0 ? "UTC" : "UTC" + (minute < 0 ? "−" : "+") + time(Math.abs(minute));
  }

  function writeDraft(policy) {
    const quiet = policy.quiet;
    input.groupMode.value = policy.group_mode;
    input.groupInterval.value = policy.group_interval_seconds;
    input.directInterval.value = policy.direct_interval_seconds;
    input.groupLimit.value = policy.group_daily_limit;
    input.burstWait.value = policy.burst_wait_ms ?? 0;
    input.quietEnabled.checked = quiet !== null;
    input.quietStart.value = time(quiet?.start_minute ?? 1320);
    input.quietEnd.value = time(quiet?.end_minute ?? 480);
    const localOffset = Math.min(840, Math.max(-720, -new Date().getTimezoneOffset()));
    const selected = quiet?.offset_minutes ?? localOffset;
    const options = offsets.includes(selected) ? offsets : [...offsets, selected].sort((a, b) => a - b);
    input.quietOffset.replaceChildren(...options.map((offset) => {
      const option = el("option", offsetLabel(offset));
      option.value = offset;
      return option;
    }));
    input.quietOffset.value = selected;
    input.quietGroups.checked = quiet?.groups_only ?? true;
    input.quietMentions.checked = quiet?.allow_mentions ?? true;
  }

  function draft() {
    return {
      group_mode: input.groupMode.value,
      group_interval_seconds: input.groupInterval.valueAsNumber,
      direct_interval_seconds: input.directInterval.valueAsNumber,
      group_daily_limit: input.groupLimit.valueAsNumber,
      burst_wait_ms: input.burstWait.valueAsNumber,
      quiet: input.quietEnabled.checked ? {
        start_minute: input.quietStart.valueAsNumber / 60000,
        end_minute: input.quietEnd.valueAsNumber / 60000,
        offset_minutes: Number(input.quietOffset.value),
        groups_only: input.quietGroups.checked,
        allow_mentions: input.quietMentions.checked,
      } : null,
    };
  }

  function matchesPolicy(policy) {
    const candidate = draft();
    const scalarMatch = candidate.group_mode === policy.group_mode &&
      candidate.group_interval_seconds === policy.group_interval_seconds &&
      candidate.group_daily_limit === policy.group_daily_limit &&
      candidate.direct_interval_seconds === policy.direct_interval_seconds &&
      candidate.burst_wait_ms === (policy.burst_wait_ms ?? 0);
    if (!scalarMatch) return false;
    if (!candidate.quiet || !policy.quiet) return candidate.quiet === policy.quiet;
    return Object.keys(candidate.quiet).every((key) => candidate.quiet[key] === policy.quiet[key]);
  }

  function updateControls() {
    const { saved, busy, stale } = current;
    const editable = !!saved && canManageLife();
    const locked = !editable || busy || stale;
    const paused = !!saved && saved.status.paused_until > saved.now;
    const quiet = input.quietEnabled.checked;
    refresh.disabled = busy;
    field("readonly").hidden = editable;
    field("policy-controls").disabled = locked;
    field("quiet-fields").hidden = !quiet;
    for (const control of quietFields) control.disabled = !quiet;
    input.quietEnd.setCustomValidity(quiet && input.quietStart.value === input.quietEnd.value
      ? uiText("请选择不同的开始和结束时间。", "Choose different start and end times.")
      : "");
    field("pause-form").hidden = !editable || paused;
    field("pause-duration").disabled = pause.disabled = locked;
    resume.hidden = !editable || !paused;
    resume.disabled = locked;
    defaults.disabled = locked || matchesPolicy(defaultsPolicy);
    save.disabled = locked || matchesPolicy(saved.policy);
  }

  function fact(label, value) {
    const item = el("div");
    item.append(el("dt", label), el("dd", value));
    return item;
  }

  function drawStatus() {
    const { saved, room } = current;
    const { status, policy } = saved;
    const paused = status.paused_until > saved.now;
    const group = room.scope.audience === "group";
    const availability = field("availability");
    const unbound = saved.planning_mode === "unbound";
    availability.textContent = store.lifecycle !== "active"
      ? uiText("主体已暂停", "Life paused")
      : reasons[status.reason] ?? (unbound
        ? uiText("待绑定规划模型", "No planner assigned")
        : uiText("可自动回复", "Eligible to auto-reply"));
    availability.classList.toggle("limited", store.lifecycle !== "active" || !!status.reason || unbound);
    const facts = [
      fact(uiText("评估对象", "Applies to"), group
        ? uiText("群内普通未点名消息", "Ordinary group messages without a mention")
        : uiText("普通私聊消息", "Ordinary direct messages")),
      fact(uiText("状态读取于", "Read at"), timestamp.format(saved.now)),
    ];
    facts.push(fact(uiText("规划方式", "Planning mode"), unbound
      ? uiText("待绑定规划模型", "No planner assigned")
      : saved.planning_mode === "local" ? uiText("本机模拟", "Local simulation") : planners.external));
    if (paused) facts.push(fact(uiText("本会话暂停至", "Chat paused until"), timestamp.format(status.paused_until)));
    if (status.quiet_now) facts.push(fact(uiText("免打扰", "Quiet hours"), uiText("时段内", "In effect")));
    if (status.last_reply_at != null)
      facts.push(fact(uiText("上次计入节奏的投递", "Last delivery attempt counted toward pacing"), timestamp.format(status.last_reply_at)));
    if (store.lifecycle === "active" && status.next_reply_at > saved.now)
      facts.push(fact(uiText("最早可再次回复", "Earliest next reply"), timestamp.format(status.next_reply_at)));
    if (group) {
      const used = count.format(status.today_unaddressed);
      facts.push(fact(
        uiText("全群今日接话用量 · UTC", "Group pacing usage today · UTC"),
        policy.group_daily_limit ? used + " / " + count.format(policy.group_daily_limit) : used,
      ));
    }
    replace("participation-current-detail", ...facts);
    field("version").textContent = saved.version === 0
      ? uiText("当前生效 · 内置默认", "Active · Defaults")
      : uiText("当前生效 · 版本 ", "Active · Version ") + count.format(saved.version);
  }

  function drawRecords() {
    const { saved, room } = current;
    replace("participation-today", ...Object.entries(totals).map(([key, label]) =>
      fact(label, count.format(saved.today[key])),
    ));
    field("record-empty").hidden = saved.records.length > 0;
    replace("participation-record-list", ...saved.records.map((record) => {
      const row = el("li");
      const summary = el("div", undefined, "participation-record-main");
      const heading = el("div", undefined, "participation-record-heading");
      const when = el("time", timestamp.format(record.at), "meta");
      when.dateTime = new Date(record.at).toISOString();
      heading.append(el("strong", outcomes[record.outcome] ?? uiText("状态更新", "Status update")), when);
      summary.append(heading);
      const mention = record.kind === "chat" && room.scope.audience === "group"
        ? record.addressed ? uiText("已被点名", "Addressed") : uiText("未被点名", "Unaddressed")
        : "";
      const metadata = [
        kinds[record.kind], mention, planners[record.planner], decisions[record.decision],
        reasons[record.reason],
        record.tokens != null ? count.format(record.tokens) + " tokens" : "",
      ].filter(Boolean);
      if (metadata.length) summary.append(el("p", metadata.join(" · "), "meta"));
      row.append(summary);
      if (record.event && (record.kind === "chat" || store.messages.some((item) =>
        !item.from_subject && item.event === record.event))) {
        row.append(button(uiText("定位原消息", "Go to original message"),
          () => goToOriginal(record.event), "quiet participation-origin"));
      }
      return row;
    }));
  }

  function accept(session, response, savedPolicy = false) {
    if (response.life !== session.life || response.room !== session.room.id ||
        !Number.isSafeInteger(response.version) || !Number.isSafeInteger(response.status.pause_version)) {
      throw new Error(uiText("主体、会话或设置版本已变化。请重新读取。", "The Life, chat or settings version has changed. Refresh to continue."));
    }
    const previous = session.saved;
    const newerPolicy = previous && previous.version !== response.version;
    const replacedDraft = !savedPolicy && newerPolicy && !matchesPolicy(previous.policy);
    if (!previous || savedPolicy || newerPolicy) writeDraft(response.policy);
    session.saved = response;
    session.stale = false;
    drawStatus();
    drawRecords();
    show(session.panel);
    return replacedDraft;
  }

  async function invoke(session, waitMessage, operation) {
    if (!isCurrent(session) || session.busy) return;
    session.busy = true;
    updateControls();
    setFeedback(waitMessage);
    try {
      await operation();
    } catch (error) {
      if (!isCurrent(session)) return;
      const conflicted = error.status === 409;
      session.stale ||= conflicted;
      setFeedback(conflicted
        ? uiText("节奏或暂停状态有更新。请刷新后核对再保存。", "Pacing or pause status has changed. Refresh and review before saving.")
        : error.message, true);
      feedback.focus();
    } finally {
      if (isCurrent(session)) {
        session.busy = false;
        updateControls();
      }
    }
  }

  function currentMessage(updated, replacedDraft) {
    return replacedDraft
      ? updated + uiText(" 已载入更新的主体设置，请核对后再编辑。", " Newer settings were loaded. Review them before editing.")
      : updated;
  }

  function load() {
    const session = current;
    const reread = !!session?.saved;
    return invoke(session, uiText("正在读取聊天参与状态…", "Loading chat participation…"), async () => {
      const result = await api(session.path);
      if (!isCurrent(session)) return;
      const changed = accept(session, result);
      setFeedback(currentMessage(reread ? uiText("已刷新。", "Refreshed.") : "", changed));
      if (reread) feedback.focus();
    });
  }

  function write(action, payload, confirmation) {
    const session = current;
    if (!session?.saved || !canManageLife() || session.stale) return;
    return invoke(session, uiText("正在保存…", "Saving…"), async () => {
      const result = await api(session.path, "POST", { action, life: session.life, ...payload });
      if (!isCurrent(session)) return;
      const changed = accept(session, result, action === "configure");
      if (action === "configure") applyBurstSetting(result.policy.burst_wait_ms);
      setFeedback(currentMessage(confirmation, changed));
      feedback.focus();
    });
  }

  function changePause(minutes) {
    write("pause", { version: current.saved.status.pause_version, minutes }, minutes
      ? uiText("本会话已暂停自动回复。", "Auto-replies paused for this chat.")
      : uiText("已结束本会话的临时暂停。", "This chat’s temporary pause has ended."));
  }

  async function goToOriginal(event) {
    const session = current;
    await invoke(session, uiText("正在定位原消息…", "Locating the original message…"), async () => {
      const result = await api(session.base + "/messages");
      if (!isCurrent(session)) return;
      acceptDialogue(result);
      renderTimeline();
      if (!result.messages.some((line) => !line.from_subject && line.event === event)) {
        setFeedback(uiText("原消息已无法在本会话中查看。", "The original message is no longer available in this chat."), true);
        feedback.focus();
        return;
      }
      dialog.close();
      focusChatMessage(event);
    });
  }

  function open(panel) {
    if (!canRead() || dialog.open) return;
    const room = store.rooms.find((value) => value.id === store.room);
    if (!room) return;
    const base = "/api/rooms/" + encodeURIComponent(room.id);
    current = {
      room, life: $("life-id").textContent, base, path: base + "/participation",
      panel, saved: null, busy: false, stale: false,
    };
    field("scope").textContent = [room.scope.conversation, room.scope.topic,
      room.scope.audience === "group" ? uiText("群聊", "Group chat") : uiText("私聊", "Direct chat"),
    ].filter(Boolean).join(" · ");
    field("pause-duration").value = "60";
    show(panel);
    dialog.showModal();
    dialog.scrollTop = 0;
    field("title").focus();
    load();
  }

  function syncContext() {
    for (const control of Object.values(entry)) control.hidden = !canRead();
    if (dialog.open && !isCurrent(current)) dialog.close();
  }

  function clear() {
    current = null;
    form.reset();
    input.quietOffset.replaceChildren();
    field("scope").textContent = "";
    field("availability").textContent = "";
    field("version").textContent = "";
    for (const id of ["current-detail", "today", "record-list"]) replace("participation-" + id);
    for (const name of Object.keys(entry)) field(name).hidden = true;
    setFeedback("");
  }

  for (const [panel, control] of Object.entries(entry)) {
    control.onclick = () => open(panel);
    field("open-" + panel).onclick = () => {
      if (isCurrent(current)) show(panel);
    };
  }
  refresh.onclick = load;
  form.oninput = () => {
    if (!isCurrent(current) || !current.saved) return;
    if (!current.stale) setFeedback("");
    updateControls();
  };
  defaults.onclick = () => {
    if (!isCurrent(current) || defaults.disabled) return;
    writeDraft(defaultsPolicy);
    setFeedback(uiText("已选择内置默认。保存后生效。", "Defaults selected. Save to apply."));
    updateControls();
    feedback.focus();
  };
  form.onsubmit = (event) => {
    event.preventDefault();
    if (!isCurrent(current) || save.disabled || !form.reportValidity()) return;
    write("configure", { version: current.saved.version, policy: draft() },
      uiText("已保存主体聊天节奏。", "Chat pacing saved for this Life."));
  };
  field("pause-form").onsubmit = (event) => {
    event.preventDefault();
    if (isCurrent(current) && !pause.disabled) changePause(Number(field("pause-duration").value));
  };
  resume.onclick = () => {
    if (isCurrent(current) && !resume.disabled) changePause(0);
  };
  dialog.addEventListener("close", () => {
    if (!dialog.open) clear();
  });
  document.addEventListener("aionema-session-ended", () => {
    clear();
    syncContext();
  });
  document.addEventListener("aionema-participation-context", syncContext);
  syncContext();
})();
