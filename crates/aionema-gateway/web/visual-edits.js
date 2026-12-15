"use strict";

window.visualEdits = (() => {
  const fields = {
    description: uiText("图片描述", "Description"),
    ocr: uiText("图中文字", "Visible text (OCR)"),
    category: uiText("分类", "Category"),
    tags: uiText("标签", "Tags"),
    uncertain: uiText("不确定内容", "Uncertain details"),
  };
  const encoder = new TextEncoder();
  const expired = uiText("预览已到期，请重新预览。", "The preview expired. Preview the changes again.");

  function versionLabel(record) {
    return `v${record.version} · ` + (record.version === 1
      ? uiText("模型识别", "Model observation")
      : uiText("人工修订", "Human correction"));
  }
  function localTime(at) {
    return new Date(at).toLocaleString(uiLocale(), { dateStyle: "medium", timeStyle: "short" });
  }
  function feedback() {
    const note = el("p", undefined, "small visual-edit-feedback");
    note.setAttribute("role", "status");
    return note;
  }
  function tell(note, message, error = false) {
    note.textContent = message;
    note.classList.toggle("feedback", error);
  }
  function namedField(label, input) {
    const wrap = el("label");
    wrap.append(el("span", label), input);
    input.addEventListener("input", () => input.setCustomValidity(""));
    return wrap;
  }
  function textField(parent, label, value, rows, required = false) {
    const input = el(rows ? "textarea" : "input");
    if (rows) input.rows = rows;
    input.value = value;
    input.required = required;
    parent.append(namedField(label, input));
    const initialValue = input.value;
    return { input, read: () => input.value === initialValue ? value : input.value };
  }
  function validText(input, value, limit, required = false) {
    if (required && !value.trim()) {
      input.setCustomValidity(uiText("请填写此项。", "Fill in this field."));
    } else if (encoder.encode(value).length > limit) {
      input.setCustomValidity(uiText(`最多 ${limit} 个 UTF-8 字节。`, `Use at most ${limit} UTF-8 bytes.`));
    } else {
      input.setCustomValidity("");
    }
    return input.reportValidity();
  }
  function listField(parent, label, singular, addLabel, values, limit, bytes) {
    const group = el("fieldset", undefined, "visual-edit-list");
    const rows = el("div", undefined, "visual-edit-list-rows");
    const entries = [];
    const add = button(addLabel, () => insert("", true));
    function sync() {
      add.disabled = entries.length >= limit;
      entries.forEach(({ input, remove }, index) => {
        const name = `${singular} ${index + 1}`;
        input.setAttribute("aria-label", name);
        remove.setAttribute("aria-label", uiText(`移除${name}`, `Remove ${name}`));
      });
    }
    function insert(value, focus = false) {
      const row = el("div", undefined, "visual-edit-list-row");
      const entry = textField(row, singular, value, 1, true);
      row.firstElementChild.firstElementChild.className = "visual-list-label";
      const remove = button(uiText("移除", "Remove"), () => {
        const index = entries.indexOf(item);
        entries.splice(index, 1);
        row.remove();
        sync();
        (entries[index]?.input || entries.at(-1)?.input || add).focus();
      });
      const item = { ...entry, remove };
      row.append(remove);
      rows.append(row);
      entries.push(item);
      sync();
      if (focus) entry.input.focus();
    }
    group.append(el("legend", label), rows, add);
    parent.append(group);
    for (const value of values) insert(value);
    return {
      read: () => entries.map(({ read }) => read()),
      validate: () => entries.every(({ input, read }) => validText(input, read(), bytes, true)),
    };
  }
  function valueNode(field, raw, categories) {
    if (Array.isArray(raw) && raw.length) {
      const list = el("ul", undefined, "visual-readout-list");
      list.append(...raw.map((value) => el("li", value, "detail-text")));
      return list;
    }
    const value = field === "category" ? categories[raw] : raw;
    return el("span", value?.length ? value : "—", "detail-text");
  }
  function readout(picture, categories, caption) {
    const list = el("dl", undefined, "visual-edit-readout");
    for (const [field, label] of Object.entries(fields)) {
      const value = el("dd");
      value.append(valueNode(field, picture[field], categories));
      list.append(el("dt", label), value);
    }
    if (caption) list.append(el("dt", uiText("原消息配文", "Original caption")), el("dd", caption, "detail-text"));
    return list;
  }
  function audit(heading, entries, categories) {
    const section = el("section", undefined, "visual-edit-section visual-edit-audit");
    section.append(el("h3", heading));
    for (const record of [...entries].sort((a, b) => b.version - a.version)) {
      const entry = el("details");
      const summary = el("summary", versionLabel(record));
      summary.append(el("span", [record.operator, localTime(record.at)].filter(Boolean).join(" · "), "small"));
      entry.append(summary);
      if (record.reason) {
        const reason = el("p", undefined, "detail-text");
        reason.append(el("strong", uiText("修订原因 ", "Reason ")), record.reason);
        entry.append(reason);
      }
      entry.append(readout(record.picture, categories));
      section.append(entry);
    }
    return section;
  }
  function differences(before, after, categories) {
    const grid = el("div", undefined, "visual-edit-diff");
    const previous = uiText("当前主线", "Current mainline");
    const revised = uiText("拟修订版本", "Proposed revision");
    const fieldsChanged = Object.keys(fields).filter((key) =>
      JSON.stringify(before.picture[key]) !== JSON.stringify(after.picture[key]),
    );
    for (const field of fieldsChanged) {
      const row = el("section", undefined, "visual-diff-row");
      row.append(el("h4", fields[field]));
      for (const [title, item] of [[previous, before], [revised, after]]) {
        const cell = el("div");
        cell.append(el("strong", `${title} · v${item.version}`), valueNode(field, item.picture[field], categories));
        row.append(cell);
      }
      grid.append(row);
    }
    if (!fieldsChanged.length) grid.append(el("p", uiText("图文内容相同。", "The picture fields match."), "small"));
    return grid;
  }
  // Use the branch that received the ticket even when the console has switched chats.
  async function release(ctx, token) {
    const result = await fetch(ctx.path + "/repair/cancel", {
      method: "POST",
      credentials: "same-origin",
      keepalive: true,
      headers: {
        "Content-Type": "application/json",
        "X-Aionema-Request": "console",
        "X-Aionema-Branch": ctx.branch,
      },
      body: JSON.stringify({ token }),
    });
    if (!result.ok) throw new Error(uiText(
      "取消请求失败。请重试，或等待预览到期。",
      "Could not cancel the preview. Retry or wait for it to expire.",
    ));
  }

  function create(initial, ctx) {
    const node = el("div", undefined, "visual-edit");
    const body = el("div");
    const approval = el("section", undefined, "visual-edit-approval");
    approval.hidden = true;
    node.append(body, approval);
    const endpoint = ctx.path + "/pictures";
    const { event } = initial.item;
    const { categories } = ctx;
    let detail = initial;
    let controls, ticket, timer, controller, working = false, applying = false, canceling = false, closed = false;

    const active = () => !closed && ctx.active();
    const versioned = () => ({ event, expected_version: detail.item.version });
    const matches = (item) => item?.event === event && ctx.inRoom(item);
    function close() {
      closed = true;
      controller?.abort();
      clearInterval(timer);
      if (ticket && !applying && !canceling) release(ctx, ticket.token).catch(() => {});
    }
    function checkedData(data) {
      if (data.life !== ctx.life) throw new Error(uiText("当前主体已变化。", "The active Life changed."));
      return data;
    }
    async function send(suffix, method, data, durable = false) {
      const response = await request(endpoint + suffix, method, data, durable ? undefined : controller.signal);
      return response.json();
    }
    function sync() {
      controls.edit.disabled = controls.simulate.disabled = working;
      if (controls.preview) controls.preview.disabled = working;
      if (ticket) {
        ticket.cancel.disabled = working;
        ticket.apply.disabled = working || !ticket.confirm.checked || Date.now() >= ticket.expires_at;
      }
    }
    async function run(note, pending, operation, onError) {
      if (!active() || working) return;
      working = true;
      controller = new AbortController();
      sync();
      tell(note, pending);
      try {
        await operation();
      } catch (error) {
        if (active()) {
          tell(note, uiError(error.message), true);
          onError?.(error);
        }
      } finally {
        working = false;
        controller = null;
        if (active()) {
          sync();
          if (ticket && Date.now() >= ticket.expires_at) hidePreview(expired, true);
        }
      }
    }
    function hidePreview(message = "", error = false) {
      clearInterval(timer);
      ticket = null;
      approval.replaceChildren();
      approval.hidden = true;
      body.hidden = false;
      tell(controls.publishNote, message, error);
      controls.preview.disabled = false;
      controls.preview.focus();
    }
    function showPreview(preview) {
      const title = el("h3", uiText("主线修订预览", "Mainline revision preview"));
      title.tabIndex = -1;
      const countdown = el("span", undefined, "visual-edit-expiry");
      const note = feedback();
      const confirm = el("input");
      confirm.type = "checkbox";
      confirm.onchange = sync;
      const consent = el("label", undefined, "visual-check");
      consent.append(confirm, el("span", uiText(
        "我确认将此来源的图文修订写入主线。",
        "I confirm this correction to the mainline visual record for this source.",
      )));
      const cancel = button(uiText("取消预览", "Cancel preview"), () =>
        run(note, uiText("正在取消预览…", "Canceling preview…"), async () => {
          canceling = true;
          try {
            await release(ctx, preview.token);
            if (active()) hidePreview();
          } finally {
            canceling = false;
          }
        }));
      const apply = button(uiText("写入主线", "Apply to mainline"), () => {
        if (!ticket || !confirm.checked || apply.disabled) return;
        if (Date.now() >= preview.expires_at) return hidePreview(expired, true);
        run(note, uiText("正在修订主线…", "Applying mainline correction…"), async () => {
          applying = true;
          try {
            const result = checkedData(await send("/apply", "POST", {
              event, token: preview.token, life_id: preview.life_id,
            }, true));
            if (!matches(result.item)) throw new Error(uiText("图文来源已变化。", "The visual source changed."));
            ticket = null;
            if (active()) await ctx.onApplied();
          } finally {
            applying = false;
            if (!active() && ticket) release(ctx, ticket.token).catch(() => {});
          }
        });
      }, "primary");
      const actions = el("div", undefined, "visual-edit-actions");
      actions.append(cancel, apply);
      const meta = el("p", undefined, "small visual-edit-meta");
      meta.append(el("span", uiText("主线版本 ", "Mainline revision ") + preview.main_revision), countdown);
      const impact = el("ul", undefined, "visual-edit-impact");
      impact.append(...[
        uiText("此来源的主线文字索引和旧回答依据将失效。", "The mainline text index and prior answer evidence for this source will be invalidated."),
        uiText("图片向量保留。需要时可手动重建文字向量。", "Image vectors stay available. Rebuild text vectors manually when needed."),
        uiText("停用图文授权时，修订记录随索引清除。", "Disabling visual memory clears the correction history with its index."),
      ].map((text) => el("li", text)));
      approval.replaceChildren(
        title, meta, differences(preview.before, preview.after, categories),
        impact, consent, actions, note,
      );
      ticket = { ...preview, confirm, cancel, apply };
      function tick() {
        const remaining = Math.max(0, Math.ceil((preview.expires_at - Date.now()) / 1000));
        if (!remaining && !working) return hidePreview(expired, true);
        countdown.textContent = uiText(`主线暂停 · 剩余 ${remaining} 秒`, `Mainline paused · ${remaining}s left`);
      }
      body.hidden = true;
      approval.hidden = false;
      sync();
      title.focus();
      tick();
      timer = setInterval(tick, 1000);
    }
    function render(message = "", simulationText = "") {
      const { item, edits, history, main } = detail;
      const source = item.picture;
      const edit = el("fieldset", undefined, "visual-edit-fields");
      const form = el("form", undefined, "visual-edit-section");
      form.autocomplete = "off";
      const heading = el("h3", ctx.live ? uiText("检修图文记忆","Edit visual memory") : uiText("分支修订", "Edit branch record"));
      heading.tabIndex = -1;
      form.append(heading, edit);
      const description = textField(edit, fields.description, source.description, 4, true);
      const ocr = textField(edit, fields.ocr, source.ocr, 3);
      const category = el("select");
      for (const [value, label] of Object.entries(categories)) {
        const option = el("option", label);
        option.value = value;
        category.append(option);
      }
      category.value = source.category;
      edit.append(namedField(fields.category, category));
      const tags = listField(edit, fields.tags, uiText("标签", "Tag"), uiText("添加标签", "Add tag"), source.tags, 12, 64);
      const uncertain = listField(edit, fields.uncertain, uiText("不确定项", "Uncertain detail"), uiText("添加不确定项", "Add uncertain detail"), source.uncertain, 8, 160);
      const reason = textField(edit, uiText("修订原因", "Reason for edit"), "", 2, true);
      const save = el("button", ctx.live ? uiText("保存到长期记忆","Save to long-term memory") : uiText("保存到分支", "Save to branch"), "primary");
      save.type = "submit";
      const editNote = feedback();
      const refresh = button(uiText("放弃草稿并读取当前版本", "Discard draft and load current version"), ctx.refresh);
      refresh.hidden = true;
      const actions = el("div", undefined, "visual-edit-actions");
      actions.append(save, refresh);
      edit.append(actions);
      form.append(editNote);
      const readPicture = () => ({
        description: description.read(), ocr: ocr.read(), category: category.value,
        tags: tags.read(), uncertain: uncertain.read(),
      });
      const dirty = (picture = readPicture()) => Object.keys(fields).some((key) =>
        JSON.stringify(picture[key]) !== JSON.stringify(source[key]),
      );
      form.onsubmit = (e) => {
        e.preventDefault();
        if (!active() || working) return;
        const picture = readPicture();
        const why = reason.input.value.trim();
        if (!validText(description.input, picture.description, 1536, true) ||
            !validText(ocr.input, picture.ocr, 3072) || !tags.validate() || !uncertain.validate() ||
            !validText(reason.input, why, 512, true)) return;
        if (!dirty(picture)) return tell(editNote, uiText("请修改至少一个图文字段。", "Change at least one visual field."), true);
        run(editNote, ctx.live ? uiText("正在保存图文记忆…","Saving visual memory…") : uiText("正在保存分支修订…", "Saving branch correction…"), async () => {
          const next = checkedData(await send("", "PATCH", { ...versioned(), picture, reason: why }));
          if (!active()) return;
          if (!matches(next.item)) throw new Error(uiText("图文来源已变化。", "The visual source changed."));
          detail = next;
          render(ctx.live ? uiText("图文记忆已更新。","Visual memory updated.") : uiText("分支版本已保存。", "Branch version saved."), question.value);
        }, (error) => { if (error.status === 409) refresh.hidden = false; });
      };

      const simulation = el("form", undefined, "visual-edit-section");
      simulation.autocomplete = "off";
      const simulate = el("fieldset", undefined, "visual-edit-fields");
      const { input: question } = textField(simulate, uiText("模拟问题", "Simulated question"), simulationText, 2, true);
      const simulateButton = el("button", uiText("模拟预览", "Preview simulation"));
      simulateButton.type = "submit";
      simulate.append(simulateButton);
      const simulateNote = feedback();
      const evidence = el("div", undefined, "visual-edit-evidence");
      const simulateTitle = el("h3", ctx.live ? uiText("当前证据","Current evidence") : uiText("分支证据", "Branch evidence"));
      simulation.append(simulateTitle, simulate, simulateNote, evidence);
      question.addEventListener("input", () => {
        evidence.replaceChildren();
        tell(simulateNote, "");
      });
      simulation.onsubmit = (e) => {
        e.preventDefault();
        if (!active() || working) return;
        const text = question.value.trim();
        if (!validText(question, text, 2048, true)) return;
        evidence.replaceChildren();
        run(simulateNote, uiText("正在本机准备证据…", "Preparing local evidence…"), async () => {
          const data = checkedData(await send("/context", "POST", { ...versioned(), text }));
          if (!active()) return;
          const pictures = (data.input.chat?.pictures || []).filter(ctx.inRoom);
          if (!pictures.length) {
            return tell(simulateNote, ctx.live ? uiText("本会话没有匹配的图片。","No pictures match in this chat.") : uiText("此问题没有匹配的分支图片。", "No branch pictures match this question."));
          }
          if (!pictures.some((picture) => matches(picture) && picture.version === item.version)) {
            throw new Error(uiText("模拟证据版本已变化。", "The previewed evidence version changed."));
          }
          tell(simulateNote, uiText("本机模拟所见证据", "Evidence in the local preview"));
          evidence.append(el("p", data.input.question.text, "detail-text"));
          for (const picture of pictures) {
            evidence.append(el("p", versionLabel(picture), "small"), readout(picture.picture, categories, picture.caption));
          }
        });
      };
      controls = { edit, simulate };
      body.replaceChildren(ctx.renderPicture(item), form, simulation);
      if (history.length) {
        const mainVersion = main ? ` · v${main.version}` : "";
        body.append(audit(uiText("主线历史", "Mainline history") + mainVersion, history, categories));
      }
      if (edits.length && !ctx.live) {
        body.append(audit(uiText("分支历史", "Branch history"), edits, categories));
        const publish = el("section", undefined, "visual-edit-section");
        const publishNote = feedback();
        const preview = button(uiText("预览主线修订", "Preview mainline revision"), () => {
          if (dirty()) return tell(publishNote, uiText("请先保存当前分支草稿。", "Save the current branch draft first."), true);
          run(publishNote, uiText("正在比较主线与分支…", "Comparing the mainline and branch…"), async () => {
            const data = await send("/preview", "POST", versioned(), true);
            if (!active() || data.life_id !== ctx.life || !matches(data.before) || !matches(data.after)) {
              await release(ctx, data.token).catch(() => {});
              if (active()) throw new Error(uiText("预览来源已变化。", "The preview source changed."));
              return;
            }
            if (Date.now() >= data.expires_at) {
              await release(ctx, data.token).catch(() => {});
              return tell(publishNote, expired, true);
            }
            showPreview(data);
          });
        });
        publish.append(preview, publishNote);
        body.append(publish);
        controls.preview = preview;
        controls.publishNote = publishNote;
      }
      if (message) {
        tell(editNote, message);
        heading.focus();
      }
      sync();
    }
    render();
    return { node, close };
  }
  return { create, versionLabel };
})();
