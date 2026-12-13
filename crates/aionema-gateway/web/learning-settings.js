"use strict";

(() => {
  const dialog = $("learning-settings-dialog");
  const title = $("learning-settings-title");
  const feedback = $("learning-settings-status");
  const reloadButton = $("learning-settings-reload");
  const form = $("learning-settings-form");
  const reset = $("learning-settings-default");
  const save = $("learning-settings-save");
  const path = "/api/learning-settings";
  const kinds = ["expression", "jargon", "sticker"];
  const actions = [
    ["learn", "自动学习"],
    ["use", "回复时推荐"],
  ];
  const controls = [];
  let current = null;

  for (const kind of kinds) {
    const row = el("div", undefined, "learning-policy-row");
    const name = el("strong", types[kind]);
    name.id = "learning-settings-" + kind;
    row.setAttribute("role", "group");
    row.setAttribute("aria-labelledby", name.id);
    row.append(name);

    for (const [action, label] of actions) {
      const wrapper = el("label", undefined, "learning-switch");
      const input = el("input", undefined, "sr");
      input.type = "checkbox";
      input.setAttribute("role", "switch");
      input.setAttribute("aria-label", types[kind] + " · " + label);
      input.onchange = () => {
        setFeedback("");
        drawChanges();
      };
      const track = el("span", undefined, "learning-track");
      track.setAttribute("aria-hidden", "true");
      wrapper.append(input, track, el("span", label));
      row.append(wrapper);
      controls.push({ kind, action, label, input });
    }

    $("learning-settings-rows").append(row);
  }

  function isCurrent(session) {
    return current === session && dialog.open && canManageLife() &&
      session.life === $("life-id").textContent;
  }

  function setFeedback(message, error = false) {
    feedback.textContent = message;
    feedback.classList.toggle("feedback", error);
  }

  function describe(settings) {
    const changes = controls.filter(
      ({ kind, action, input }) => input.checked !== settings[kind][action],
    );
    return changes.map(({ kind, label, input }) =>
      el(
        "li",
        types[kind] + " · " + label + (input.checked ? "由关闭改为开启" : "由开启改为关闭"),
      ),
    );
  }

  function draft() {
    const settings = Object.fromEntries(kinds.map((kind) => [kind, {}]));
    for (const { kind, action, input } of controls) {
      settings[kind][action] = input.checked;
    }
    return settings;
  }

  function drawChanges() {
    const changes = describe(current.saved.settings);
    replace("learning-settings-diff", ...changes);
    $("learning-settings-impact").hidden = !changes.length;
    for (const { input } of controls) {
      input.disabled = current.busy || current.stale;
    }
    reset.disabled =
      current.busy || current.stale || controls.every(({ input }) => input.checked);
    save.disabled = current.busy || current.stale || !changes.length;
  }

  function drawSaved(response) {
    if (response.life !== current.life || !Number.isSafeInteger(response.version))
      throw new Error("主体或学习设置版本已变化，请重新读取。");
    current.saved = response;
    current.stale = false;
    for (const { kind, action, input } of controls) {
      input.checked = response.settings[kind][action];
    }
    $("learning-settings-version").textContent =
      response.version === 0
        ? "当前生效 · 内置默认"
        : "当前生效 · 版本 " + response.version;
    form.hidden = false;
  }

  async function load(session, reread = false) {
    form.hidden = true;
    reloadButton.hidden = true;
    setFeedback("正在读取主体学习设置…");
    try {
      const response = await api(path);
      if (!isCurrent(session)) return;
      drawSaved(response);
      drawChanges();
      setFeedback(reread ? "已重新读取。请核对后再修改设置。" : "");
      if (reread) feedback.focus();
    } catch (error) {
      if (!isCurrent(session)) return;
      setFeedback(error.message, true);
      reloadButton.hidden = false;
      reloadButton.focus();
    }
  }

  function open() {
    if (!canManageLife()) return;
    const session = { life: $("life-id").textContent, saved: null, busy: false, stale: false };
    current = session;
    $("learning-settings-scope").textContent = lifeScope();
    dialog.showModal();
    title.focus();
    load(session);
  }

  $("chat-learning-settings").onclick = $("library-learning-settings").onclick = open;
  reloadButton.onclick = () => load(current, true);
  reset.onclick = () => {
    for (const { input } of controls) input.checked = true;
    setFeedback("已选内置默认。保存后生效。");
    drawChanges();
    feedback.focus();
  };
  $("learning-settings-library").onclick = () => {
    dialog.close();
    navigate("library");
    $("library-title").focus();
  };
  function clear() {
    current = null;
    form.hidden = true;
    for (const { input } of controls) input.checked = false;
    replace("learning-settings-diff");
    $("learning-settings-version").textContent = "";
    $("learning-settings-scope").textContent = "";
    setFeedback("");
  }
  dialog.addEventListener("close", () => {
    if (!dialog.open) clear();
  });
  document.addEventListener("aionema-session-ended", clear);

  form.onsubmit = async (event) => {
    event.preventDefault();
    const session = current;
    if (!session?.saved || !isCurrent(session) || save.disabled) return;
    const payload = { version: session.saved.version, settings: draft() };
    session.busy = true;
    drawChanges();
    setFeedback("正在保存主体学习设置…");
    try {
      const response = await api(path, "POST", payload);
      if (!isCurrent(session)) return;
      drawSaved(response);
      setFeedback("已保存，所有现有和未来会话统一使用这些学习设置。");
      feedback.focus();
    } catch (error) {
      if (!isCurrent(session)) return;
      session.stale = error.status === 409;
      if (session.stale) {
        setFeedback("当前设置无法按此版本保存。请重新读取后再核对变更。", true);
        reloadButton.hidden = false;
        reloadButton.focus();
      } else {
        setFeedback(error.message, true);
        feedback.focus();
      }
    } finally {
      if (isCurrent(session)) {
        session.busy = false;
        drawChanges();
      }
    }
  };
})();
