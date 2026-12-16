"use strict";

window.lifeArchivePage = (() => {
  const base = "/api/life-archive",
    limit = 32 * 1024 * 1024,
    page = $("life-archive"),
    file = $("life-archive-file"),
    restore = $("life-archive-restore"),
    download = $("life-archive-export"),
    includePersonality = $("life-archive-personality"),
    message = $("life-archive-status"),
    personaTab = $("life-persona-tab"),
    backupTab = $("life-backup-tab");
  const uuid = /^[a-f\d]{8}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{12}$/i;
  let generation = 0,
    selection = 0,
    pending = false,
    restored = null,
    shown = false,
    operator = null,
    host = null;

  function note(text, error = false) {
    message.textContent = text;
    message.classList.toggle("archive-error", error);
    if (error && shown) message.focus();
  }
  function fileError(chosen) {
    if (!chosen.size)
      return uiText(
        "文件为空，请选择完整的 .lifebundle 档案。",
        "This file is empty. Choose a complete .lifebundle archive.",
      );
    if (chosen.size > limit)
      return uiText(
        "文件超过 32 MiB，请用本机命令行恢复。",
        "This file exceeds 32 MiB. Restore it from the local command line.",
      );
    return "";
  }
  function controls() {
    personaTab.disabled = pending;
    download.disabled = pending;
    includePersonality.disabled = pending || !!store.continuity;
    file.disabled = pending || !!store.continuity;
    restore.disabled = file.disabled || !file.files[0] || !!fileError(file.files[0]);
    $("life-archive-option-note").hidden = !includePersonality.checked;
    page.querySelector(".life-archive-actions").setAttribute("aria-busy", String(pending));
  }
  includePersonality.onchange = controls;
  function validSession(n) {
    return n === generation && host === $("life-id").textContent &&
      operator === $("operator").textContent && !$("workspace").hidden;
  }
  function visible(n) {
    return validSession(n) && shown && store.view === "life-archive" && !page.hidden;
  }
  function clearSession() {
    generation++;
    host = operator = restored = null;
    pending = false;
    close();
  }
  document.addEventListener("aionema-session-ended", clearSession);
  window.addEventListener("pagehide", clearSession);
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) open();
  });
  function close() {
    window.lifePersona.close();
    shown = false;
    selection++;
    file.value = "";
    includePersonality.checked = false;
    $("life-archive-identity").textContent = "";
    replace("life-archive-result");
    if (!pending) note("");
    controls();
  }

  function resultRecord(value, life) {
    if (
      !value ||
      !uuid.test(value.life) ||
      (life && value.life !== life) ||
      typeof value.name !== "string" ||
      typeof value.directory !== "string" ||
      !value.directory ||
      !Number.isSafeInteger(value.snapshot_at_ms) ||
      !Number.isSafeInteger(value.revision) ||
      (value.personality_rooms !== undefined &&
        (!Number.isSafeInteger(value.personality_rooms) || value.personality_rooms < 0)) ||
      value.current !== (value.life === host) ||
      typeof value.shadow !== "boolean" ||
      (!life && !["restored", "advanced", "preserved"].includes(value.disposition))
    )
      throw new Error(
        uiText(
          "管理台未返回可辨认的恢复结果。",
          "The console returned an invalid restore result.",
        ),
      );
    return value;
  }
  function showDetails(details, record) {
    details.replaceChildren();
    details.hidden = false;
    const values = [
      [
        uiText("主体", "Life"),
        record.name +
          (record.current ? uiText(" · 当前主体", " · Current Life") : "") +
          (record.shadow ? uiText(" · 离线影子", " · Offline shadow") : ""),
      ],
      ["LifeId", record.life],
      [uiText("本机目录", "Local folder"), record.directory],
      [
        uiText("快照时间", "Snapshot time"),
        new Date(record.snapshot_at_ms).toLocaleString(uiLocale(), {
          hour12: false,
          timeZoneName: "short",
        }),
      ],
      [uiText("账本修订", "Ledger revision"), String(record.revision)],
    ];
    for (const [label, value] of values) details.append(el("dt", label), el("dd", value));
    if (record.personality_rooms !== undefined) {
      const notice = $("life-archive-continuation");
      notice.hidden = false;
      notice.textContent = record.personality_rooms
        ? uiText(
            "该主体有一条可延续的 Ethos5M 人格时间线，来源涉及 ",
            "You can resume this Life’s Ethos5M timeline. It draws on ",
          ) +
          record.personality_rooms +
          uiText(
            " 个会话。启动恢复后的主体，在「模型服务」绑定外部模型，再选择「启用 Ethos5M」并确认延续一次即可。",
            (record.personality_rooms === 1 ? " chat." : " chats.") +
              " Start the restored Life, connect an external model under Models, then select “Enable Ethos5M” and confirm once to resume.",
          )
        : uiText(
            "当前主体没有待延续的 Ethos5M 人格记录。",
            "This Life has no pending Ethos5M history to resume.",
          );
    }
  }
  function showResult(record) {
    const descriptions = {
      restored: [
        uiText("主体已恢复", "Life restored"),
        uiText(
          "已保存到独立目录，当前主体保持不变。",
          "Saved to a separate folder. The current Life is unchanged.",
        ),
      ],
      advanced: [
        uiText("已从较新档案更新", "Updated from a newer archive"),
        uiText(
          "已将同源的新快照写入本机恢复副本。",
          "The local copy now uses the newer snapshot from the same source.",
        ),
      ],
      preserved: [
        uiText("已保留本机状态", "Local state preserved"),
        uiText(
          "未覆盖已有账本，下方显示本机的快照。",
          "The existing ledger is unchanged. The local snapshot appears below.",
        ),
      ],
    };
    const [heading, text] = record
      ? descriptions[record.disposition]
      : [
          uiText("最近查看的主体", "Last Life viewed"),
          uiText(
            "以下资料来自本机的最新快照。",
            "These records come from the latest local snapshot.",
          ),
        ];
    const title = el("h2", heading);
    title.id = "life-archive-result-title";
    title.tabIndex = -1;
    const details = el("dl", undefined, "archive-origin");
    details.hidden = true;
    const continuation = el("p");
    continuation.id = "life-archive-continuation";
    continuation.hidden = true;
    const history = el("div", undefined, "life-archive-history");
    replace("life-archive-result", title, el("p", text), details, continuation, history);
    if (record) {
      showDetails(details, record);
      title.focus();
    }
    void showHistory(restored, details, history);
  }
  async function showHistory(life, details, target) {
    const n = generation,
      s = ++selection;
    const valid = () => visible(n) && s === selection && target.isConnected;
    const route = base + "/restored/" + encodeURIComponent(life);
    target.replaceChildren(
      el("p", uiText("正在读取本机会话…", "Loading local chats…"), "meta"),
    );
    try {
      const data = await api(route);
      if (!valid()) return;
      if (!Array.isArray(data.rooms))
        throw new Error(
          uiText(
            "会话摘要与所选主体不符。",
            "The chat summary does not match the selected Life.",
          ),
        );
      showDetails(details, resultRecord(data, life));
      const rooms = data.rooms;
      const title = el("h3", uiText("会话资料", "Chat records"));
      const total = (field) => rooms.reduce((sum, r) => sum + r[field], 0);
      const counts = (messages, items) =>
        [
          messages + uiText(" 条消息", messages === 1 ? " message" : " messages"),
          items + uiText(" 条资料", items === 1 ? " item" : " items"),
        ].join(" · ");
      target.replaceChildren(
        title,
        el(
          "p",
          rooms.length +
            uiText(" 个会话 · ", rooms.length === 1 ? " chat · " : " chats · ") +
            counts(total("messages"), total("items")),
        ),
      );
      if (!rooms.length) return;
      const select = el("select"),
        label = el("label", uiText("选择会话", "Choose a chat")),
        scope = el("p", "", "meta"),
        contents = el("div", undefined, "life-archive-catalog");
      const placeholder = el(
        "option",
        uiText("选择会话查看资料", "Choose a chat to view its records"),
      );
      placeholder.value = "";
      select.id = "life-archive-room";
      label.htmlFor = select.id;
      scope.setAttribute("role", "status");
      select.append(placeholder);
      for (const r of rooms) {
        const option = el(
          "option",
          [
            r.scope.conversation,
            r.scope.topic,
            r.scope.audience === "group"
              ? uiText("群聊", "Group chat")
              : uiText("私聊", "Direct chat"),
            r.scope.platform + " / " + r.scope.account,
          ]
            .filter(Boolean)
            .join(" · "),
        );
        option.value = r.id;
        select.append(option);
      }
      let requestNumber = 0;
      select.onchange = async () => {
        const id = select.value,
          ticket = ++requestNumber;
        contents.replaceChildren();
        scope.textContent = "";
        if (!id || !valid()) return;
        const room = rooms.find((r) => r.id === id);
        if (!room) return;
        scope.textContent = uiText("正在读取目录…", "Loading the catalog…");
        try {
          const data = await api(route + "/rooms/" + encodeURIComponent(id) + "/catalog");
          if (!valid() || ticket !== requestNumber) return;
          if (!Array.isArray(data.items))
            throw new Error(
              uiText("管理台未返回会话目录。", "The console did not return a chat catalog."),
            );
          scope.textContent =
            uiText("本会话 · ", "This chat · ") + counts(room.messages, data.items.length);
          contents.replaceChildren();
          if (!data.items.length)
            contents.append(
              el(
                "p",
                uiText(
                  "此会话暂无可查目录资料。",
                  "This chat has no catalog entries to display.",
                ),
                "meta",
              ),
            );
          for (const item of data.items) {
            const row = el("article", undefined, "archive-room");
            row.append(
              el("small", (types[item.kind] || item.kind) + " · v" + item.version),
              el("strong", item.label),
            );
            if (item.detail && item.detail !== item.label) row.append(el("p", item.detail));
            contents.append(row);
          }
        } catch (e) {
          if (valid() && ticket === requestNumber) {
            scope.textContent = uiText("会话资料读取失败。", "Could not load chat records.");
            contents.replaceChildren(el("p", uiError(e.message), "feedback"));
          }
        }
      };
      target.append(label, select, scope, contents);
    } catch (e) {
      if (valid())
        target.replaceChildren(
          el(
            "p",
            uiText("会话摘要读取失败。", "Could not load the chat summary. ") +
              uiError(e.message),
            "feedback",
          ),
          button(uiText("重新读取会话", "Reload chats"), () => {
            if (valid()) showHistory(life, details, target);
          }),
        );
    }
  }

  function showPanel(backup) {
    if (!validSession(generation) || !shown || (!backup && (pending || store.continuity))) return;
    personaTab.setAttribute("aria-pressed", String(!backup));
    backupTab.setAttribute("aria-pressed", String(backup));
    $("life-persona").hidden = backup;
    $("life-backup").hidden = !backup;
    if (!backup) window.lifePersona.open();
    else if (restored && !store.continuity && !pending && !$("life-archive-result").firstChild)
      showResult();
  }
  personaTab.onclick = () => showPanel(false);
  backupTab.onclick = () => showPanel(true);

  function open() {
    if ($("workspace").hidden || store.view !== "life-archive" || page.hidden) return;
    if (!validSession(generation)) clearSession();
    if (shown) return;
    shown = true;
    host = $("life-id").textContent;
    operator = $("operator").textContent;
    $("life-archive-identity").textContent = $("life-name").textContent + " · " + host;
    $("life-archive-import").hidden = !!store.continuity;
    $("life-archive-option").hidden = !!store.continuity;
    includePersonality.checked = false;
    if (!pending) note("");
    controls();
    $("life-archive-title").focus();
    $("life-archive-nav").hidden = !!store.continuity;
    showPanel(!!store.continuity || pending || !!restored);
  }
  download.onclick = async () => {
    if (pending || $("life-backup").hidden || !visible(generation)) return;
    const n = generation,
      include = includePersonality.checked && !store.continuity;
    pending = true;
    controls();
    note(uiText("正在生成当前主体的档案…", "Creating a Life archive…"));
    try {
      const response = await request(base + "/export" + (include ? "?personality=true" : ""));
      const type = (response.headers.get("content-type") || "").split(";")[0].trim();
      const disposition = response.headers.get("content-disposition") || "";
      const owner = disposition.match(
        /^attachment\s*;\s*filename\s*=\s*("?)aionema-([a-f\d-]{36})\.lifebundle\1$/i,
      )?.[2];
      if (
        response.status !== 200 ||
        type !== "application/octet-stream" ||
        owner?.toLowerCase() !== host?.toLowerCase()
      )
        throw new Error(
          uiText(
            "服务返回的内容不是可下载的生命档案。",
            "The service did not return a downloadable Life archive.",
          ),
        );
      const data = await response.blob();
      if (!visible(n)) return;
      if (!data.size)
        throw new Error(
          uiText("管理台返回了空档案。", "The console returned an empty archive."),
        );
      const url = URL.createObjectURL(data),
        link = el("a");
      link.href = url;
      const version = store.version ? "-" + store.version : "";
      link.download = "aionema-" + host + version + ".lifebundle";
      link.click();
      includePersonality.checked = false;
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      note(uiText("已将档案交给浏览器下载。", "Your browser will download the archive."));
    } catch (e) {
      if (visible(n)) note(uiError(e.message), true);
    } finally {
      if (validSession(n)) {
        pending = false;
        controls();
      }
    }
  };
  file.onchange = () => {
    if ($("life-backup").hidden || !visible(generation) || store.continuity || pending) return;
    const chosen = file.files[0];
    if (chosen) {
      selection++;
      replace("life-archive-result");
    }
    const error = chosen && fileError(chosen);
    note(error || "", !!error);
    controls();
  };
  $("life-archive-form").onsubmit = async (e) => {
    e.preventDefault();
    const chosen = file.files[0];
    if (pending || $("life-backup").hidden || !chosen || fileError(chosen) || store.continuity || !visible(generation))
      return;
    const n = generation;
    selection++;
    restored = null;
    replace("life-archive-result");
    pending = true;
    controls();
    note(uiText("正在恢复档案到本机…", "Restoring the archive locally…"));
    try {
      const response = await request(base + "/restore", "POST", chosen);
      let value;
      try {
        value = await response.json();
      } catch {
        throw new Error(
          uiText(
            "管理台未返回可辨认的恢复结果。",
            "The console returned an invalid restore result.",
          ),
        );
      }
      const record = resultRecord(value);
      if (!validSession(n)) return;
      restored = record.life;
      file.value = "";
      if (visible(n)) {
        note("");
        showResult(record);
      }
    } catch (err) {
      if (visible(n))
        note(
          uiText("无法确认恢复结果。", "Could not confirm the restore. ") +
            uiError(err.message),
          true,
        );
    } finally {
      if (validSession(n)) {
        pending = false;
        controls();
      }
    }
  };
  return { open, close, reset: clearSession };
})();
