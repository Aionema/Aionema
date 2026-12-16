"use strict";

// Keep the local echo outside the authoritative transcript. It cannot be
// quoted, inspected, learned from or mixed into a different chat.
const submittedChats = new Map();

function sendScope(room = store.room) {
  return JSON.stringify([$("life-id").textContent, $("operator").textContent, room]);
}

function forgetSubmitted(room) {
  submittedChats.delete(sendScope(room));
}

function sendsInProgress() {
  const entries = submittedChats.get(sendScope());
  return !!entries && [...entries.values()].some((entry) => entry.state === "sending");
}

function submittedHandoff() {
  return store.rooms.flatMap(({ id: room, version }) => {
    const entries = submittedChats.get(sendScope(room));
    if (!entries?.size) return [];
    return [{ room, version, entries: [...entries.values()] }];
  });
}

function restoreSubmitted(saved) {
  for (const { room, version, entries } of saved.submitted ?? []) {
    const chat = store.rooms.find((value) => value.id === room);
    if (!chat || chat.version !== version || chat.scope.platform !== "console" || !canSend(chat)) continue;
    for (const entry of entries) {
      // A language change may interrupt an upload. Check existing tickets
      // automatically, but never start a fresh upload on navigation.
      if (entry.state === "sending" && !entry.ticket) entry.state = "unconfirmed";
      chatOutbox.add(chat, entry);
    }
  }
}

const chatOutbox = (() => {
  let uploads = Promise.resolve();
  const active = (entry) => submittedChats.get(entry.scope)?.get(entry.id) === entry;
  const visible = (entry) => active(entry) && entry.scope === sendScope() && window.chatThreads.canCompose();
  const eventId = (entry) => "chat/" + entry.room + "/" + entry.id;
  const endpoint = (entry) => "/api/rooms/" + encodeURIComponent(entry.room) + "/submissions";

  function remove(entry) {
    if (!active(entry)) return;
    const entries = submittedChats.get(entry.scope);
    entries.delete(entry.id);
    if (!entries.size) submittedChats.delete(entry.scope);
  }

  function merge(dialogue) {
    const entries = submittedChats.get(sendScope());
    if (!entries?.size) return;
    const received = new Set(dialogue.messages.filter((line) => !line.from_subject).map((line) => line.event));
    for (const entry of entries.values()) {
      if (received.has(eventId(entry))) {
        entry.observed = true;
        entry.file = null;
      } else if (entry.observed) {
        // An authoritative correction or erasure must also remove the echo.
        remove(entry);
        continue;
      }
      if (entry.state === "complete" && dialogue.revision >= entry.revision) remove(entry);
      if (entry.observed && entry.state === "unconfirmed" && !entry.ticket) remove(entry);
    }
  }

  function pendingRows() {
    if (!window.chatThreads.canCompose()) return [];
    const rows = [];
    for (const entry of submittedChats.get(sendScope())?.values() ?? []) {
      if (entry.observed || !["sending", "complete"].includes(entry.state)) continue;
      const row = el("article", undefined, "msg own");
      row.dataset.pending = entry.id;
      const avatar = el("div", Array.from(entry.operator)[0] || "·", "avatar");
      avatar.setAttribute("aria-hidden", "true");
      const bubble = el("div", undefined, "bubble");
      const hint = entry.state === "complete" ? uiText("已接收", "Received")
        : entry.ticket ? uiText("已排队", "Queued") : uiText("待提交", "Pending");
      bubble.append(el("div", [entry.operator, date(entry.at), hint].join(" · "), "meta"));
      if (entry.replyTo) bubble.append(el("div", uiText("含引用", "Quoted reply"), "meta"));
      if (entry.text) bubble.append(el("div", entry.text, "bodytext"));
      if (entry.file) {
        const image = el("img", undefined, "media");
        image.alt = entry.file.name;
        const url = URL.createObjectURL(entry.file);
        image.onload = image.onerror = () => URL.revokeObjectURL(url);
        image.src = url;
        bubble.append(image);
      }
      row.append(avatar, bubble);
      rows.push(row);
    }
    return rows;
  }

  function renderResults() {
    const list = $("chat-send-results");
    const rows = [];
    for (const entry of submittedChats.get(sendScope())?.values() ?? []) {
      if (!visible(entry) || ["sending", "complete"].includes(entry.state)) continue;
      const row = el("li");
      const details = el("div");
      const hint = entry.error || uiText("发送结果未确认", "Send not confirmed");
      details.append(el("p", entry.text || entry.file?.name || uiText("图片", "Image")), el("p", hint, "meta"));
      const actions = el("div", undefined, "chat-send-result-actions");
      if ((!entry.observed && entry.state !== "stopped") || entry.ticket) {
        actions.append(button(entry.ticket ? uiText("查看结果", "Check result") : uiText("重试", "Retry"), () => {
          if (!visible(entry) || entry.state === "sending") return;
          $("message").focus();
          start(entry);
          renderTimeline();
        }, "quiet"));
      }
      actions.append(button(uiText("移除提醒", "Dismiss"), () => {
        if (!visible(entry) || entry.state === "sending") return;
        remove(entry);
        $("message").focus();
        renderResults();
      }, "quiet"));
      row.append(details, actions);
      rows.push(row);
    }
    list.hidden = !rows.length;
    list.replaceChildren(...rows);
  }

  function failure(code) {
    return ({
      400: uiText("请检查消息长度或图片格式。", "Check the message length or image format."),
      403: uiText("发送权限已改变。", "Permission to send has changed."),
      409: uiText("会话或设置已改变，请核对后重试。", "The chat or settings changed. Review them before retrying."),
      429: uiText("排队的消息较多，请稍后重试。", "The queue is full. Try again shortly."),
      502: uiText("本次规划未完成。请检查模型连接和分工设置。", "Planning failed. Check the model connection and task assignments."),
    })[code] || uiText("未能完成这次发送。", "Could not complete this send.");
  }

  function settle(entry, state, error, decision) {
    if (!active(entry)) return;
    Object.assign(entry, { state, error });
    if (!visible(entry)) return;
    if (decision && entry.latest && store.view === "chat") showSendDecision(decision);
    if (entry.observed && state === "unconfirmed" && !entry.ticket) remove(entry);
    if (state !== "complete") refreshPendingRows();
    renderSendResults();
    void refreshSubmittedChat(entry.scope);
  }

  async function watch(entry) {
    const until = Date.now() + 5 * 60 * 1000;
    let misses = 0;
    for (let delay = 200; active(entry) && Date.now() < until; delay = Math.min(2500, delay * 1.6)) {
      await new Promise((resolve) => setTimeout(resolve, delay));
      if (!active(entry)) return;
      let result;
      try {
        const url = endpoint(entry) + "/" + encodeURIComponent(entry.ticket);
        result = await (await request(url, "GET", undefined, AbortSignal.timeout(12000))).json();
      } catch (error) {
        if (error.status === 404 || error.status === 409 || error.status === 403) {
          entry.ticket = null;
          break;
        }
        if (++misses >= 3) break;
        continue;
      }
      if (!active(entry)) return;
      misses = 0;
      if (result.pending) continue;
      entry.ticket = null;
      if (result.failed || result.unavailable) {
        const code = result.failed || 502;
        return settle(entry, code === 502 ? "stopped" : "failed",
          result.reason === "quote" ? window.chatThreads.unavailableError : failure(code));
      }
      if (result.waiting)
        return settle(entry, "unconfirmed", lifeName() + uiText(" 仍在等待后续消息。", " is waiting for follow-up messages."));
      entry.revision = result.revision;
      return settle(entry, "complete", null, result.decision);
    }
    settle(entry, "unconfirmed");
  }

  function start(entry) {
    entry.error = null;
    entry.state = "sending";
    if (entry.ticket) return void watch(entry);
    // Serialize only until the server has reserved this position, including
    // file reads. The next upload never waits for a model or a burst timer.
    uploads = uploads.then(async () => {
      if (!active(entry)) return;
      try {
        const attachment = entry.file ? await attachmentData(entry.file) : null;
        if (!active(entry)) return;
        const payload = {
          id:entry.id, text:entry.text, attachment, reply_to:entry.replyTo,
          expected_life:entry.life, expected_operator:entry.operator, expected_source_version:entry.version,
        };
        const response = await request(endpoint(entry), "POST", payload, AbortSignal.timeout(30000));
        const result = await response.json();
        if (!active(entry)) return;
        entry.ticket = result.ticket;
        if (visible(entry)) refreshPendingRows();
        void watch(entry);
      } catch (error) {
        settle(entry, error.status ? "failed" : "unconfirmed",
          error.status ? failure(error.status) : undefined);
      }
    });
  }

  function add(chat, entry) {
    const scope = sendScope(chat.id);
    const entries = submittedChats.get(scope) ?? new Map();
    const previous = [...entries.values()].at(-1);
    if (previous) previous.latest = false;
    Object.assign(entry, {
      room: chat.id, version: chat.version, scope, latest: true,
      life: $("life-id").textContent, operator: $("operator").textContent,
    });
    entries.set(entry.id, entry);
    submittedChats.set(scope, entries);
    if (entry.state === "sending") start(entry);
  }

  function submit(text, file, replyTo) {
    const chat = store.rooms.find((value) => value.id === store.room);
    if (!chat || !window.chatThreads.canCompose()) return;
    add(chat, { id: crypto.randomUUID(), at: Date.now(), text, file, replyTo, state: "sending" });
    $("message").value = "";
    clearFile();
    window.chatThreads.clear();
    status("");
    refreshPendingRows(true);
    $("message").focus();
  }

  function refreshPendingRows(scroll = false) {
    const timeline = $("timeline");
    const reading = timeline.scrollHeight - timeline.clientHeight - timeline.scrollTop > 40;
    const rows = pendingRows();
    for (const old of timeline.querySelectorAll("[data-pending]")) old.remove();
    if (rows.length) timeline.querySelector(":scope > .empty")?.remove();
    timeline.append(...rows);
    if (scroll || !reading) timeline.scrollTop = timeline.scrollHeight;
  }

  return { add, submit, pendingRows, renderResults, merge };
})();

function renderSendResults() {
  chatOutbox.renderResults();
}
