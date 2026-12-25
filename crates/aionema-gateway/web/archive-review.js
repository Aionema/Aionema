"use strict";

(() => {
  const dialog = $("archive-review-dialog");
  const names = {
    pending_review: uiText("待核实", "Pending review"),
    imported: uiText("已导入", "Imported"),
    verified: uiText("已核实", "Verified"),
    revoked: uiText("已撤销", "Revoked"),
  };
  let roomId = null,
    offset = 0,
    sequence = 0;
  let rowToFocus = null;
  const active = (n) =>
    dialog.open && store.room === roomId && n === sequence && !$("workspace").hidden;
  const path = () => "/api/rooms/" + encodeURIComponent(roomId) + "/archive-reviews";
  const setStatus = (s) => {
    $("archive-review-status").textContent = s;
  };
  const time = (ms) => new Date(ms).toLocaleString(uiLocale(), { hour12: false });
  function reset() {
    sequence++;
    roomId = null;
    offset = 0;
    rowToFocus = null;
    replace("archive-review-list");
    replace("archive-review-pages");
    replace("archive-review-item");
    $("archive-review-index").hidden = false;
    $("archive-review-item").hidden = true;
    $("archive-review-filter").value = "pending_review";
    $("archive-review-room").textContent = "";
    setStatus("");
  }
  function recordName(v) {
    return uiText("原记录 ", "Source record ") + v.source_key;
  }
  function historyRow(item) {
    const row = el("article", undefined, "archive-review-row archive-history-entry");
    row.dataset.event = item.event;
    const chat = item.category === "legacy-message";
    const title = chat
      ? [item.sender, item.direction === "outbound" ? uiText("原机器人", "Previous bot") : null,
         item.timestamp, item.review ? names[item.review] : null]
      : [archiveKind(item.category), item.persona?.name];
    row.append(el("strong", title.filter(Boolean).join(" · ")));
    if (item.persona) {
      const fields = [
        [uiText("人设", "Description"), item.persona.description],
        [uiText("行为", "Behavior"), item.persona.behavior],
        [uiText("表达", "Style"), item.persona.style],
        [uiText("群聊", "Group chats"), item.persona.group_guidance],
        [uiText("私聊", "Direct chats"), item.persona.direct_guidance],
        [uiText("其他表达", "Alternatives"), item.persona.alternatives?.join("\n")],
      ];
      for (const [label, value] of fields)
        if (value) row.append(el("span", label, "meta"), el("div", value, "detail-text"));
    } else if (item.text) row.append(el("div", item.text, "detail-text"));
    if (item.processed) {
      const details = el("details");
      details.append(el("summary", uiText("MaiBot 显示文本", "MaiBot display text")),
        el("div", item.processed, "detail-text"));
      row.append(details);
    }
    for (const m of item.media) {
      const resource = el("div", undefined, "archive-resource");
      if (chat) resource.append(el("span", [archiveKind(m.category), m.description].filter(Boolean).join(" · "), "meta"));
      if (m.has_file) resource.append(originalLink(m.room, m.event, m.status === "thumbnail_only"));
      else resource.append(el("span", uiText("备份缺少原件", "Original missing from backup"), "meta"));
      row.append(resource);
    }
    if (item.unlinked || (item.resource_status && !item.media.length))
      row.append(el("span", uiText("没有可用的媒体附件", "Media attachment unavailable"), "meta"));
    if (item.review)
      row.append(button(uiText("查看核实记录", "Review receipt"), () => showItem(item.event), "quiet"));
    return row;
  }
  async function showList(focus = false) {
    const n = ++sequence,
      filter = $("archive-review-filter").value;
    const history = filter === "history";
    $("archive-review-title").textContent = history
      ? uiText("导入记录", "Imported history")
      : store.continuity
      ? uiText("收件记录", "Receipt history")
      : uiText("旧档核实", "Review archived messages");
    $("archive-review-index").hidden = false;
    $("archive-review-item").hidden = true;
    replace("archive-review-item");
    replace("archive-review-list");
    replace("archive-review-pages");
    setStatus(uiText("正在读取本会话的旧档目录…", "Loading archived messages for this chat…"));
    try {
      const result = await api(
        history
          ? "/api/rooms/" + encodeURIComponent(roomId) + "/archive-history?offset=" + offset
          : path() + "?" + new URLSearchParams({ status: filter, offset: String(offset) }),
      );
      if (!active(n)) return;
      const rows = result.items.map((v) => {
        if (history) return historyRow(v);
        const b = button("", () => showItem(v.event), "archive-review-row");
        b.dataset.event = v.event;
        b.append(
          el("strong", recordName(v)),
          el(
            "span",
            [v.namespace, v.actor, v.source_time_ms == null ? null : time(v.source_time_ms)]
              .filter(Boolean)
              .join(" · "),
            "meta",
          ),
        );
        return b;
      });
      if (!rows.length)
        rows.push(
          el(
            "p",
            uiText(
              history ? "本会话没有导入记录。" : "本会话没有" + names[filter] + "的旧消息。",
              "No archived messages in this chat match the selected status.",
            ),
            "hint",
          ),
        );
      replace("archive-review-list", ...rows);
      const pages = [];
      if (offset > 0)
        pages.push(
          button(uiText("上一页", "Previous"), () => {
            offset = Math.max(0, offset - 25);
            showList(true);
          }),
        );
      if (result.has_more)
        pages.push(
          button(uiText("下一页", "Next"), () => {
            offset += result.items.length;
            showList(true);
          }),
        );
      replace("archive-review-pages", ...pages);
      setStatus(
        result.items.length
          ? uiText(
              `显示第 ${offset + 1} 至 ${offset + result.items.length} 条`,
              `Showing ${offset + 1}–${offset + result.items.length}`,
            )
          : "",
      );
      if (focus) {
        const previous = rows.find((b) => b.dataset.event === rowToFocus);
        (previous || $("archive-review-filter")).focus();
      }
    } catch (e) {
      if (active(n)) setStatus(uiError(e.message));
    }
  }
  function showHistory(history) {
    const group = el("details");
    group.append(el("summary", uiText("核实记录 · ", "Review history · ") + history.length));
    for (const h of [...history].reverse()) {
      const row = el("div", undefined, "evidence");
      row.append(
        el(
          "strong",
          (h.action === "verify"
            ? uiText("核实收件", "Receipt verified")
            : uiText("撤销核实", "Verification revoked")) +
            " · " +
            h.operator,
        ),
        el("p", h.reason, "detail-text"),
        el("p", time(h.at) + " · v" + h.version, "meta"),
        el("small", h.receipt, "archive-ref"),
      );
      group.append(row);
    }
    return group;
  }
  function showSource(source) {
    const d = el("details");
    d.append(el("summary", uiText("查看旧档来源", "View source details")));
    const info = el("dl", undefined, "archive-origin");
    for (const [label, value] of [
      [uiText("来源实例", "Source instance"), source.namespace],
      [uiText("原记录 ID", "Source record ID"), source.key],
      [uiText("原发送者", "Original sender"), source.actor],
      [uiText("原始时间", "Original time"), source.at == null ? null : time(source.at)],
      [uiText("来源文件 SHA-256", "Source file SHA-256"), source.sha256.join(", ")],
    ])
      if (value) info.append(el("dt", label), el("dd", value));
    d.append(info);
    if (source.original && Object.keys(source.original).length)
      d.append(el("pre", JSON.stringify(source.original, null, 2), "archive-metadata"));
    return d;
  }
  async function showItem(event) {
    const n = ++sequence;
    rowToFocus = event;
    $("archive-review-index").hidden = true;
    $("archive-review-item").hidden = false;
    $("archive-review-title").textContent = store.continuity
      ? uiText("旧消息原文", "Original message")
      : uiText("检查旧消息", "Review archived message");
    $("archive-review-title").focus();
    replace("archive-review-item");
    setStatus(uiText("正在读取原文与来源…", "Loading the original message and its source…"));
    try {
      const x = await api(path() + "/item?" + new URLSearchParams({ event }));
      if (!active(n)) return;
      const r = x.review,
        verified = r.status === "verified" || r.status === "imported",
        action = verified ? "revoke" : "verify";
      const head = el("div", undefined, "archive-heading");
      head.append(el("strong", recordName(r)), el("span", names[r.status], "kind"));
      const raw = el("blockquote", x.source.text, "archive-text");
      if (store.continuity) {
        replace(
          "archive-review-item",
          head,
          raw,
          showSource(x.source),
          ...(x.history.length ? [showHistory(x.history)] : []),
          button(uiText("返回列表", "Back to list"), () => showList(true)),
        );
        setStatus(
          verified
            ? uiText("原档已核实收件。", "Receipt verified.")
            : r.status === "pending_review"
              ? uiText("原档的收件经过仍待核实。", "Receipt is pending review.")
              : uiText("原档的收件核实已撤销。", "Receipt verification revoked."),
        );
        return;
      }
      const form = el("form", undefined, "fields");
      const label = el(
        "label",
        verified
          ? uiText("撤销原因", "Reason for revoking")
          : uiText("核实依据", "Evidence of receipt"),
      );
      const reason = el("textarea");
      reason.rows = 2;
      reason.maxLength = 500;
      reason.required = true;
      reason.placeholder = verified
        ? uiText("说明为何撤回这次收件核实", "Explain why you are revoking this verification")
        : uiText(
            "说明如何确认原机器人收到这条消息",
            "How did you confirm that the original bot received this message?",
          );
      label.append(reason);
      const help = el(
        "p",
        verified
          ? uiText(
              "撤销会停止在回答中使用这条旧消息，原件与核实记录仍可在这里查阅。",
              "Revoking verification excludes this message from future replies. You can still view the original and the review history here.",
            )
          : uiText(
              "核实只确认旧机器人收到了这条消息。它的内容会以有出处的说法进入本会话。",
              "Verification confirms that the original bot received this message. This chat can cite it as a claim from the original sender.",
            ),
        "meta",
      );
      const controls = el("div", undefined, "intake-actions");
      const submit = el(
        "button",
        verified
          ? uiText("撤销核实并停止引用", "Revoke and stop citing")
          : uiText("核实收件并允许引用", "Verify receipt and allow citations"),
        "primary",
      );
      submit.type = "submit";
      controls.append(
        button(uiText("返回列表", "Back to list"), () => showList(true)),
        submit,
      );
      form.append(label, help, controls);
      form.onsubmit = async (e) => {
        e.preventDefault();
        if (!active(n) || submit.disabled) return;
        if (!reason.value.trim()) {
          setStatus(
            uiText(
              "请填写核实依据或撤销原因。",
              "Enter evidence of receipt or a reason for revoking verification.",
            ),
          );
          reason.focus();
          return;
        }
        submit.disabled = true;
        try {
          const saved = await api(path() + "/item", "POST", {
            event: r.event,
            version: r.version,
            action,
            reason: reason.value.trim(),
            ticket: x.ticket,
          });
          if (!active(n)) return;
          $("archive-review-title").textContent = verified
            ? uiText("已撤销核实", "Verification revoked")
            : uiText("已核实收件", "Receipt verified");
          $("archive-review-title").focus();
          const done = el("div", undefined, "intake-actions");
          done.append(
            button(uiText("返回列表", "Back to list"), () => showList(true)),
            button(uiText("查看本会话资料", "View this chat’s records"), async () => {
              dialog.close();
              $("kind").value = "";
              $("search").value = "";
              navigate("library");
              await reload();
            }),
          );
          replace(
            "archive-review-item",
            el(
              "p",
              verified
                ? uiText(
                    "原文已退出本会话的回答依据。",
                    "Replies in this chat will no longer cite the original message.",
                  )
                : x.source.original?.received_at
                  ? uiText(
                      "本会话可以引用这条旧档。管理员核实时间与旧平台所记时间分别保留。",
                      "This chat can now cite the message. The review time and original receipt time are recorded separately.",
                    )
                  : uiText(
                      "本会话可以引用这条旧档。已记录管理员核实时间，旧平台的收件时间仍未知。",
                      "This chat can now cite the message. The review time is recorded. The original receipt time is unknown.",
                    ),
            ),
            showHistory(saved.history),
            done,
          );
          setStatus("");
          await reload();
        } catch (error) {
          if (active(n)) {
            setStatus(uiError(error.message));
            controls.replaceChildren(
              button(uiText("重新查看当前记录", "Reload this record"), () => showItem(event)),
              button(uiText("返回列表", "Back to list"), () => showList(true)),
            );
          }
        }
      };
      replace(
        "archive-review-item",
        head,
        raw,
        showSource(x.source),
        ...(x.history.length ? [showHistory(x.history)] : []),
        form,
      );
      setStatus("");
    } catch (e) {
      if (active(n)) {
        setStatus(uiError(e.message));
        replace(
          "archive-review-item",
          button(uiText("返回列表", "Back to list"), () => showList(true)),
        );
      }
    }
  }
  function openArchive(mode) {
    if (store.research) return;
    const room = store.rooms.find((r) => r.id === store.room);
    if (!room) return;
    reset();
    roomId = room.id;
    $("archive-review-filter").value = mode;
    $("archive-review-filter").hidden = !store.continuity;
    document.querySelector('label[for="archive-review-filter"]').hidden = !store.continuity;
    $("archive-review-room").textContent = roomLabel(room);
    dialog.showModal();
    showList();
  }
  $("archive-review-open").onclick = () => openArchive(store.continuity ? "pending_review" : "history");
  $("chat-history").onclick = () => {
    $("chat-extras").open = false;
    openArchive("history");
  };
  $("archive-review-filter").onchange = () => {
    offset = 0;
    rowToFocus = null;
    showList();
  };
  dialog.addEventListener("close", reset);
})();
