"use strict";

window.modelWorkspace = (() => {
  const t = window.uiText;
  const pages = ["tasks", "providers", "library", "memory", "compare"];
  const protocols = {
    openai: "OpenAI · Responses",
    openai_compatible: t("OpenAI 兼容 · Chat Completions", "OpenAI compatible · Chat Completions"),
    deepseek: "DeepSeek",
    qwen: t("通义千问 Qwen", "Qwen"),
    gemini: "Google Gemini",
  };
  const localProvider = t("本机 · Ethos5M", "Local · Ethos5M");
  const protocolLabel = (key) => key === "local_e5" ? localProvider : protocols[key] ?? key;
  const endpoints = {
    openai: "https://api.openai.com/v1",
    deepseek: "https://api.deepseek.com",
    gemini: "https://generativelanguage.googleapis.com/v1beta",
    openai_compatible: "",
    qwen: "",
  };
  const summary = window.modelTuning.summary;
  const roles = {
    planner: t("规划", "Planner"),
    replyer: t("回复", "Replyer"),
    learner: t("学习整理", "Learner"),
    vision: t("图片理解", "Image understanding"),
    text_embedding: t("文字向量", "Text embeddings"),
    image_embedding: t("图片向量", "Image embeddings"),
  };
  const settings = [
    ["temperature", t("温度", "Temperature"), 0, 2, "any"],
    ["reasoning_effort", t("思考力度", "Reasoning effort")],
    ["max_output_tokens", t("最大输出（tokens）", "Output limit (tokens)"), 1, 131072, "1"],
    ["timeout_seconds", t("超时（秒）", "Timeout (s)"), 1, 600, "1"],
    ["top_p", "Top P", 0, 1, "any"],
  ];
  const url = "/api/model-library";
  const nav = document.getElementById("model-pages");
  const board = document.getElementById("model-directory");
  const prompt = document.getElementById("model-workspace-notice");
  let session = null;
  let page = "tasks";
  const active = (s) =>
    !!s &&
    session === s &&
    store.view === "models" &&
    !s.controller.signal.aborted &&
    s.life === $("life-id").textContent &&
    s.operator === $("operator").textContent &&
    !$("workspace").hidden;
  function route() {
    const path = location.hash.split("/");
    return path[1] === "models" && pages.includes(path[2]) ? path[2] : "tasks";
  }
  function stop() {
    window.localReranker.reset();
    window.memoryRanker?.reset();
    window.localModels?.reset();
    session?.controller.abort();
    session = null;
    board.inert = board.hidden = true;
    board.removeAttribute("aria-busy");
    board.replaceChildren();
    prompt.hidden = true;
    prompt.textContent = "";
  }
  function close() {
    stop();
    window.modelTasks.reset();
    window.modelTuning.reset();
    window.visualMemory.reset();
    window.denseMemory.reset();
  }
  function message(text = "", error = false) {
    prompt.textContent = text;
    prompt.hidden = !text;
    prompt.classList.toggle("feedback", error);
  }
  function open(next, intent = {}) {
    if (store.view !== "models" || !pages.includes(next)) return;
    if (route() !== next) history.pushState(null, "", "#/models/" + next);
    render(intent);
    $("models-title").focus({ preventScroll: true });
    window.scrollTo({ top: 0 });
  }
  for (const entry of nav.querySelectorAll("button")) {
    entry.onclick = () => open(entry.dataset.modelPage);
  }
  function render(intent = {}) {
    if (store.view !== "models") return;
    const target = route();
    const previous = page;
    window.denseMemory.reset();
    if (target !== previous || target !== "tasks") window.modelTasks.reset();
    if (target !== previous || target !== "memory") window.visualMemory.reset();
    if (target !== previous) {
      window.modelTuning.reset();
      if (previous === "memory") personality.closeReadout();
    }
    stop();
    page = target;
    const s = (session = {
      life: $("life-id").textContent,
      operator: $("operator").textContent,
      controller: new AbortController(),
      busy: false,
      filter: intent.provider || "",
      query: "",
    });
    for (const entry of nav.querySelectorAll("button")) {
      if (entry.dataset.modelPage === page) entry.setAttribute("aria-current", "page");
      else entry.removeAttribute("aria-current");
    }
    $("model-memory").hidden = page !== "memory";
    $("model-compare").hidden = page !== "compare";
    $("chat-tuning").disabled = !canManageLife();
    $("models").dataset.page = page;
    if (!canManageLife()) {
      message(
        store.research
          ? t("请先退出独立实验。", "Exit the isolated experiment to edit models.")
          : t("唤醒主体后即可管理模型。", "Resume this Life to manage models."),
      );
      return;
    }
    if (page === "memory") window.localReranker.render();
    if (page === "tasks") {
      window.modelTasks.render(intent.selection);
      personality.load();
    } else if (page === "compare") {
      renderModelComparison();
    } else if (page === "memory") {
      window.denseMemory.render();
      window.memoryRanker?.render();
      window.localModels?.render();
      window.visualMemory.render(intent.visionOutputTokens === true);
      personality.load();
    } else {
      board.hidden = board.inert = false;
      if (!store.owner) {
        const heading = el(
          "h2",
          page === "providers" ? t("供应商", "Providers") : t("模型库", "Model library"),
        );
        heading.id = "model-directory-title";
        board.append(
          heading,
          el(
            "p",
            t("供应商连接和密钥由部署者管理。", "The deployer manages connections and credentials."),
            "small",
          ),
        );
        if (page === "library")
          for (const m of store.profiles.items)
            board.append(el("p", [m.name, protocolLabel(m.provider), m.model].join(" · ")));
        return;
      }
      loadDirectory(s, intent);
    }
    if (intent.note) message(intent.note);
  }
  async function changed(note = "") {
    const s = session;
    if (!active(s)) return;
    const state = await api("/api/state");
    if (!active(s)) return;
    if (String(state.life) !== s.life || state.operator?.name !== s.operator) return loginView();
    acceptProfiles(state.profiles);
    store.lifecycle = state.lifecycle;
    store.owner = state.operator.owner === true;
    if (page !== "memory") window.visualMemory.reset();
    render({ note });
  }

  function fields(parent, label, name, input, hint) {
    const wrap = el("label", undefined, "model-field");
    input.id = (parent.closest("#model-form") ? "standalone-" : "ml-") + name;
    input.name = name;
    wrap.htmlFor = input.id;
    wrap.append(el("span", label), input);
    if (hint) wrap.append(el("small", hint));
    parent.append(wrap);
    return input;
  }
  function textField(parent, label, name, value = "", options = {}) {
    const box = el("input");
    box.type = options.type || "text";
    box.autocomplete = box.type === "password" ? "new-password" : "off";
    box.spellcheck = false;
    box.value = value ?? "";
    box.required = !!options.required;
    if (options.max) box.maxLength = options.max;
    box.placeholder = options.placeholder || "";
    return fields(parent, label, name, box, options.hint);
  }
  function selectField(parent, label, name, items, selected) {
    const select = el("select");
    for (const [key, text] of Object.entries(items)) select.append(new Option(text, key));
    if (selected != null) select.value = selected;
    return fields(parent, label, name, select);
  }
  // Editing a standalone connection must preserve its explicit chat preference.
  const standaloneForm = document.getElementById("model-form");
  const standaloneSummary = selectField(standaloneForm.querySelector(".model-override-fields"),
    summary.label, "reasoning_summary", summary.options());
  function syncStandalone() {
    const protocol = standaloneForm.elements.namedItem("provider").value;
    standaloneSummary.disabled = standaloneSummary.parentElement.hidden = !summary.supports(protocol);
    if (standaloneSummary.disabled) standaloneSummary.value = "";
  }
  standaloneForm.elements.namedItem("provider").addEventListener("change", syncStandalone);
  standaloneForm.addEventListener("reset", () => queueMicrotask(syncStandalone));
  syncStandalone();
  function generationFields(parent, current, provider, inherited = {}) {
    const block = el("fieldset", undefined, "model-defaults");
    block.append(
      el("legend", provider ? t("供应商默认参数", "Provider defaults") : t("模型参数", "Model parameters")),
    );
    block.append(
      el(
        "p",
        provider
          ? t(
              "留空时使用分工默认值。指定模型或角色可以单独调整。",
              "Blank fields use task defaults. You can override values for a model or role.",
            )
          : t("留空时沿用供应商或分工的默认值。", "Leave a field blank to use provider or task defaults."),
        "small",
      ),
    );
    const grid = el("div", undefined, "model-params-grid");
    const inputs = settings.map(([key, label, min, max, step]) => {
      const fallback = t("继承", "Inherit");
      const box = textField(grid, label, key, current?.[key], {
        type: step ? "number" : "text",
        placeholder: inherited[key] ?? fallback,
      });
      if (step) {
        box.min = min;
        box.max = max;
        box.step = step;
      } else {
        box.setAttribute("list", "service-efforts");
        box.maxLength = 32;
        box.pattern = "[a-zA-Z0-9][a-zA-Z0-9_.\\-]{0,31}";
      }
      return box;
    });
    const request = selectField(grid, summary.label, "reasoning_summary",
      summary.options(inherited.reasoning_summary), current?.reasoning_summary);
    const help = el("p", summary.hint, "small");
    block.append(grid, help);
    parent.append(block);
    function protocol(key) {
      request.parentElement.hidden = request.disabled = help.hidden = !summary.supports(key);
      if (request.disabled) request.value = "";
    }
    return {
      protocol,
      update(data = {}, key) {
        protocol(key);
        request.options[0].text = summary.options(data.reasoning_summary)[""];
        for (const box of inputs) box.placeholder = data[box.name] ?? t("继承", "Inherit");
      },
      collect() {
        const data = {};
        for (const box of inputs)
          if (box.value.trim()) data[box.name] = box.type === "number" ? box.valueAsNumber : box.value.trim();
        if (!request.disabled && request.value) data.reasoning_summary = request.value === "true";
        return data;
      },
    };
  }
  function parameterNote(values = {}) {
    const parts = settings
      .filter(([key]) => values[key] != null)
      .map(([key, label]) => label + " " + values[key]);
    if (values.reasoning_summary != null) parts.push(summary.label + " " + summary.text(values.reasoning_summary));
    return parts.join(" · ");
  }
  function primary(text, action) {
    return button(text, action, "primary");
  }
  function title(text, ...actions) {
    const heading = el("h2", text);
    heading.id = "model-directory-title";
    heading.tabIndex = -1;
    const top = el("div", undefined, "model-directory-header");
    const controls = el("div", undefined, "model-inline-actions");
    controls.append(...actions);
    top.append(heading, controls);
    return top;
  }
  function providerName(s, id) {
    return s.data.providers.find((p) => p.id === id)?.name || t("独立配置", "Standalone");
  }
  function row(name, info) {
    const item = el("article", undefined, "model-library-row");
    const meta = el("div", undefined, "model-library-meta");
    meta.append(el("h3", name), el("p", info, "small"));
    const actions = el("div", undefined, "model-inline-actions");
    item.append(meta, actions);
    return { item, meta, actions };
  }
  function empty(text, action) {
    const box = el("div", undefined, "model-library-empty");
    box.append(el("p", text));
    if (action) box.append(action);
    return box;
  }
  function errorText(error) {
    return error.status === 409
      ? t("配置已经更新，请重新读取。", "Settings changed. Refresh and try again.")
      : uiError(error.message);
  }
  async function get(s, path, body) {
    const r = await request(
      url + path,
      body ? "POST" : "GET",
      body ? { life: s.life, ...body } : undefined,
      s.controller.signal,
    );
    const data = await r.json();
    if (!active(s)) return null;
    if (path !== "/discover" && data.life !== s.life) {
      loginView();
      return null;
    }
    return data;
  }
  async function loadDirectory(s, intent) {
    board.replaceChildren(el("p", t("正在读取模型库…", "Loading models…"), "small"));
    try {
      s.data = await get(s, "");
      if (!s.data) return;
      if (intent.newProvider) return editProvider(s);
      if (intent.newModel && s.data.providers.length) return editModel(s);
      show(s);
    } catch (e) {
      if (!active(s)) return;
      const titleEl = title(t("模型设置", "Model settings"));
      board.replaceChildren(
        titleEl,
        el("p", errorText(e), "feedback"),
        button(t("重新读取", "Refresh"), () => render()),
      );
    }
  }
  function show(s) {
    if (!active(s)) return;
    if (page === "providers") providers(s);
    else library(s);
  }

  function providers(s) {
    const head = title(
      t("供应商", "Providers"),
      primary(t("添加供应商", "Add provider"), () => editProvider(s)),
    );
    const list = el("div", undefined, "model-library-list");
    const desc = el(
      "p",
      t(
        "在这里保存 API 连接。同一供应商下的模型共用一份密钥。",
        "Models from the same provider share one API connection and key.",
      ),
      "small",
    );
    const local = s.data.local_e5;
    if (local) {
      const { item, meta, actions } = row(localProvider, local.model);
      meta.append(el("p", t(
        "复用已校验的 E5 编码器，在本机生成文字向量，无需密钥。",
        "Uses the verified E5 encoder for on-device text embeddings. No API key required.",
      ), "small"));
      actions.append(button(t("模型 · 1", "Models · 1"), () => open("library", { provider: local.provider })));
      list.append(item);
    }
    for (const p of s.data.providers) {
      const { item, meta, actions } = row(p.name, protocols[p.provider]);
      const mark = el(
        "span",
        p.has_key ? t("已设置密钥", "Key saved") : t("未设密钥", "No key"),
        "model-key-state",
      );
      meta.querySelector("h3").append(mark);
      meta.append(el("code", p.base_url));
      const note = parameterNote(p.defaults);
      if (note) meta.append(el("p", note, "small"));
      const filter = button(t("模型", "Models") + " · " + p.model_count, () =>
        open("library", { provider: p.id }),
      );
      const edit = button(t("编辑", "Edit"), () => editProvider(s, p));
      edit.setAttribute("aria-label", t("编辑供应商", "Edit provider") + " · " + p.name);
      const add = button(t("添加模型", "Add model"), () =>
        open("library", { newModel: true, provider: p.id }),
      );
      actions.append(filter, edit, add);
      list.append(item);
    }
    if (!list.childElementCount)
      list.append(empty(t("先添加供应商，再选择它提供的模型。", "Connect a provider to add its models.")));
    board.replaceChildren(head, desc, list);
  }
  function library(s) {
    const hasProviders = s.data.providers.length > 0;
    const heading = title(
      t("模型库", "Model library"),
      hasProviders
        ? primary(t("添加模型", "Add model"), () => editModel(s))
        : primary(t("添加供应商", "Add provider"), () => open("providers", { newProvider: true })),
    );
    const bar = el("div", undefined, "model-library-filters");
    const choices = { "": t("所有供应商", "All providers") };
    const local = s.data.local_e5;
    if (local) choices[local.provider] = localProvider;
    for (const p of s.data.providers) choices[p.id] = p.name;
    if (s.data.models.some((m) => m.provider_id == null)) choices.local = t("独立配置", "Standalone");
    const filter = selectField(bar, t("供应商", "Provider"), "filter", choices, s.filter);
    const search = textField(bar, t("搜索模型", "Search models"), "search", s.query, {
      type: "search",
      placeholder: t("本地名称、模型 ID 或分工", "Name, model ID or role"),
    });
    const list = el("div", undefined, "model-library-list");
    const models = [...s.data.models];
    if (local) models.unshift({
      ...local, provider_id: local.provider, assigned: local.assigned ? ["text_embedding"] : [],
    });
    function refresh() {
      s.filter = filter.value;
      s.query = search.value;
      list.replaceChildren();
      for (const m of models) {
        if (s.filter && (m.provider_id || "local") !== s.filter) continue;
        const builtin = m.provider === "local_e5";
        const assigned = m.assigned.map((v) => roles[v] || v);
        const info = [builtin ? localProvider : providerName(s, m.provider_id), m.model].join(" · ");
        if (
          ![m.name, m.model, info, ...assigned, ...m.assigned, builtin ? roles.text_embedding : ""]
            .join(" ")
            .toLocaleLowerCase()
            .includes(s.query.trim().toLocaleLowerCase())
        )
          continue;
        const { item, meta, actions } = row(m.name, info);
        const tags = el("div", undefined, "model-tags");
        for (const a of assigned) tags.append(el("span", a, "kind"));
        if (tags.childElementCount) meta.append(tags);
        if (builtin) {
          meta.append(el("p", m.dimensions + t(" 维 · 跟随本机推理设备", " dimensions · Uses the local inference device"), "small"));
          actions.append(button(t("设置文字向量", "Set up text embeddings"), () =>
            open("tasks", { selection: { task: "text_embedding", model: m } })));
          list.append(item);
          continue;
        }
        const params = parameterNote(m.overrides);
        if (params) meta.append(el("p", params, "small"));
        const tune = button(t("参数", "Parameters"), () => window.modelTuning.profile(m, tune));
        const edit = button(t("编辑", "Edit"), () => editModel(s, m));
        const choose = button(t("分配", "Assign"), () => assign(s, m));
        for (const btn of [tune, edit, choose])
          btn.setAttribute("aria-label", btn.textContent + " · " + m.name);
        actions.append(tune, edit, choose);
        list.append(item);
      }
      if (!list.childElementCount)
        list.append(
          empty(
            models.length
              ? t("没有匹配的模型。", "No matching models.")
              : t("还没有模型。", "No models yet."),
            hasProviders && !models.length
              ? button(t("添加第一个模型", "Add your first model"), () => editModel(s))
              : null,
          ),
        );
    }
    filter.onchange = search.oninput = refresh;
    board.replaceChildren(heading, bar, list);
    refresh();
  }
  function assign(s, model) {
    const back = button(t("← 返回模型库", "← Back to models"), () => show(s), "quiet");
    const choices = el("div", undefined, "model-assign");
    for (const [task, label] of Object.entries(roles))
      choices.append(button(label, () => open("tasks", { selection: { task, model } })));
    board.replaceChildren(
      title(t("选择分工", "Choose a task"), back),
      el("p", model.name + " · " + model.model, "small"),
      choices,
    );
    $("model-directory-title").focus();
  }
  function editor(s, heading) {
    message("");
    const form = el("form", undefined, "model-library-form");
    form.autocomplete = "off";
    const grid = el("div", undefined, "model-fields-grid");
    const alert = el("p", undefined, "feedback");
    alert.setAttribute("role", "status");
    alert.tabIndex = -1;
    alert.hidden = true;
    const controls = el("div", undefined, "model-save-actions");
    const back = button(t("取消", "Cancel"), () => {
      if (!s.busy) {
        show(s);
        $("model-directory-title").focus();
      }
    });
    const submit = el("button", t("保存", "Save"), "primary");
    submit.type = "submit";
    controls.append(back, submit);
    form.append(grid, alert, controls);
    const head = title(
      heading,
      button(
        t("← 返回列表", "← Back to list"),
        () => {
          if (!s.busy) show(s);
        },
        "quiet",
      ),
    );
    board.replaceChildren(head, form);
    $("model-directory-title").focus();
    function say(text, error = true) {
      alert.textContent = text;
      alert.hidden = !text;
      alert.classList.toggle("feedback", error);
      if (error) alert.focus({ preventScroll: false });
    }
    function hint(text) {
      form.insertBefore(el("p", text, "small"), alert);
    }
    async function update(path, body, success) {
      if (!active(s) || s.busy) return;
      s.busy = board.inert = true;
      board.setAttribute("aria-busy", "true");
      try {
        const saved = await get(s, path, body);
        if (!saved) return;
        form.querySelectorAll('input[type="password"]').forEach((node) => (node.value = ""));
        s.data = saved;
        show(s);
        message(success);
        const state = await api("/api/state");
        if (!active(s)) return;
        if (String(state.life) !== s.life || state.operator?.name !== s.operator) return loginView();
        acceptProfiles(state.profiles);
        s.query = "";
        if (path === "/model") s.filter = body.provider_id;
        show(s);
        message(success);
        personality.load();
        $("model-directory-title")?.focus();
      } catch (e) {
        if (active(s)) {
          if (form.isConnected) say(errorText(e));
          else message(t("已保存，请刷新页面核对分工。", "Saved. Refresh to check assignments."), true);
        }
      } finally {
        if (active(s)) {
          s.busy = board.inert = false;
          board.removeAttribute("aria-busy");
        }
      }
    }
    function remove(path, body, name, kind) {
      const area = el("details", undefined, "model-remove");
      area.append(
        el("summary", kind),
        el(
          "p",
          t(
            "确认移除「" + name + "」？已应用的分工和相关授权会失效。",
            "Remove “" + name + "”? Its assignments and related permissions will become invalid.",
          ),
        ),
        button(
          t("确认移除", "Confirm removal"),
          () => update(path, { ...body, confirm: true }, t("已移除。", "Removed.")),
          "model-danger",
        ),
      );
      form.append(area);
    }
    return { form, grid, say, hint, update, remove, alert, submit };
  }
  function editProvider(s, prior) {
    const c = editor(s, prior ? t("编辑供应商", "Edit provider") : t("添加供应商", "Add provider"));
    const name = textField(c.grid, t("供应商名称", "Provider name"), "name", prior?.name, {
      required: true,
      max: 80,
      placeholder: t("例如：日常模型", "For example, everyday models"),
    });
    const protocol = selectField(
      c.grid,
      t("接口协议", "API protocol"),
      "provider",
      protocols,
      prior?.provider || "openai_compatible",
    );
    const base = textField(c.grid, t("API 根地址", "API base URL"), "base", prior?.base_url, {
      type: "url",
      placeholder: "https://…/v1",
    });
    const key = textField(c.grid, t("API 密钥", "API key"), "key", "", { type: "password", max: 8192 });
    const clear = el("input");
    clear.type = "checkbox";
    const clearLabel = el("label", undefined, "model-key-clear");
    clearLabel.append(clear, t("清除已保存的密钥", "Clear saved key"));
    c.form.insertBefore(clearLabel, c.alert);
    function requirements() {
      const compatible = protocol.value === "openai_compatible";
      const changed = prior && (prior.provider !== protocol.value || prior.base_url !== base.value.trim());
      clearLabel.hidden = !compatible || !prior?.has_key;
      if (clearLabel.hidden) clear.checked = false;
      key.disabled = clear.checked;
      if (clear.checked) key.value = "";
      key.required = !compatible && (!prior?.has_key || !!changed);
      key.placeholder =
        prior?.has_key && !changed
          ? t("留空保留现有密钥", "Leave blank to keep the saved key")
          : compatible
            ? t("无鉴权的本地接口可留空", "Optional for unauthenticated local APIs")
            : t("请输入密钥", "Enter the API key");
    }
    function suggest() {
      const defaultUrl = endpoints[protocol.value];
      base.value = defaultUrl;
      base.placeholder =
        defaultUrl ||
        (protocol.value === "qwen"
          ? t("填写所在地区的兼容地址", "Regional compatible endpoint")
          : "https://…/v1");
      base.required = !defaultUrl;
      key.value = "";
      requirements();
    }
    if (!prior) suggest();
    base.required = !endpoints[protocol.value];
    base.oninput = clear.onchange = requirements;
    requirements();
    const parameters = generationFields(c.form, prior?.defaults, true);
    parameters.protocol(protocol.value);
    protocol.onchange = () => {
      suggest();
      parameters.protocol(protocol.value);
    };
    c.form.append(c.alert, c.form.querySelector(".model-save-actions"));
    if (prior?.model_count)
      c.hint(
        t(
          "这项修改将影响该供应商下的 " + prior.model_count + " 个模型。保存变动后请重新核对分工与授权。",
          "Changes affect " + prior.model_count + " models. Review assignments and permissions after saving.",
        ),
      );
    const pin = prior ? { id: prior.id, generation: prior.generation } : {};
    c.form.onsubmit = (e) => {
      e.preventDefault();
      if (!c.form.reportValidity()) return;
      c.update(
        "/provider",
        {
          ...pin,
          name: name.value.trim(),
          provider: protocol.value,
          base_url: base.value.trim() || null,
          key: key.value.trim() || null,
          clear_key: clear.checked,
          defaults: parameters.collect(),
        },
        t("供应商已保存，可添加模型。", "Provider saved. You can add models now."),
      );
    };
    if (prior && !prior.model_count)
      c.remove("/provider/remove", pin, prior.name, t("移除供应商", "Remove provider"));
  }
  function editModel(s, prior) {
    const c = editor(s, prior ? t("编辑模型", "Edit model") : t("添加模型", "Add model"));
    const standalone = prior && prior.provider_id == null;
    const vendors = Object.fromEntries(s.data.providers.map((p) => [p.id, p.name]));
    const provider = selectField(
      c.grid,
      t("供应商", "Provider"),
      "model-provider",
      standalone ? { local: protocols[prior.provider] } : vendors,
      standalone ? "local" : prior?.provider_id || (vendors[s.filter] ? s.filter : s.data.providers[0]?.id),
    );
    provider.disabled = !!prior;
    const selected = () => s.data.providers.find((p) => p.id === provider.value);
    const name = textField(c.grid, t("本地名称", "Local name"), "model-name", prior?.name, {
      max: 80,
      placeholder: t("默认使用模型 ID", "Defaults to the model ID"),
    });
    const model = textField(c.grid, "Model ID", "model-id", prior?.model, {
      required: true,
      max: 256,
      placeholder: t("手动填写或读取列表", "Enter an ID or load the list"),
    });
    const options = el("datalist");
    options.id = "ml-discovered";
    model.setAttribute("list", options.id);
    c.grid.append(options);
    const tokenField = selectField(
      c.grid,
      t("输出上限字段", "Output limit field"),
      "token-field",
      {
        "": t("协议默认", "Protocol default"),
        max_tokens: "max_tokens",
        max_completion_tokens: "max_completion_tokens",
      },
      prior?.chat_token_field || "",
    );
    const discover = button(t("读取模型列表", "Load model IDs"), () => loadModels());
    discover.id = "ml-discover";
    const found = el("div", undefined, "model-discovery");
    const response = el("p", "", "small");
    response.setAttribute("role", "status");
    found.append(discover, response);
    if (!standalone) c.form.insertBefore(found, c.alert);
    const overrides = generationFields(c.form, prior?.overrides, false, selected()?.defaults);
    c.form.append(c.alert, c.form.querySelector(".model-save-actions"));
    if (prior?.assigned.length)
      c.hint(
        t(
          "正在用于 " + prior.assigned.map((v) => roles[v] || v).join("、") + "。修改后请重新核对分工。",
          "Assigned to " +
            prior.assigned.map((v) => roles[v] || v).join(", ") +
            ". Review assignments after editing.",
        ),
      );
    const refreshSource = () => {
      const active = selected();
      tokenField.parentElement.hidden =
        standalone || !["openai_compatible", "deepseek", "qwen"].includes(active?.provider);
      if (tokenField.parentElement.hidden) tokenField.value = "";
      options.replaceChildren();
      response.textContent = "";
      found.querySelector("select")?.remove();
      overrides.update(active?.defaults, active?.provider);
    };
    provider.onchange = refreshSource;
    refreshSource();
    async function loadModels() {
      const p = selected();
      if (!p || discover.disabled || !active(s)) return;
      discover.disabled = provider.disabled = true;
      c.submit.disabled = true;
      response.textContent = t("正在读取模型 ID…", "Loading model IDs…");
      try {
        const data = await get(s, "/discover", { id: p.id, generation: p.generation });
        if (!data || !c.form.isConnected || data.id !== p.id || data.generation !== p.generation) return;
        found.querySelector("select")?.remove();
        options.replaceChildren();
        const menu = el("select");
        menu.setAttribute("aria-label", t("可用模型", "Available models"));
        menu.append(new Option(t("选择模型 ID", "Choose an ID"), ""));
        for (const id of data.models) {
          options.append(new Option(id, id));
          menu.append(new Option(id, id));
        }
        menu.onchange = () => {
          if (menu.value) model.value = menu.value;
        };
        if (data.models.length) found.append(menu);
        response.textContent =
          t("返回 " + data.models.length + " 个模型", "Found " + data.models.length + " models") +
          (data.truncated
            ? t("，还可手动填写 ID。", " on the first page. You can enter other IDs manually.")
            : "");
      } catch (e) {
        if (active(s) && c.form.isConnected) response.textContent = errorText(e);
      } finally {
        if (active(s) && c.form.isConnected) {
          discover.disabled = c.submit.disabled = false;
          provider.disabled = !!prior;
        }
      }
    }
    const pin = prior ? { previous_name: prior.name, generation: prior.generation } : {};
    if (standalone) {
      model.readOnly = name.readOnly = true;
      c.hint(
        t(
          "此模型使用独立连接。更换地址或密钥时请重新填写连接资料。",
          "This model uses its own connection. Enter the connection details again to change its endpoint or key.",
        ),
      );
      c.form.querySelector(".model-defaults").remove();
      c.submit.type = "button";
      c.submit.textContent = t("编辑通用参数", "Edit parameters");
      c.submit.onclick = () => window.modelTuning.profile(prior, c.submit);
      const replace = button(t("编辑独立连接", "Edit connection"), () => {
        const form = $("model-form");
        form.reset();
        for (const [field, value] of Object.entries({
          name: prior.name,
          provider: prior.provider,
          model: prior.model,
          base_url: prior.base_url,
          ...prior.overrides,
          effort: prior.overrides?.reasoning_effort,
        })) {
          if (form.elements.namedItem(field)) form.elements.namedItem(field).value = value ?? "";
        }
        syncStandalone();
        form.elements.namedItem("name").readOnly = true;
        const key = form.elements.namedItem("key");
        key.required = prior.has_key;
        key.placeholder = prior.has_key ? t("重新输入密钥", "Re-enter the API key") : "";
        $("model-dialog").showModal();
      });
      c.form.querySelector(".model-save-actions").prepend(replace);
      c.form.onsubmit = (e) => e.preventDefault();
    } else
      c.form.onsubmit = (e) => {
        e.preventDefault();
        const p = selected();
        if (!p || !c.form.reportValidity() || c.submit.disabled) return;
        c.update(
          "/model",
          {
            ...pin,
            name: name.value.trim() || model.value.trim(),
            model: model.value.trim(),
            provider_id: p.id,
            provider_generation: p.generation,
            chat_token_field: tokenField.value || null,
            overrides: overrides.collect(),
          },
          t("模型已保存，可为它分配工作。", "Model saved. Assign it to a task."),
        );
      };
    if (prior)
      c.remove(
        "/model/remove",
        { name: prior.name, generation: prior.generation },
        prior.name,
        t("移除模型", "Remove model"),
      );
  }
  document.addEventListener("aionema-session-ended", close);
  window.addEventListener("pagehide", close);
  return {
    render,
    close,
    changed,
    protocolLabel,
    library: () => open("library"),
    provider: () => open("providers", { newProvider: true }),
    compare: () => open("compare"),
    visionOutputTokens: () => open("memory", { visionOutputTokens: true }),
  };
})();
