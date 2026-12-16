"use strict";

window.denseMemory = (() => {
  const panel = document.getElementById("dense-settings");
  const t = window.uiText;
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
    return s === session && !s.controller.signal.aborted && store.view === "models" &&
      store.owner && canManageLife() && $("life-id").textContent === s.life &&
      $("operator").textContent === s.operator && !panel.hidden && !$("model-memory").hidden;
  }

  function numberField(text, value, max) {
    const input = el("input");
    input.type = "number";
    input.inputMode = "numeric";
    input.required = true;
    input.min = 1;
    input.max = max;
    input.value = value;
    const label = el("label", text);
    label.append(input);
    return { input, label };
  }

  function choices(s, data) {
    const { status: stats, service } = data;
    const box = s.content;
    box.replaceChildren();
    s.token = stats.token;
    const state = !stats.enabled ? t("未授权", "Off")
      : stats.failed ? t("调用失败，已暂停", "Call failed · paused")
      : stats.paused ? t("已暂停", "Paused")
      : stats.used >= stats.daily_limit ? t("今日额度已用完", "Daily limit reached")
      : t("已授权", "Enabled");
    s.state.textContent = state;
    const local = service?.provider === "local_e5";
    const protocol = { local_e5: t("本机", "Local"), openai_compatible: t("OpenAI 兼容", "OpenAI compatible"), openai: "OpenAI", gemini: "Gemini", qwen: "Qwen" };
    const recipient = service ? [service.name, protocol[service.provider] || service.provider, service.origin,
      service.model, service.returned_model !== service.model ? service.returned_model : null, service.dimensions + t(" 维", " dimensions")]
      .filter(Boolean).join(" · ") : t("请先在「分工」中试测并应用文字向量模型。",
        "Test and apply a text embedding model under Tasks first.");
    box.append(el("p", (local ? t("本机模型 · ", "Local model · ") : t("接收方 · ", "Recipient · ")) + recipient, "dense-recipient"));
    if (!data.active) box.append(el("p", t("此会话暂不允许调用文字向量模型。", "Text embeddings are unavailable for this chat."), "feedback"));
    if (!stats.enabled) {
      if (!data.active || !service) return;
      const limit = numberField(t("本会话每日总调用上限", "Daily calls for this chat"), stats.daily_limit, 10000);
      const consent = el("input");
      consent.type = "checkbox";
      const agree = el("label", undefined, "visual-check");
      agree.append(consent, el("span", local ? t(
        "允许本机 E5 处理此会话授权后的新消息，以及基于这些消息的记忆标题和正文。查询、建库和失败调用共用额度。",
        "Allow local E5 to process new messages in this chat and the titles and text of memories derived from them. Queries, indexing and failed calls share the daily limit.",
      ) : t(
        "允许向上述服务发送此会话授权后的新消息，以及基于这些消息的记忆标题和正文。查询和建库共用额度，失败也计次。",
        "Allow this service to receive new messages from this chat and the titles and text of memories derived from them. Queries, indexing and failed calls count toward the same limit.",
      )));
      const enable = button(t("仅授权此会话", "Enable for this chat"), () => {
        if (consent.checked && limit.input.reportValidity())
          perform(s, { action: "enable", daily_limit: limit.input.valueAsNumber });
      }, "primary");
      enable.disabled = true;
      consent.onchange = () => { enable.disabled = !consent.checked; };
      const controls = el("div", undefined, "dense-actions");
      controls.append(limit.label, enable);
      box.append(agree, controls, el("p", t(
        "历史资料需要单独预览并确认。更换接收方后须重新授权。",
        "Earlier records require a separate preview and approval. A new recipient requires fresh consent.",
      ), "small"));
      return;
    }
    const totals = el("dl", undefined, "visual-totals");
    for (const [label, value] of [
      [t("已建库", "Indexed"), stats.indexed],
      [t("待处理", "Queued"), stats.ready],
      [t("处理中", "In flight"), stats.sending],
      [t("待发布", "Staged"), stats.staged],
      [t("今日调用", "Calls today"), stats.used + " / " + stats.daily_limit],
    ]) {
      const row = el("div");
      row.append(el("dt", label), el("dd", value));
      totals.append(row);
    }
    const controls = el("div", undefined, "dense-actions");
    const suspended = stats.paused || stats.failed;
    if (service && data.active) {
      controls.append(button(suspended ? t("继续并重试未完成项", "Resume and retry unfinished jobs") : t("暂停", "Pause"),
        () => perform(s, { action: suspended ? "resume" : "pause" })));
      controls.append(button(t("重建本地索引", "Rebuild locally"), () => perform(s, { action: "repair" })));
    }
    controls.append(button(t("撤权并清除", "Revoke and clear"), () => {
      if (window.confirm(t(
        "清除此会话的文字向量与待办任务？保留原始记忆和今日计量，已发出的请求无法追回。",
        "Remove this chat’s text vectors and jobs? Memories and today’s usage remain. Requests already sent cannot be recalled.",
      ))) perform(s, { action: "revoke" });
    }));
    box.append(totals, controls);
    if (!service || !data.active) return;
    if (suspended) box.append(el("p", t(
      "暂停期间收到的内容不会自动补建。恢复后可单独预览并批准。",
      "Messages received while paused require a separate historical approval.",
    ), "small"));
    if (stats.failed) box.append(el("p", t(
      "请核对模型和服务状态后再继续。重试会占用当天额度。",
      "Check the service and model before resuming. Retries consume daily calls.",
    ), "feedback"));
    if (stats.sending) box.append(el("p", t(
      "如上次调用已中断，可暂停后继续，重新处理未完成项。",
      "If a call was interrupted, pause and resume to retry unfinished jobs.",
    ), "small"));
    const jobs = el("div", undefined, "dense-actions");
    if (stats.historical) {
      box.append(el("p", t("本次历史补建 · ", "Historical batch · ") + stats.historical +
        t(" 项，全部完成后一起发布。", " items. All publish together when complete.")));
      jobs.append(button(t("取消历史批次", "Cancel historical batch"), () => perform(s, { action: "cancel" })));
    } else if (!suspended) {
      const limit = numberField(t("最近的历史记忆条数", "Most recent earlier records"), s.limit ?? 50, 1000);
      const preview = button(t("预览历史补建", "Preview earlier records"), () => {
        if (!limit.input.reportValidity()) return;
        s.limit = limit.input.valueAsNumber;
        perform(s, { action: "preview", limit: s.limit });
      });
      jobs.append(limit.label, preview);
      if (stats.preview) {
        const { count, bytes, receipt } = stats.preview;
        const summary = el("div", undefined, "dense-preview");
        summary.append(el("p", roomLabel(s.room) + " · " + recipient),
          el("p", (local ? t("可在本机处理 ", "Eligible for local processing · ") : t("可发送 ", "Eligible to send ")) + count + t(" 项，合计 ", " records, ") +
            bytes + t(" 字节，预计调用 ", " bytes. Estimated calls · ") + count));
        if (count) {
          const start = button(t("批准所列批次", "Approve this batch"), () =>
            perform(s, { action: "start", receipt, limit: s.limit }), "primary");
          summary.append(el("p", local ? t(
            "批准后点击「处理下一批」，本机 E5 每次最多处理 8 项记忆的标题和正文。",
            "After approval, choose Process next batch. Local E5 encodes the titles and text of up to eight memories at a time.",
          ) : t(
            "发送这些记忆的标题和正文。批准后点击「处理下一批」执行，每次最多 8 项。",
            "This sends the selected titles and text. After approval, choose Process next batch to run up to eight jobs.",
          ), "small"), start);
        }
        limit.input.oninput = () => summary.remove();
        box.append(summary);
      }
    }
    if (!suspended && stats.ready && !stats.sending && stats.used < stats.daily_limit) {
      jobs.append(button(t("处理下一批", "Process next batch"), () => run(s), "primary"));
    }
    box.append(jobs);
  }

  async function perform(s, change, step = false) {
    if (!active(s)) return;
    const serial = ++s.serial;
    s.note.textContent = step ? t("正在调用文字向量服务…", "Calling the embedding service…")
      : t("正在读取授权…", "Checking access…");
    s.content.inert = !step;
    const body = step || change ? { life: s.life, token: s.token, confirm: step || change.action !== "preview", change } : undefined;
    try {
      const result = await request(s.path + (step ? "/step" : ""), body ? "POST" : "GET", body, s.controller.signal);
      const data = await result.json();
      if (!active(s) || serial !== s.serial) return;
      if (data.life !== s.life || data.room !== s.room.id) return reset();
      s.note.textContent = "";
      choices(s, data);
      return data.status;
    } catch (error) {
      if (!active(s) || serial !== s.serial) return;
      if ([401, 403].includes(error.status)) return reset();
      s.note.textContent = error.status === 409
        ? t("资料或授权已变化，请刷新后核对。", "Records or permissions changed. Refresh and review.")
        : uiError(error.message);
    } finally {
      if (active(s) && serial === s.serial) s.content.inert = false;
    }
  }

  async function run(s) {
    if (s.running) return;
    s.running = true;
    try {
      for (let i = 0; i < 8 && active(s); i++) {
        const next = await perform(s, undefined, true);
        if (!next?.enabled || next.failed || next.paused || !next.ready || next.sending || next.used >= next.daily_limit) break;
      }
    } finally {
      s.running = false;
    }
  }

  function render(selected = store.room) {
    reset();
    if (!store.owner || !canManageLife() || !store.rooms.length) return;
    const room = store.rooms.find((entry) => entry.id === selected) || store.rooms[0];
    const s = session = {
      room, controller: new AbortController(), life: $("life-id").textContent,
      operator: $("operator").textContent, path: "/api/rooms/" + encodeURIComponent(room.id) + "/text-memory",
      state: el("span", "", "small"), note: el("p", "", "small"), content: el("div"), serial: 0,
    };
    s.note.setAttribute("role", "status");
    const heading = el("div", undefined, "rowhead");
    const title = el("h2", t("文字语义记忆", "Semantic text memory"));
    title.id = "dense-title";
    heading.append(title, s.state);
    const select = el("select");
    for (const option of store.rooms) {
      const item = el("option", roomLabel(option));
      item.value = option.id;
      select.append(item);
    }
    select.value = room.id;
    select.onchange = () => render(select.value);
    const label = el("label", t("来源会话", "Source chat"));
    label.append(select);
    const source = el("div", undefined, "dense-actions");
    source.append(label, button(t("刷新", "Refresh"), () => render(select.value)));
    panel.hidden = false;
    panel.setAttribute("aria-labelledby", title.id);
    panel.append(heading, source, s.content, s.note);
    perform(s);
  }

  return { render, reset };
})();
