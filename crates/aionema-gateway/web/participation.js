"use strict";

(() => {
  const field = (name) => $("participation-" + name);
  const dialog = field("dialog");
  const form = field("policy-form");
  const input = form.elements;
  const initiativeForm = field("initiative-form");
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
  const panels = ["settings", "records", "initiative"];
  const defaultsPolicy = {
    group_mode: "open",
    group_interval_seconds: 0,
    direct_interval_seconds: 0,
    group_daily_limit: 0,
    burst_wait_ms: 0,
    quiet: null,
  };
  const initiativeDefaults = {
    commitments: false,
    offset_minutes: 0,
    follow_up_seconds: 0,
    opening_seconds: 0,
    window_seconds: 300,
    daily_limit: 3,
  };
  const initiativeKeys = Object.keys(initiativeDefaults);
  const quietFields = [input.quietStart, input.quietEnd, input.quietOffset, input.quietGroups, input.quietMentions];
  const count = new Intl.NumberFormat(uiLocale());
  const timestamp = new Intl.DateTimeFormat(uiLocale(), {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", timeZoneName: "short",
  });
  const opportunityTime = new Intl.DateTimeFormat(uiLocale(), {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
    second: "2-digit", timeZoneName: "short",
  });
  const commitmentTime = new Intl.DateTimeFormat(uiLocale(), {
    year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
    second: "2-digit", timeZone: "UTC",
  });
  const reasons = {
    paused: uiText("本会话已暂停", "Paused for this chat"),
    group_silent: uiText("只观察", "Observe only"),
    mentions_only: uiText("仅回应提及", "Mentions only"),
    quiet_hours: uiText("免打扰时段", "Quiet hours"),
    cooldown: uiText("等待回复间隔", "Waiting for reply interval"),
    daily_limit: uiText("已达群聊每日上限", "Group daily limit reached"),
    settings_changed: uiText("节奏设置已更新", "Pacing settings updated"),
    send_denied: uiText("当前会话无发送权限", "Sending is disabled in this chat"),
    continued: uiText("同一人接着说了下一句", "The same speaker continued"),
  };
  window.participationReasons = Object.freeze(reasons);
  const initiativeReasons = {
    ...reasons,
    disabled: uiText("主体已关闭主动发言", "Proactive messaging is off for this Life"),
    unauthorized: uiText("待授权当前会话", "This chat needs permission"),
    inactive: uiText("主体已暂停", "Life paused"),
    no_model: uiText("待绑定外部规划模型", "No external planner assigned"),
    research_locked: uiText("主线修订期间暂停主动发言", "Proactive messaging is paused during a mainline repair"),
    no_candidate: uiText("暂无发言机会", "No opportunity yet"),
    not_due: uiText("等待计划时间", "Waiting until the scheduled time"),
    expired: uiText("发言机会已过期", "The opportunity expired"),
    claimed: uiText("本次机会已计入规划额度", "This opportunity counts toward today’s limit"),
    daily_limit: uiText("已达主体每日规划上限", "This Life reached its daily planning limit"),
    group_daily_limit: reasons.daily_limit,
    settings_changed: uiText("发言规则已更新", "Messaging rules changed"),
    adapter_unavailable: uiText("平台适配器暂不可用", "Platform adapter unavailable"),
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
    planning_round_limit: uiText("达到思考轮数上限", "Planning round limit reached"),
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
    image: uiText("图片回复", "Image reply"),
    decline: uiText("婉拒", "Decline"),
    silence: uiText("保持沉默", "Stay silent"),
    wait: uiText("等待", "Wait"),
    rest: uiText("休息", "Rest"),
  };
  const kinds = {
    plugin: uiText("插件命令", "Plugin command"),
    control: uiText("系统命令", "System command"),
    ...initiativeKinds,
  };
  const commitmentStatuses = {
    pending: uiText("待跟进", "Pending"),
    unscheduled: uiText("时间未定", "Unscheduled"),
    claimed: uiText("已计入规划额度", "Counted toward planning limit"),
    expired: uiText("已过期", "Expired"),
    cancelled: uiText("已取消", "Cancelled"),
    completed: uiText("已完成", "Completed"),
  };
  const planners = {
    external: uiText("外部规划", "External planning"),
  };
  const toolStatuses = {
    invalid: uiText("请求无效", "Invalid request"),
    failed: uiText("工具运行失败", "Tool failed"),
    budget: uiText("预算不足", "Insufficient budget"),
    planning_round_limit: uiText("达到思考轮数上限", "Planning round limit reached"),
    stale: uiText("请求已失效", "Request expired"),
    requested: uiText("已请求工具", "Tool requested"),
    repeated: uiText("已拦截重复调用", "Repeat call blocked"),
    completed: uiText("模型已完成规划", "Planning complete"),
    unavailable: uiText("后续规划不可用", "Follow-up planning unavailable"),
  };
  const totals = {
    messages: uiText("收件", "Messages"),
    planning: uiText("外部模型调用", "External model calls"),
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
      store.room === session.room.id && $("life-id").textContent === session.life &&
      $("operator").textContent === session.operator;
  }

  function setFeedback(message, error = false) {
    feedback.textContent = message;
    feedback.classList.toggle("feedback", error);
  }

  function show(panel) {
    current.panel = panel;
    const room = current.room;
    field("scope").textContent = panel === "initiative" ? roomLabel(room)
      : [room.scope.conversation, room.scope.topic,
        room.scope.audience === "group" ? uiText("群聊", "Group chat") : uiText("私聊", "Direct chat"),
      ].filter(Boolean).join(" · ");
    for (const name of panels) {
      field("open-" + name).setAttribute("aria-pressed", String(name === panel));
      const loaded = name === "initiative" ? current.initiative : current.saved;
      field(name).hidden = !loaded || name !== panel;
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
    for (const panel of panels) field("open-" + panel).setAttribute("aria-disabled", String(busy));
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
    updateInitiativeControls();
  }

  function fact(label, value) {
    const item = el("div");
    item.append(el("dt", label), el("dd", value));
    return item;
  }

  function initiativeDraft() {
    return Object.fromEntries(initiativeKeys.map((key) => {
      const control = initiativeForm.elements[key];
      return [key, control.type === "checkbox" ? control.checked : control.valueAsNumber];
    }));
  }

  function writeInitiativeDraft(policy) {
    for (const key of initiativeKeys) {
      const control = initiativeForm.elements[key];
      if (control.type === "checkbox") control.checked = policy[key];
      else control.value = policy[key];
    }
  }

  function sameInitiativePolicy(a, b) {
    return initiativeKeys.every((key) => a[key] === b[key]);
  }

  function canEditInitiative(session) {
    return !!session.initiative && canManageLife() && canSend(session.room) &&
      !["inactive", "send_denied", "research_locked"].includes(session.initiative.blocked);
  }

  function updateInitiativeControls() {
    const editable = canEditInitiative(current);
    const locked = !editable || current.busy || current.initiativeStale;
    const policy = initiativeDraft();
    field("initiative-readonly").hidden = editable;
    field("initiative-controls").disabled = locked;
    field("initiative-authorize").hidden = !editable;
    field("initiative-authorize").disabled = locked;
    field("initiative-pacing").hidden = !editable;
    field("initiative-pacing").disabled = current.busy;
    field("initiative-anchor").disabled = current.busy;
    field("offset-label").textContent = Number.isFinite(policy.offset_minutes) && initiativeForm.elements.offset_minutes.validity.valid
      ? offsetLabel(policy.offset_minutes) + " · " : "";
    for (const control of field("commitment-list").querySelectorAll("button")) {
      if (control.classList.contains("participation-dismiss")) {
        control.hidden = !editable || !current.initiative.authorized;
        control.disabled = locked || control.hidden;
      } else control.disabled = current.busy;
    }
    field("initiative-default").disabled = locked || sameInitiativePolicy(policy, initiativeDefaults);
    field("initiative-save").disabled = locked || sameInitiativePolicy(policy, current.initiative.policy);
  }

  function scheduledTime(at, reason) {
    if (reason !== "commitment") return opportunityTime.format(at);
    const offset = current.initiative.policy.offset_minutes;
    return commitmentTime.format(at + offset * 60000) + " " + offsetLabel(offset);
  }

  function drawCommitments() {
    const view = current.initiative;
    const entries = view.commitments ?? [];
    field("commitments").hidden = !entries.length && !(view.policy.commitments && view.authorized);
    field("commitment-count").textContent = count.format(entries.length);
    field("commitment-empty").hidden = entries.length > 0;
    replace("participation-commitment-list", ...entries.map((entry) => {
      const row = el("li");
      const summary = el("div", undefined, "participation-record-main");
      const heading = el("div", undefined, "participation-record-heading");
      heading.append(el("strong", entry.item), el("span", commitmentStatuses[entry.status], "meta"));
      summary.append(heading, el("p", uiText("发言人 ", "Speaker ") + entry.speaker, "meta"));
      if (entry.due_at != null)
        summary.append(el("p", uiText("计划时间 ", "Scheduled for ") + scheduledTime(entry.due_at, "commitment"), "meta"));
      if (entry.expires_at != null)
        summary.append(el("p", uiText("有效至 ", "Expires at ") + scheduledTime(entry.expires_at, "commitment"), "meta"));
      const actions = el("div", undefined, "participation-actions");
      actions.append(button(uiText("定位原话", "Go to original"), () => goToOriginal(entry.origin), "quiet"));
      if (entry.anchor !== entry.origin)
        actions.append(button(uiText("定位更新", "Go to update"), () => goToOriginal(entry.anchor), "quiet"));
      if (entry.status === "pending" || entry.status === "unscheduled") {
        const dismiss = button(uiText("取消跟进", "Cancel follow-up"), () => {
          if (current?.initiative !== view || dismiss.disabled) return;
          writeInitiative("dismiss", { key: entry.key }, uiText("已取消该项跟进。", "Follow-up cancelled."));
        }, "participation-dismiss");
        dismiss.setAttribute("aria-label", [dismiss.textContent, entry.item, entry.speaker].join(" · "));
        actions.append(dismiss);
      }
      row.append(summary, actions);
      return row;
    }));
  }

  function drawInitiative() {
    const { policy, authorized, used_today, candidate, blocked, now, commitments } = current.initiative;
    const authorization = field("initiative-authorization");
    authorization.textContent = authorized ? uiText("已授权", "Authorized") : uiText("未授权", "Not authorized");
    authorization.classList.toggle("limited", !authorized);
    field("initiative-authorize").textContent = authorized
      ? uiText("撤销本会话授权", "Revoke permission for this chat")
      : uiText("授权本会话主动发言", "Allow proactive messages in this chat");
    field("initiative-usage").textContent = uiText("今日主动规划 · UTC", "Proactive plans today · UTC") +
      " · " + count.format(used_today) + " / " + count.format(policy.daily_limit);
    const detail = [
      fact(uiText("当前状态", "Current status"), blocked === null
        ? uiText("当前可主动规划", "Eligible for proactive planning")
        : initiativeReasons[blocked] ?? uiText("主动发言暂不可用", "Proactive messaging is unavailable")),
    ];
    if (candidate) {
      const selected = candidate.key && commitments.find((entry) => entry.key === candidate.key);
      detail.push(
        fact(uiText("发言机会", "Opportunity"), [kinds[candidate.reason], selected?.item].filter(Boolean).join(" · ")),
        fact(uiText("计划时间", "Scheduled for"), scheduledTime(candidate.due_at, candidate.reason)),
        fact(uiText("有效至", "Expires at"), scheduledTime(candidate.expires_at, candidate.reason)),
      );
    }
    if (current.room.scope.platform === "bridge") detail.push(
      fact(uiText("投递方式", "Delivery"), uiText("桥接适配器轮询领取", "The bridge adapter polls for messages")),
    );
    if (Number.isFinite(now))
      detail.push(fact(uiText("状态读取于", "Read at"), opportunityTime.format(now)));
    field("initiative-anchor").hidden = !candidate?.anchor;
    replace("participation-initiative-status", ...detail);
    drawCommitments();
  }

  function acceptInitiative(session, response, savedPolicy = false) {
    if (!matchesScope(session, response) || !Number.isSafeInteger(response.version)) {
      throw new Error(uiText("主体、会话或设置版本已变化。请重新读取。", "The Life, chat or settings version has changed. Refresh to continue."));
    }
    const previous = session.initiative;
    const policyChanged = previous && !sameInitiativePolicy(previous.policy, response.policy);
    const replacedDraft = !savedPolicy && policyChanged &&
      !sameInitiativePolicy(initiativeDraft(), previous.policy);
    if (!previous || savedPolicy || policyChanged) writeInitiativeDraft(response.policy);
    session.initiative = response;
    session.initiativeStale = false;
    drawInitiative();
    show(session.panel);
    return replacedDraft;
  }

  function drawStatus() {
    const { saved, room } = current;
    const { status, policy } = saved;
    const paused = status.paused_until > saved.now;
    const group = room.scope.audience === "group";
    const availability = field("availability");
    const unbound = saved.planning_mode === "unbound";
    const off = saved.planning_mode === "off";
    availability.textContent = store.lifecycle !== "active"
      ? uiText("主体已暂停", "Life paused")
      : off ? reasons.send_denied : reasons[status.reason] ?? (unbound
        ? uiText("待绑定规划模型", "No planner assigned")
        : uiText("可自动回复", "Eligible to auto-reply"));
    availability.classList.toggle("limited", store.lifecycle !== "active" || !!status.reason || unbound || off);
    const facts = [
      fact(uiText("评估对象", "Applies to"), group
        ? uiText("群内未被提及的普通消息", "Ordinary group messages without a mention")
        : uiText("普通私聊消息", "Ordinary direct messages")),
      fact(uiText("状态读取于", "Read at"), timestamp.format(saved.now)),
    ];
    facts.push(fact(uiText("规划方式", "Planning mode"), off ? uiText("不规划", "Off") : unbound
      ? uiText("待绑定规划模型", "No planner assigned")
      : planners.external));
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

  const mentions = {
    platform: uiText("平台 @ 提及", "Platform @mention"),
    quote: uiText("直接引用主体", "Direct reply to this Life"),
    name: uiText("名字或别名提及", "Name or alias"),
  };
  function mentionLabel(record) {
    if (Object.hasOwn(mentions, record.mention_kind)) return mentions[record.mention_kind];
    return record.addressed ? uiText("已被提及", "Mentioned") : uiText("未被提及", "Not mentioned");
  }

  function drawRecords() {
    const { saved, room } = current;
    const facts = Object.entries(totals).map(([key, label]) =>
      fact(label, count.format(saved.today[key])),
    );
    if (saved.today.initiatives > 0) {
      facts.push(fact(uiText("主动规划次数", "Proactive planning attempts"), count.format(saved.today.initiatives)));
    }
    replace("participation-today", ...facts);
    field("record-empty").hidden = saved.records.length > 0;
    replace("participation-record-list", ...saved.records.map((record) => {
      const row = el("li");
      const summary = el("div", undefined, "participation-record-main");
      const heading = el("div", undefined, "participation-record-heading");
      const when = el("time", timestamp.format(record.at), "meta");
      when.dateTime = new Date(record.at).toISOString();
      const skipped = record.sampling?.selected === false;
      const title = skipped ? uiText("未送审", "Not sampled") : outcomes[record.outcome];
      heading.append(el("strong", title ?? uiText("状态更新", "Status update")), when);
      summary.append(heading);
      const mention = !skipped && record.kind === "chat" && room.scope.audience === "group"
        ? mentionLabel(record)
        : "";
      const review = window.turnTrace.reviewSummary(record.review);
      const tokens = record.tokens != null && (!review || record.review.metered_here || record.review.result === "focus")
        ? (review ? uiText("本条合计 ", "Entry total ") : "") + count.format(record.tokens) + " tokens" : "";
      const metadata = [
        kinds[record.kind], mention, !skipped && planners[record.planner], decisions[record.decision],
        (Object.hasOwn(initiativeKinds, record.kind) ? initiativeReasons : reasons)[record.reason],
        tokens,
      ].filter(Boolean);
      if (metadata.length) summary.append(el("p", metadata.join(" · "), "meta"));
      const sampling = window.turnTrace.samplingSummary(record.sampling);
      if (sampling) summary.append(el("p", sampling, "meta"));
      if (review) summary.append(el("p", review, "meta participation-review"));
      if (record.filters) {
        const parts = [];
        for (const [key, label] of [["recall", uiText("检索", "Recall")], ["learning", uiText("学习提案", "Proposals")]]) {
          const stats = record.filters[key];
          if (!stats) continue;
          parts.push(label + " · " + (stats.failed
            ? uiText(`筛选失败，跳过 ${stats.total} 项`, `Filter failed, skipped ${stats.total}`)
            : uiText(`保留 ${stats.kept}/${stats.total} 项`, `Kept ${stats.kept}/${stats.total}`)));
        }
        if (parts.length) summary.append(el("p", parts.join("　"), "meta"));
      }
      if (record.plugin_history) {
        const { plugin, messages, replies } = record.plugin_history;
        const text = uiText("读取历史 " + messages + " 条，含主体回复 " + replies + " 条",
          "History read · " + (messages - replies) + " from members · " + replies + " from the Life");
        summary.append(el("p", (record.plugin_model ? "" : plugin + " · ") + text, "meta"));
      }
      if (record.plugin_model) {
        const { plugin, model, status } = record.plugin_model;
        const result = status === "completed" ? uiText("生成完成", "Generated")
          : status === "unavailable" ? uiText("生成失败", "Generation failed") : toolStatuses[status];
        summary.append(el("p", [plugin, model, result].filter(Boolean).join(" · "), "meta"));
      }
      if (record.tool) {
        const { plugin, name, status, calls } = record.tool;
        const details = [
          uiText("工具", "Tool"), [plugin, name].filter(Boolean).join(" / "),
          toolStatuses[status],
          uiText(`模型调用 ${calls} 次`, calls === 1 ? "1 model call" : `${calls} model calls`),
        ];
        summary.append(el("p", details.filter(Boolean).join(" · "), "meta"));
      }
      row.append(summary);
      const original = record.anchor || (record.kind === "chat" || store.messages.some((item) =>
        !item.from_subject && item.event === record.event) ? record.event : null);
      if (original) {
        row.append(button(uiText("定位原消息", "Go to original message"),
          () => goToOriginal(original), "quiet participation-origin"));
      }
      return row;
    }));
  }

  function matchesScope(session, response) {
    return response.life === session.life && response.room === session.room.id;
  }

  function accept(session, response, savedPolicy = false) {
    if (!matchesScope(session, response) ||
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
    session.revision++;
    const initiative = session.panel === "initiative";
    updateControls();
    setFeedback(waitMessage);
    try {
      await operation();
    } catch (error) {
      if (!isCurrent(session)) return;
      const conflicted = error.status === 409;
      if (initiative) session.initiativeStale ||= conflicted;
      else session.stale ||= conflicted;
      setFeedback(conflicted
        ? initiative
          ? uiText("主动发言状态已更新。请刷新后核对。", "Proactive messaging has changed. Refresh to review it.")
          : uiText("节奏或暂停状态有更新。请刷新后核对再保存。", "Pacing or pause status has changed. Refresh and review before saving.")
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
    const initiative = session?.panel === "initiative";
    const reread = !!(initiative ? session.initiative : session?.saved);
    return invoke(session, uiText("正在读取聊天参与状态…", "Loading chat participation…"), async () => {
      const result = await api(initiative ? session.base + "/initiative" : session.path);
      if (!isCurrent(session)) return;
      const changed = initiative ? acceptInitiative(session, result) : accept(session, result);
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
      if (action === "configure") applyBurstSetting(result.effective.burst_wait_ms);
      setFeedback(currentMessage(confirmation, changed));
      feedback.focus();
    });
  }

  function writeInitiative(action, payload, confirmation) {
    const session = current;
    if (!isCurrent(session) || !canEditInitiative(session) || session.initiativeStale) return;
    return invoke(session, uiText("正在保存…", "Saving…"), async () => {
      const result = await api(session.base + "/initiative", "POST", {
        action, life: session.life, version: session.initiative.version, ...payload,
      });
      if (!isCurrent(session)) return;
      const changed = acceptInitiative(session, result, action === "configure");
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
      const result = await api(session.base + "/messages?after=");
      if (!isCurrent(session)) return;
      if (!acceptDialogue(result)) return;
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

  async function selectPanel(panel, reread = false) {
    const session = current;
    if (!isCurrent(session) || session.busy || session.panel === panel) return;
    session.revision++;
    setFeedback("");
    show(panel);
    if (reread || !(panel === "initiative" ? session.initiative : session.saved)) await load();
  }

  function canRefreshInitiative(session) {
    return session.initiative && !session.initiativeStale &&
      sameInitiativePolicy(initiativeDraft(), session.initiative.policy) &&
      document.activeElement !== field("initiative-anchor") &&
      !field("commitments").contains(document.activeElement);
  }

  async function poll(session) {
    if (!isCurrent(session) || session.busy || session.polling || document.hidden ||
        session.panel === "settings") return;
    const initiative = session.panel === "initiative";
    if (initiative) {
      if (!canRefreshInitiative(session)) return;
    } else if (!session.saved || field("record-list").contains(document.activeElement)) return;

    session.polling = true;
    const revision = session.revision;
    const messageRevision = dialogueRead;
    try {
      const [response, dialogue] = await Promise.all([
        api(initiative ? session.base + "/initiative" : session.path),
        api(session.base + "/messages?after="),
      ]);
      if (!isCurrent(session) || session.revision !== revision || !matchesScope(session, response)) return;
      if (initiative) {
        if (!canRefreshInitiative(session)) return;
        acceptInitiative(session, response);
        updateControls();
      } else if (!field("record-list").contains(document.activeElement) &&
          (JSON.stringify(response.records) !== JSON.stringify(session.saved.records) ||
           JSON.stringify(response.today) !== JSON.stringify(session.saved.today))) {
        session.saved = { ...session.saved, records: response.records, today: response.today };
        drawRecords();
      }
      if (messageRevision === dialogueRead &&
          (dialogue.version !== session.room.version || dialogue.burst_wait_ms !== store.burstWaitMs ||
           JSON.stringify(dialogue.messages) !== JSON.stringify(store.messages))) {
        if (!acceptDialogue(dialogue)) return;
        renderTimeline();
        updateControls();
      }
    } catch {
      // The visible snapshot and manual refresh remain available.
    } finally {
      session.polling = false;
    }
  }

  function open(panel) {
    if (!canRead() || dialog.open) return;
    const room = store.rooms.find((value) => value.id === store.room);
    if (!room) return;
    clear();
    const base = "/api/rooms/" + encodeURIComponent(room.id);
    const session = {
      room, life: $("life-id").textContent, operator: $("operator").textContent, base,
      path: base + "/participation", panel, saved: null, initiative: null,
      busy: false, stale: false, initiativeStale: false, revision: 0, polling: false,
    };
    current = session;
    field("pause-duration").value = "60";
    show(panel);
    dialog.showModal();
    dialog.scrollTop = 0;
    field("title").focus();
    load();
    session.timer = setInterval(() => poll(session), 20000);
  }

  function syncContext() {
    for (const control of Object.values(entry)) control.hidden = !canRead();
    if (dialog.open && !isCurrent(current)) dialog.close();
  }

  function clear() {
    if (current?.timer) clearInterval(current.timer);
    current = null;
    form.reset();
    initiativeForm.reset();
    input.quietOffset.replaceChildren();
    field("scope").textContent = "";
    field("availability").textContent = "";
    field("version").textContent = "";
    field("commitments").open = true;
    for (const id of ["current-detail", "today", "record-list", "initiative-status",
      "initiative-authorization", "initiative-usage", "initiative-authorize", "commitment-list",
      "commitment-count", "offset-label"]) replace("participation-" + id);
    for (const name of panels) field(name).hidden = true;
    setFeedback("");
  }

  for (const [panel, control] of Object.entries(entry)) control.onclick = () => open(panel);
  for (const panel of panels) field("open-" + panel).onclick = () => selectPanel(panel);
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
  initiativeForm.oninput = () => {
    if (!isCurrent(current) || !current.initiative) return;
    if (!current.initiativeStale) setFeedback("");
    updateControls();
  };
  initiativeForm.onsubmit = (event) => {
    event.preventDefault();
    if (!isCurrent(current) || field("initiative-save").disabled || !initiativeForm.reportValidity()) return;
    writeInitiative("configure", { policy: initiativeDraft() },
      uiText("已保存主体主动发言规则。", "Proactive messaging rules saved for this Life."));
  };
  field("initiative-default").onclick = () => {
    if (!isCurrent(current) || field("initiative-default").disabled) return;
    writeInitiativeDraft(initiativeDefaults);
    setFeedback(uiText("已选择内置默认。保存后生效。", "Defaults selected. Save to apply."));
    updateControls();
    feedback.focus();
  };
  field("initiative-authorize").onclick = () => {
    if (!isCurrent(current) || field("initiative-authorize").disabled) return;
    const enabled = !current.initiative.authorized;
    writeInitiative("authorize", { enabled }, enabled
      ? uiText("已授权本会话主动发言。", "Proactive messages are authorized for this chat.")
      : uiText("已撤销本会话主动发言授权。", "Proactive messaging permission was revoked for this chat."));
  };
  field("initiative-anchor").onclick = () => {
    if (isCurrent(current) && current.initiative?.candidate?.anchor)
      goToOriginal(current.initiative.candidate.anchor);
  };
  field("initiative-pacing").onclick = async () => {
    await selectPanel("settings", true);
    if (!isCurrent(current) || current.panel !== "settings") return;
    (field("pause-form").hidden ? resume : field("pause-duration")).focus();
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
