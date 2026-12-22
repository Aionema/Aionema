"use strict";

window.chatThreads = (() => {
  const field = (name) => document.getElementById("thread-" + name);
  const dialog = field("dialog");
  const topicDialog = field("topic-dialog");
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
  let topicSession = null;
  const topicNotes = new Map([
    ["suggested", uiText("这条话题线索待确认。", "This topic clue is unconfirmed.")],
    ["ambiguous", uiText("话题未确定。", "The topic is unclear.")],
    ["selected", uiText(
      "外部模型在规划时选择了这条线索，关联仍待确认。",
      "The external model chose this clue while planning. The connection is still uncertain.",
    )],
  ]);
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
    return !!room && room.scope.platform === "console" && canSend(room) && !!selectedModel();
  }

  function findLine(ref) {
    const id = key(ref);
    return id ? store.messages.find((line) => key(line) === id) : undefined;
  }

  function quotable(ref) {
    const line = findLine(ref);
    return line?.quote_unavailable ? null : line;
  }

  function duration(seconds) {
    if (!Number.isSafeInteger(seconds) || seconds <= 0) return "";
    for (const [unit, zh, en] of [[86400, "天", "day"], [3600, "小时", "hour"],
      [60, "分钟", "minute"], [1, "秒", "second"]]) {
      if (seconds % unit === 0) {
        const value = seconds / unit;
        return uiText(" " + value + " " + zh, " for " + value + " " + en + (value === 1 ? "" : "s"));
      }
    }
  }

  // Platform actions have their own typed payload. A caption and an
  // explicit reply reference remain independent parts of the same line.
  function actionText(action) {
    if (!action) return "";
    const target = action.subject_target === true ? lifeName()
      : typeof action.target === "string" ? action.target.trim() : "";
    const member = target || uiText("一位成员", "a member");
    switch (action.kind) {
      case "poke": return uiText("戳了戳 " + member, "Poked " + member);
      case "recall": return target
        ? uiText("撤回了 " + target + " 的消息", "Recalled a message from " + target)
        : uiText("撤回了一条消息", "Recalled a message");
      case "face": return uiText("发送了 QQ 表情", "Sent a QQ emoji");
      case "reaction": return target
        ? uiText("回应了 " + target + " 的消息", "Reacted to a message from " + target)
        : uiText("回应了一条消息", "Reacted to a message");
      case "mute": return uiText("禁言了 " + member, "Muted " + member) + duration(action.duration_seconds);
      case "unmute": return uiText("解除了 " + member + " 的禁言", "Unmuted " + member);
      default: return "";
    }
  }

  function interaction(line) {
    const text = actionText(line.interaction);
    if (!text) return null;
    const node = el("div", undefined, "chat-interaction");
    node.append(el("span", text));
    const emojis = line.interaction.emojis;
    if (Array.isArray(emojis)) {
      for (const em of emojis) {
        if (typeof em?.id !== "string" || !em.id || !Number.isSafeInteger(em.count) || em.count < 0) continue;
        const info = el("details", undefined, "chat-emoji");
        info.append(el("summary", uiText("表情 ", "Emoji ") + em.id + " × " + em.count),
          el("span", em.description || uiText("平台未提供表情说明。", "No description was supplied by the platform.")));
        node.append(info);
      }
    }
    return node;
  }

  function summary(line) {
    const text = [actionText(line.interaction), line.text].filter(Boolean).join(" · ").trim().replace(/\s+/gu, " ");
    const symbols = Array.from(text);
    if (symbols.length > 100) return symbols.slice(0, 100).join("") + "…";
    return text || (line.media ? uiText("图片", "Image") : uiText("消息", "Message"));
  }

  function quoteAvailable() {
    return !quote || (!quote.invalid && !!quotable(quote.target));
  }

  function drawComposer() {
    const writable = canCompose();
    const visible = !!quote && writable;
    const line = visible && !quote.invalid ? quotable(quote.target) : null;
    if (visible && !line) quote.invalid = true;
    quotePanel.hidden = !visible;
    quoteCancel.disabled = store.busy;
    updateComposerSend();
    for (const control of $("timeline").querySelectorAll(".thread-quote-action"))
      control.disabled = store.busy;
    for (const control of topicDialog.querySelectorAll(".thread-quote-action"))
      control.disabled = !writable || store.busy;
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

  function topicRoom() {
    const room = readRoom();
    return room?.scope.audience === "group" && room.version === store.dialogueVersion ? room : null;
  }

  function availableInScope(line, scope) {
    return !!line && !line.quote_unavailable && sameScope(line.scope, scope);
  }

  function topicClues(line, byId, scope) {
    if (!availableInScope(line, scope) || line.from_subject || line.reply_to || !line.topic) return null;
    const { resolution, candidates } = line.topic;
    const note = topicNotes.get(resolution);
    if (!note || !Array.isArray(candidates) || candidates.length === 0 ||
        candidates.length > (resolution === "ambiguous" ? 3 : 1)) return null;
    const matches = new Map();
    for (const candidate of candidates) {
      const id = key(candidate?.anchor);
      const related = id && byId.get(id);
      const reason = candidate?.basis === "recent"
        ? uiText("近期消息", "Recent message")
        : uiText("同一会话中的消息", "Message in this chat");
      if (id !== key(line) && availableInScope(related, scope))
        matches.set(id, { line: related, reason });
    }
    return matches.size ? { note, matches: [...matches.values()] } : null;
  }

  function topicButton(ref) {
    const control = button(uiText("话题线索", "Topic clues"), () => openTopic(ref), "source-link thread-topic-action");
    control.setAttribute("aria-haspopup", "dialog");
    control.setAttribute("aria-controls", topicDialog.id);
    return control;
  }

  function referenceButton(line, parent, activate) {
    const jump = button("", activate, "thread-reference-jump");
    const label = line.from_subject ? uiText("回复 ", "Replying to ") : uiText("引用 ", "In reply to ");
    jump.append(el("strong", label + parent.display), el("span", summary(parent), "thread-preview-text"));
    return jump;
  }

  function timeline(lines) {
    const readable = !!readRoom();
    const writable = canCompose();
    const cluesRoom = topicRoom();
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
        reference.append(referenceButton(line, parent, () => {
          if (readRoom() && quotable(parent)) focusChatMessage(parent.event, parent.from_subject);
        }));
        reference.append(threadButton(ref, true));
      } else if (available && (parentId || parents.has(key(ref)))) {
        actions.append(threadButton(ref));
      }
      if (cluesRoom && topicClues(line, byId, cluesRoom.scope)) actions.append(topicButton(ref));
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
    closeTopic();
  }

  function sameScope(a, b) {
    return !!a && ["platform", "account", "audience", "conversation", "topic"].every(
      (name) => (a[name] ?? null) === (b[name] ?? null),
    );
  }

  function isCurrentTopic(session) {
    const room = topicRoom();
    return topicSession === session && topicDialog.open && room?.id === session.room &&
      room.version === session.version && store.request === session.generation;
  }

  function clearTopic() {
    topicSession = null;
    field("topic-note").textContent = "";
    field("topic-lines").replaceChildren();
  }

  function closeTopic() {
    if (topicDialog.open) topicDialog.close();
    clearTopic();
  }

  function openTopic(anchor) {
    const room = topicRoom();
    if (!room || dialog.open || topicDialog.open || !findLine(anchor)) return;
    topicSession = { anchor, room: room.id, version: room.version, generation: store.request };
    topicDialog.showModal();
    refreshTopic();
    field("topic-title").focus();
    void checkChatUpdates();
  }

  function refreshTopic() {
    const session = topicSession;
    if (!session) return;
    if (!isCurrentTopic(session)) return closeTopic();
    const scope = topicRoom().scope;
    const byId = new Map(store.messages.map((line) => [key(line), line]));
    const clues = topicClues(byId.get(key(session.anchor)), byId, scope);
    const writable = canCompose();
    const cards = (clues?.matches ?? []).map(({ line, reason }) => {
      const duplicateName = store.messages.some((other) => availableInScope(other, scope) &&
        other.display === line.display && other.speaker !== line.speaker);
      return {
        ref: target(line), display: line.display, speaker: duplicateName ? line.speaker : null,
        at: line.at, reason, summary: summary(line),
      };
    });
    const note = clues?.note ?? uiText("这些话题线索已无法查看。", "These topic clues are no longer available.");
    const signature = JSON.stringify([note, cards, writable]);
    if (session.signature === signature) return;
    session.signature = signature;
    field("topic-note").textContent = note;
    const list = field("topic-lines");
    const focusLost = list.contains(document.activeElement);
    list.replaceChildren(...cards.map((card, index) => {
      const row = el("li", undefined, "thread-line");
      const headline = el("div", undefined, "thread-line-title");
      headline.id = "thread-topic-candidate-" + index;
      const time = el("time", date(card.at), "meta");
      time.dateTime = new Date(card.at).toISOString();
      headline.append(el("strong", card.display));
      if (card.speaker) headline.append(el("span", card.speaker, "meta"));
      headline.append(time);
      const actions = el("div", undefined, "thread-actions");
      const jump = button(uiText("在聊天中定位", "Find in chat"), () => {
        if (!isCurrentTopic(session) || !availableInScope(findLine(card.ref), scope)) return;
        closeTopic();
        focusChatMessage(card.ref.event, card.ref.from_subject);
      }, "source-link");
      jump.setAttribute("aria-describedby", headline.id);
      actions.append(jump);
      if (writable) {
        const quoteAction = button(uiText("明确引用此消息", "Quote this message"), () => {
          if (!isCurrentTopic(session) || !canCompose() || store.busy ||
              !availableInScope(findLine(card.ref), scope)) return;
          closeTopic();
          select(card.ref);
        }, "source-link thread-quote-action");
        quoteAction.setAttribute("aria-describedby", headline.id);
        quoteAction.disabled = store.busy;
        actions.append(quoteAction);
      }
      row.append(
        headline,
        el("p", card.reason, "thread-topic-reason"),
        el("p", card.summary, "thread-topic-summary"),
        actions,
      );
      return row;
    }));
    if (focusLost) field("topic-title").focus();
  }

  async function goToLine(session, ref) {
    if (!isCurrent(session) || session.jumping) return;
    if (!findLine(ref)) {
      session.jumping = true;
      setFeedback(uiText("正在定位消息…", "Locating message…"));
      try {
        const result = await request(session.base + "/messages?after=", "GET", undefined, session.controller.signal);
        const dialogue = await result.json();
        if (!isCurrent(session)) return;
        if (!acceptDialogue(dialogue)) return;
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
    const previous = new Map();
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
      const parent = previous.get(key(line.reply_to));
      if (parent && !parent.quote_unavailable && !line.quote_unavailable) {
        const reference = el("div", undefined, "thread-reference");
        reference.append(referenceButton(line, parent, () => goToLine(session, target(parent))));
        row.append(reference);
      }
      previous.set(key(line), line);
      const action = interaction(line);
      if (action) row.append(action);
      if (line.text) row.append(el("p", line.text, "thread-line-text"));
      if (line.media) row.append(window.visualMemory.chatMedia(line));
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
  topicDialog.addEventListener("close", () => {
    if (topicDialog.open || !topicSession) return;
    const { anchor } = topicSession;
    const row = [...$("timeline").children].find(
      (line) => line.dataset.event === anchor.event && line.dataset.side === "message",
    );
    clearTopic();
    (row?.querySelector(".thread-topic-action") ?? row ?? $("room")).focus();
  });
  return {
    canCompose, draft, drawComposer, quoteAvailable, restore, invalidate, unavailableError, clear, close, timeline,
    refreshTopic, interaction,
  };
})();
