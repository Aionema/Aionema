"use strict";

// Only a user submission starts a query. Pins, switches and results live in
// this dialog for the duration of one authorized branch session.
(() => {
  const t = uiText;
  const launch = button(t("检索检查", "Inspect recall"), open);
  launch.id = "memory-inspection-open";
  launch.hidden = true;
  launch.setAttribute("aria-haspopup", "dialog");
  $("probe-open").before(launch);

  const dialog = el("dialog");
  dialog.id = "memory-inspection";
  dialog.setAttribute("aria-labelledby", "inspection-title");
  const heading = el("h2", t("检查记忆检索", "Inspect memory retrieval"));
  heading.id = "inspection-title";
  heading.tabIndex = -1;
  const close = button("×", () => dialog.close());
  close.setAttribute("aria-label", t("关闭检索检查", "Close inspection"));
  const exit = el("div", undefined, "dialog-close");
  exit.append(close);
  const scope = el("p", "", "meta");
  const note = el("p", t(
    "仅查本分支的检查点原版。草稿不参与，已撤权或改动的资料会被排除。每次只查一次，不调用外部模型，不保存查询，不发送消息。",
    "Only unchanged, authorized checkpoint records are eligible. Branch drafts stay separate. Each search runs once locally. It calls no external model, saves no query and sends no message.",
  ), "small");
  const feedback = el("p", "", "feedback");
  feedback.setAttribute("role", "status");
  const form = el("form", undefined, "fields");
  form.autocomplete = "off";
  function input(label, type) {
    const field = el("input");
    field.type = type;
    field.required = true;
    const wrapper = el("label", label);
    wrapper.append(field);
    form.append(wrapper);
    return field;
  }
  const query = input(t("检索文字", "Search text"), "search");
  query.maxLength = 1024;
  query.spellcheck = false;
  const watermark = input(t("读到第几条获准观察", "Include authorized observations through"), "number");
  watermark.min = "1";
  watermark.step = "1";
  const range = el("span", "", "small");
  watermark.parentElement.append(range);
  const settings = el("fieldset");
  settings.append(el("legend", t("本次检索", "This search")));
  const options = {};
  for (const [key, label] of [
    ["mask_episodes", t("屏蔽经历与回顾", "Hide episodes and reviews")],
    ["mask_relations", t("屏蔽人物关联", "Hide social links")],
    ["mask_personality", t("屏蔽人格信号", "Mask personality signals")],
    ["graph", t("沿证据图查找关联", "Follow evidence graph links")],
    ["ranker", t("按查询词覆盖率精排", "Rerank by query term coverage")],
  ]) {
    const line = el("label", undefined, "source-option");
    const box = options[key] = el("input");
    box.type = "checkbox";
    box.defaultChecked = key === "graph" || key === "mask_personality";
    line.append(box, label);
    settings.append(line);
  }
  const personality = el("p", "", "small");
  const pins = el("div");
  const submit = el("button", t("检索一次", "Search once"), "primary");
  submit.type = "submit";
  form.append(settings, personality, pins, submit);
  const output = el("section", undefined, "fields");
  output.setAttribute("aria-label", t("检索结果", "Search results"));
  dialog.append(exit, heading, scope, note, form, feedback, output);
  document.body.append(dialog);

  let session;
  const valid = (s) => s && s === session && dialog.open &&
    s.branch === store.research && s.room === store.room &&
    !store.continuity && !store.maintenance && Date.now() < s.branch.expires_at;
  const eligible = () => store.research?.mode === "experiment" && !store.continuity &&
    !store.maintenance && store.lifecycle === "active" && Date.now() < store.research.expires_at;
  function reset() {
    if (session) {
      session.controller.abort();
      clearTimeout(session.timer);
      session.fixed.clear();
    }
    session = null;
    form.reset();
    form.hidden = true;
    output.replaceChildren();
    pins.replaceChildren();
    pins.hidden = false;
    scope.textContent = feedback.textContent = range.textContent = personality.textContent = "";
    if (dialog.open) dialog.close();
    launch.hidden = !eligible();
  }
  dialog.addEventListener("close", () => { if (!dialog.open) reset(); });
  for (const event of ["aionema-inspection-reset", "aionema-session-ended"]) {
    document.addEventListener(event, reset);
  }
  document.addEventListener("aionema-participation-context", () => {
    if (session && !valid(session)) reset();
    launch.hidden = !eligible();
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && session) reset();
  });
  function failure(s, error) {
    if (!valid(s)) return;
    form.hidden = true;
    pins.replaceChildren();
    output.replaceChildren();
    s.fixed.clear();
    feedback.textContent = t(
      "检查失败，请关闭后重新核对分支、资料权限和历史位置。",
      "Inspection failed. Close this dialog and check the branch, source access and history position.",
    );
    if (error.status === 401 || error.status === 403) reset();
  }
  async function open() {
    if (!eligible() || session) return;
    const s = session = {
      branch: store.research, room: store.room, controller: new AbortController(), fixed: new Set(),
    };
    s.timer = setTimeout(reset, Math.max(0, s.branch.expires_at - Date.now()));
    form.hidden = true;
    dialog.showModal();
    heading.focus();
    feedback.textContent = t("正在核对检查点…", "Checking the checkpoint…");
    try {
      const response = await request(researchPath("/memory-inspection"), "GET", undefined, s.controller.signal);
      const data = await response.json();
      if (!valid(s)) return;
      if (data.checkpoint !== s.branch.checkpoint || data.expires_at !== s.branch.expires_at) {
        throw new Error();
      }
      s.bounds = data;
      scope.textContent = s.branch.experiment + t(" · 检查点 ", " · Checkpoint ") + data.checkpoint;
      if (!data.positions) {
        feedback.textContent = t("此检查点没有仍可用的条目。", "No authorized entries remain at this checkpoint.");
        return;
      }
      watermark.value = watermark.max = String(data.positions);
      range.textContent = t("本会话获准范围 ", "Authorized range in this chat ") + "1 – " + data.positions;
      options.mask_personality.disabled = !data.personality_available;
      personality.textContent = data.personality_available
        ? t("仅使用本分支明确授权的结构化人格信号。", "Only structured personality signals approved for this branch are available.")
        : t("本分支未授权人格信号，已保持屏蔽。", "No personality signals were granted to this branch. They remain masked.");
      feedback.textContent = "";
      submit.disabled = false;
      settings.disabled = false;
      query.disabled = watermark.disabled = false;
      form.hidden = false;
      query.focus();
    } catch (error) {
      failure(s, error);
    }
  }

  function drawPins(s) {
    pins.replaceChildren();
    if (!s.fixed.size) return;
    pins.append(el("span", t("下次只查已固定的条目 · ", "Next search uses only pinned entries · ") + s.fixed.size),
      button(t("全部取消固定", "Unpin all"), () => {
        s.fixed.clear();
        output.querySelectorAll("input").forEach(box => { box.checked = false; });
        drawPins(s);
      }));
  }
  function show(s, result) {
    if (result.checkpoint !== s.bounds.checkpoint || result.watermark !== watermark.valueAsNumber) {
      throw new Error();
    }
    const rows = result.results;
    feedback.textContent = rows.length
      ? t("获准候选 ", "Eligible entries ") + result.eligible + t(" · 命中 ", " · Matches ") + rows.length
      : t("没有符合本次条件的证据。", "No evidence matched these conditions.");
    if (!options.mask_personality.checked && !result.personality) {
      feedback.textContent += t(" 当前候选没有可用人格信号。", " No personality signal applies to these entries.");
    }
    for (const row of rows) {
      const block = el("article", undefined, "evidence");
      const label = el("label", undefined, "source-option");
      const box = el("input");
      box.type = "checkbox";
      box.checked = s.fixed.has(row.token);
      box.onchange = () => {
        if (!valid(s)) return;
        if (box.checked) s.fixed.add(row.token);
        else s.fixed.delete(row.token);
        drawPins(s);
      };
      label.append(box, t("固定此候选", "Pin this candidate"));
      const details = t("版本 ", "Version ") + row.version +
        t(" · 证据 ", " · Sources ") + row.sources +
        t(" · 图路径 ", " · Graph paths ") + row.graph_paths +
        (row.rerank == null ? "" : t(" · 词项覆盖 ", " · Term coverage ") + row.rerank) +
        t(" · 基础分 ", " · Base ") + row.base +
        t(" · 人格增量 ", " · Personality delta ") + row.personality_delta +
        t(" · 最终分 ", " · Final ") + row.score;
      if (row.title) block.append(el("strong", row.title));
      block.append(el("p", row.item.summary, "detail-text"), el("p", details, "small"), label);
      output.append(block);
    }
  }
  form.onsubmit = async (event) => {
    event.preventDefault();
    const s = session;
    if (!valid(s) || !s.bounds || submit.disabled) return;
    const body = {
      checkpoint: s.bounds.checkpoint, basis: s.bounds.basis,
      query: query.value.trim(), watermark: watermark.valueAsNumber,
      fixed: Array.from(s.fixed),
    };
    if (!body.query) { query.focus(); return; }
    for (const [key, control] of Object.entries(options)) body[key] = control.checked;
    settings.disabled = submit.disabled = query.disabled = watermark.disabled = true;
    pins.hidden = true;
    output.replaceChildren();
    feedback.textContent = t("正在检查…", "Searching…");
    try {
      const response = await request(researchPath("/memory-inspection"), "POST", body, s.controller.signal);
      const result = await response.json();
      if (valid(s)) show(s, result);
    } catch (error) {
      failure(s, error);
    } finally {
      if (valid(s)) {
        settings.disabled = submit.disabled = query.disabled = watermark.disabled = false;
        pins.hidden = false;
      }
    }
  };
})();
