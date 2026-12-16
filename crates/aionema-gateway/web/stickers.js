"use strict";

window.stickers = (() => {
  const mood = uiText("心情或名称", "Mood or name");
  const meaning = uiText("释义与使用场合", "Meaning and when to use it");

  function decorate(line, bubble, actions, learned) {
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
    const sticker = learned || line.media.presentation === "sticker";
    const caption = sticker
      ? (line.media.animated ? uiText("动态表情包", "Animated sticker") : uiText("表情包", "Sticker"))
      : (line.media.animated ? uiText("动图", "Animated image") : uiText("图片", "Image"));
    bubble.append(el("span", caption, "kind"));
    if (learned) actions.prepend(button(
      uiText("表情释义 · ", "Sticker meaning · ") + learned.label,
      () => inspect(learned.id), "source-link",
    ));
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

  return { mood, meaning, decorate, preview, info };
})();
