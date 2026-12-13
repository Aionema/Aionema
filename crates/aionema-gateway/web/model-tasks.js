"use strict";

window.modelTasks = (() => {
  const path = "/api/model-tasks";
  const labels = {
    vision: "视觉理解",
    text_embedding: "文字向量",
    image_embedding: "图片向量",
  };
  let current = null;

  function authorized() {
    return store.view === "models" && canManageLife();
  }
  function active(s) {
    return (
      s &&
      s === current &&
      authorized() &&
      s.life === $("life-id").textContent
    );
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
      ["输入", counts.input],
      ["输出", counts.output],
      ["合计", counts.total],
    ].filter(([, value]) => value != null);
    if (!values.length) return "服务未返回用量";
    return "用量（tokens）" + values.map(([k, n]) => k + " " + n).join(" · ");
  }
  function latest(last, profiles) {
    const result = el("div", undefined, "model-task-result");
    result.tabIndex = -1;
    const { probe } = last;
    const title = [
      last.name,
      profiles.some((p) => matches(p, last)) ? "" : "旧配置",
      date(last.at),
    ].filter(Boolean);
    if (last.error) {
      result.append(
        el("strong", "试测失败 · " + title.join(" · "), "feedback"),
        el("p", last.error),
      );
      return result;
    }
    if (!probe) {
      result.append(
        el("strong", "试测尚无结果 · " + title.join(" · ")),
        el("p", "可稍后重新读取。再次试测会发起新请求。", "small"),
      );
      return result;
    }
    title.push(probe.latency_ms + " ms");
    if (probe.dimensions != null) title.push(probe.dimensions + " 维");
    result.append(el("strong", "试测成功 · " + title.join(" · ")));
    if (probe.preview) result.append(el("p", probe.preview, "detail-text"));
    result.append(el("p", usage(probe.usage), "small"));
    const details = el("details");
    details.append(
      el("summary", "模型信息"),
      el("p", "返回模型 · " + (probe.returned_model || "未提供")),
      el("p", "任务指纹"),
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
    if (!binding) summary.append(el("p", "未配置", "small"));
    else if (!binding.valid)
      summary.append(el("p", binding.name + " 已失效，请重新试测。", "feedback"));
    else {
      const info = ["已应用", binding.name];
      if (binding.probe.dimensions != null)
        info.push(binding.probe.dimensions + " 维");
      summary.append(el("p", info.join(" · "), "model-task-active"));
    }

    const editor = el("div");
    const controls = el("div", undefined, "model-task-controls");
    const select = el("select");
    select.id = id + "-service";
    select.setAttribute("aria-label", name + "服务");
    select.autocomplete = "off";
    select.append(new Option(profiles.length ? "选择服务" : "暂无可用服务", ""));
    select.disabled = profiles.length === 0;
    for (const p of profiles)
      select.append(new Option([p.name, p.provider, p.model].join(" · "), p.name));
    const selected = s.choices.has(task) ? s.choices.get(task) : last ?? binding;
    select.value = profiles.find((p) => matches(p, selected))?.name ?? "";
    const profile = () => profiles.find((p) => p.name === select.value);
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
        ? "英文短句“A red circle on a blue square.”"
        : "蓝底红圆 PNG";
    note.textContent = "试测会向所选服务发送" + sample + "，可能产生费用。";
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
      control.setAttribute("aria-label", label + name);
      return control;
    };
    const test = action("probe", "试测", (p) => {
      if (!p) return;
      feedback.textContent = "正在试测 " + p.name + "…";
      return update(s, "/probe", {
        ...base,
        name: p.name,
        generation: p.generation,
      });
    });
    test.setAttribute("aria-describedby", note.id);
    const bind = (probe_id) => {
      feedback.textContent = "正在保存…";
      return update(s, "/bind", { ...base, probe_id });
    };
    const apply = action("apply", "应用", (p) => canApply(p) && bind(last.id));
    controls.append(select, test, apply);
    if (binding) controls.append(action("disable", "停用", () => bind(null)));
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
    const hint = "各项服务试测通过后可单独应用。当前只保存配置，暂不处理真实对话。";
    s.content.replaceChildren(
      el("p", data.profiles.length ? hint : hint + "请先在上方添加服务。", "small"),
      ...rows,
    );
    if (body) {
      const row = $("model-task-" + body.task);
      if ("probe_id" in body) {
        const feedback = row.querySelector(".model-task-feedback");
        feedback.textContent = body.probe_id === null ? "已停用。" : "已应用。";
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
    } catch (error) {
      if (!active(s)) return;
      const message =
        error.status === 409
          ? "模型或任务配置已变化，请重新读取。"
          : error.message;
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
    const title = el("h2", "模型分工", "detail-title");
    title.id = "model-tasks-title";
    panel.setAttribute("aria-labelledby", title.id);
    heading.append(title, button("重新读取", render));
    const content = el("div");
    content.append(el("p", "正在读取模型任务…", "small"));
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
