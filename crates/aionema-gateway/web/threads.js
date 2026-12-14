"use strict";

window.chatThreads = (() => {
  const field = (name) => document.getElementById("thread-" + name);
  const dialog = field("dialog");
  const quotePanel = field("quote");
  const quoteContent = field("quote-content");
  const quoteCancel = field("quote-cancel");
  const feedback = field("feedback");
  const unavailableError = uiText(
    "这条消息已无法引用，请重新选择。",
    "This message is no longer available to quote. Choose another message.",
  );
  let quote = null;
  let current = null;

  function key(value) {
    if (!value || typeof value.event !== "string" || !value.event ||
        typeof value.from_subject !== "boolean") return null;
    return JSON.stringify([value.event, value.from_subject]);
  }

  function target(line) {
    return { event: line.event, from_subject: line.from_subject };
  }

  function readRoom() {
    if (!store.dailyReady || store.continuity || store.research || $("workspace").hidden) return null;
    return store.rooms.find((room) => room.id === store.room) ?? null;
  }

  function canCompose() {
    const room = readRoom();
    return !!room && room.scope.platform === "console" && room.can_send === true;
  }

  function findLine(ref) {
    const id = key(ref);
    return id ? store.messages.find((line) => key(line) === id) : undefined;
  }

  function quotable(ref) {
    const line = findLine(ref);
    return line?.quote_unavailable ? null : line;
  }

  function summary(line) {
    const text = line.text.trim().replace(/\s+/gu, " ");
    const symbols = Array.from(text);
    if (symbols.length > 100) return symbols.slice(0, 100).join("") + "…";
    return text || (line.media ? uiText("图片", "Image") : uiText("消息", "Message"));
  }

  function quoteAvailable() {
    return !quote || (!quote.invalid && !!quotable(quote.target));
  }

  function drawComposer() {
    const visible = !!quote && canCompose();
    const line = visible && !quote.invalid ? quotable(quote.target) : null;
    if (visible && !line) quote.invalid = true;
    quotePanel.hidden = !visible;
    quoteCancel.disabled = store.busy;
    $("send").disabled = store.busy || (visible && !line);
    for (const control of $("timeline").querySelectorAll(".thread-quote-action"))
      control.disabled = store.busy;
    if (!visible) quoteContent.replaceChildren();
    else if (!line) quoteContent.replaceChildren(el("p", unavailableError, "meta"));
    else quoteContent.replaceChildren(
      el("strong", uiText("引用 ", "Quoting ") + line.display),
      el("span", summary(line), "thread-preview-text"),
    );
  }

  function select(ref) {
    if (!canCompose() || store.busy || !quotable(ref)) return;
    quote = { target: ref, invalid: false };
    if ($("status").textContent === unavailableError) status("");
    drawComposer();
    $("message").focus();
  }

  function clear() {
    quote = null;
    drawComposer();
  }

  function draft() {
    return quote ? { target: quote.target, invalid: !quoteAvailable() } : null;
  }

  function restore(saved) {
    if (canCompose() && key(saved?.target)) {
      quote = { target: target(saved.target), invalid: saved.invalid === true };
      drawComposer();
    }
  }

  function invalidate(ref) {
    if (quote && key(ref) === key(quote.target)) {
      quote.invalid = true;
      drawComposer();
    }
  }

  quoteCancel.onclick = () => {
    if (!canCompose() || store.busy) return;
    clear();
    if ($("status").textContent === unavailableError) status("");
    $("message").focus();
  };

  function threadButton(ref, compact = false) {
    const control = button(
      compact ? uiText("话题", "Thread") : uiText("相关话题", "Related conversation"),
      () => open(ref),
      "source-link",
    );
    if (compact) control.setAttribute("aria-label", uiText("查看相关话题", "View related conversation"));
    control.setAttribute("aria-haspopup", "dialog");
    control.setAttribute("aria-controls", dialog.id);
    return control;
  }

  function timeline(lines) {
    const readable = !!readRoom();
    const writable = canCompose();
    const byId = new Map(lines.map((line) => [key(line), line]));
    const parents = new Set(lines.map((line) => key(line.reply_to)).filter(Boolean));
    for (const line of lines)
      if (line.from_subject) parents.add(key({ event: line.event, from_subject: false }));
    return (line) => {
      const available = readable && !line.quote_unavailable;
      const actions = el("div", undefined, "thread-actions");
      const ref = target(line);
      const parentId = key(line.reply_to);
      const parent = parentId ? byId.get(parentId) : null;
      let reference = null;
      if (available && parent && !parent.quote_unavailable) {
        reference = el("div", undefined, "thread-reference");
        const jump = button("", () => {
          if (readRoom() && quotable(parent)) focusChatMessage(parent.event, parent.from_subject);
        }, "thread-reference-jump");
        jump.append(
          el("strong", uiText("引用 ", "In reply to ") + parent.display),
          el("span", summary(parent), "thread-preview-text"),
        );
        reference.append(jump);
        reference.append(threadButton(ref, true));
      } else if (available && (parentId || parents.has(key(ref)))) {
        actions.append(threadButton(ref));
      }
      if (writable && available) {
        const control = button(uiText("引用", "Quote"), () => select(ref), "source-link thread-quote-action");
        control.disabled = store.busy;
        actions.append(control);
      }
      return [reference, actions];
    };
  }

  function isCurrent(session) {
    return current === session && dialog.open && readRoom()?.id === session.room.id &&
      $("life-id").textContent === session.life && store.request === session.generation;
  }

  function setFeedback(message, error = false) {
    feedback.textContent = message;
    feedback.classList.toggle("feedback", error);
  }

  function clearDialog() {
    current?.controller.abort();
    current = null;
    field("room").textContent = "";
    field("truncated").hidden = true;
    field("lines").replaceChildren();
    setFeedback("");
  }

  function close() {
    if (dialog.open) dialog.close();
    clearDialog();
  }

  function sameScope(a, b) {
    return !!a && ["platform", "account", "audience", "conversation", "topic"].every(
      (name) => (a[name] ?? null) === (b[name] ?? null),
    );
  }

  async function goToLine(session, ref) {
    if (!isCurrent(session) || session.jumping) return;
    if (!findLine(ref)) {
      session.jumping = true;
      setFeedback(uiText("正在定位消息…", "Locating message…"));
      try {
        const result = await request(session.base + "/messages", "GET", undefined, session.controller.signal);
        const dialogue = await result.json();
        if (!isCurrent(session)) return;
        store.messages = dialogue.messages;
        renderTimeline();
        if (!findLine(ref)) {
          setFeedback(uiText("这条消息已无法在本会话中查看。", "This message is no longer available in this chat."), true);
          feedback.focus();
          return;
        }
      } catch (error) {
        if (isCurrent(session)) {
          setFeedback(error.message, true);
          feedback.focus();
        }
        return;
      } finally {
        session.jumping = false;
      }
    }
    close();
    focusChatMessage(ref.event, ref.from_subject);
  }

  function drawThread(session, data) {
    if (data.life !== session.life || data.room !== session.room.id ||
        key(data.anchor) !== key(session.anchor) || !Array.isArray(data.lines) ||
        data.lines.some((line) => !key(line) || !sameScope(line.scope, session.room.scope))) {
      throw new Error(uiText("话题与当前会话不匹配。", "This thread does not match the current chat."));
    }
    let anchor = null;
    const lines = data.lines.map((line) => {
      const row = el("li", undefined, "thread-line");
      const headline = el("div", undefined, "thread-line-title");
      const time = el("time", date(line.at), "meta");
      time.dateTime = new Date(line.at).toISOString();
      headline.append(el("strong", line.display), time);
      if (key(line) === key(session.anchor)) {
        anchor = row;
        row.setAttribute("aria-current", "true");
        headline.append(el("span", uiText("所选消息", "Selected message"), "thread-anchor"));
      }
      row.append(headline);
      if (line.text) row.append(el("p", line.text, "thread-line-text"));
      if (line.media) row.append(media(line.media, uiText("会话图片", "Chat image")));
      row.append(button(uiText("在聊天中定位", "Find in chat"), () => goToLine(session, target(line)), "source-link"));
      return row;
    });
    if (!anchor) throw new Error(uiText("所选消息已无法查看。", "The selected message is no longer available."));
    field("lines").replaceChildren(...lines);
    field("truncated").hidden = !data.truncated;
    anchor.scrollIntoView({ block: "nearest", behavior: "instant" });
  }

  async function open(anchor) {
    const room = readRoom();
    if (!room || dialog.open || !quotable(anchor)) return;
    clearDialog();
    const session = {
      room, anchor, life: $("life-id").textContent, generation: store.request,
      base: "/api/rooms/" + encodeURIComponent(room.id), controller: new AbortController(),
      jumping: false,
    };
    current = session;
    field("room").textContent = [room.scope.conversation, room.scope.topic].filter(Boolean).join(" · ");
    setFeedback(uiText("正在读取相关话题…", "Loading related conversation…"));
    dialog.showModal();
    field("title").focus();
    const query = new URLSearchParams({ event: anchor.event, from_subject: String(anchor.from_subject) });
    try {
      const response = await request(session.base + "/thread?" + query, "GET", undefined, session.controller.signal);
      const data = await response.json();
      if (!isCurrent(session)) return;
      drawThread(session, data);
      setFeedback("");
    } catch (error) {
      if (!isCurrent(session)) return;
      setFeedback(error.status === 404
        ? uiText("这条消息暂无可查看的相关话题。", "No related conversation is available for this message.")
        : error.message, true);
    }
  }

  dialog.addEventListener("close", () => {
    if (!dialog.open) clearDialog();
  });
  return { canCompose, draft, drawComposer, quoteAvailable, restore, invalidate, unavailableError, clear, close, timeline };
})();
