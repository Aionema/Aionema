"use strict";

window.visualMemory = (() => {
  const path = "/api/visual-memory";
  const rebuildPath = path + "/rebuild";
  const title = uiText("图文记忆", "Visual memory");
  const categories = {
    photo: uiText("照片", "Photo"),
    screenshot: uiText("截图", "Screenshot"),
    sticker: uiText("表情包", "Sticker"),
    document: uiText("文档", "Document"),
    illustration: uiText("插画", "Illustration"),
    other: uiText("其他", "Other"),
    unknown: uiText("未分类", "Unclassified"),
  };
  const dialog = document.createElement("dialog");
  dialog.id = "visual-dialog";
  dialog.setAttribute("aria-labelledby", "visual-title");
  document.body.append(dialog);
  let settings = null, library = null;

  function canConfigure() {
    return store.view === "models" && store.owner && canManageLife();
  }
  function active(s) {
    return s === settings && canConfigure() && s.life === $("life-id").textContent && s.room === store.room;
  }
  function clearSettings() {
    settings?.controller.abort();
    if (settings) clearRebuild(settings);
    settings = null;
    const panel = $("visual-settings");
    panel.hidden = true;
    panel.inert = false;
    panel.removeAttribute("aria-busy");
    panel.replaceChildren();
  }
  function clearLibrary() {
    const s = library;
    library = null;
    s?.controller?.abort();
    s?.editor?.close();
    clearTimeout(s?.expiry);
    if (dialog.open) dialog.close();
    dialog.replaceChildren();
  }
  function reset() {
    clearSettings();
    clearLibrary();
  }
  dialog.onclose = () => {
    if (!dialog.open) clearLibrary();
  };
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);
  window.addEventListener("pageshow", (event) => {
    if (event.persisted && canConfigure()) render();
  });

  function totals(stats) {
    const list = el("dl", undefined, "visual-totals");
    const format = new Intl.NumberFormat(uiLocale());
    for (const [label, value] of [
      [uiText("图片", "Pictures"), stats.pictures],
      [uiText("已建文字向量", "Text vectors"), stats.indexed],
      [uiText("已建图片向量", "Image vectors"), stats.image_indexed],
      [uiText("今日调用", "Calls today"), stats.today],
      [uiText("失败次数", "Failed calls"), stats.failed],
    ]) {
      const cell = el("div");
      cell.append(el("dt", label), el("dd", format.format(value)));
      list.append(cell);
    }
    return list;
  }
  function check(id, text, checked = false) {
    const input = el("input");
    input.id = "visual-" + id;
    input.type = "checkbox";
    input.checked = checked;
    const label = el("label", undefined, "visual-check");
    label.append(input, el("span", text));
    return { label, input };
  }
  function services(data, semantic, imageSemantic) {
    const list = el("dl", undefined, "visual-services");
    const add = (name, value, purpose) => {
      const description = el("dd");
      description.append(
        el("strong", value || uiText("尚未配置", "Not configured"), value ? "" : "feedback"),
        el("span", purpose, "small"),
      );
      list.append(el("dt", name), description);
    };
    add(uiText("视觉理解", "Vision"), data.vision, uiText(
      "接收静图，描述画面并识别图中文字。",
      "Receives a still image to describe it and read visible text.",
    ));
    add(uiText("规划与回答", "Planning and replies"), data.planner, uiText(
      "用本会话的图片描述、图中文字、分类、标签、不确定内容、配文和来源信息生成回复，可包含相似候选的记录。",
      "Uses observations, captions and source information from this chat, including eligible similar-image records, to compose replies.",
    ));
    if (data.learner) add(uiText("学习整理", "Learner"), data.learner, uiText(
      "接收本次表情包的描述、标签、摘要值和获准配文，判断含义与用途。",
      "Uses the current sticker’s description, tags, digest and authorized caption to interpret its meaning and use.",
    ));
    if (semantic) add(uiText("文字向量", "Text embeddings"), data.embedding, data.local_embedding ? uiText(
      "在本机编码图片描述、图中文字、分类、标签和配文，用同一会话的消息在本机查询相关图片。",
      "Encodes descriptions, visible text, categories, tags and captions locally. Search queries from the same chat also run locally.",
    ) : uiText(
      "接收图片描述、图中文字、分类、标签和配文，用同一会话的消息文本查询相关图片。",
      "Receives descriptions, visible text, categories, tags and captions. Message text from the same chat is sent as a search query.",
    ));
    if (imageSemantic) add(uiText("图片向量", "Image embeddings"), data.image_embedding, uiText(
      "接收授权后新收到且已识别的静图，返回的向量保存在本机。",
      "Receives new images after authorization and successful description. Aionema stores the returned vectors locally.",
    ));
    return list;
  }
  function edit(s, data, saved) {
    const form = el("form");
    form.id = "visual-form";
    form.autocomplete = "off";
    const enabled = check("enabled", uiText("启用图文记忆", "Enable visual memory"), data.enabled);
    const direct = check("allow-direct", uiText("包含私聊", "Include direct messages"), data.enabled && data.allow_direct);
    const frame = check("first-frame", uiText("识别动图首帧", "Analyze first frame"), !data.enabled || data.first_frame);
    const semantic = check("semantic", uiText("文字语义检索", "Text semantic search"), data.enabled && data.semantic);
    const imageSemantic = check("image-semantic", uiText("图片相似检索", "Similar image search"), data.enabled && data.image_semantic);
    const options = el("div", undefined, "visual-options");
    const controls = el("div", undefined, "visual-controls");
    const limitLabel = el("label", uiText("每日总调用上限", "Daily call limit"));
    const limit = el("input");
    limit.id = "visual-daily-limit";
    limit.type = "number";
    limit.min = 1;
    limit.max = 10000;
    limit.required = true;
    limit.inputMode = "numeric";
    limit.value = data.daily_limit ?? 100;
    limitLabel.append(limit, el("span", "1–10,000", "small"));
    controls.append(direct.label, frame.label, semantic.label, imageSemantic.label, limitLabel);
    const budgetLabel = el("label", uiText("图片理解输出 Token 上限", "Vision output token limit"), "visual-output-budget");
    const tokens = el("input");
    const inherited = data.inherited_vision_output_tokens;
    Object.assign(tokens, { id: "visual-output-tokens", type: "number", min: 1, max: 131072,
      step: 1, inputMode: "numeric", value: data.vision_output_tokens ?? "",
      placeholder: inherited == null ? uiText("继承", "Inherit") : String(inherited) });
    budgetLabel.append(tokens, el("span", "1–131,072 tokens", "small"));
    const budgetHint = el("p", uiText(
      "仅覆盖图片理解的单次输出，包含描述、图中文字和标签。上限过低可能导致返回的 JSON 不完整。",
      "Applies only to vision calls, including descriptions, OCR and tags. A low limit may leave the JSON response incomplete.",
    ), "small");
    budgetHint.id = "visual-output-help";
    const fallback = el("p", inherited == null
      ? uiText("留空沿用所选视觉模型的输出设置。", "Leave blank to inherit the selected vision model’s output limit.")
      : uiText("留空沿用当前模型的 " + inherited + " tokens。", "Leave blank to inherit " + inherited + " tokens from the current model."), "small");
    fallback.id = "visual-output-fallback";
    tokens.setAttribute("aria-describedby", budgetHint.id + " " + fallback.id);
    const recipients = el("div");
    const missing = el("p", undefined, "feedback");
    options.append(
      controls,
      el("p", uiText(
        "开启首帧识别后，新收到的 GIF 和动图仅发送首帧 PNG 给已授权的视觉和图片向量服务，原图保存在本机。调用上限只统计图文记忆。",
        "When enabled, only the first frame of new GIFs and animations goes to authorized vision and image embedding services as a PNG. Originals stay local. The limit covers visual memory calls.",
      ), "small"),
      recipients,
      el("p", uiText(
        "更换规划模型或让已授权的视觉、文字向量服务失效，会终止图文授权并清除索引。图片向量服务失效时仅撤销图片向量授权并清除图片向量。",
        "Switching the planner or invalidating an authorized vision or text embedding service clears visual memory authorization and its index. An invalid image embedding service clears only its authorization and vectors.",
      ), "small"),
      missing,
    );
    const consequences = el("p");
    const confirm = check("confirm", "");
    const save = el("button", undefined, "primary");
    save.id = "visual-save";
    save.type = "submit";
    const cancel = button(uiText("取消修改", "Discard changes"), () => edit(s, data, false));
    const actions = el("div", undefined, "rowhead");
    actions.append(save, cancel);
    const approval = el("div", undefined, "visual-approval");
    approval.append(consequences, confirm.label, actions);
    const feedback = el("p", saved ? uiText("设置已保存。", "Settings saved.") : "", "small");
    feedback.setAttribute("role", "status");
    form.append(
      enabled.label,
      el("p", uiText(
        "日常授权用于主体启用后新收到的普通图片消息，默认限群聊。处理历史图片需另行授权。",
        "Daily permissions cover new image messages this Life receives after authorization. Group chats only by default. Historical images require separate approval.",
      ), "small"),
      budgetLabel, budgetHint, fallback, options, approval, feedback,
    );
    function sync() {
      const on = enabled.input.checked;
      const useTextVectors = on && semantic.input.checked;
      const useImageVectors = on && imageSemantic.input.checked;
      const privateChats = on && direct.input.checked;
      const firstFrame = on && frame.input.checked;
      limit.disabled = !on;
      options.hidden = !on;
      const daily = on ? limit.valueAsNumber : data.daily_limit;
      const textChanged = useTextVectors !== data.semantic;
      const imageChanged = useImageVectors !== data.image_semantic;
      const directChanged = privateChats !== data.allow_direct;
      const outputTokens = tokens.value === "" ? null : tokens.valueAsNumber;
      const accessChanged = on !== data.enabled || (on && (
        textChanged || imageChanged || directChanged || firstFrame !== data.first_frame || daily !== data.daily_limit
      ));
      const budgetChanged = outputTokens !== data.vision_output_tokens;
      const budgetOnly = !accessChanged && budgetChanged;
      const dirty = accessChanged || budgetChanged || (on && data.learner && !data.learner_current);
      const ready = !on || (data.vision && data.planner &&
        (!useTextVectors || data.embedding) && (!useImageVectors || data.image_embedding));
      missing.textContent = ready ? "" : uiText(
        "请先为缺少的任务应用模型服务。",
        "Assign the missing model services first.",
      );
      approval.hidden = !dirty;
      consequences.textContent = "";
      if (budgetOnly) {
        consequences.textContent = uiText("下次图片理解调用生效，已有图文记录保持不变。",
          "Takes effect on the next vision request. Existing records stay intact.");
      } else if (data.enabled && (!on || directChanged || textChanged || (data.first_frame && !firstFrame))) {
        consequences.textContent = uiText(
          "保存后会清除图文索引和依赖图文识别的表情包条目及其修订。聊天原图保留。",
          "Saving clears the visual index and dependent sticker entries, including edits. Original chat images remain.",
        );
      } else if (data.enabled && data.learner && !data.learner_current) {
        consequences.textContent = uiText(
          "确认后，学习整理服务可以接收新表情包的识别结果。",
          "Confirm to let the Learner receive descriptions of new stickers.",
        );
      } else if (data.enabled && imageChanged) {
        consequences.textContent = useImageVectors
          ? uiText("只为授权后的新图建立图片向量。", "Image indexing starts with new images after authorization.")
          : uiText("停用将清除图片向量，保留图片说明与文字向量。", "Disabling this option clears image vectors and keeps descriptions and text vectors.");
      }
      confirm.label.lastChild.textContent = on
        ? uiText(
          "我授权上述模型按所列用途处理内容。外部服务可能收费。",
          "I authorize these models to process the listed content as described. External services may charge fees.",
        )
        : uiText("确认停用并清除图文索引", "Confirm disabling and clearing the visual index");
      save.textContent = budgetOnly ? uiText("保存输出上限", "Save output limit")
        : on ? uiText("授权并保存", "Authorize and save")
        : uiText("停用并清除索引", "Disable and clear index");
      confirm.label.hidden = budgetOnly;
      save.disabled = !dirty || !tokens.validity.valid ||
        (!budgetOnly && (!ready || (on && !limit.validity.valid) || !confirm.input.checked));
      return {
        life: data.life, version: data.version, token: data.token,
        enabled: on, semantic: useTextVectors, image_semantic: useImageVectors,
        allow_direct: privateChats, first_frame: firstFrame,
        vision_output_tokens: outputTokens, daily_limit: daily, confirm: !budgetOnly && confirm.input.checked,
      };
    }
    form.oninput = (event) => {
      feedback.textContent = "";
      if (event.target !== confirm.input) confirm.input.checked = false;
      if (event.target === semantic.input || event.target === imageSemantic.input)
        recipients.replaceChildren(services(data, semantic.input.checked, imageSemantic.input.checked));
      sync();
    };
    form.onsubmit = (event) => {
      event.preventDefault();
      if (!active(s) || s.busy || !form.isConnected) return;
      const body = sync();
      if (!save.disabled && form.reportValidity()) update(s, body);
    };
    recipients.append(services(data, semantic.input.checked, imageSemantic.input.checked));
    sync();
    s.content.replaceChildren(totals(data.stats), form);
  }
  async function update(s, body) {
    if (!active(s) || s.busy) return;
    s.busy = true;
    clearRebuild(s);
    const panel = $("visual-settings");
    panel.inert = true;
    panel.setAttribute("aria-busy", "true");
    try {
      const response = await request(path, body ? "POST" : "GET", body, s.controller.signal);
      const data = await response.json();
      if (!active(s)) return;
      if (data.life !== s.life) return clearSettings();
      edit(s, data, !!body);
      renderRebuild(s, data);
    } catch (error) {
      if (!active(s)) return;
      if (error.status === 401 || error.status === 403) return clearSettings();
      const message = error.status === 409
        ? uiText("模型或授权已变化，请重新读取。", "Models or permissions changed. Refresh to review them.")
        : uiError(error.message);
      const note = el("p", message, "feedback");
      note.setAttribute("role", "alert");
      s.content.replaceChildren(note);
    } finally {
      if (s === settings && !active(s)) clearSettings();
      else if (active(s)) {
        panel.inert = false;
        panel.removeAttribute("aria-busy");
        s.busy = false;
      }
    }
  }
  function render(focusLimit = false) {
    clearSettings();
    if (!canConfigure()) return;
    const panel = $("visual-settings");
    const heading = el("div", undefined, "rowhead");
    const name = el("h2", title);
    name.id = "visual-settings-title";
    panel.setAttribute("aria-labelledby", name.id);
    const refresh = button(uiText("重新读取", "Refresh"), render);
    refresh.id = "visual-refresh";
    heading.append(name, refresh);
    const content = el("div");
    content.append(el("p", uiText("正在读取授权…", "Loading permissions…"), "small"));
    panel.replaceChildren(heading, content);
    panel.hidden = false;
    settings = { life: $("life-id").textContent, room: store.room, content, controller: new AbortController() };
    const s = settings;
    return update(s).then(() => {
      if (focusLimit === true && active(s)) {
        const input = $("visual-output-tokens");
        input?.scrollIntoView({block: "center"});
        input?.focus({preventScroll: true});
      }
    });
  }

  function clearRebuild(s) {
    const r = s.rebuild;
    if (!r) return;
    s.rebuild = null;
    clearTimeout(r.timer);
    r.controller?.abort();
    r.card.remove();
  }
  function rebuilding(r) {
    return active(r.settings) && r.settings.rebuild === r;
  }
  function rebuildMetrics(values) {
    const list = el("dl", undefined, "visual-rebuild-metrics");
    const format = new Intl.NumberFormat(uiLocale());
    for (const [label, value] of values) {
      const cell = el("div");
      cell.append(el("dt", label), el("dd", format.format(value)));
      list.append(cell);
    }
    return list;
  }
  function rebuildSource(id) {
    const room = store.rooms.find((room) => room.id === id);
    return room ? roomLabel(room) : uiText("来源已不可用", "Source unavailable");
  }
  const rebuildStates = {
    running: [uiText("运行中", "Running"), ["pause", "cancel"]],
    paused: [uiText("已暂停", "Paused"), ["resume", "cancel"]],
    budget: [uiText("今日额度已用完", "Daily limit reached"), ["resume", "cancel"]],
    interrupted: [uiText("已中断", "Interrupted"), ["resume", "cancel"]],
    failed: [uiText("失败", "Failed"), ["retry", "cancel"]],
    completed: [uiText("已完成并发布索引", "Completed and published"), []],
    cancelled: [uiText("已取消，暂存结果已丢弃", "Cancelled and staged results discarded"), []],
  };
  const rebuildErrors = {
    request_failed: uiText("模型服务调用失败。", "A model request failed."),
    interrupted: uiText("服务停止前有请求尚未完成。", "A request was in flight when processing stopped."),
    budget: uiText("每日额度按 UTC 重置。额度恢复后可继续。", "The daily allowance resets at midnight UTC. Resume when calls are available."),
    paused: uiText("可以继续此任务。", "You can resume this job."),
    grant_changed: uiText("服务或授权已变化。", "Model services or permissions changed."),
    source_busy: uiText("来源暂时无法处理，稍后可继续。", "The source is temporarily busy. Resume later."),
    source_changed: uiText("来源资料在重建期间已变化。", "Source data changed during the rebuild."),
  };
  function rebuildCanCreate(r) {
    return r.job === null || ["completed", "cancelled"].includes(r.job?.status);
  }
  function syncRebuild(r) {
    const showForm = rebuildCanCreate(r);
    r.form.hidden = !showForm;
    r.previewCard.hidden = !showForm || !r.preview;
    r.source.disabled = r.limit.disabled = r.busy || !r.hasSources;
    r.previewButton.disabled = r.busy || !r.hasSources || !r.source.value || !r.limit.validity.valid;
    r.confirm.input.disabled = r.busy || !r.preview?.selected || !r.preview?.receipt;
    r.start.disabled = r.confirm.input.disabled || !r.confirm.input.checked;
    r.refresh.disabled = r.busy;
    r.card.setAttribute("aria-busy", String(r.busy));
    const permitted = rebuildStates[r.job?.status]?.[1] ?? [];
    for (const [action, control] of Object.entries(r.controls)) {
      control.hidden = !permitted.includes(action);
      control.disabled = r.busy;
    }
  }
  function setRebuildNote(r, message, error = false) {
    r.note.className = error ? "feedback" : "small";
    r.note.textContent = message;
  }
  function showRebuildJob(r, job) {
    const old = r.job;
    r.job = job;
    r.jobCard.hidden = !job;
    if (!job) return;
    const label = rebuildStates[job.status]?.[0] ?? job.status;
    if (r.jobName.textContent !== label) r.jobName.textContent = label;
    if (!old || old.id !== job.id || old.room !== job.room || old.limit !== job.limit) {
      r.jobSource.textContent = uiText("来源 · ", "Source · ") + rebuildSource(job.room) +
        uiText(` · 最近 ${job.limit} 张图片`, ` · Latest ${job.limit} images`);
    }
    if (!old || ["total", "done", "failed", "skipped", "used"].some((key) => old[key] !== job[key])) {
      r.progress.max = Math.max(1, job.total);
      r.progress.value = Math.min(job.total, job.done + job.failed + job.skipped);
      r.jobMetrics.replaceChildren(rebuildMetrics([
        [uiText("待处理总数", "Total items"), job.total],
        [uiText("已处理", "Processed"), job.done],
        [uiText("失败", "Failed"), job.failed],
        [uiText("跳过", "Skipped"), job.skipped],
        [uiText("已用调用", "Calls used"), job.used],
      ]));
    }
    const code = job.error || (job.status === "budget" ? "budget" : "");
    const message = (Object.hasOwn(rebuildErrors, code) ? rebuildErrors[code] : uiError(code)) || "";
    if (r.jobNote.textContent !== message) r.jobNote.textContent = message;
    r.jobNote.className = job.status === "failed" ? "feedback" : "small";
  }
  function discardRebuildPreview(r) {
    r.preview = null;
    r.previewDetails.replaceChildren();
    r.confirm.input.checked = false;
  }
  function showRebuildPreview(r, preview) {
    r.preview = preview;
    const format = new Intl.NumberFormat(uiLocale());
    const services = el("dl", undefined, "visual-services");
    for (const [key, label, count, text] of [
      ["vision", uiText("视觉理解", "Vision"), preview.describe, false],
      ["embedding", uiText("文字向量", "Text embeddings"), preview.text, true],
      ["image_embedding", uiText("图片向量", "Image embeddings"), preview.image, false],
    ]) {
      const detail = el("dd");
      const model = preview.models?.[key];
      const n = format.format(count);
      detail.append(el("strong", preview[key] || uiText("未使用", "Unused")));
      if (text && count && r.policy.local_embedding)
        detail.append(el("span", uiText("本机处理", "Processed locally"), "small"));
      if (model && model !== preview[key]) detail.append(el("span", model, "small"));
      detail.append(el("span", text
        ? uiText(`最多 ${n} 条图文记录，包含描述、图中文字、分类、标签和配文。`, `Up to ${n} visual records with descriptions, visible text, categories, tags and captions.`)
        : uiText(`最多 ${n} 张原图。`, `Up to ${n} original images.`), "small"));
      services.append(el("dt", label), detail);
    }
    r.previewDetails.replaceChildren(
      el("p", uiText("资料来源 · ", "Source · ") + rebuildSource(preview.room), "small"),
      rebuildMetrics([
        [uiText("可用历史图片", "Eligible historical images"), preview.eligible],
        [uiText("所选最近图片数", "Recent image limit"), preview.limit],
        [uiText("需补齐索引", "Images to index"), preview.selected],
        [uiText("预计调用上限", "Maximum calls for this job"), preview.calls],
        [uiText("主体每日上限", "Life’s daily call limit"), r.policy.daily_limit],
        [uiText("今日剩余调用", "Calls left today"), preview.remaining],
      ]),
      services,
    );
    if (preview.calls > preview.remaining) {
      r.previewDetails.append(el("p", uiText(
        "额度用完后任务会等待，额度恢复后可手动继续。",
        "The job will wait when it reaches the daily limit. Resume when calls are available.",
      ), "small"));
    }
    if (preview.selected === 0) {
      r.previewDetails.append(el("p", uiText("这个范围内没有需要补齐的图片索引。", "No images in this window need indexing."), "small"));
    }
    r.startApproval.hidden = !preview.selected || !preview.receipt;
  }
  function scheduleRebuild(r, delay = 5000) {
    clearTimeout(r.timer);
    if (rebuilding(r) && !document.hidden && r.job?.status === "running") {
      r.timer = setTimeout(() => requestRebuild(r, undefined, true), delay);
    }
  }
  document.addEventListener("visibilitychange", () => {
    const r = settings?.rebuild;
    if (!r || !rebuilding(r)) return;
    clearTimeout(r.timer);
    if (!document.hidden && !r.controller && r.job?.status === "running") requestRebuild(r, undefined, true);
  });
  async function requestRebuild(r, body, background = false) {
    if (!rebuilding(r) || r.busy || (background && document.hidden)) return;
    clearTimeout(r.timer);
    r.controller?.abort();
    const controller = new AbortController();
    r.controller = controller;
    const current = () => rebuilding(r) && r.controller === controller;
    r.busy = !background;
    let failed = false;
    if (!background) {
      const progress = !body
        ? uiText("正在读取重建状态…", "Loading rebuild status…")
        : body.action === "preview"
          ? uiText("正在本机预览…", "Preparing local preview…")
          : uiText("正在提交重建操作…", "Submitting rebuild action…");
      setRebuildNote(r, progress);
      syncRebuild(r);
    }
    try {
      const response = await request(rebuildPath, body ? "POST" : "GET", body, controller.signal);
      const data = await response.json();
      if (!current()) return;
      if (data.life !== r.settings.life) return clearSettings();
      if (body?.action === "preview") {
        if (data.preview.room !== body.room || data.preview.limit !== body.limit) {
          throw new Error(uiText("预览范围已变化，请重新预览。", "The preview scope changed. Preview it again."));
        }
        showRebuildPreview(r, data.preview);
      } else {
        showRebuildJob(r, data.job);
        // Refresh counters without replacing a partially edited grant form.
        if (data.stats) {
          r.settings.content.querySelector(".visual-totals")?.replaceWith(totals(data.stats));
        }
        if (!rebuildCanCreate(r)) discardRebuildPreview(r);
      }
      if (!background || r.pollFailed) setRebuildNote(r, "");
      r.pollFailed = false;
    } catch (error) {
      if (!current()) return;
      if (error.status === 401 || (error.status === 403 && !body)) return clearSettings();
      failed = true;
      r.pollFailed = background;
      const message = error.status === 409
        ? uiText("任务、来源或授权已变化。请刷新状态。若要重新预览，请先重新读取授权。", "The job, source or permissions changed. Refresh the status. Reload permissions before requesting another preview.")
        : uiError(error.message);
      setRebuildNote(r, message, true);
    } finally {
      if (current()) {
        r.busy = false;
        r.controller = null;
        syncRebuild(r);
        if (!failed && body?.action === "preview") r.previewTitle.focus();
        scheduleRebuild(r, failed ? 10000 : 5000);
      }
    }
  }
  function rebuildAction(r, action) {
    if (!rebuilding(r) || r.busy || !rebuildStates[r.job?.status]?.[1].includes(action)) return;
    const { id, version, status } = r.job;
    let confirm = "";
    if (action === "cancel") {
      confirm = uiText("取消任务并丢弃暂存的索引结果？", "Cancel the job and discard its staged index entries?");
    } else if (action === "retry" || (action === "resume" && status === "interrupted")) {
      confirm = uiText(
        "重试未完成的请求可能再次调用服务并产生费用。继续？",
        "Retrying unfinished requests may call the services again and incur charges. Continue?",
      );
    }
    if (confirm && !window.confirm(confirm)) return;
    requestRebuild(r, { life: r.settings.life, action, id, version, confirm: true });
  }
  function renderRebuild(s, policy) {
    const card = el("section", undefined, "platform-card visual-rebuild");
    card.id = "visual-rebuild";
    const heading = el("h2", uiText("历史索引重建", "Rebuild historical index"));
    heading.id = "visual-rebuild-title";
    card.setAttribute("aria-labelledby", heading.id);
    const refresh = button(uiText("刷新任务状态", "Refresh job status"), () => requestRebuild(r));
    const head = el("div", undefined, "rowhead");
    head.append(heading, refresh);
    const note = el("p", undefined, "small");
    note.setAttribute("role", "status");
    const jobCard = el("div", undefined, "visual-rebuild-job");
    jobCard.hidden = true;
    const jobName = el("h3");
    jobName.setAttribute("aria-live", "polite");
    const jobSource = el("p", undefined, "small");
    const progress = el("progress");
    progress.setAttribute("aria-label", uiText("历史图片处理进度", "Historical image processing progress"));
    const jobMetrics = el("div");
    const jobNote = el("p", undefined, "small");
    const actions = el("div", undefined, "rowhead visual-rebuild-actions");
    const controls = {
      pause: button(uiText("暂停", "Pause"), () => rebuildAction(r, "pause")),
      resume: button(uiText("继续", "Resume"), () => rebuildAction(r, "resume"), "primary"),
      retry: button(uiText("重试失败项", "Retry failed items"), () => rebuildAction(r, "retry"), "primary"),
      cancel: button(uiText("取消任务", "Cancel job"), () => rebuildAction(r, "cancel")),
    };
    actions.append(...Object.values(controls));
    jobCard.append(jobName, jobSource, progress, jobMetrics, jobNote, actions);
    const form = el("form", undefined, "visual-rebuild-form");
    form.autocomplete = "off";
    const source = el("select");
    source.required = true;
    const sourceLabel = el("label");
    const hintOption = el("option", uiText("选择一个获准会话", "Choose an authorized chat"));
    hintOption.value = "";
    source.append(hintOption);
    const rooms = policy.enabled ? store.rooms.filter((room) =>
      room.scope.audience === "group" || (policy.allow_direct && room.scope.audience === "direct"),
    ) : [];
    for (const room of rooms) {
      const option = el("option", roomLabel(room));
      option.value = room.id;
      source.append(option);
    }
    sourceLabel.append(el("span", uiText("历史图片来源", "Historical image source")), source);
    const limitLabel = el("label");
    const limit = el("input");
    limit.type = "number";
    limit.inputMode = "numeric";
    limit.required = true;
    limit.min = 1;
    limit.max = 1000;
    limit.value = 50;
    limitLabel.append(el("span", uiText("最近图片数（1–1,000）", "Recent images (1–1,000)")), limit);
    const previewButton = el("button", uiText("在本机预览", "Preview locally"));
    previewButton.type = "submit";
    form.append(sourceLabel, limitLabel, previewButton);
    const previewCard = el("div", undefined, "visual-rebuild-preview");
    const previewTitle = el("h3", uiText("本机预览", "Local preview"));
    previewTitle.tabIndex = -1;
    const previewDetails = el("div");
    const startApproval = el("div", undefined, "visual-rebuild-approval");
    const confirm = check("rebuild-confirm", uiText(
      "我授权所列模型按预览处理历史图片和图文记录。外部服务可能收费。",
      "I authorize the listed models to process the historical images and visual records as previewed. External services may charge fees.",
    ));
    const start = button(uiText("授权并启动重建", "Authorize and start rebuild"), () => {
      if (!rebuilding(r) || r.busy || !rebuildCanCreate(r) || !r.preview || r.start.disabled) return;
      if (r.preview.room !== source.value || r.preview.limit !== limit.valueAsNumber) return;
      const { receipt, room, limit: count } = r.preview;
      discardRebuildPreview(r);
      requestRebuild(r, {
        action: "start", life: policy.life, version: policy.version, token: policy.token,
        room, limit: count, receipt, confirm: true,
      });
    }, "primary");
    startApproval.append(confirm.label, start);
    previewCard.append(previewTitle, previewDetails, startApproval);
    card.append(
      head,
      el("p", uiText(
        "从一个获准会话补齐缺失的图片描述与向量，复用仍有效的结果。索引在任务完成后统一发布。",
        "Fill in missing image descriptions and vectors from one authorized chat. Existing valid results are reused. The index is published when the job finishes.",
      )),
      el("p", uiText(
        "模型服务与每日额度由整个主体共享。历史图片需在此单独授权。",
        "Model services and the daily allowance are shared across this Life. Approve historical images separately here.",
      ), "small"),
      note, jobCard, form,
    );
    if (!rooms.length) {
      const unavailable = el("p", policy.enabled
        ? uiText("暂无符合图文授权的会话。", "No chats match the current visual memory permissions.")
        : uiText("请先保存图文记忆的日常服务授权。", "Authorize the daily visual memory services first."), "small");
      form.append(unavailable);
    }
    card.append(previewCard);
    const r = {
      settings: s, policy, card, note, jobCard, jobName, jobSource, progress, jobMetrics, jobNote,
      refresh, controls, form, hasSources: rooms.length > 0, source, limit, previewButton,
      previewCard, previewTitle, previewDetails, startApproval, confirm, start,
    };
    function changePreviewScope() {
      discardRebuildPreview(r);
      setRebuildNote(r, "");
      syncRebuild(r);
    }
    source.onchange = limit.oninput = changePreviewScope;
    confirm.input.oninput = () => syncRebuild(r);
    form.onsubmit = (event) => {
      event.preventDefault();
      if (!rebuilding(r) || r.busy || !rebuildCanCreate(r) || r.previewButton.disabled || !form.reportValidity()) return;
      discardRebuildPreview(r);
      requestRebuild(r, {
        action: "preview", life: policy.life, version: policy.version, token: policy.token,
        room: source.value, limit: limit.valueAsNumber,
      });
    };
    s.rebuild = r;
    syncRebuild(r);
    $("visual-settings").after(card);
    requestRebuild(r);
  }

  // Browsing is scoped to the signed-in chat, independently of deployer access.
  function viewing(s) {
    return s === library && dialog.open && !$("workspace").hidden &&
      s.life === $("life-id").textContent && s.room.id === store.room &&
      s.revision === store.request && s.branch === editorSession()?.branch;
  }
  function sameScope(a, b) {
    return a && b && a.platform === b.platform && a.account === b.account &&
      a.conversation === b.conversation && a.audience === b.audience &&
      (a.topic ?? null) === (b.topic ?? null);
  }
  function original(event) {
    return Array.from($("timeline").children).find((row) =>
      row.dataset.event === event && row.dataset.side === "message",
    );
  }
  function select(s, kind, event) {
    if (!viewing(s)) return;
    s.query.value = "";
    s.query.setCustomValidity("");
    s.selection = kind ? { kind, event } : null;
    search(s);
    if (kind) s.filter.focus({ preventScroll: true });
    else s.query.focus({ preventScroll: true });
  }
  function queryImage(item) {
    const reference = el("div", undefined, "visual-query-source");
    const image = el("img");
    image.alt = item.picture.description;
    image.onerror = () => {
      image.replaceWith(el("p", uiText("原图不可用", "Image unavailable"), "small"));
    };
    image.src = mediaUrl({ digest: item.digest });
    reference.append(
      image,
      el("p", item.caption || item.picture.description, "detail-text"),
    );
    return reference;
  }
  function picture(s, item, detail = false) {
    const data = item.picture;
    const card = el("article", undefined, "visual-picture");
    const image = el("img");
    image.alt = data.description;
    image.loading = "lazy";
    const expand = button("", () => {
      const expanded = card.classList.toggle("expanded");
      expand.setAttribute("aria-expanded", String(expanded));
      expand.setAttribute("aria-label", expanded
        ? uiText("缩小图片", "Reduce image")
        : uiText("放大原图", "Enlarge original image"));
    }, "visual-preview");
    expand.setAttribute("aria-label", uiText("放大原图", "Enlarge original image"));
    expand.setAttribute("aria-expanded", "false");
    expand.append(image);
    image.onerror = () => {
      expand.replaceWith(el("p", uiText("原图不可用", "Image unavailable"), "small"));
    };
    image.src = mediaUrl({ digest: item.digest });
    const info = el("div", undefined, "visual-info");
    const category = Object.hasOwn(categories, data.category)
      ? categories[data.category]
      : categories.unknown;
    const time = new Date(item.at).toLocaleString(uiLocale(), {
      dateStyle: "medium", timeStyle: "short",
    });
    const heading = el("div", undefined, "rowhead");
    if (!detail) heading.append(el("strong", category));
    heading.append(el("span", time, "small"));
    if (item.version >= 1) {
      heading.append(el("span", window.visualEdits.versionLabel(item), "visual-match"));
    }
    if (item.match_kind === "same_file") {
      heading.append(el("span", uiText("同一文件", "Same file"), "visual-match"));
    } else if (item.match_kind === "visual_similarity") {
      const score = (item.similarity_milli / 1000).toLocaleString(uiLocale(), {
        minimumFractionDigits: 3, maximumFractionDigits: 3,
      });
      heading.append(el("span", uiText("视觉相似 · ", "Visual similarity · ") + score, "visual-match"));
    }
    const details = el("dl");
    const field = (label, text) => {
      if (text) details.append(el("dt", label), el("dd", text, "detail-text"));
    };
    if (detail) {
      if (item.source_revision != null) {
        field(uiText("来源版本", "Source revision"), String(item.source_revision));
      }
      field(uiText("原消息配文", "Original caption"), item.caption || uiText("无", "None"));
    } else {
      field(uiText("图片描述", "Description"), data.description);
      field(uiText("原消息配文", "Original caption"), item.caption);
      field(uiText("图中文字", "Visible text (OCR)"), data.ocr);
      field(uiText("标签", "Tags"), data.tags.join(uiText("、", ", ")));
      field(uiText("不确定内容", "Uncertain details"), data.uncertain.join("\n"));
    }
    const actions = el("div", undefined, "rowhead");
    if (s.branch) {
      if (!detail) actions.append(button(uiText("查看与修订", "Review and edit"), () => {
        s.selection = { kind: "event", event: item.event };
        search(s);
        s.back.focus({ preventScroll: true });
      }, "source-link"));
    } else {
      if (s.selection?.kind !== "event") {
        actions.append(button(uiText("只看这条消息", "Filter by message"), () =>
          select(s, "event", item.event), "source-link"));
      }
      actions.append(button(uiText("查找相似图片", "Find similar images"), () =>
        select(s, "similar", item.event), "source-link"));
      if (original(item.event)) {
        actions.append(button(uiText("定位原消息", "Go to original message"), () => {
          if (!viewing(s)) return;
          const row = original(item.event);
          if (!row) return;
          clearLibrary();
          if ($("sources-dialog").open) $("sources-dialog").close();
          navigate("chat");
          row.focus({ preventScroll: true });
          row.scrollIntoView({ block: "center", behavior: "instant" });
        }, "source-link"));
      }
    }
    info.append(heading, details);
    if (actions.childElementCount) info.append(actions);
    card.append(expand, info);
    return card;
  }
  function expireLibrary() {
    clearLibrary();
    status(uiText("编辑授权已到期，请重新打开。", "Editing access expired. Reopen to continue."));
    reload().catch((error) => status(uiError(error.message)));
  }
  async function search(s) {
    if (!viewing(s)) return;
    if (s.branch && Date.now() >= s.expiresAt) return expireLibrary();
    s.editor?.close();
    s.editor = null;
    s.controller?.abort();
    const controller = new AbortController();
    s.controller = controller;
    const valid = () => viewing(s) && !controller.signal.aborted;
    const detail = s.branch && s.selection?.kind === "event";
    const q = detail ? "" : s.query.value.trim();
    if (q) s.selection = null;
    const selection = s.selection;
    const similar = !s.branch && selection?.kind === "similar";
    const params = new URLSearchParams();
    if (q) params.set("q", q);
    else if (selection) params.set(selection.kind, selection.event);
    s.form.hidden = !!detail;
    s.back.hidden = !detail;
    s.all.hidden = !q && !selection;
    s.filter.hidden = !selection;
    s.filter.textContent = similar
      ? uiText("查询图片", "Query image")
      : selection ? uiText("来源消息 · ", "Source message · ") + selection.event : "";
    s.reference.replaceChildren();
    s.results.replaceChildren();
    s.results.setAttribute("aria-busy", "true");
    s.note.className = "small";
    s.note.textContent = uiText("正在本机查找…", "Searching locally…");
    dialog.scrollTop = 0;
    try {
      const url = s.path + "/pictures";
      const get = async (query) => {
        const response = await request(
          query.size ? url + "?" + query : url, "GET", undefined, controller.signal,
        );
        return response.json();
      };
      const [data, source] = await Promise.all([
        get(params),
        similar ? get(new URLSearchParams({ event: selection.event })) : null,
      ]);
      if (!valid()) return;
      if (s.branch && Date.now() >= s.expiresAt) return expireLibrary();
      if (data.life !== s.life || (source && source.life !== s.life)) return clearLibrary();
      const inRoom = (item) => sameScope(item.scope, s.room.scope);
      let items = data.items.filter(inRoom);
      if (similar) {
        const origin = source.items.find((item) => inRoom(item) && item.event === selection.event);
        if (!origin) {
          s.note.textContent = uiText("查询图片已不可用。", "The query image is unavailable.");
          return;
        }
        s.reference.append(queryImage(origin));
        items = items.filter((item) => item.event !== selection.event && (
          item.match_kind === "same_file" ||
          (item.match_kind === "visual_similarity" && Number.isInteger(item.similarity_milli))
        ));
        if (items.some((item) => item.match_kind === "visual_similarity")) {
          s.reference.append(el("p", uiText(
            "视觉相似度为模型计算的余弦值。请对照原图确认。",
            "Visual similarity is a model-based cosine score. Compare the originals to confirm the match.",
          ), "small"));
        }
      } else if (selection) {
        items = items.filter((item) => item.event === selection.event);
      }
      if (detail) {
        if (!items.length || data.item?.event !== selection.event || !inRoom(data.item)) {
          s.note.textContent = uiText("这条消息暂无可编辑的图文记录。", "This message has no editable picture.");
          return;
        }
        s.editor = window.visualEdits.create(data, {
          path: s.path, life: s.life, branch: s.branch, live: s.live, categories,
          renderPicture: (item) => picture(s, item, true),
          active: () => valid() && Date.now() < s.expiresAt,
          inRoom,
          refresh: () => {
            search(s);
            s.back.focus({ preventScroll: true });
          },
          onApplied: () => {
            clearLibrary();
            status(uiText("已修订主线图文记录。", "Mainline visual record corrected."));
            return reload().catch((error) => status(uiError(error.message)));
          },
        });
        s.results.replaceChildren(s.editor.node);
        s.note.textContent = "";
        return;
      }
      s.results.replaceChildren(...items.map((item) => picture(s, item)));
      if (items.length === 50)
        s.note.textContent = similar
          ? uiText("显示前 50 个匹配结果", "Showing the first 50 matches")
          : uiText("显示最近匹配的 50 张图片", "Showing the 50 most recent matches");
      else if (items.length)
        s.note.textContent = uiText(items.length + " 张图片", items.length === 1 ? "1 picture" : items.length + " pictures");
      else
        s.note.textContent = q || similar
          ? uiText("没有匹配的图片。", "No matching pictures.")
          : selection
            ? uiText("这条消息暂无图文记录。", "No visual record for this message.")
            : uiText("本会话暂无图文记录。", "No visual records in this chat.");
    } catch (error) {
      if (!valid()) return;
      s.note.className = "feedback";
      s.note.textContent = uiError(error.message);
    } finally {
      if (valid()) s.results.removeAttribute("aria-busy");
      else if (library === s && !viewing(s)) clearLibrary();
    }
  }
  function open(eventId = null) {
    const room = store.rooms.find((entry) => entry.id === store.room);
    if (!room || $("workspace").hidden) return;
    clearLibrary();
    const session = editorSession();
    if (session && Date.now() >= session.expires_at) return expireLibrary();
    const heading = el("header");
    const name = el("h2", store.maintenance ? uiText("图文记忆检修","Edit visual memory") :
      session ? uiText("研究分支 · 图文记忆", "Visual memory · Research branch") : title);
    name.id = "visual-title";
    const close = button("×", clearLibrary);
    close.setAttribute("aria-label", uiText("关闭", "Close"));
    heading.append(name, close);
    const form = el("form");
    form.setAttribute("role", "search");
    const query = el("input");
    query.type = "search";
    query.id = "visual-query";
    query.autocomplete = "off";
    query.spellcheck = false;
    query.placeholder = store.research
      ? uiText("搜索分支图文记录", "Search branch pictures")
      : uiText("搜索本会话的图文记录", "Search pictures in this chat");
    query.setAttribute("aria-label", query.placeholder);
    query.oninput = () => {
      query.setCustomValidity(new TextEncoder().encode(query.value.trim()).length > 512
        ? uiText("搜索词最多 512 个 UTF-8 字节。", "Search text can contain up to 512 UTF-8 bytes.")
        : "");
    };
    const submit = el("button", uiText("本地搜索", "Search locally"), "primary");
    submit.type = "submit";
    submit.id = "visual-search";
    const all = button(uiText("清除筛选", "Clear filters"), () => select(s, null));
    all.id = "visual-all";
    form.append(query, submit, all);
    const back = button(uiText("返回图片列表", "Back to pictures"), () => {
      s.selection = null;
      search(s);
      query.focus({ preventScroll: true });
    }, "source-link");
    back.hidden = true;
    const note = el("p", undefined, "small");
    note.id = "visual-count";
    note.setAttribute("role", "status");
    const filter = el("p", undefined, "small");
    filter.id = "visual-filter";
    filter.tabIndex = -1;
    const reference = el("div");
    const results = el("div");
    results.id = "visual-results";
    dialog.append(heading, el("p", roomLabel(room), "small"), form, back, filter, reference, note, results);
    const s = {
      life: $("life-id").textContent, room, revision: store.request,
      branch: session?.branch, live:!!store.maintenance, expiresAt: session?.expires_at,
      selection: eventId ? { kind: "event", event: eventId } : null,
      path: "/api/rooms/" + encodeURIComponent(room.id) + (session ? "/research" : ""),
      form, query, all, back, note, filter, reference, results,
    };
    library = s;
    form.onsubmit = (event) => {
      event.preventDefault();
      search(s);
    };
    dialog.showModal();
    if (s.branch) {
      s.expiry = setTimeout(() => {
        if (viewing(s)) expireLibrary();
      }, s.expiresAt - Date.now());
    }
    const pending = search(s);
    (s.branch && eventId ? back : query).focus({ preventScroll: true });
    return pending;
  }
  // The key includes the side: a delivered sticker and the triggering
  // image may share an event. Never infer a description from the caption.
  let reading;
  function closeDescription() {
    const current = reading;
    if (!current) return;
    reading = null;
    current.controller.abort();
    current.dialog.close();
    current.dialog.remove();
  }
  function chatMedia(line) {
    const img = media(line.media, line.text || uiText("会话图片", "Chat image"));
    if (store.continuity || line.quote_unavailable || img.tagName !== "IMG") return img;
    if (store.research && line.from_subject) return img;
    const link = button("", () => {
      if (!link.isConnected) return;
      if (store.research) return open(line.event);
      void describe(line);
    }, "chat-picture");
    const label = uiText("查看图片或表情包描述", "View image or sticker description");
    link.title = label;
    link.setAttribute("aria-label", label);
    link.setAttribute("aria-haspopup", "dialog");
    link.append(img);
    return link;
  }
  async function describe(line) {
    closeDescription();
    const room = store.rooms.find(r => r.id === store.room);
    if (!room || store.continuity || store.research) return;
    const life = $("life-id").textContent, version = room.version;
    const modal = el("dialog", undefined, "chat-picture-dialog");
    modal.setAttribute("aria-labelledby", "chat-picture-title");
    const current = reading = { dialog: modal, controller: new AbortController() };
    const active = () => reading === current && modal.open && room.id === store.room &&
      store.rooms.includes(room) && room.version === version && $("life-id").textContent === life &&
      !$("workspace").hidden;
    modal.onclose = () => { if (reading === current) closeDescription(); };
    const heading = el("h2", uiText("图片描述", "Image description"));
    heading.id = "chat-picture-title";
    const close = button("×", closeDescription, "quiet");
    close.setAttribute("aria-label", uiText("关闭", "Close"));
    const header = el("header", undefined, "rowhead");
    header.append(heading, close);
    const note = el("p", uiText("正在读取本地描述…", "Reading the local description…"), "small");
    note.setAttribute("role", "status");
    const image = media(line.media, line.text);
    const data = el("div", undefined, "chat-picture-details");
    modal.append(header, image, note, data);
    document.body.append(modal);
    modal.showModal();
    const params = new URLSearchParams({ life, event: line.event, digest: line.media.digest,
      from_subject: String(line.from_subject), source_version: String(version) });
    const add = (title, text) => {
      if (!text) return;
      data.append(el("h3", title), el("p", text, "detail-text"));
    };
    try {
      const response = await request("/api/rooms/" + encodeURIComponent(room.id) +
        "/media-description?" + params, "GET", undefined, current.controller.signal);
      const result = await response.json();
      if (!active()) return;
      if (result.life !== life || result.room !== room.id || result.event !== line.event ||
          result.from_subject !== line.from_subject || result.source_version !== version ||
          result.digest !== line.media.digest) return closeDescription();
      const p = result.observation?.picture, sticker = result.sticker;
      if (sticker || line.media.presentation === "sticker" || p?.category === "sticker")
        heading.textContent = uiText("表情包描述", "Sticker description");
      if (p) {
        image.alt = p.description;
        add(result.observation.version > 1 ? uiText("修订后的描述", "Edited description") :
          uiText("图片理解", "Visual description"), p.description);
      }
      if (sticker) {
        add(window.stickers.mood, sticker.label);
        if (sticker.detail !== p?.description) add(window.stickers.meaning, sticker.detail);
      }
      if (p) {
        add(uiText("图中文字", "Visible text (OCR)"), p.ocr);
        add(uiText("标签", "Tags"), p.tags.join(uiText("、", ", ")));
        add(uiText("不确定内容", "Uncertain details"), p.uncertain.join("\n"));
      }
      note.hidden = !!(p || sticker);
      note.textContent = uiText("这条消息暂无可用的图片描述。", "No description is available for this message yet.");
      if (!p && !sticker)
        data.append(button(uiText("重新读取", "Refresh"), () => describe(line)));
    } catch (error) {
      if (active()) note.textContent = uiError(error.message);
    } finally {
      if (reading === current && !active()) closeDescription();
    }
  }
  document.addEventListener("aionema-session-ended", closeDescription);
  document.addEventListener("aionema-inspection-reset", closeDescription);
  window.addEventListener("pagehide", closeDescription);
  return { render, reset, open, chatMedia, closeDescription };
})();
