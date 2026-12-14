"use strict";

window.modelTasks = (() => {
  const path = "/api/model-tasks";
  const labels = {
    vision: uiText("视觉理解", "Vision"),
    text_embedding: uiText("文字向量", "Text embeddings"),
    image_embedding: uiText("图片向量", "Image embeddings"),
  };
  let current = null;

  function authorized() {
    return store.view === "models" && canManageLife();
  }
  function active(s) {
    return s && s === current && authorized() && s.life === $("life-id").textContent;
  }
  function reset() {
    current?.controller.abort();
    current = null;
    const panel = $("model-tasks");
    panel.hidden = true;
    panel.inert = false;
    panel.removeAttribute("aria-busy");
    panel.replaceChildren();
  }
  function matches(profile, record) {
    return (
      !!profile &&
      !!record &&
      profile.name === record.name &&
      profile.generation === record.generation
    );
  }
  function applied(profile, binding, probe) {
    return (
      binding?.valid &&
      matches(profile, binding) &&
      binding.probe.fingerprint === probe.fingerprint &&
      binding.probe.returned_model === probe.returned_model &&
      binding.probe.dimensions === probe.dimensions
    );
  }
  function usage(counts) {
    const values = [
      [uiText("输入", "Input"), counts.input],
      [uiText("输出", "Output"), counts.output],
      [uiText("合计", "Total"), counts.total],
    ].filter(([, value]) => value != null);
    if (!values.length)
      return uiText("服务未返回用量", "The service did not report token usage.");
    return (
      uiText("用量（tokens）", "Tokens · ") + values.map(([k, n]) => k + " " + n).join(" · ")
    );
  }
  function latest(last, profiles) {
    const result = el("div", undefined, "model-task-result");
    result.tabIndex = -1;
    const { probe } = last;
    const title = [
      last.name,
      profiles.some((p) => matches(p, last)) ? "" : uiText("旧配置", "Previous settings"),
      date(last.at),
    ].filter(Boolean);
    if (last.error) {
      result.append(
        el("strong", uiText("试测失败 · ", "Test failed · ") + title.join(" · "), "feedback"),
        el("p", uiError(last.error)),
      );
      return result;
    }
    if (!probe) {
      result.append(
        el("strong", uiText("试测尚无结果 · ", "Test pending · ") + title.join(" · ")),
        el(
          "p",
          uiText(
            "可稍后重新读取。再次试测会发起新请求。",
            "Refresh for the result. Running another test sends a new request.",
          ),
          "small",
        ),
      );
      return result;
    }
    title.push(probe.latency_ms + " ms");
    if (probe.dimensions != null) title.push(probe.dimensions + uiText(" 维", " dimensions"));
    result.append(el("strong", uiText("试测成功 · ", "Test passed · ") + title.join(" · ")));
    if (probe.preview) result.append(el("p", probe.preview, "detail-text"));
    result.append(el("p", usage(probe.usage), "small"));
    const details = el("details");
    details.append(
      el("summary", uiText("模型信息", "Model details")),
      el(
        "p",
        uiText("返回模型 · ", "Reported model · ") +
          (probe.returned_model || uiText("未提供", "Not provided")),
      ),
      el("p", uiText("任务指纹", "Task fingerprint")),
      el("code", probe.fingerprint),
    );
    result.append(details);
    return result;
  }
  function taskRow(s, item, profiles) {
    const { task, binding, last, version } = item;
    const name = labels[task];
    const id = "model-task-" + task;
    const row = el("section", undefined, "model-task");
    row.id = id;
    const summary = el("div");
    const title = el("h3", name);
    title.id = id + "-title";
    row.setAttribute("aria-labelledby", title.id);
    summary.append(title);
    if (!binding) summary.append(el("p", uiText("未配置", "Not configured"), "small"));
    else if (!binding.valid)
      summary.append(
        el(
          "p",
          binding.name +
            uiText(" 已失效，请重新试测。", " is no longer valid. Run a new test."),
          "feedback",
        ),
      );
    else {
      const info = [uiText("已应用", "Active"), binding.name];
      if (binding.probe.dimensions != null)
        info.push(binding.probe.dimensions + uiText(" 维", " dimensions"));
      summary.append(el("p", info.join(" · "), "model-task-active"));
    }

    const editor = el("div");
    const controls = el("div", undefined, "model-task-controls");
    const select = el("select");
    select.id = id + "-service";
    select.setAttribute("aria-label", name + uiText("服务", " service"));
    select.autocomplete = "off";
    select.append(
      new Option(
        profiles.length
          ? uiText("选择服务", "Choose a service")
          : uiText("暂无可用服务", "No services available"),
        "",
      ),
    );
    select.disabled = profiles.length === 0;
    for (const p of profiles)
      select.append(new Option([p.name, p.provider, p.model].join(" · "), p.name));
    const selected = s.choices.has(task) ? s.choices.get(task) : (last ?? binding);
    select.value = profiles.find((p) => matches(p, selected))?.name ?? "";
    const profile = () => profiles.find((p) => p.name === select.value);
    const tuning = button(uiText("任务参数", "Task parameters"), () =>
      window.modelTuning.task(task, tuning, profile()?.name ?? null), "quiet",
    );
    tuning.id = id + "-tuning";
    tuning.setAttribute("aria-label", name + uiText("参数", " parameters"));
    tuning.setAttribute("aria-haspopup", "dialog");
    summary.append(tuning);
    const canApply = (p) =>
      matches(p, last) &&
      last.id != null &&
      !last.error &&
      last.probe?.task === task &&
      !applied(p, binding, last.probe);
    const note = el("p", undefined, "small");
    note.id = id + "-sample";
    const sample =
      task === "text_embedding"
        ? uiText(
            "英文短句“A red circle on a blue square.”",
            "the sample sentence “A red circle on a blue square.”",
          )
        : uiText("蓝底红圆 PNG", "a PNG of a red circle on a blue background");
    note.textContent =
      uiText("试测会向所选服务发送", "The test sends ") +
      sample +
      uiText("，可能产生费用。", " to the selected service. Charges may apply.");
    note.hidden = !profiles.length;
    const feedback = el("p", undefined, "model-task-feedback");
    feedback.setAttribute("role", "status");
    feedback.tabIndex = -1;
    const base = { life: s.life, task, version };
    const action = (kind, label, run) => {
      const control = button(label, () => {
        if (!active(s) || s.busy || !row.isConnected) return;
        return run(profile());
      });
      control.id = id + "-" + kind;
      control.setAttribute(
        "aria-label",
        uiText(label + name, label + " " + name.toLowerCase()),
      );
      return control;
    };
    const test = action("probe", uiText("试测", "Test"), (p) => {
      if (!p) return;
      feedback.textContent = uiText("正在试测 ", "Testing ") + p.name + "…";
      return update(s, "/probe", {
        ...base,
        name: p.name,
        generation: p.generation,
      });
    });
    test.setAttribute("aria-describedby", note.id);
    const bind = (probe_id) => {
      feedback.textContent = uiText("正在保存…", "Saving…");
      return update(s, "/bind", { ...base, probe_id });
    };
    const apply = action(
      "apply",
      uiText("应用", "Apply"),
      (p) => canApply(p) && bind(last.id),
    );
    controls.append(select, test, apply);
    if (binding)
      controls.append(action("disable", uiText("停用", "Disable"), () => bind(null)));
    const sync = () => {
      const p = profile();
      test.disabled = !p;
      apply.disabled = !canApply(p);
      apply.classList.toggle("primary", !apply.disabled);
    };
    select.onchange = () => {
      s.choices.set(task, profile() || null);
      feedback.textContent = "";
      sync();
    };
    sync();
    editor.append(controls, note, feedback);
    if (last) editor.append(latest(last, profiles));
    row.append(summary, editor);
    return row;
  }
  function display(s, data, body) {
    const rows = [];
    for (const task of Object.keys(labels)) {
      const item = data.items.find((entry) => entry.task === task);
      const profiles = data.profiles.filter((p) => p.tasks.includes(task));
      rows.push(taskRow(s, item, profiles));
    }
    const hint = uiText(
      "各项服务试测通过后可单独应用。图文记忆由部署者另行授权。",
      "Apply each service after testing it. The deployer authorizes visual memory separately.",
    );
    s.content.replaceChildren(
      el(
        "p",
        data.profiles.length
          ? hint
          : hint + uiText("请先在上方添加服务。", " Add a service above to get started."),
        "small",
      ),
      ...rows,
    );
    if (body) {
      const row = $("model-task-" + body.task);
      if ("probe_id" in body) {
        const feedback = row.querySelector(".model-task-feedback");
        feedback.textContent =
          body.probe_id === null
            ? uiText("已停用。", "Disabled.")
            : uiText("已应用。", "Applied.");
        feedback.focus({ preventScroll: true });
      } else row.querySelector(".model-task-result")?.focus({ preventScroll: true });
    }
  }
  async function update(s, suffix = "", body) {
    if (!active(s) || s.busy) return;
    s.busy = true;
    const panel = $("model-tasks");
    panel.inert = true;
    panel.setAttribute("aria-busy", "true");
    try {
      const response = await request(
        path + suffix,
        body ? "POST" : "GET",
        body,
        s.controller.signal,
      );
      const data = await response.json();
      if (!active(s)) return;
      if (data.life !== s.life) return reset();
      panel.inert = false;
      display(s, data, body);
      if (suffix === "/bind") window.visualMemory.render();
    } catch (error) {
      if (!active(s)) return;
      const message =
        error.status === 409
          ? uiText(
              "模型或任务配置已变化，请重新读取。",
              "The model or task settings have changed. Refresh to continue.",
            )
          : uiError(error.message);
      const failure = el("p", message, "feedback");
      failure.setAttribute("role", "alert");
      s.content.replaceChildren(failure);
      s.choices.clear();
    } finally {
      if (s === current && !active(s)) reset();
      else if (active(s)) {
        panel.inert = false;
        panel.removeAttribute("aria-busy");
        s.busy = false;
        if (s.refresh) render();
      }
    }
  }
  function render() {
    if (!authorized()) return reset();
    if (active(current) && current.busy) {
      current.refresh = true;
      return;
    }
    const choices = active(current) ? current.choices : new Map();
    reset();
    const panel = $("model-tasks");
    const heading = el("div", undefined, "rowhead");
    const title = el("h2", uiText("模型分工", "Model tasks"), "detail-title");
    title.id = "model-tasks-title";
    panel.setAttribute("aria-labelledby", title.id);
    heading.append(title, button(uiText("重新读取", "Refresh"), render));
    const content = el("div");
    content.append(el("p", uiText("正在读取模型任务…", "Loading model tasks…"), "small"));
    panel.replaceChildren(heading, content);
    panel.hidden = false;
    current = {
      life: $("life-id").textContent,
      choices,
      content,
      controller: new AbortController(),
    };
    return update(current);
  }
  return { render, reset };
})();
