"use strict";

// Keep the selected source separate from the chat and its unsent draft.
window.sourceAccess = (() => {
  const field = (name) => $("access-" + name);
  const modes = Array.from($("room-form").elements.mode.options, (option) => option.value);
  const count = new Intl.NumberFormat(uiLocale());
  const timestamp = new Intl.DateTimeFormat(uiLocale(), {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
    timeZone: "UTC", timeZoneName: "short",
  });
  const planners = {
    external: uiText("外部规划", "External planning"),
    unbound: uiText("未绑定外部模型", "No external planner"),
    off: uiText("不规划", "Planning off"),
  };
  const platforms = {
    console: uiText("本机", "Local"),
    bridge: uiText("桥接", "Bridge"),
    onebot: "QQ",
    telegram: "Telegram",
  };
  const metrics = {
    messages: uiText("收件", "Received"),
    planning: uiText("外部模型调用", "External model calls"),
    delivered: uiText("已投递", "Delivered"),
    known_tokens: uiText("已知 tokens", "Known tokens"),
  };
  let current = null;
  const changes = typeof BroadcastChannel === "function" ? new BroadcastChannel("aionema-source-access") : null;
  const stale = () => Object.assign(new Error(uiText(
    "来源权限已变化，请刷新后核对。", "Source access changed. Refresh to review it.",
  )), { status: 409 });

  function canRead() {
    return store.dailyReady && !store.continuity && !store.research && !$("workspace").hidden;
  }

  function isCurrent(session) {
    return session && session === current && store.view === "source-access" && canRead() &&
      session.generation === store.request && session.life === $("life-id").textContent &&
      session.operator === $("operator").textContent;
  }

  function notice(message = "", error = false) {
    field("status").textContent = message;
    field("status").classList.toggle("feedback", error);
  }

  function usage(today) {
    const list = el("dl", undefined, "access-metrics");
    for (const [key, label] of Object.entries(metrics)) {
      const row = el("div");
      row.append(el("dt", label), el("dd", count.format(today[key])));
      list.append(row);
    }
    const detail = [
      [uiText("主动规划", "Proactive plans"), today.initiatives],
      [uiText("拦下回复", "Held replies"), today.held],
      [uiText("投递待确认", "Unconfirmed deliveries"), today.uncertain],
      [uiText("用量不完整的调用", "Calls with incomplete usage"), today.unmetered],
    ].filter(([, value]) => value).map(([label, value]) => label + " " + count.format(value));
    return detail.length ? [list, el("p", detail.join(" · "), "small access-counts")] : [list];
  }

  function budget(label, { used, limit, enabled }, unlimited = false) {
    const row = el("div");
    const header = el("div", undefined, "access-head");
    const amounts = count.format(used) + " / " +
      (unlimited ? uiText("未设上限", "No limit") : count.format(limit));
    const off = enabled === false;
    header.append(el("span", label), el("strong", off ? uiText("已关闭 · ", "Off · ") + amounts : amounts));
    row.append(header);
    if (!unlimited && !off && used >= limit) row.className = "access-limit";
    if (!unlimited && limit > 0) {
      const bar = el("progress");
      bar.setAttribute("aria-label", label);
      bar.max = limit;
      bar.value = used;
      row.append(bar);
    }
    return row;
  }

  function overview({ now, today, budgets, learning, planner }) {
    field("time").dateTime = new Date(now).toISOString();
    field("time").textContent = timestamp.format(now);
    field("usage").replaceChildren(...usage(today));
    const rows = [
      budget(uiText("主动规划次数", "Proactive planning attempts"), budgets.initiative),
      budget(uiText("图文记忆调用", "Visual memory calls"), budgets.visual),
    ];
    const strict = budgets.strict;
    if (strict) rows.push(
      budget(uiText("在线 tokens", "Online tokens"), strict.tokens),
      budget(uiText("后台任务数", "Background jobs"), strict.background_jobs),
      budget(uiText("后台 tokens", "Background tokens"), strict.background_tokens),
    );
    field("budgets").replaceChildren(...rows);
    const enabled = (action) => ["expression", "jargon", "sticker", "person", "memory"]
      .filter((key) => learning[key][action]).map((key) => types[key]).join(" / ") || uiText("关闭", "Off");
    field("sharing").replaceChildren(
      el("p", lifeLabel() + " · " + planners[planner] +
        uiText(" · 自动学习 ", " · Learn automatically · ") + enabled("learn") +
        uiText(" · 回复推荐 ", " · Suggest for replies · ") + enabled("use")),
      el("p", uiText(
        "模型、学习和插件由整个人格共用，聊天节奏可按会话调整。原文访问和收发权限按来源核对。临时暂停只限制发言，外部规划仍可能产生费用。",
        "This Life shares models, learning settings and plugins. You can adjust pacing per chat. Each source controls message access and delivery. A temporary pause limits replies. External planning can still incur charges.",
      )),
      el("p", uiText(
        "按 UTC 日统计。外部规划包括未成功发出的请求，已知 tokens 只统计服务报告的用量。总数包含已撤回的调用，擦除后可能与账单不同。图文记忆调用包括看图、向量和历史重建。",
        "Days start at 00:00 UTC. External plans include failed attempts. Known tokens count only reported usage. Totals include calls for withdrawn messages and may differ from invoices after erasure. Visual memory calls cover image analysis, embeddings and history rebuilds.",
      )),
    );
    if (strict) field("sharing").append(el("p", uiText(
      "严格调度的额度包含预留用量，可能与服务商报告的用量不同。",
      "Strict scheduling counts reservations, so usage may differ from provider totals.",
    )));
  }

  function title({ scope }) {
    return [scope.conversation, scope.topic].filter(Boolean).join(" / ");
  }

  function subtitle({ scope }) {
    return [platforms[scope.platform] ?? scope.platform, scope.account,
      scope.audience === "group" ? uiText("群聊", "Group chat") : uiText("私聊", "Direct chat"),
    ].join(" · ");
  }

  function flag(mode) {
    const label = el("span", sourceModeLabel(mode), "access-flag");
    label.dataset.mode = mode;
    return label;
  }

  function drawState(source) {
    const lines = [flag(source.mode), el("span", planners[source.planner])];
    if (source.deleted) lines.push(el("span", uiText(
      "此会话已删除。恢复收件后将从空记录开始。", "Deleted chat. Reopening starts a new history.",
    )));
    if (source.scope.platform !== "console") lines.push(el("span", source.ready
      ? uiText("适配器已配置", "Adapter configured")
      : uiText("适配器未就绪", "Adapter unavailable")));
    if (source.mode === "active") {
      lines.push(el("span", source.initiative_authorized
        ? uiText("已授权主动发言", "Proactive messages authorized")
        : uiText("未授权主动发言", "Proactive messages not authorized")));
      if (source.reason && source.reason !== "paused")
        lines.push(el("span", window.participationReasons[source.reason]));
    }
    if (source.paused_until > current.data.now) lines.push(el("span",
      uiText("暂停发言至 ", "Replies paused until ") + timestamp.format(source.paused_until)));
    field("state").replaceChildren(...lines);
  }

  function canEdit() {
    return isCurrent(current) && !current.busy && canManageLife() &&
      current.data?.lifecycle === "active" && current.source?.editable === true;
  }

  function describe() {
    const source = current.source;
    const mode = field("form").elements.mode.value;
    const changed = mode !== source.mode;
    field("description").textContent = sourceModeNote(mode, source.scope.platform);
    const impact = [];
    if (changed && source.mode === "active") impact.push(uiText(
      "保存会撤销本来源的主动发言授权，清空约定并取消待发回复。恢复收发后需重新授权，跳过的回复不会补发。",
      "Saving revokes proactive messaging here, clears commitments and cancels pending replies. Reauthorize it after restoring access. Skipped replies are never sent later.",
    ));
    else if (changed && mode === "active") impact.push(uiText(
      "只处理恢复后的新消息。主动发言需另行授权。",
      "Only new messages will be processed. Proactive messaging requires separate permission.",
    ));
    if (mode === "active" && source.paused_until > current.data.now) impact.push(uiText(
      "聊天节奏中的暂停仅限制发言。模型仍可规划并产生费用。",
      "Chat pacing pauses replies. Planning can continue and incur charges.",
    ));
    field("impact").textContent = impact.join(" ");
    field("impact").hidden = !impact.length;
    field("controls").disabled = !canEdit();
    field("save").disabled = !canEdit() || !changed;
  }

  function select(source) {
    current.source = source;
    field("detail").hidden = !source;
    if (!source) return;
    field("chat").disabled = source.deleted;
    field("name").textContent = title(source);
    field("scope").textContent = subtitle(source);
    drawState(source);
    field("form").elements.mode.value = source.mode;
    field("feedback").textContent = current.data.lifecycle !== "active"
      ? uiText("主体已暂停，当前仅可查阅。", "Life paused. Access is read-only.")
      : !source.editable ? uiText("当前仅可查阅此来源。", "This source is read-only right now.") : "";
    describe();
    field("source-usage").replaceChildren(...usage(source.today));
    const budgets = [];
    if (source.scope.audience === "group") budgets.push(budget(
      uiText("全群接话 · 含所有话题", "Group pacing · all topics"),
      { used: source.group_used, limit: source.group_limit }, !source.group_limit,
    ));
    if (source.strict_calls) budgets.push(budget(
      uiText("会话模型调用 · 含所有话题", "Chat model calls · all topics"), source.strict_calls,
    ));
    field("source-budgets").replaceChildren(...budgets);
  }

  function list() {
    if (!isCurrent(current) || !current.data || current.busy) return;
    const query = field("search").value.trim().toLocaleLowerCase();
    const sources = current.data.sources;
    const matches = sources.filter((row) =>
      [roomLabel(row), subtitle(row), row.id]
        .some((value) => value.toLocaleLowerCase().includes(query)));
    field("count").textContent = count.format(matches.length) + " / " + count.format(sources.length);
    const selected = matches.find((s) => s.id === current.selected) ?? matches[0];
    const container = field("list");
    let active;
    container.replaceChildren(...matches.map((source) => {
      const control = button("", () => {
        if (!isCurrent(current) || current.busy) return;
        current.selected = source.id;
        if (active === control) return;
        active?.setAttribute("aria-pressed", "false");
        active = control;
        control.setAttribute("aria-pressed", "true");
        select(source);
      });
      if (source === selected) active = control;
      const heading = el("span", undefined, "access-head");
      heading.append(el("strong", title(source)), flag(source.mode));
      control.append(heading, el("span", subtitle(source), "small"));
      control.title = roomLabel(source);
      control.setAttribute("aria-pressed", String(source === selected));
      control.setAttribute("aria-controls", "access-detail");
      return control;
    }));
    if (!selected) container.append(el("p", sources.length
      ? uiText("没有匹配的来源。", "No matching sources.")
      : uiText("新建会话后即可管理来源。", "Create a chat to manage its access."), "small"));
    if (selected !== current.source) select(selected);
    if (active) {
      const offset = active.getBoundingClientRect().top - container.getBoundingClientRect().top;
      if (offset < 0 || offset + active.offsetHeight > container.clientHeight)
        container.scrollTop += offset;
    }
  }

  function render(session, data, changed) {
    if (data.life !== session.life || data.operator !== session.operator) {
      loginView();
      return;
    }
    const rooms = new Map(store.rooms.map((room) => [room.id, room]));
    const edited = changed && data.sources.find((source) => source.id === changed.id);
    if ((changed && (!edited || edited.mode !== changed.mode || edited.version <= changed.version)) ||
        data.sources.some((source) => !modes.includes(source.mode) || !Number.isSafeInteger(source.version) ||
          source.version < (rooms.get(source.id)?.version ?? 0))) {
      throw stale();
    }
    let refreshChat = false;
    for (const source of data.sources) {
      const room = rooms.get(source.id);
      if (source.deleted) {
        if (room) {
          store.rooms.splice(store.rooms.indexOf(room), 1);
          forgetSubmitted(room.id);
          roomDrafts.delete(room.id);
          if (room.id === store.room) { initialize().catch(() => {}); return; }
        }
        continue;
      }
      if (room) {
        if (updateRoomAccess(room, source) && room.id === store.room) refreshChat = true;
      } else {
        const { id, scope, version, mode, can_send } = source;
        store.rooms.push({ id, scope, version, mode, can_send });
      }
    }
    renderRoomOptions();
    if (refreshChat) renderTimeline();
    if (!store.room && store.rooms.length) {
      initialize().catch((error) => notice(uiError(error.message), true));
      return;
    }
    session.data = data;
    session.busy = false;
    field("content").hidden = false;
    overview(data);
    list();
    notice();
    if (changed && current.source?.id === changed.id) {
      field("feedback").textContent = uiText("已保存 · ", "Saved · ") + sourceModeLabel(changed.mode);
      field("feedback").focus();
    }
  }

  function reconcile(room, data) {
    if (!canRead() || !store.rooms.includes(room) || room.updatingAccess ||
        data.life !== $("life-id").textContent || data.operator !== $("operator").textContent) return;
    const source = data.sources.find((row) => row.id === room.id);
    if (!source || source.deleted) return;
    if (source.version > room.version && updateRoomAccess(room, source) && room.id === store.room)
      renderTimeline();
  }

  async function save(session, change) {
    const room = store.rooms.find((row) => row.id === change.id)
      ?? session.data?.sources.find((row) => row.id === change.id && row.deleted);
    if (!room || room.version !== change.version || room.updatingAccess)
      throw stale();
    const redraw = () => {
      if (canRead() && room.id === store.room && store.rooms.includes(room)) {
        renderChatAccess(room);
        updateComposerSend();
      }
    };
    // The operator may return to Chat before the host acknowledges this change.
    room.updatingAccess = true;
    redraw();
    let data;
    try {
      data = await api("/api/sources/" + encodeURIComponent(change.id), "POST", {
        life: session.life, expected_operator: session.operator, mode: change.mode, version: change.version,
      });
    } finally {
      delete room.updatingAccess;
      redraw();
    }
    if (data.life !== session.life || data.operator !== session.operator) throw stale();
    if (!isCurrent(session)) {
      reconcile(room, data);
      if (isCurrent(current)) void load(null, true);
    }
    changes?.postMessage({ life: session.life, id: change.id });
    return data;
  }

  async function load(change = null, background = false) {
    const session = current;
    if (!isCurrent(session)) return;
    if (session.busy) {
      if (background) session.refreshQueued = true;
      return;
    }
    // A change elsewhere must not discard an unsaved radio selection.
    // Never carry that selection across a change to its own source version.
    const previous = background && canEdit() ? session.source : null;
    const draft = field("form").elements.mode.value;
    session.busy = true;
    field("refresh").disabled = true;
    field("content").inert = true;
    notice(change ? uiText("正在保存权限…", "Saving access…") : uiText("正在读取来源…", "Loading sources…"));
    try {
      const data = change ? await save(session, change) : await api("/api/sources");
      if (!isCurrent(session)) return;
      if (data.lifecycle !== store.lifecycle && data.life === session.life && data.operator === session.operator) {
        await initialize();
        return;
      }
      render(session, data, change);
      if (previous && draft !== previous.mode && canEdit() &&
          previous.id === session.source.id && previous.version === session.source.version) {
        field("form").elements.mode.value = draft;
        describe();
      }
    } catch (error) {
      if (!isCurrent(session)) return;
      session.source = session.data = null;
      field("controls").disabled = field("save").disabled = true;
      field("content").hidden = true;
      notice(error.status === 409
        ? uiText("权限或登录身份已变化。请刷新后核对，再决定是否修改。", "Access or sign-in has changed. Refresh and review before editing.")
        : error.message, true);
      field("status").focus();
    } finally {
      if (isCurrent(session)) {
        session.busy = false;
        field("content").inert = false;
        field("refresh").disabled = false;
        if (session.refreshQueued) {
          session.refreshQueued = false;
          void load(null, true);
        }
      }
    }
  }

  function reset() {
    current = null;
    field("life").textContent = field("search").value = "";
    field("info").open = false;
    field("content").hidden = field("detail").hidden = true;
    field("controls").disabled = field("save").disabled = true;
    field("form").reset();
    field("time").removeAttribute("datetime");
    for (const id of ["time", "usage", "budgets", "sharing", "count", "list", "state",
      "name", "scope", "description", "impact", "feedback", "source-usage", "source-budgets"])
      field(id).replaceChildren();
    notice();
  }

  function sync() {
    const available = canRead();
    $("chat-access").hidden = $("platform-access").hidden = !available;
    $("add-room").disabled = !canManageLife();
    for (const control of document.querySelectorAll(".register-room"))
      control.disabled = !canManageLife();
    if (isCurrent(current)) return;
    reset();
    if (store.view !== "source-access") return;
    field("refresh").hidden = !available;
    if (!available) {
      if (store.research) notice(uiText("退出研究模式后可管理来源。", "Exit Research mode to manage sources."));
      return;
    }
    current = {
      generation: store.request, life: $("life-id").textContent, operator: $("operator").textContent,
      selected: store.restoredSource ?? store.room, source: null, data: null, busy: false,
    };
    store.restoredSource = null;
    field("life").textContent = lifeLabel();
    load();
  }

  field("modes").replaceChildren(...modes.map((mode) => {
    const label = el("label");
    const radio = el("input");
    radio.type = "radio";
    radio.name = "mode";
    radio.value = mode;
    radio.setAttribute("aria-describedby", "access-description access-impact");
    label.append(radio, el("span", sourceModeLabel(mode)));
    return label;
  }));
  field("form").onchange = () => {
    if (!canEdit()) return;
    field("feedback").textContent = "";
    describe();
  };
  field("form").onsubmit = (event) => {
    event.preventDefault();
    if (!canEdit() || field("save").disabled) return;
    const { id, version } = current.source;
    const mode = field("form").elements.mode.value;
    if (mode === current.source.mode || !modes.includes(mode)) return;
    current.selected = id;
    load({ id, version, mode });
  };
  field("search").oninput = list;
  field("refresh").onclick = () => load();
  field("platforms").onclick = () => navigate("platforms");
  field("chat").onclick = async () => {
    if (!isCurrent(current) || !current.source || current.busy) return;
    const id = current.source.id;
    navigate("chat");
    try {
      await switchRoom(id);
      if (store.view === "chat" && store.room === id) $("room-title").focus();
    } catch (error) {
      status(error.message);
    }
  };
  $("platform-access").onclick = $("chat-access").onclick = () => {
    if (!canRead()) return;
    navigate("source-access");
    field("title").focus();
  };
  document.addEventListener("aionema-session-ended", () => {
    store.restoredSource = null;
    reset();
  });
  document.addEventListener("aionema-participation-context", sync);
  sync();
  // Notifications only invalidate a view. Always reread permissions from
  // the authenticated host, never from another tab's message.
  if (changes) changes.onmessage = async ({ data }) => {
    if (!canRead() || data?.life !== $("life-id").textContent) return;
    if (isCurrent(current)) return load(null, true);
    if (store.view !== "chat-options" || store.room !== data.id) return;
    const room = store.rooms.find(row => row.id === data.id);
    if (!room || room.updatingAccess) return;
    try { reconcile(room, await api("/api/sources")); }
    catch { /* The next edit still checks the source version. */ }
  };
  async function setProcessing(room, enabled, version) {
    if (!canManageLife() || room.id !== store.room || !store.rooms.includes(room) ||
        room.version !== version || room.mode !== (enabled ? "receive_only" : "active")) throw stale();
    const mode = enabled ? "active" : "receive_only";
    await save({ life: $("life-id").textContent, operator: $("operator").textContent },
      { id: room.id, version, mode });
    if (room.mode !== mode || room.version !== version + 1) throw stale();
  }
  return { sync, setProcessing, selected: () => current?.source?.id };
})();
