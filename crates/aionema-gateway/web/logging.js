"use strict";

// Only metadata belongs to the page state. One explicitly requested pair
// of bodies may be present in the DOM while the owner is reading it.
window.loggingPage = (() => {
  const page = $("logs"), t = uiText, field = (name) => $("logs-" + name);
  const apiPath = "/api/logs", mib = 1024 * 1024;
  const levels = {
    off: t("关闭记录", "Off"),
    error: t("仅错误", "Errors only"),
    info: t("信息", "Info"),
    developer: t("开发者", "Developer"),
  };
  const roles = {
    planner: t("规划 · Planner", "Planner"),
    learner: t("学习整理 · Learner", "Learner"),
    replyer: t("回复 · Replyer", "Replyer"),
    group_review: t("群聊短读", "Group review"),
    tool: t("工具", "Tool"),
    vision: t("图片识别", "Vision"),
    embedding: t("向量化", "Embedding"),
    token_count: t("Token 计数", "Token count"),
    other: t("其他", "Other"),
  };
  const hints = {
    off: t("暂停记录新调用。", "New calls will not be logged."),
    error: t("只记录调用失败的时间、模型和错误信息。", "Record the time, model and error for failed calls."),
    info: t("记录调用时间、角色、模型、耗时和结果。", "Log the time, role, model, duration and outcome of each call."),
    developer: t(
      "部署者可查看请求体和返回体，其中可能包含聊天原文和系统指令。访问凭据会脱敏。失败或失效的调用可能只保留摘要。",
      "The owner can view bodies that may include private messages and system instructions. Credentials are redacted. Failed or invalidated calls may retain only metadata.",
    ),
  };
  const clock = new Intl.DateTimeFormat(uiLocale(), {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
    second: "2-digit", hour12: false,
  });
  const units = new Intl.NumberFormat(uiLocale(), { maximumFractionDigits: 2 });
  const number = (v) => Number.isSafeInteger(v) && v >= 0;
  const role = (entry) => Object.hasOwn(roles, entry.role) ? entry.role : "other";
  const limits = (value, max) => Number.isInteger(value) && value >= 1 && value <= max;
  const level = field("level"), size = field("max-mib"), days = field("days");
  const kindFilter = field("filter-level"), roleFilter = field("filter-role");
  let session;
  for (const [key, label] of Object.entries(roles)) {
    const option = el("option", label);
    option.value = key;
    roleFilter.append(option);
  }

  function active(s) {
    return !!s && session === s && store.view === "logs" && !page.hidden &&
      !$("workspace").hidden && !store.continuity && !s.controller.signal.aborted &&
      s.life === $("life-id").textContent && s.operator === $("operator").textContent &&
      s.owner === store.owner;
  }
  function writable(s) {
    return active(s) && s.owner && s.view?.can_change && !s.busy && !s.stale;
  }
  function canRead(s) {
    return active(s) && s.owner && !s.busy && !s.stale && s.view?.can_read_bodies &&
      s.view.level === "developer" && level.value === "developer";
  }
  function notice(text = "", error = false) {
    const box = field("status");
    box.hidden = !text;
    box.textContent = text;
    box.classList.toggle("feedback", error);
  }
  function hideBody(s) {
    const item = s?.body;
    if (!item) return;
    s.body = null;
    clearTimeout(item.timer);
    clearTimeout(item.deadline);
    item.controller.abort();
    item.target.replaceChildren();
    item.target.hidden = true;
    item.button.textContent = t("查看正文", "View bodies");
    item.button.setAttribute("aria-expanded", "false");
  }
  function close() {
    hideBody(session);
    session?.controller.abort();
    session = null;
    field("workspace").hidden = true;
    field("fields").disabled = field("save").disabled = true;
    field("actions").hidden = field("privacy").hidden = field("validation").hidden = true;
    field("entries").replaceChildren();
    for (const key of ["scope", "count", "bytes", "current", "help", "validation"]) field(key).textContent = "";
    field("usage").value = 0;
    field("form").reset();
    kindFilter.value = roleFilter.value = "all";
    field("refresh").disabled = false;
    page.removeAttribute("aria-busy");
    notice();
  }
  function lock(s, message) {
    if (!active(s)) return;
    hideBody(s);
    s.stale = true;
    s.view = null;
    field("entries").replaceChildren();
    field("count").textContent = "";
    field("fields").disabled = field("save").disabled = true;
    field("workspace").hidden = true;
    notice(message, true);
  }
  const expired = t("日志设置或访问权限已变化，请刷新。", "Log settings or access changed. Refresh to continue.");

  function metadata(data, life) {
    const ids = new Set(), entries = [];
    if (data?.life !== life || !number(data.version) || !Object.hasOwn(levels, data.level) ||
        !limits(data.max_mib, 1024) || !limits(data.days, 365) || !number(data.used_bytes) ||
        typeof data.can_change !== "boolean" || typeof data.can_read_bodies !== "boolean" ||
        !Array.isArray(data.entries) || data.entries.length > 100)
      throw new Error("Invalid log view");
    for (const row of data.entries) {
      if (!number(row?.id) || ids.has(row.id) || !number(row.at_ms) ||
          !Number.isFinite(new Date(row.at_ms).getTime()) || !number(row.duration_ms) ||
          ![row.group, row.role, row.provider, row.model].every((v) => typeof v === "string") ||
          typeof row.ok !== "boolean" || typeof row.has_bodies !== "boolean" ||
          !(row.status == null || number(row.status)) || !(row.reason == null || typeof row.reason === "string"))
        throw new Error("Invalid log entry");
      ids.add(row.id);
      const { id, at_ms, group, role, provider, model, status, duration_ms, ok, has_bodies, reason } = row;
      entries.push({ id, at_ms, group, role, provider, model, status, duration_ms, ok, has_bodies, reason });
    }
    const { version, level, max_mib, days, can_change, can_read_bodies, used_bytes } = data;
    return { life, version, level, max_mib, days, can_change, can_read_bodies, used_bytes, entries };
  }

  function bodyActive(s, item) {
    if (s.body !== item) return false;
    if (canRead(s) && item.details.open && item.target.isConnected &&
        !document.hidden && !item.controller.signal.aborted) return true;
    hideBody(s);
    return false;
  }
  function bodySection(label, text) {
    const block = el("section");
    const content = el("pre", text || t("正文为空", "Empty body"));
    content.setAttribute("translate", "no");
    content.setAttribute("dir", "auto");
    content.setAttribute("aria-label", label);
    content.tabIndex = 0;
    block.append(el("h4", label), content);
    return block;
  }

  // While a body is open, check only the current policy and the existence
  // of this row. A slow or disconnected host cannot keep the text open.
  function verifyAccess(s, item) {
    clearTimeout(item.deadline);
    item.deadline = setTimeout(() => {
      if (bodyActive(s, item)) lock(s, expired);
    }, 15000);
    item.timer = setTimeout(async () => {
      if (!bodyActive(s, item)) return;
      try {
        const response = await request(apiPath, "GET", undefined, item.controller.signal);
        const fresh = metadata(await response.json(), s.life);
        if (!bodyActive(s, item)) return;
        if (fresh.version !== s.view.version || fresh.level !== "developer" ||
            !fresh.can_read_bodies || !fresh.entries.some((e) => e.id === item.id && e.has_bodies))
          return lock(s, expired);
        verifyAccess(s, item);
      } catch {
        if (bodyActive(s, item)) lock(s, expired);
      }
    }, 6000);
  }
  async function showBody(s, row) {
    if (!canRead(s) || !row.details.open || !row.target.isConnected || document.hidden) return;
    const wasOpen = s.body?.target === row.target;
    hideBody(s);
    if (wasOpen) return;
    // A close and immediate reopen creates a distinct request, even on the same row.
    const item = s.body = { ...row, controller: new AbortController() };
    item.button.textContent = t("收起正文", "Hide bodies");
    item.button.setAttribute("aria-expanded", "true");
    item.target.hidden = false;
    item.target.textContent = t("正在读取正文…", "Loading bodies…");
    try {
      const url = apiPath + "/" + item.id + "?life=" + encodeURIComponent(s.life);
      const response = await request(url, "GET", undefined, item.controller.signal);
      const record = await response.json();
      if (!bodyActive(s, item)) return;
      if (record?.life !== s.life || record.id !== item.id || record.version !== s.view.version ||
          typeof record.request !== "string" || typeof record.response !== "string")
        return lock(s, expired);
      // Preserve the returned text exactly, including JSON formatting.
      item.target.replaceChildren(
        bodySection(t("请求体", "Request body"), record.request),
        bodySection(t("返回体", "Response body"), record.response),
      );
      verifyAccess(s, item);
    } catch (error) {
      if (s.body !== item || !active(s)) return;
      if ([401, 403, 404, 409, 410].includes(error.status)) return lock(s, expired);
      hideBody(s);
      notice(t("正文读取失败，请重试。", "Could not load the bodies. Try again."), true);
    }
  }

  function entry(s, row) {
    const details = el("details", undefined, "logs-entry");
    const line = el("summary");
    const identity = el("span", undefined, "logs-service");
    identity.append(el("strong", roles[role(row)]), el("span", row.model || row.provider || "—", "small"));
    const outcome = row.ok ? t("成功", "OK") : t("错误", "Error");
    const result = el("span", [outcome, row.status].filter((v) => v != null).join(" "),
      row.ok ? "logs-success" : "logs-error");
    line.append(identity, el("span", units.format(row.duration_ms) + " ms", "logs-elapsed"), result);
    const info = el("div", undefined, "logs-detail");
    const stamp = new Date(row.at_ms).toLocaleString(uiLocale(), {
      year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
      second: "2-digit", fractionalSecondDigits: 3, hour12: false,
    });
    const data = el("dl");
    for (const [title, value] of [
      [t("时间", "Time"), stamp],
      [t("调用链", "Call chain"), row.group || "—"],
      [t("记录编号", "Entry ID"), "#" + row.id],
      [t("服务商", "Provider"), row.provider || "—"],
      [t("模型", "Model"), row.model || "—"],
      [t("返回状态", "Status"), row.status == null ? outcome : "HTTP " + row.status],
    ]) data.append(el("dt", title), el("dd", value));
    info.append(data);
    if (row.reason) info.append(el("p", row.reason, row.ok ? "small" : "logs-error"));
    if (canRead(s) && row.has_bodies) {
      const target = el("div", undefined, "logs-bodies");
      target.id = "logs-body-" + row.id;
      target.hidden = true;
      const inspect = button(t("查看正文", "View bodies"), () => showBody(s, item));
      inspect.setAttribute("aria-controls", target.id);
      inspect.setAttribute("aria-expanded", "false");
      const item = { id: row.id, target, details, button: inspect };
      details.ontoggle = () => {
        if (!details.open && s.body?.target === target) hideBody(s);
      };
      info.append(inspect, target);
    } else info.append(el("p", t("仅显示调用信息。", "Metadata only."), "small"));
    details.append(line, info);
    return details;
  }

  function renderEntries(s) {
    hideBody(s);
    const rows = field("entries");
    rows.replaceChildren();
    const groups = new Map();
    const filter = kindFilter.value;
    const all = [...s.view.entries].sort((a, b) => b.at_ms - a.at_ms || b.id - a.id);
    let count = 0;
    for (const row of all) {
      if (roleFilter.value !== "all" && role(row) !== roleFilter.value) continue;
      if (filter === "error" && row.ok || filter === "info" && !row.ok ||
          filter === "developer" && !row.has_bodies) continue;
      const key = row.group || row.id;
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(row);
      count++;
    }
    field("count").textContent = t("显示 " + count + " / " + all.length + " 条", count + " of " + all.length + " shown");
    if (!count) {
      const empty = all.length
        ? t("当前筛选没有匹配的记录。", "No entries match the filters.")
        : t("暂无调用记录。", "No calls recorded yet.");
      rows.append(el("p", empty, "logs-empty small"));
      return;
    }
    for (const calls of groups.values()) {
      const group = el("section", undefined, "logs-chain");
      const head = el("h3", undefined, "logs-row");
      const first = calls.reverse()[0];
      const id = first.group ? first.group.slice(0, 10) : String(first.id);
      head.append(
        el("span", clock.format(new Date(first.at_ms))),
        el("span", t("调用链 ", "Chain ") + id + " · " + calls.length +
          t(" 次", calls.length === 1 ? " call" : " calls")),
      );
      group.append(head, ...calls.map((row) => entry(s, row)));
      rows.append(group);
    }
  }

  function draft() {
    return { level: level.value, max_mib: size.valueAsNumber, days: days.valueAsNumber };
  }
  function changed(s) {
    return s.view && Object.entries(draft()).some(([k, v]) => v !== s.view[k]);
  }
  function controls(s) {
    field("refresh").disabled = !!s.busy;
    page.setAttribute("aria-busy", String(!!s.busy));
    if (!s.view) return;
    const allowed = s.owner && s.view.can_change;
    const mine = writable(s);
    const policy = draft();
    const validSize = limits(policy.max_mib, 1024), validDays = limits(policy.days, 365);
    const dirty = changed(s);
    const valid = validDays && validSize && Object.hasOwn(levels, policy.level);
    field("fields").disabled = !mine;
    field("actions").hidden = !allowed;
    field("readonly").hidden = allowed;
    if (!allowed) field("readonly").textContent = s.owner
      ? t("当前会话只读。", "This session is read-only.")
      : t("仅部署者可以修改设置和查看正文。", "Only the owner can change settings and view request and response bodies.");
    field("undo").disabled = !mine || !dirty;
    field("save").disabled = !mine || !valid || !dirty;
    field("help").textContent = hints[policy.level] || "";
    field("help").classList.toggle("logs-warning", policy.level === "developer");
    field("privacy").hidden = !canRead(s);
    size.setAttribute("aria-invalid", String(!validSize));
    days.setAttribute("aria-invalid", String(!validDays));
    const validation = field("validation");
    validation.hidden = !dirty;
    validation.classList.toggle("feedback", !valid);
    validation.classList.toggle("small", valid);
    if (!valid)
      validation.textContent = t("容量需为 1 至 1024 MiB，保留天数需为 1 至 365，请填写整数。",
        "Use whole numbers from 1 to 1024 MiB and 1 to 365 days.");
    else if (policy.days < s.view.days || policy.max_mib < s.view.max_mib)
      validation.textContent = t("保存较低的上限可能会立即移除较早的记录。",
        "Lower limits may immediately remove older entries when saved.");
    else validation.textContent = t("有未保存的更改。", "Unsaved changes.");
  }
  function populate(s, keepDraft = false) {
    if (!keepDraft) {
      level.value = s.view.level;
      size.value = s.view.max_mib;
      days.value = s.view.days;
    }
    const bytes = s.view.used_bytes;
    const used = bytes < 1024 ? bytes + " B" : bytes < mib
      ? units.format(bytes / 1024) + " KiB" : units.format(bytes / mib) + " MiB";
    field("bytes").textContent = used + " / " + s.view.max_mib + " MiB";
    const meter = field("usage");
    meter.max = s.view.max_mib * mib;
    meter.value = Math.min(meter.max, bytes);
    field("current").textContent = t("当前 · ", "Active · ") + levels[s.view.level];
    controls(s);
  }

  async function load(s, update) {
    if (!active(s) || s.busy || (update && !writable(s))) return;
    const old = s.view;
    const preserve = !update && old && changed(s);
    hideBody(s);
    s.busy = true;
    controls(s);
    notice(update ? t("正在保存…", "Saving…") : t("正在读取日志…", "Loading logs…"));
    try {
      const response = await request(apiPath, update ? "POST" : "GET", update, s.controller.signal);
      const data = await response.json();
      if (!active(s)) return;
      const view = metadata(data, s.life);
      s.stale = false;
      s.busy = false;
      s.view = view;
      populate(s, preserve && view.version === old.version && view.can_change && s.owner);
      renderEntries(s);
      field("workspace").hidden = false;
      if (update) notice(t("日志设置已保存。", "Log settings saved."));
      else if (preserve && (view.version !== old.version || !view.can_change))
        notice(t("日志设置已更新，当前显示最新值。", "Settings changed. The latest values are shown."));
      else notice();
    } catch (error) {
      if (!active(s)) return;
      if ([401, 403, 404, 409, 410].includes(error.status)) lock(s, expired);
      else if (update && error.status === 400)
        notice(t("请核对记录等级、容量和保留天数。", "Check the level, size and retention period."), true);
      else lock(s, update
        ? t("无法确认保存结果，请刷新。", "Could not confirm the save. Refresh to check.")
        : t("无法读取日志，请刷新。", "Could not load the logs. Refresh to retry."));
    } finally {
      if (active(s)) {
        s.busy = false;
        controls(s);
      }
    }
  }

  function open() {
    if (session && active(session)) return;
    close();
    if (store.continuity || store.view !== "logs" || page.hidden || $("workspace").hidden) return;
    const s = session = {
      controller: new AbortController(), life: $("life-id").textContent,
      operator: $("operator").textContent, owner: store.owner,
      view: null, body: null, busy: false, stale: false,
    };
    field("scope").textContent = lifeName() + t(" · 本机最近 100 条调用记录", " · Last 100 calls on this device");
    void load(s);
  }
  field("refresh").onclick = () => load(session);
  field("undo").onclick = () => {
    if (!writable(session)) return;
    populate(session);
    renderEntries(session);
    notice();
  };
  field("form").oninput = (event) => {
    if (!writable(session)) return;
    notice();
    hideBody(session);
    controls(session);
    if (event.target === level) renderEntries(session);
  };
  field("form").onsubmit = (event) => {
    event.preventDefault();
    const s = session;
    if (!writable(s)) return;
    controls(s);
    if (field("save").disabled) return;
    return load(s, { life: s.life, version: s.view.version, ...draft() });
  };
  roleFilter.onchange = kindFilter.onchange = () => {
    if (active(session) && session.view) renderEntries(session);
  };
  document.addEventListener("aionema-session-ended", close);
  document.addEventListener("aionema-inspection-reset", () => hideBody(session));
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) hideBody(session);
    else if (session && !active(session)) close();
  });
  document.addEventListener("aionema-participation-context", () => {
    if (!session) return;
    if (!active(session)) close();
    else if (!store.dailyReady) hideBody(session);
  });
  window.addEventListener("pagehide", close);
  window.addEventListener("pageshow", (event) => { if (event.persisted) open(); });
  return { open, close };
})();
