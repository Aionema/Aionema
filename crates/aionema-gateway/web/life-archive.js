"use strict";

(() => {
  const base = "/api/life-archive",
    limit = 32 * 1024 * 1024,
    dialog = $("life-archive-dialog"),
    file = $("life-archive-file"),
    restore = $("life-archive-restore"),
    download = $("life-archive-export"),
    includePersonality = $("life-archive-personality"),
    message = $("life-archive-status");
  const uuid = /^[a-f\d]{8}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{12}$/i;
  let generation = 0,
    selection = 0,
    pending = false,
    restored = null,
    host = null;

  function note(text, error = false) {
    message.textContent = text;
    message.classList.toggle("archive-error", error);
    if (error && dialog.open) message.scrollIntoView({ block: "nearest" });
  }
  function fileError(chosen) {
    if (!chosen.size) return "文件为空，请选择完整的 .lifebundle 档案。";
    if (chosen.size > limit) return "文件超过 32 MiB，请用本机命令行恢复。";
    return "";
  }
  function controls() {
    download.disabled = pending;
    includePersonality.disabled = pending || !!store.continuity;
    file.disabled = pending || !!store.continuity;
    restore.disabled =
      file.disabled || !file.files[0] || !!fileError(file.files[0]);
  }
  function validSession(n) {
    return (
      n === generation &&
      host === $("life-id").textContent &&
      !$("workspace").hidden
    );
  }
  function visible(n) {
    return validSession(n) && dialog.open;
  }
  function clearSession() {
    generation++;
    selection++;
    host = restored = null;
    pending = false;
    includePersonality.checked = false;
    file.value = "";
    note("");
    replace("life-archive-result");
    $("life-archive-identity").textContent = "";
    controls();
  }
  document.addEventListener("aionema-session-ended", clearSession);
  dialog.addEventListener("close", () => {
    if (dialog.open) return;
    selection++;
    file.value = "";
    includePersonality.checked = false;
    replace("life-archive-result");
    controls();
  });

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
        (!Number.isSafeInteger(value.personality_rooms) ||
          value.personality_rooms < 0)) ||
      value.current !== (value.life === host) ||
      typeof value.shadow !== "boolean" ||
      (!life &&
        !["restored", "advanced", "preserved"].includes(value.disposition))
    )
      throw new Error("管理台未返回可辨认的恢复结果。");
    return value;
  }
  function showDetails(details, record) {
    details.replaceChildren();
    details.hidden = false;
    const values = [
      [
        "主体",
        record.name +
          (record.current ? " · 当前主体" : "") +
          (record.shadow ? " · 离线影子" : ""),
      ],
      ["LifeId", record.life],
      ["本机目录", record.directory],
      [
        "快照时间",
        new Date(record.snapshot_at_ms).toLocaleString("zh-CN", {
          hour12: false,
          timeZoneName: "short",
        }),
      ],
      ["账本修订", String(record.revision)],
    ];
    for (const [label, value] of values)
      details.append(el("dt", label), el("dd", value));
    if (record.personality_rooms !== undefined) {
      const notice = $("life-archive-continuation");
      notice.hidden = false;
      notice.textContent = record.personality_rooms
        ? "该主体有一条可延续的 Ethos5M 人格时间线，来源涉及 " +
          record.personality_rooms +
          " 个会话。启动恢复后的主体，在「模型服务」绑定外部模型，再选择「启用 Ethos5M」并确认延续一次即可。"
        : "当前主体没有待延续的 Ethos5M 人格记录。";
    }
  }
  function showResult(record) {
    const descriptions = {
      restored: ["主体已恢复", "已保存到独立目录，当前主体保持不变。"],
      advanced: ["已从较新档案更新", "已将同源的新快照写入本机恢复副本。"],
      preserved: ["已保留本机状态", "未覆盖已有账本，下方显示本机的快照。"],
    };
    const [heading, text] = record
      ? descriptions[record.disposition]
      : ["最近查看的主体", "以下资料来自本机的最新快照。"];
    const title = el("h3", heading);
    title.tabIndex = -1;
    const details = el("dl", undefined, "archive-origin");
    details.hidden = true;
    const continuation = el("p");
    continuation.id = "life-archive-continuation";
    continuation.hidden = true;
    const history = el("div", undefined, "life-archive-history");
    replace(
      "life-archive-result",
      title,
      el("p", text),
      details,
      continuation,
      history,
    );
    if (record) {
      showDetails(details, record);
      dialog.scrollTop = 0;
      title.focus({ preventScroll: true });
    }
    void showHistory(restored, details, history);
  }
  async function showHistory(life, details, target) {
    const n = generation,
      s = ++selection;
    const valid = () => visible(n) && s === selection && target.isConnected;
    const route = base + "/restored/" + encodeURIComponent(life);
    target.replaceChildren(el("p", "正在读取本机会话…", "meta"));
    try {
      const data = await api(route);
      if (!valid()) return;
      if (!Array.isArray(data.rooms))
        throw new Error("会话摘要与所选主体不符。");
      showDetails(details, resultRecord(data, life));
      const rooms = data.rooms;
      const title = el("h4", "会话资料");
      const total = (field) => rooms.reduce((sum, r) => sum + r[field], 0);
      target.replaceChildren(
        title,
        el(
          "p",
          rooms.length +
            " 个会话 · " +
            total("messages") +
            " 条消息 · " +
            total("items") +
            " 条资料",
        ),
      );
      if (!rooms.length) return;
      const select = el("select"),
        label = el("label", "选择会话", "sr"),
        scope = el("p", "", "meta"),
        contents = el("div", undefined, "life-archive-catalog");
      const placeholder = el("option", "选择会话查看资料");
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
            r.scope.audience === "group" ? "群聊" : "私聊",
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
        if (!id) return;
        const room = rooms.find((r) => r.id === id);
        scope.textContent = "正在读取目录…";
        try {
          const data = await api(
            route + "/rooms/" + encodeURIComponent(id) + "/catalog",
          );
          if (!valid() || ticket !== requestNumber) return;
          if (!Array.isArray(data.items))
            throw new Error("管理台未返回会话目录。");
          scope.textContent =
            "本会话 · " +
            room.messages +
            " 条消息 · " +
            data.items.length +
            " 条资料";
          contents.replaceChildren();
          if (!data.items.length)
            contents.append(el("p", "此会话暂无可查目录资料。", "meta"));
          for (const item of data.items) {
            const row = el("article", undefined, "archive-room");
            row.append(
              el(
                "small",
                (types[item.kind] || item.kind) + " · v" + item.version,
              ),
              el("strong", item.label),
            );
            if (item.detail && item.detail !== item.label)
              row.append(el("p", item.detail));
            contents.append(row);
          }
        } catch (e) {
          if (valid() && ticket === requestNumber) {
            scope.textContent = "会话资料读取失败。";
            contents.replaceChildren(el("p", e.message, "feedback"));
          }
        }
      };
      target.append(label, select, scope, contents);
    } catch (e) {
      if (valid())
        target.replaceChildren(
          el("p", "会话摘要读取失败。" + e.message, "feedback"),
          button("重新读取会话", () => showHistory(life, details, target)),
        );
    }
  }

  $("life-archive-open").onclick = () => {
    if ($("workspace").hidden) return;
    if (host !== $("life-id").textContent) clearSession();
    host = $("life-id").textContent;
    $("life-archive-identity").textContent =
      $("life-name").textContent + " · " + host;
    $("life-archive-import").hidden = !!store.continuity;
    $("life-archive-option").hidden = !!store.continuity;
    includePersonality.checked = false;
    if (!pending) note("");
    controls();
    dialog.showModal();
    dialog.scrollTop = 0;
    $("life-archive-title").focus();
    if (restored && !store.continuity) showResult();
  };
  download.onclick = async () => {
    if (pending || $("workspace").hidden) return;
    const n = generation,
      include = includePersonality.checked && !store.continuity;
    pending = true;
    controls();
    note("正在生成当前主体的档案…");
    try {
      const response = await request(
        base + "/export" + (include ? "?personality=true" : ""),
      );
      const type = (response.headers.get("content-type") || "")
        .split(";")[0]
        .trim();
      const disposition = response.headers.get("content-disposition") || "";
      const owner = disposition.match(
        /^attachment\s*;\s*filename\s*=\s*("?)aionema-([a-f\d-]{36})\.lifebundle\1$/i,
      )?.[2];
      if (
        response.status !== 200 ||
        type !== "application/octet-stream" ||
        owner?.toLowerCase() !== host?.toLowerCase()
      )
        throw new Error("服务返回的内容不是可下载的生命档案。");
      const data = await response.blob();
      if (!visible(n)) return;
      if (!data.size) throw new Error("管理台返回了空档案。");
      const url = URL.createObjectURL(data),
        link = el("a");
      link.href = url;
      const version = store.version ? "-" + store.version : "";
      link.download = "aionema-" + host + version + ".lifebundle";
      link.click();
      includePersonality.checked = false;
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      note("已将档案交给浏览器下载。");
    } catch (e) {
      if (visible(n)) note(e.message, true);
    } finally {
      if (validSession(n)) {
        pending = false;
        controls();
      }
    }
  };
  file.onchange = () => {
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
    if (
      pending ||
      !chosen ||
      fileError(chosen) ||
      store.continuity ||
      $("workspace").hidden
    )
      return;
    const n = generation;
    selection++;
    restored = null;
    replace("life-archive-result");
    pending = true;
    controls();
    note("正在恢复档案到本机…");
    try {
      const response = await request(base + "/restore", "POST", chosen);
      let value;
      try {
        value = await response.json();
      } catch {
        throw new Error("管理台未返回可辨认的恢复结果。");
      }
      const record = resultRecord(value);
      if (!validSession(n)) return;
      restored = record.life;
      file.value = "";
      if (dialog.open) {
        note("");
        showResult(record);
      }
    } catch (err) {
      if (visible(n)) note("无法确认恢复结果。" + err.message, true);
    } finally {
      if (validSession(n)) {
        pending = false;
        controls();
      }
    }
  };
})();
