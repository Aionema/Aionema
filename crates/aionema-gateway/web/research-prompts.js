"use strict";

// Keep the two drafts and the host protocol inside one maintenance session.
(() => {
  const t = uiText;
  const field = (name) => $("research-prompts-" + name);
  const launch = field("open"), dialog = field("dialog"), form = field("form");
  const roles = ["planner", "replyer"];
  const names = { planner: "Planner", replyer: "Replyer" };
  const max = 12000;
  let session;

  function eligible() {
    return store.dailyReady && store.lifecycle === "active" && !store.continuity &&
      !store.research && !$("workspace").hidden && !!store.room &&
      store.maintenance?.mode === "maintenance" && !!store.maintenance.branch &&
      Date.now() < store.maintenance.expires_at;
  }
  function valid(s) {
    return !!s && session === s && dialog.open && eligible() &&
      s.access === store.maintenance && s.branch === store.maintenance.branch &&
      s.life === $("life-id").textContent && s.operator === $("operator").textContent &&
      s.room === store.room && !s.controller.signal.aborted;
  }
  function reset() {
    const s = session;
    session = null;
    if (s) {
      clearTimeout(s.timer);
      s.controller.abort();
      s.data = null;
    }
    for (const role of roles) {
      field(role).value = "";
      field(role).removeAttribute("aria-invalid");
      field(role).readOnly = true;
      field("tab-" + role).removeAttribute("data-dirty");
    }
    for (const id of ["scope", "role", "preview", "edits", "count", "error", "note", "message", "record"])
      field(id).textContent = "";
    for (const id of ["body", "discard", "stay", "reload"]) field(id).hidden = true;
    form.removeAttribute("aria-busy");
    field("save").disabled = true;
    if (dialog.open) dialog.close();
    launch.hidden = !eligible();
  }
  function sync() {
    if (session && !valid(session)) reset();
    launch.hidden = !eligible();
  }
  function message(text, error = false) {
    field("message").textContent = text;
    field("message").classList.toggle("feedback", error);
  }
  function problem(text) {
    if (!text) return t("请填写角色正文，或恢复默认内容。", "Enter instructions or restore the default text.");
    if (Array.from(text).length > max)
      return t("每个角色最多 12,000 个字符。", "Each role allows up to 12,000 characters.");
    if (/\p{Cc}/u.test(text.replace(/[\n\t]/g, "")))
      return t("请去掉换行和制表符以外的控制字符。", "Remove control characters other than line breaks and tabs.");
    return "";
  }
  const value = (role) => field(role).value.trim();
  const changed = (s, role) => value(role) !== s.data[role];
  const dirty = (s) => !!s.data && roles.some((role) => changed(s, role));

  function render(s) {
    const { data, role } = s;
    const locked = s.busy || !!s.stale;
    form.setAttribute("aria-busy", String(s.busy));
    field("body").hidden = !data;
    field("reload").hidden = s.confirm || s.busy || (!!data && !s.stale);
    field("reload").textContent = s.stale
      ? t("放弃草稿并重新读取", "Discard draft and reload") : t("重新读取", "Reload");
    field("stay").hidden = field("discard").hidden = !s.confirm;
    field("save").hidden = s.confirm || !data;
    if (!data) return;
    const invalid = roles.find((key) => problem(value(key)));
    const modified = roles.filter((key) => changed(s, key));
    for (const key of roles) {
      const input = field(key), tab = field("tab-" + key);
      input.hidden = role !== key;
      input.readOnly = locked;
      input.setAttribute("aria-invalid", String(!!problem(value(key))));
      tab.setAttribute("aria-pressed", String(role === key));
      tab.toggleAttribute("data-dirty", modified.includes(key));
    }
    const text = value(role);
    field("label").htmlFor = field(role).id;
    field("role").textContent = role === "planner"
      ? data.split
        ? t("Planner 决定是否参与、读哪些资料以及如何回应。", "Planner decides whether to participate, what to read and how to respond.")
        : t("Planner 负责规划并撰写回复。", "Planner currently plans and writes replies.")
      : data.split
        ? t("Replyer 根据 Planner 的决定撰写最终回复。", "Replyer writes the final message from Planner’s decision.")
        : t("当前由 Planner 撰写回复。这里的设定会在单独启用 Replyer 时生效。",
            "Planner currently writes replies. These settings take effect when you enable a separate Replyer.");
    const atDefault = text === data.defaults[role];
    field("reset").disabled = locked || atDefault;
    field("edits").textContent = (atDefault ? t("默认正文", "Default") : t("自定义", "Custom")) +
      (changed(s, role) ? t(" · 未保存", " · Unsaved") : "");
    field("count").textContent = Array.from(text).length + " / " + max;
    field("error").textContent = problem(text) ||
      (invalid ? t("请检查 ", "Check ") + names[invalid] + t(" 的正文。", " instructions.") : "");
    field("live").setAttribute("aria-pressed", String(!s.defaults));
    field("default").setAttribute("aria-pressed", String(s.defaults));
    field("preview").setAttribute("aria-labelledby", field(s.defaults ? "default" : "live").id);
    field("preview").textContent = s.defaults ? data.defaults[role] : text + "\n\n" + data.protocol[role];
    field("note").textContent = s.defaults
      ? t("恢复默认只修改当前角色的草稿。保存后生效。", "Restore changes only this role’s draft. Save to apply it.")
      : t("预览包含角色正文和固定协议。管理台会按需追加工具、引用和图片指令。",
          "The preview combines your text with the fixed protocol. The host adds tool, citation and image instructions as needed.");
    field("save").disabled = locked || !modified.length || !!invalid;
    if (s.confirm) message(t("放弃未保存的更改并关闭？", "Discard unsaved changes and close?"));
    else if (s.stale && !s.busy)
      message(s.stale, true);
    else if (!s.busy && !s.result) {
      const draft = modified.map((key) => names[key]).join(" / ");
      message(draft ? t(draft + " 有未保存的更改。保存将取消待发送的旧回复。",
        "Unsaved changes to " + draft + ". Saving cancels pending replies.") : "");
    }
  }

  function projection(data, s) {
    if (data?.life !== s.life || !Number.isSafeInteger(data.version) || data.version < 0 ||
        typeof data.split !== "boolean" ||
        !roles.every((key) => typeof data[key] === "string" && !problem(data[key]) &&
          typeof data.defaults?.[key] === "string" && !problem(data.defaults[key]) &&
          typeof data.protocol?.[key] === "string"))
      throw new Error("Invalid prompt view");
    return data;
  }

  async function exchange(s, update) {
    if (!valid(s) || s.busy || (update && s.stale)) return;
    s.busy = true;
    s.confirm = false;
    s.result = false;
    message(update ? t("正在保存…", "Saving…") : t("正在读取…", "Loading…"));
    render(s);
    try {
      const response = await request(researchPath("/prompts"), update ? "POST" : "GET",
        update, s.controller.signal);
      if (!valid(s)) return;
      const data = await response.json();
      if (!valid(s)) return;
      if (data?.life !== s.life || (update && data.version < update.version)) {
        reset();
        status(t("主体或设定版本已变化，请重新打开研究模式。", "The Life or settings version changed. Reopen research mode."));
        return;
      }
      s.data = projection(data, s);
      s.stale = false;
      for (const role of roles) field(role).value = data[role];
      const stamps = [t("版本 ", "Version ") + data.version];
      if (data.updated_at != null)
        stamps.push(new Date(data.updated_at).toLocaleString(uiLocale(), { dateStyle: "medium", timeStyle: "short" }));
      if (data.operator) stamps.push(data.operator);
      field("record").textContent = stamps.join(" · ");
      store.systemPromptsCustom = roles.some((key) => data[key] !== data.defaults[key]);
      window.lifePersona.syncPrompts();
      if (update) {
        s.result = true;
        message(t("已保存，适用于本主体的所有会话。", "Saved for all chats with this Life."));
      }
    } catch (error) {
      if (!valid(s)) return;
      if ([401, 403, 404, 410].includes(error.status) || (!update && error.status === 409)) {
        reset();
        status(t("请重新进入研究模式。", "Reopen research mode to continue."));
        return;
      }
      s.result = true;
      if (error.status === 409) s.stale = t(
        "版本或权限已变化。请先复制要保留的内容，再重新读取。",
        "The version or access changed. Copy any edits you want to keep before reloading.");
      else if (update && error.status !== 400) s.stale = t(
        "无法确认保存结果。请先复制要保留的内容，再重新读取。",
        "Could not confirm the save. Copy any edits you want to keep before reloading.");
      message(update ? t("请检查两个角色的正文后重新保存。", "Check both roles’ instructions and try saving again.")
        : t("暂时无法读取系统 Prompt。", "Could not load system prompts."), true);
    } finally {
      if (valid(s)) {
        s.busy = false;
        render(s);
      }
    }
  }

  function open() {
    if (!eligible() || session) return;
    const s = session = {
      access: store.maintenance, branch: store.maintenance.branch, room: store.room,
      life: $("life-id").textContent, operator: $("operator").textContent,
      controller: new AbortController(), role: "planner", defaults: false, data: null,
      stale: false, busy: false, confirm: false,
    };
    s.timer = setTimeout(reset, Math.max(0, s.access.expires_at - Date.now()));
    field("scope").textContent = lifeName() + t(" · 两个角色的设定适用于所有群聊和私聊。",
      " · Both roles apply across all group and direct chats.");
    dialog.showModal();
    field("title").focus();
    void exchange(s);
  }

  function select(role, defaults) {
    const s = session;
    if (!valid(s) || !s.data) return;
    s.role = role;
    s.defaults = defaults;
    s.confirm = false;
    field("preview").scrollTop = 0;
    render(s);
  }
  function askClose() {
    const s = session;
    if (!valid(s) || !dirty(s) || s.busy) return reset();
    s.confirm = true;
    render(s);
    field("stay").focus();
  }
  launch.onclick = open;
  field("close").onclick = askClose;
  field("discard").onclick = reset;
  field("stay").onclick = () => {
    const s = session;
    if (!valid(s)) return reset();
    s.confirm = s.result = false;
    render(s);
    field(s.role).focus();
  };
  field("reload").onclick = () => exchange(session);
  field("live").onclick = () => select(session?.role, false);
  field("default").onclick = () => select(session?.role, true);
  field("reset").onclick = () => {
    const s = session;
    if (!valid(s) || !s.data || s.busy || s.stale) return;
    field(s.role).value = s.data.defaults[s.role];
    s.result = false;
    select(s.role, false);
    field(s.role).focus();
  };
  for (const role of roles) {
    field("tab-" + role).onclick = () => select(role, false);
    field(role).oninput = () => {
      const s = session;
      if (!valid(s) || !s.data || s.busy || s.stale) return;
      s.result = s.confirm = false;
      render(s);
    };
  }
  form.onsubmit = (event) => {
    event.preventDefault();
    const s = session;
    if (!valid(s) || !s.data || s.confirm || s.busy || s.stale || !dirty(s)) return;
    const invalid = roles.find((role) => problem(value(role)));
    if (invalid) {
      select(invalid, false);
      field(invalid).focus();
      return;
    }
    return exchange(s, {
      life: s.life, version: s.data.version,
      planner: value("planner"), replyer: value("replyer"),
    });
  };
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    askClose();
  });
  dialog.addEventListener("close", () => { if (!dialog.open) reset(); });
  document.addEventListener("aionema-inspection-reset", reset);
  document.addEventListener("aionema-session-ended", reset);
  document.addEventListener("aionema-participation-context", sync);
  document.addEventListener("visibilitychange", sync);
  window.addEventListener("pagehide", reset);
  sync();
})();
