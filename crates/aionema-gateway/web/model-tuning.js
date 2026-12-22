"use strict";

window.modelTuning = (() => {
  const path = "/api/model-tuning";
  const tasks = {
    chat: uiText("规划 · Planner", "Planner"),
    replyer: uiText("回复 · Replyer", "Replyer"),
    learner: uiText("学习整理 · Learner", "Learner"),
    vision: uiText("视觉理解", "Vision"),
    text_embedding: uiText("文字向量", "Text embeddings"),
    image_embedding: uiText("图片向量", "Image embeddings"),
  };
  const summary = {
    label: uiText("推理摘要", "Reasoning summary"),
    supports: (provider) => provider === "openai" || provider === "gemini",
    options: (inherited) => ({
      "": uiText("继承", "Inherit") + (inherited == null ? "" : " · " + summary.text(inherited)),
      true: summary.text(true),
      false: summary.text(false),
    }),
    text: (on) => on ? uiText("请求", "Request") : uiText("不请求", "Do not request"),
    hint: uiText("聊天时向 OpenAI Responses 或 Gemini 请求摘要。模型返回后，可在消息的调用记录中查看。",
      "Request a summary from OpenAI Responses or Gemini in chat. If provided, it appears in the message’s call history."),
  };
  const fields = {
    temperature: { label: uiText("温度", "Temperature"), min: 0, max: 2 },
    top_p: { label: "Top P", min: 0, max: 1 },
    max_output_tokens: {
      label: uiText("最大输出", "Output limit"),
      min: 1, max: 131072, unit: "tokens", fallback: 1024,
    },
    reasoning_effort: { label: uiText("思考力度", "Reasoning effort") },
    reasoning_summary: { label: summary.label, fallback: false },
    timeout_seconds: {
      label: uiText("超时", "Timeout"),
      min: 1, max: 600, unit: uiText("秒", "seconds"), fallback: 60,
    },
  };
  const embedding = (task) => task === "text_embedding" || task === "image_embedding";
  const numbers = new Intl.NumberFormat(uiLocale(), { maximumFractionDigits: 20 });
  const sources = {
    role: uiText("角色覆盖", "Role override"),
    vision: uiText("图片理解专用上限", "Vision output override"),
    model: uiText("模型", "Model"),
    provider: uiText("供应商", "Provider"),
    task: uiText("任务", "Task"),
    planner: uiText("规划默认值", "Planner defaults"),
    host: uiText("恒宇默认", "Aionema default"),
    api: uiText("API 默认", "API default"),
  };
  let current = null;
  const dialog = document.createElement("dialog");
  dialog.id = "model-tuning-dialog";
  dialog.setAttribute("aria-labelledby", "model-tuning-title");
  document.body.append(dialog);

  function authorized() {
    return store.view === "models" && canManageLife();
  }
  function active(s) {
    return current === s && dialog.open && sameSession(s);
  }
  function sameSession(s) {
    return authorized() && s.life === $("life-id").textContent && s.operator === $("operator").textContent;
  }
  async function refreshWorkspace(s, saved = false) {
    if (!sameSession(s)) return;
    try {
      await window.modelWorkspace.changed(saved ? uiText("参数已保存。", "Parameters saved.") : "");
    } catch (error) {
      if (sameSession(s)) status(uiError(error.message));
    }
  }
  function reset() {
    const s = current;
    current = null;
    s?.controller.abort();
    if (dialog.open) dialog.close();
    dialog.replaceChildren();
    if (s?.opener?.isConnected && sameSession(s))
      s.opener.focus({ preventScroll: true });
  }
  dialog.onclose = () => {
    if (!dialog.open && current) reset();
  };
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);

  function setting(key, field, model, initial) {
    const row = el("div", undefined, "tuning-row");
    const label = el("label", field.label);
    const efforts = model?.reasoning_efforts;
    const choice = key === "reasoning_effort" && Array.isArray(efforts);
    const isSummary = key === "reasoning_summary";
    const input = el(choice || isSummary ? "select" : "input");
    input.id = "model-tuning-" + key;
    input.name = key;
    label.htmlFor = input.id;
    const empty = model ? uiText("继承", "Inherit") : field.fallback == null ? sources.api : sources.host;
    if (isSummary) {
      for (const [value, name] of Object.entries(summary.options())) input.append(new Option(name, value));
    } else if (choice) {
      input.append(new Option(empty, ""));
      for (const effort of efforts) input.append(new Option(effort, effort));
      if (initial && !efforts.includes(initial)) input.append(new Option(initial, initial));
      input.disabled = !efforts.length && !initial;
    } else {
      input.placeholder = empty;
      if (key === "reasoning_effort") {
        input.pattern = "[A-Za-z0-9][A-Za-z0-9_.\\-]{0,31}";
        input.maxLength = 32;
        input.spellcheck = false;
        input.autocapitalize = "none";
        const list = el("datalist");
        list.id = "model-tuning-efforts";
        for (const effort of ["none", "minimal", "low", "medium", "high", "xhigh", "max"])
          list.append(new Option(effort, effort));
        input.setAttribute("list", list.id);
        row.append(list);
      } else {
        input.type = "number";
        input.min = field.min;
        input.max = field.max;
        input.step = field.unit ? "1" : "any";
        input.inputMode = field.unit ? "numeric" : "decimal";
        const unit = field.unit ? " " + field.unit : "";
        label.append(el("small", numbers.format(field.min) + "–" + numbers.format(field.max) + unit));
      }
    }
    input.value = initial ?? "";
    const result = el("output");
    result.id = input.id + "-effective";
    result.setAttribute("for", input.id + " model-tuning-reference");
    row.append(label, input, result);
    return { row, input, result };
  }

  function editor(s, data, model) {
    const roleOverride = !!model && !!s.task;
    const form = el("form");
    form.autocomplete = "off";
    const reference = el("select");
    reference.id = "model-tuning-reference";
    const label = el("label", model
      ? uiText("参考任务", "Preview task")
      : uiText("参考模型", "Preview model"));
    label.htmlFor = reference.id;
    const preview = el("div", undefined, "tuning-reference");
    preview.append(label, reference);
    if (roleOverride) {
      preview.hidden = true;
      reference.append(new Option(tasks[s.task], s.task));
    } else if (model) {
      for (const [task, title] of Object.entries(tasks))
        if (model.effective[task]) reference.append(new Option(title, task));
    } else {
      reference.append(new Option(uiText("仅任务设置", "Task settings only"), ""));
      for (const p of data.profiles) {
        if (!p.effective[s.task]) continue;
        const option = new Option(p.name + " · " + p.model, p.name);
        option.selected = s.profileName === p.name;
        reference.append(option);
      }
    }
    const scope = [tasks[s.task], model?.name, model?.model].filter(Boolean).join(" · ");
    const hint = roleOverride
      ? uiText("只影响此模型在该分工中的表现。留空时依次沿用模型、供应商和分工默认值。",
        "Changes apply to this model in this role. Empty fields inherit model, provider, then task defaults.")
      : model
        ? uiText("留空时沿用供应商设置，其次使用分工默认值。单独为角色设置的参数优先。",
          "Empty fields inherit provider settings, then task defaults. Role overrides take priority.")
        : uiText("仅当角色、模型和供应商都未指定该参数时，才使用此默认值。",
          "This default applies when the role, model and provider leave a field blank.");
    const heading = el("div", undefined, "tuning-head");
    heading.append(
      el("span", uiText("参数", "Parameter")),
      el("span", roleOverride ? sources.role : model ? uiText("模型值", "Model value") : uiText("任务值", "Task value")),
      el("span", uiText("生效值 · 来源", "Effective value · Source")),
    );
    const initial = roleOverride ? model.role_overrides[s.task] : model ? model.overrides : data.defaults[s.task];
    const controls = new Map();
    form.append(el("strong", scope), el("p", hint, "small"));
    if (s.task === "replyer") form.append(el("p", uiText(
      "独立回复的任务默认值留空时，继承规划任务的默认值。跟随规划时直接使用规划模型的参数。",
      "Blank Replyer defaults inherit Planner defaults. When following the Planner, replies use its effective parameters.",
    ), "small"));
    if (s.task === "learner") form.append(el("p", uiText(
      "学习整理的任务默认值留空时，继承规划任务的默认值。",
      "Blank Learner defaults inherit Planner defaults.",
    ), "small"));
    form.append(preview, heading);
    for (const [key, field] of Object.entries(fields)) {
      if (embedding(s.task) && key !== "timeout_seconds") continue;
      if (key === "reasoning_summary" &&
          (["vision", "learner"].includes(s.task) || (model && !summary.supports(model.provider)))) continue;
      const control = setting(key, field, model, initial[key]);
      controls.set(key, control);
      form.append(control.row);
    }
    if (controls.has("reasoning_summary")) form.append(el("small", summary.hint, "small"));
    const footer = el("footer");
    const clear = button(uiText("全部清空", "Clear all"), () => {
      for (const { input } of controls.values()) input.value = "";
      refresh();
    }, "quiet");
    clear.id = "model-tuning-clear";
    const cancel = button(uiText("取消", "Cancel"), reset);
    const save = el("button", uiText("保存", "Save"), "primary");
    save.id = "model-tuning-save";
    save.type = "submit";
    footer.append(clear, cancel, save);
    const retest = el("p", uiText(
      "生效参数有变的视觉和向量任务需重新试测并应用。",
      "Retest and apply vision or embedding tasks if their effective settings change.",
    ), "small");
    form.append(retest, s.feedback, footer);

    // Keep the edited scope fixed when the user changes the preview.
    function refresh() {
      const task = s.task || reference.value;
      const profile = model || data.profiles.find((p) => p.name === reference.value);
      const effective = profile?.effective[task];
      const values = {};
      let dirty = false;
      for (const [key, { input, result }] of controls) {
        if (input.value !== "")
          values[key] = key === "reasoning_summary" ? input.value === "true"
            : input.type === "number" ? input.valueAsNumber : input.value;
        const changed = values[key] !== (initial[key] ?? undefined);
        dirty ||= changed;
        if (!input.validity.valid) {
          result.textContent = uiText("请检查输入", "Check value");
          continue;
        }
        if (!task || (embedding(task) && key !== "timeout_seconds") ||
            (key === "reasoning_summary" && (["vision", "learner"].includes(task) || (profile && !summary.supports(profile.provider))))) {
          result.textContent = uiText("不适用", "Not applicable");
          continue;
        }
        // Keep this order aligned with TunedProfile::chat_parameters. Inheriting
        // a planner task default does not inherit the planner model's overrides.
        const layers = [
          ["vision", task === "vision" && key === "max_output_tokens" ? data.vision_output_tokens : null],
          ["role", roleOverride ? values[key] : profile?.role_overrides?.[task]?.[key]],
          ["model", model && !roleOverride ? values[key] : profile?.overrides[key]],
          ["provider", profile?.provider_defaults?.[key]],
          ["task", model ? data.defaults[task][key] : values[key]],
          ["planner", ["replyer", "learner"].includes(task) ? data.defaults.chat[key] : undefined],
          ["host", fields[key].fallback],
        ];
        const [source, param] = layers.find(([, v]) => v != null) ?? ["api", null];
        const efforts = profile?.reasoning_efforts;
        if (
          key === "reasoning_effort" &&
          Array.isArray(efforts) &&
          (!efforts.length || (param != null && !efforts.includes(param)))
        ) {
          result.textContent = uiText("模型不支持", "Unsupported by model");
          continue;
        }
        // The server owns the current effective value. Recompute just the draft.
        const value = !changed && effective ? effective[key] ?? fields[key].fallback : param;
        if (value == null) {
          result.textContent = sources.api;
          continue;
        }
        const text = key === "reasoning_summary" ? summary.text(value)
          : typeof value === "number" ? numbers.format(value) : value;
        result.replaceChildren(el("strong", text), el("small", sources[source]));
      }
      clear.disabled = !Object.keys(values).length;
      save.disabled = !dirty;
      retest.hidden = !dirty || ["chat", "replyer", "learner"].includes(s.task);
      return values;
    }
    form.oninput = () => {
      s.feedback.textContent = "";
      refresh();
    };
    reference.onchange = refresh;
    form.onsubmit = (event) => {
      event.preventDefault();
      if (!active(s) || s.busy || !form.isConnected) return;
      const values = refresh();
      if (save.disabled || !form.reportValidity()) return;
      const target = s.task ? { task: s.task } : {};
      if (model) Object.assign(target, { name: model.name, generation: model.generation });
      return sync(s, { life: s.life, version: data.version, ...target, values });
    };
    refresh();
    return form;
  }

  async function sync(s, body) {
    if (!active(s) || s.busy) return;
    s.busy = true;
    s.content.inert = true;
    s.feedback.className = "small";
    s.feedback.textContent = body
      ? uiText("正在保存…", "Saving…")
      : uiText("正在读取参数…", "Loading parameters…");
    try {
      const response = await request(path, body ? "POST" : "GET", body, s.controller.signal);
      const data = await response.json();
      if (!active(s)) return;
      if (data.life !== s.life) return reset();
      if (body) {
        reset();
        return refreshWorkspace(s, true);
      }
      const model = s.name && data.profiles.find((p) => p.name === s.name);
      if (s.name && (!model || (s.generation != null && model.generation !== s.generation)))
        throw Object.assign(new Error(), { status: 409 });
      s.feedback.textContent = "";
      s.content.replaceChildren(editor(s, data, model));
    } catch (error) {
      if (!active(s)) return;
      if (error.status === 401 || error.status === 403) {
        reset();
        status(uiError(error.message));
        return;
      }
      const stale = error.status === 409;
      s.feedback.className = "feedback";
      s.feedback.textContent = stale
        ? uiText("参数或模型已变化，请重新读取。", "The model or its parameters changed. Reload to continue.")
        : uiError(error.message);
      if (!body || stale) {
        const reload = button(uiText("重新读取", "Reload"), () => {
          if (s.name) {
            reset();
            return refreshWorkspace(s);
          }
          sync(s);
        });
        reload.id = "model-tuning-reload";
        s.content.replaceChildren(s.feedback, reload);
      }
    } finally {
      if (s === current) {
        s.content.inert = false;
        s.busy = false;
        if (!active(s)) reset();
      }
    }
  }

  function open(target, opener) {
    if (!authorized()) return;
    reset();
    const header = el("header");
    const title = el("h2", target.task && target.name
      ? uiText("角色参数覆盖", "Role overrides")
      : target.task ? uiText("任务默认参数", "Task defaults") : uiText("模型参数", "Model parameters"));
    title.id = "model-tuning-title";
    const close = button("×", reset);
    close.setAttribute("aria-label", uiText("关闭", "Close"));
    header.append(title, close);
    const content = el("div", undefined, "tuning-content");
    const feedback = el("p", undefined, "small");
    feedback.id = "model-tuning-status";
    feedback.setAttribute("role", "status");
    content.append(feedback);
    dialog.replaceChildren(header, content);
    current = {
      ...target, opener, content, feedback,
      life: $("life-id").textContent, operator: $("operator").textContent,
      controller: new AbortController(),
    };
    dialog.showModal();
    return sync(current);
  }
  return {
    summary,
    profile(profile, opener) {
      if (profile?.name)
        return open({ name: profile.name, generation: profile.generation }, opener);
    },
    task(task, opener, profileName = null) {
      if (Object.hasOwn(tasks, task)) return open({ task, profileName }, opener);
    },
    role(task, profile, opener) {
      if (["chat", "replyer", "learner"].includes(task) && profile?.name && profile.generation)
        return open({ task, name: profile.name, generation: profile.generation }, opener);
    },
    reset,
  };
})();
