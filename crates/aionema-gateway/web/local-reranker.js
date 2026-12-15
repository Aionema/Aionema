"use strict";

window.localReranker = (() => {
  const panel = document.getElementById("rerank-settings");
  const t = window.uiText;
  const path = "/api/local-reranker";
  const schema = "aionema-local-reranker-v1";
  const names = {
    bm25: t("词项相关性 BM25", "Lexical relevance · BM25"),
    semantic: t("语义相似度", "Semantic similarity"),
    coverage: t("查询词覆盖", "Query coverage"),
    neighbors: t("相近候选共同覆盖", "Neighbor coverage"),
    channels: t("检索通道支持", "Channel support"),
  };
  let session;

  function reset() {
    session?.controller.abort();
    session = null;
    panel.hidden = true;
    panel.replaceChildren();
  }
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);

  function active(s) {
    return session === s && store.owner && canManageLife() && store.view === "models" &&
      $("life-id").textContent === s.life && $("operator").textContent === s.operator &&
      !$("model-memory").hidden && !s.controller.signal.aborted;
  }

  function download(model) {
    const link = el("a");
    const file = new Blob([JSON.stringify(model, null, 2)], { type: "application/json" });
    link.download = "aionema-local-reranker.json";
    link.href = URL.createObjectURL(file);
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 5000);
  }

  function field(parent, label, value, min, max) {
    const wrap = el("label", label);
    const input = el("input");
    input.required = true;
    input.value = value;
    if (max) {
      input.type = "number";
      input.min = min;
      input.max = max;
      input.step = 1;
    } else {
      input.maxLength = 64;
    }
    wrap.append(input);
    parent.append(wrap);
    return input;
  }

  function preview(s, proof, config) {
    const { model, sha256 } = proof;
    const block = s.proof;
    block.hidden = false;
    const weights = el("dl");
    for (const [field, label] of Object.entries(names)) {
      weights.append(el("dt", label), el("dd", String(model.weights[field])));
    }
    block.replaceChildren(
      el("strong", t("待启用 · ", "Ready to apply · ") + model.name + " · v" + model.version),
      weights, el("code", "SHA-256 " + sha256),
      button(t("确认并启用", "Confirm and enable"), () => act(s, { action: "apply", sha256, config }), "primary"),
    );
    block.scrollIntoView({ block: "nearest" });
  }

  function controls(s, data) {
    s.revision = data.revision;
    s.label.textContent = data.invalid ? t("校验失败 · 使用基础检索", "Invalid · native retrieval")
      : data.enabled ? data.model.name + " · v" + data.model.version : t("已关闭", "Off");
    const form = el("form");
    form.autocomplete = "off";
    const note = el("p", t(
      "在本机重排此主体已获准的候选。使用已有的文字向量相关分，向量不可用时忽略该项。权重为 0 至 100 的整数，按可用项归一化。",
      "Rerank approved candidates for this Life on this device. Existing semantic scores are used when available. Choose whole weights from 0 to 100. Available weights are normalized.",
    ), "small");
    form.append(note);
    if (data.model || data.invalid) {
      const current = el("div", undefined, "rerank-controls");
      if (data.model) {
        current.append(
          el("strong", data.model.name + " · v" + data.model.version),
          button(data.enabled ? t("关闭重排", "Disable") : t("重新启用", "Enable again"), () =>
            act(s, data.enabled ? { action: "disable" } : { action: "enable", sha256: data.sha256 })),
        );
      }
      current.append(button(t("移除配置", "Remove configuration"), () => {
        if (window.confirm(t("移除本地重排配置并使用基础检索？", "Remove this configuration and use native retrieval?")))
          act(s, { action: "remove" });
      }));
      form.append(current);
      if (data.sha256) form.append(el("code", "SHA-256 " + data.sha256));
    }
    const grid = el("div", undefined, "rerank-fields");
    const name = field(grid, t("模型名称", "Model name"), data.model?.name ?? "Local");
    const version = field(grid, t("版本", "Version"), data.model?.version ?? 1, 1, 4294967295);
    const weights = Object.entries(names).map(([key, label]) =>
      [key, field(grid, label, data.model?.weights[key] ?? 1, 0, 100)]);
    const read = () => ({
      schema, name: name.value.trim(), version: version.valueAsNumber,
      weights: Object.fromEntries(weights.map(([key, input]) => [key, input.valueAsNumber])),
    });
    const actions = el("div", undefined, "rerank-controls");
    const save = button(t("检查参数", "Review weights"), () => {
      if (form.reportValidity()) act(s, { action: "preview", config: JSON.stringify(read(), null, 2) });
    });
    const exportButton = button(t("导出 JSON", "Export JSON"), () => {
      if (form.reportValidity()) download(read());
    });
    const file = el("input");
    file.type = "file";
    file.accept = ".json,application/json";
    file.hidden = true;
    const importButton = button(t("导入 JSON", "Import JSON"), () => file.click());
    file.onchange = async () => {
      const selected = file.files[0];
      if (!selected || !active(s)) return;
      file.value = "";
      s.proof.hidden = true;
      try {
        if (!selected.size || selected.size > 8192) throw new Error();
        const config = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(await selected.arrayBuffer());
        if (active(s) && form.isConnected) act(s, { action: "preview", config });
      } catch {
        if (active(s)) s.note.textContent = t("请选择不超过 8 KiB 的 UTF-8 JSON 文件。", "Choose a UTF-8 JSON file up to 8 KiB.");
      }
    };
    actions.append(save, exportButton, importButton, file);
    s.proof = el("div", undefined, "rerank-proof");
    s.proof.hidden = true;
    form.append(grid, actions,
      el("p", t("导出当前参数可取得模板。导入只接受 8 KiB 以内的 JSON。", "Export the current weights for a template. Import accepts JSON up to 8 KiB."), "small"),
      s.proof);
    form.onsubmit = (event) => { event.preventDefault(); save.click(); };
    form.oninput = () => { s.proof.hidden = true; };
    s.body.replaceChildren(form);
  }

  async function act(s, change) {
    if (!active(s) || s.busy) return;
    s.body.inert = s.busy = true;
    s.note.textContent = "";
    try {
      const body = change ? { life: s.life, revision: s.revision, change } : undefined;
      const response = await request(path, change ? "POST" : "GET", body, s.controller.signal);
      const data = await response.json();
      if (!active(s)) return;
      if (data.life !== s.life) return reset();
      if (data.preview) preview(s, data.preview, change.config);
      else controls(s, data);
    } catch (error) {
      if (!active(s)) return;
      if ([401, 403].includes(error.status)) return reset();
      const reason = error.status === 409
        ? t("配置已变化，请刷新后核对。", "Configuration changed. Refresh and review.")
        : change?.action === "preview"
          ? t("请核对模型名称、版本和五项整数权重，至少一项应为正数。", "Check the name, version and five integer weights. At least one weight must be positive.")
          : uiError(error.message);
      s.note.replaceChildren(el("span", reason), button(t("刷新", "Refresh"), () => act(s)));
    } finally {
      if (active(s)) s.body.inert = s.busy = false;
    }
  }

  function render() {
    reset();
    if (!store.owner || !canManageLife()) return;
    const details = el("details");
    const summary = el("summary", t("本地语义重排", "Local semantic reranking"));
    const s = session = {
      controller: new AbortController(), life: $("life-id").textContent, operator: $("operator").textContent,
      label: el("span", "", "small"), note: el("p", "", "feedback"), body: el("div"),
    };
    s.note.setAttribute("role", "status");
    summary.append(s.label);
    details.append(summary, s.body, s.note);
    panel.replaceChildren(details);
    panel.hidden = false;
    act(s);
  }

  return { render, reset };
})();
