"use strict";

window.stickers = (() => {
  const mood = uiText("心情或名称", "Mood or name");
  const meaning = uiText("释义与使用场合", "Meaning and when to use it");

  function caption(media, learned) {
    if (learned || media.presentation === "sticker")
      return media.animated ? uiText("动态表情包", "Animated sticker") : uiText("表情包", "Sticker");
    return media.animated ? uiText("动图", "Animated image") : uiText("图片", "Image");
  }

  function decorate(line, bubble) {
    if (!line.media) {
      // Preserve the literal legacy placeholder. It contains no locator
      // from which the original image could be recovered.
      if (!line.from_subject && line.scope?.platform === "onebot" && line.text === "[unavailable image]") {
        bubble.append(el("p", uiText(
          "若原消息包含图片，本机未保存原图。请让发送者重新发图。",
          "If this message contained an image, no local copy was saved. Ask the sender to resend it.",
        ), "small"));
      }
      return;
    }
    bubble.append(el("span", caption(line.media), "kind media-kind"));
  }

  // The catalog may arrive later than the transcript. Patch only the caption
  // and meaning link so media, focus, expanded details and drafts stay in place.
  function sync() {
    const labels = $("timeline").querySelectorAll('[data-side="message"] .media-kind');
    if (!labels.length) return;
    const images = new Map();
    for (const line of store.messages)
      if (!line.from_subject && line.media) images.set(line.event, line.media);
    const learned = new Map();
    for (const item of store.items) {
      if (item.kind !== "sticker" || !item.media) continue;
      for (const event of item.evidence)
        if (images.get(event)?.digest === item.media.digest) learned.set(event, item);
    }
    for (const label of labels) {
      const row = label.closest("[data-event]");
      const event = row.dataset.event;
      const media = images.get(event);
      const actions = row.querySelector(".thread-actions");
      if (!media || !actions) continue;
      const item = learned.get(event);
      const text = caption(media, item);
      if (label.textContent !== text) label.textContent = text;
      const link = actions.querySelector(".sticker-meaning");
      if (!item) {
        link?.remove();
        continue;
      }
      const name = uiText("表情释义 · ", "Sticker meaning · ") + item.label;
      if (link?.dataset.item === item.id && link.textContent === name) continue;
      const next = button(name, () => inspect(item.id), "source-link sticker-meaning");
      next.dataset.item = item.id;
      if (link) link.replaceWith(next);
      else actions.prepend(next);
    }
  }

  function preview(item) {
    const thumb = media(item.media, item.label, !!editorSession());
    thumb.className = "sticker-thumb";
    thumb.onerror = () => thumb.replaceWith(el("span", types.sticker, "kind"));
    return thumb;
  }

  function info(body, item) {
    body.append(
      el("span", item.media?.animated ? uiText("动态表情包", "Animated sticker") : uiText("表情包", "Sticker"), "kind"),
      el("h2", item.label),
      el("h3", meaning, "detail-title"),
      el("p", item.detail, "detail-text"),
    );
    if (!editorSession() && !store.continuity && canManageLife()) {
      body.append(el("p", uiText(
        "进入检修模式可修改心情和释义。回复时仅在本会话推荐。",
        "Use maintenance mode to edit the mood and meaning. Suggestions stay in this conversation.",
      ), "small"));
    }
  }

  return { mood, meaning, decorate, sync, preview, info };
})();
