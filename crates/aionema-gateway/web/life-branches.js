"use strict";

// Independent lives have their own LifeId. This dialog never addresses a research branch.
(() => {
  const dialog = $("life-branches-dialog"),
    open = $("life-branches-open"),
    name = $("branch-name"),
    input = $("branch-message"),
    origin = $("branch-personality"),
    birth = origin.querySelector('[value="birth"]'),
    fork = origin.querySelector('[value="branch"]'),
    effect = $("branch-personality-note"),
    readout = $("branch-personality-readout"),
    readingStatus = $("branch-personality-status"),
    refresh = $("branch-personality-refresh"),
    status = $("branch-status"),
    panels = ["branch-home", "branch-form", "branch-review", "branch-view"];
  let session = null,
    reading = null;

  function active(s) {
    return (
      s &&
      session === s &&
      dialog.open &&
      store.room === s.room.id &&
      s.parent === $("life-id").textContent &&
      !$("workspace").hidden
    );
  }
  function sameScope(s, scope) {
    return ["platform", "account", "audience", "conversation", "topic"].every(
      (key) => scope?.[key] === s.room.scope[key],
    );
  }
  function note(text, error = false) {
    status.textContent = text;
    status.classList.toggle("feedback", error);
    if (error) status.focus();
  }
  function show(panel, focus) {
    for (const id of panels) $(id).hidden = id !== panel;
    if (panel) note("");
    if (focus) {
      dialog.scrollTop = 0;
      $(focus).focus({ preventScroll: true });
    }
  }
  function clear() {
    clearReadout();
    readout.hidden = true;
    origin.value = "structured";
    birth.disabled = fork.disabled = true;
    effect.classList.remove("incomplete");
    for (const id of [
      "branch-list",
      "branch-sources",
      "branch-preview-content",
      "branch-review-title",
      "branch-origin",
      "branch-view-title",
      "branch-child-title",
      "branch-parent-title",
      "branch-child-id",
      "branch-parent-id",
      "branch-child-feed",
      "branch-parent-feed",
      "branch-count",
      "branch-personality-note",
      "branch-personality-origin",
    ])
      replace(id);
    name.value = input.value = "";
    show(null);
  }
  function end() {
    session = null;
    clear();
    note("");
    replace("branch-room");
  }
  dialog.addEventListener("close", () => {
    if (!dialog.open) end();
  });
  document.addEventListener("aionema-session-ended", end);
  window.addEventListener("pagehide", () => {
    dialog.close();
    end();
  });

  function lock(busy) {
    for (const node of dialog.querySelectorAll(
      "button:not(.dialog-close button), input, textarea, select",
    ))
      node.disabled = busy;
    if (!busy && !$("branch-form").hidden) count();
    dialog.setAttribute("aria-busy", String(busy));
  }
  async function run(label, action) {
    const s = session;
    if (!s || s.busy || !active(s)) return;
    clearReadout();
    s.busy = true;
    lock(true);
    note(label);
    try {
      await action(s);
    } catch (e) {
      if (!active(s)) return;
      // Do not keep material or a confirmation receipt from a stale or revoked view.
      clear();
      s.data = s.preview = s.view = null;
      note(
        e.status === 409
          ? uiText(
              "主线或分支资料已变化，请重新读取后再操作。",
              "The mainline or branch records have changed. Refresh to continue.",
            )
          : uiError(e.message),
        true,
      );
    } finally {
      if (active(s)) {
        s.busy = false;
        lock(false);
      }
    }
  }
  function childPath(s, life) {
    return s.base + "/" + encodeURIComponent(life);
  }
  function personalityName(info) {
    if (!info) return uiText("结构化人格", "Structured personality");
    return info.mode === "birth" ? birth.text : fork.text;
  }
  function personalityImpact(info) {
    if (!info)
      return uiText(
        "使用结构化人格，不继承父主体的神经状态。",
        "The child uses a structured personality and inherits no neural state from the parent.",
      );
    const source =
      info.mode === "birth"
        ? uiText(
            "从初态开始，只用子生命自己的新消息更新人格。",
            "The child starts from the initial state. Only its new messages update its personality.",
          )
        : uiText("按顺序延续父检查点的全部 ", "The child replays ") +
          info.inherited +
          uiText(
            " 条获准观察，再随子生命的新消息更新。",
            (info.inherited === 1 ? " authorized observation" : " authorized observations") +
              " from the parent checkpoint in order. New messages then update the child’s state.",
          );
    return (
      source +
      uiText(
        "本机模型只比较状态。分支独立保留观察记录，主线人格保持不变。",
        " The local model compares states. This branch records observations independently and leaves the main Life unchanged.",
      )
    );
  }
  function matchesPersonality(info, spec, observations) {
    if (!spec) return info == null;
    return (
      info?.mode === spec.mode &&
      info.binding_sha256 === spec.binding_sha256 &&
      info.inherited === (spec.mode === "branch" ? observations : 0) &&
      info.removed === 0
    );
  }
  const axes = [
    uiText("正向情绪", "Positive affect"),
    uiText("负向情绪", "Negative affect"),
    uiText("激活水平", "Activation"),
    uiText("压力", "Stress"),
    uiText("社交接近", "Social approach"),
    uiText("社交回避", "Social avoidance"),
    uiText("目标投入", "Goal engagement"),
    uiText("疲劳", "Fatigue"),
  ];
  function clearReadout(close = true) {
    reading?.abort();
    reading = null;
    if (close) readout.open = false;
    readingStatus.textContent = "";
    refresh.disabled = false;
    $("branch-personality-table").hidden = true;
    replace("branch-personality-rows");
  }
  function signal(n) {
    return n !== 0 && Math.abs(n) < 0.0001 ? n.toExponential(2) : n.toFixed(4);
  }
  async function loadReadout() {
    clearReadout(false);
    const s = session;
    const b = s?.view?.branch;
    const info = b?.personality;
    if (
      !active(s) ||
      s.busy ||
      !readout.open ||
      readout.hidden ||
      !info ||
      info.binding_sha256 !== s.binding ||
      store.continuity ||
      store.research ||
      open.hidden
    )
      return;
    const controller = new AbortController();
    reading = controller;
    refresh.disabled = true;
    readingStatus.textContent = uiText(
      "正在本机读取子生命状态…",
      "Loading the child’s local state…",
    );
    try {
      const response = await request(
        childPath(s, b.life) + "/personality",
        "GET",
        undefined,
        controller.signal,
      );
      const result = await response.json();
      if (reading !== controller || !active(s) || !readout.open) return;
      if (
        s.view?.branch !== b ||
        result.life !== b.life ||
        result.revision !== b.revision ||
        result.binding_sha256 !== info.binding_sha256 ||
        result.mode !== info.mode ||
        result.inherited !== info.inherited ||
        result.removed !== info.removed ||
        store.continuity ||
        store.research ||
        open.hidden
      )
        throw Object.assign(new Error("Stale branch"), { status: 409 });
      if (
        !Number.isSafeInteger(result.own) ||
        result.own < 0 ||
        ![result.initial, result.current, result.delta].every(
          (v) => Array.isArray(v) && v.length === axes.length && v.every(Number.isFinite),
        )
      )
        throw new Error("Invalid branch readout");
      const rows = axes.map((axis, i) => {
        const row = el("tr"),
          label = el("th", axis);
        label.scope = "row";
        const delta = result.delta[i];
        row.append(
          label,
          el("td", signal(result.initial[i])),
          el("td", signal(result.current[i])),
          el("td", (delta > 0 ? "+" : "") + signal(delta)),
        );
        return row;
      });
      readingStatus.textContent = uiText(
        `有效父来源 ${result.inherited} 条 · 已撤回 ${result.removed} 条 · 子生命新消息 ${result.own} 条`,
        `Active parent sources ${result.inherited} · Withdrawn ${result.removed} · New child messages ${result.own}`,
      );
      replace("branch-personality-rows", ...rows);
      $("branch-personality-table").hidden = false;
    } catch (error) {
      if (reading !== controller || !active(s)) return;
      if ([403, 404, 409].includes(error.status)) {
        clear();
        s.data = s.preview = s.view = null;
        note(
          uiText(
            "分支授权、修订或来源已变化，请重新读取。",
            "Branch access, revision or sources have changed. Refresh to continue.",
          ),
          true,
        );
      } else {
        readingStatus.textContent = uiText(
          "暂时无法读取子生命的人格状态，请稍后刷新。",
          "Could not load the child’s personality state. Try refreshing later.",
        );
      }
    } finally {
      if (reading === controller) {
        reading = null;
        refresh.disabled = false;
      }
    }
  }
  readout.ontoggle = () => (readout.open ? loadReadout() : clearReadout());
  refresh.onclick = loadReadout;
  function image(s, ref, life) {
    if (!life) return media(ref, uiText("主线图片", "Mainline image"));
    const img = el("img", undefined, "media");
    img.alt = uiText("分支图片", "Branch image");
    img.src = childPath(s, life) + "/media/" + encodeURIComponent(ref.digest);
    return img;
  }
  function entry(s, item, life) {
    const row = el("span", undefined, "branch-entry");
    row.append(
      el("small", types[item.kind] + " · v" + item.version + " · " + date(item.at), "small"),
      el("strong", item.label),
    );
    if (item.detail && item.detail !== item.label) row.append(el("span", item.detail));
    if (item.media) row.append(image(s, item.media, life));
    return row;
  }
  function checkpoint(info) {
    const details = el("details", undefined, "branch-checkpoint");
    details.append(
      el(
        "summary",
        uiText("分叉点 · 主线修订 ", "Fork point · Mainline revision ") +
          info.checkpoint +
          (info.created_at
            ? " · " +
              new Date(info.created_at).toLocaleString(uiLocale(), {
                hour12: false,
              })
            : ""),
      ),
      el("small", uiText("检查点 SHA-256", "Checkpoint SHA-256")),
      el("code", info.checkpoint_hash),
      el("small", uiText("前史 SHA-256", "Shared history SHA-256")),
      el("code", info.sources_hash),
    );
    if (info.personality)
      details.append(
        el("small", uiText("人格模型绑定 SHA-256", "Personality model binding SHA-256")),
        el("code", info.personality.binding_sha256),
      );
    return details;
  }
  function home(focus = true) {
    return run(uiText("正在读取分支…", "Loading branches…"), async (s) => {
      clear();
      s.data = s.preview = s.view = null;
      s.library = false;
      const data = await api(s.base);
      if (!active(s)) return;
      if (
        data.parent !== s.parent ||
        !data.sources.every((item) => sameScope(s, item.scope)) ||
        !data.branches.every((b) => b.parent === s.parent && sameScope(s, b.scope))
      )
        throw new Error(
          uiText(
            "分支来源与当前主体或会话不符。",
            "The branch sources do not match this Life or chat.",
          ),
        );
      s.data = data;
      s.binding = data.personality?.binding_sha256;
      const list = $("branch-list");
      for (const b of data.branches) {
        const row = button("", () => read(b.life), "branch-choice");
        row.append(
          el("strong", b.name),
          el(
            "small",
            personalityName(b.personality) +
              uiText(
                ` · 分叉于修订 ${b.checkpoint} · 共享 ${b.inherited} 条 · 对话 ${b.turns} 轮`,
                ` · Forked at revision ${b.checkpoint} · Shared items ${b.inherited} · Turns ${b.turns}`,
              ),
            "small",
          ),
          el("code", b.life, "branch-id"),
        );
        list.append(row);
      }
      if (!data.branches.length)
        list.append(
          el(
            "p",
            uiText("本会话还没有独立分支。", "This chat has no independent branches yet."),
            "small",
          ),
        );
      show("branch-home", focus ? "branch-list-title" : null);
    });
  }
  open.onclick = () => {
    const room = store.rooms.find((r) => r.id === store.room);
    if (
      !room?.can_send ||
      room.scope.platform !== "console" ||
      store.lifecycle !== "active" ||
      store.continuity ||
      store.research ||
      $("workspace").hidden
    )
      return;
    session = {
      room,
      parent: $("life-id").textContent,
      base: "/api/rooms/" + encodeURIComponent(room.id) + "/branches",
    };
    $("branch-room").textContent = roomLabel(room);
    dialog.showModal();
    $("life-branches-title").focus();
    home(false);
  };
  $("branch-back").onclick = $("branch-cancel").onclick = () => home();
  $("branch-refresh").onclick = () =>
    session?.view ? read(session.view.branch.life) : home();
  function selection() {
    return Array.from($("branch-sources").querySelectorAll("input:checked"), (n) => n.value);
  }
  function count() {
    const selected = selection();
    $("branch-count").textContent =
      uiText("已选 ", "Selected ") + selected.length + uiText(" / 64 条", " / 64");
    const info = session.data.personality;
    const extending = origin.value === "branch";
    const missing =
      extending && !fork.disabled
        ? info.required_items.filter((id) => !selected.includes(id)).length
        : 0;
    for (const label of $("branch-sources").querySelectorAll(".branch-required"))
      label.hidden = !extending;
    effect.classList.toggle("incomplete", missing > 0);
    if (!info) {
      effect.textContent = uiText(
        "本机未加载可用的 Ethos5M 模型。这里不会下载模型或启用主线人格。",
        "No compatible Ethos5M model is loaded locally. This dialog cannot download models or enable the mainline personality.",
      );
    } else if (extending) {
      effect.textContent =
        uiText(
          "须覆盖父检查点全部 ",
          "Your selection must cover " + (info.observations === 1 ? "the " : "all "),
        ) +
        info.observations +
        uiText(
          " 条获准观察，且都须来自你在当前本机会话中有权共享的资料。",
          (info.observations === 1 ? " authorized observation" : " authorized observations") +
            " in the parent checkpoint. You must have permission to share each source from this local chat.",
        ) +
        (missing
          ? uiText("还需勾选 ", " Select ") +
            missing +
            uiText(
              " 条标为「延续必选」的资料。",
              missing === 1
                ? " more item marked “Required to resume”."
                : " more items marked “Required to resume”.",
            )
          : uiText("已选齐延续所需的资料。", " All required items are selected.")) +
        uiText(
          "只在本机比较状态，不更改主线。",
          " The comparison runs locally and leaves the mainline unchanged.",
        );
    } else {
      effect.textContent =
        personalityImpact(origin.value === "birth" ? { mode: "birth" } : null) +
        (fork.disabled
          ? uiText(
              "只有父主体的全部获准观察都来自你在当前本机会话中有权共享的资料，才能延续父检查点。不能只复制其中一部分。",
              " To resume the parent checkpoint, you must be able to share every authorized observation from this local chat. Partial copies are unavailable.",
            )
          : "");
    }
    $("branch-preview").disabled = !!missing;
  }
  origin.onchange = count;
  $("branch-new").onclick = () => {
    const s = session;
    if (!s?.data || !active(s) || s.busy) return;
    const info = s.data.personality;
    const required = new Set(info?.can_fork ? info.required_items : []);
    const ids = new Set(s.data.sources.map((v) => v.id));
    origin.value = "structured";
    birth.disabled = !info?.binding_sha256;
    fork.disabled =
      birth.disabled ||
      !info.can_fork ||
      !info.observations ||
      !required.size ||
      required.size > 64 ||
      !Array.from(required).every((id) => ids.has(id));
    const container = $("branch-sources");
    container.replaceChildren();
    for (const item of s.data.sources) {
      const label = el("label"),
        box = el("input");
      box.type = "checkbox";
      box.value = item.id;
      box.onchange = () => {
        if (selection().length > 64) {
          box.checked = false;
          note(
            uiText("每个分支最多共享 64 条资料。", "Each branch can share up to 64 items."),
            true,
          );
        } else note("");
        count();
      };
      const source = entry(s, item);
      if (!fork.disabled && required.has(item.id))
        source.append(
          el("small", uiText("延续必选", "Required to resume"), "branch-required"),
        );
      label.append(box, source);
      container.append(label);
    }
    if (!s.data.sources.length)
      container.append(
        el(
          "p",
          uiText(
            "暂无可共享的资料，可以创建空白分支。",
            "No items are available to share. You can start with an empty branch.",
          ),
          "small",
        ),
      );
    count();
    show("branch-form", "branch-name");
  };
  $("branch-edit").onclick = () => {
    session.preview = null;
    replace("branch-preview-content");
    show("branch-form", "branch-name");
  };
  $("branch-form").onsubmit = (e) => {
    e.preventDefault();
    if (!session?.data || !active(session) || session.busy) return;
    const spec = { name: name.value.trim(), items: selection() };
    const info = session.data.personality;
    if (origin.value !== "structured") {
      if (!info || birth.disabled) return;
      if (
        origin.value === "branch" &&
        (fork.disabled || !info.required_items.every((id) => spec.items.includes(id)))
      ) {
        note(
          uiText(
            "请先选齐延续父检查点所需的全部资料。",
            "Select all items needed to resume the parent checkpoint.",
          ),
          true,
        );
        return;
      }
      spec.personality = {
        mode: origin.value,
        binding_sha256: info.binding_sha256,
      };
    }
    const key = spec.name.toLowerCase();
    if (
      !spec.name ||
      Array.from(spec.name).length > 80 ||
      key === $("life-name").textContent.trim().toLowerCase() ||
      session.data.branches.some((b) => b.name.toLowerCase() === key)
    ) {
      note(
        uiText(
          "请使用 1 至 80 个字符的新名字，避免与已有主体重名。",
          "Choose a unique name between 1 and 80 characters.",
        ),
        true,
      );
      name.focus();
      return;
    }
    run(uiText("正在核对共享前史…", "Checking shared history…"), async (s) => {
      const preview = await api(s.base + "/preview", "POST", spec);
      if (!active(s)) return;
      if (
        !preview.receipt ||
        preview.parent !== s.parent ||
        preview.name !== spec.name ||
        !matchesPersonality(preview.personality, spec.personality, info?.observations) ||
        !sameScope(s, preview.scope) ||
        preview.items.length !== spec.items.length ||
        !preview.items.every((i, index) => spec.items[index] === i.id && sameScope(s, i.scope))
      )
        throw new Error(
          uiText("预览与当前选择不符。", "The preview does not match your selection."),
        );
      s.preview = { ...spec, receipt: preview.receipt };
      $("branch-review-title").textContent = uiText("预览 · ", "Preview · ") + preview.name;
      replace(
        "branch-preview-content",
        el("p", uiText("父主体 · ", "Parent Life · ") + $("life-name").textContent),
        el("code", s.parent, "branch-id"),
        checkpoint(preview),
        el(
          "h4",
          uiText("人格起点 · ", "Starting personality · ") +
            personalityName(preview.personality),
        ),
        el("p", personalityImpact(preview.personality), "small"),
        el(
          "h4",
          preview.items.length
            ? uiText("将共享 ", "Sharing ") +
                preview.items.length +
                uiText(
                  " 条前史",
                  preview.items.length === 1 ? " history item" : " history items",
                )
            : uiText("空白分支 · 不继承任何前史", "Empty branch · No inherited history"),
        ),
        ...preview.items.map((i) => entry(s, i)),
      );
      show("branch-review", "branch-review-title");
    });
  };
  $("branch-create").onclick = () => {
    if (!session?.preview || $("branch-review").hidden) return;
    run(uiText("正在创建独立生命…", "Creating an independent Life…"), async (s) => {
      const approved = s.preview;
      s.preview = null;
      const view = await api(s.base, "POST", approved);
      if (!active(s)) return;
      if (
        !matchesPersonality(
          view.branch.personality,
          approved.personality,
          s.data.personality?.observations,
        )
      )
        throw new Error(
          uiText(
            "子生命的人格起点与预览不符，请重新读取。",
            "The child’s starting personality differs from the preview. Refresh to continue.",
          ),
        );
      clear();
      await render(s, view, view.branch.life);
    });
  };

  function line(s, message, life) {
    const row = el("div", undefined, "branch-line" + (message.from_subject ? "" : " own"));
    row.append(el("div", message.display + " · " + date(message.at), "meta"));
    if (message.text) row.append(el("div", message.text, "bodytext"));
    if (message.media) row.append(image(s, message.media, life));
    return row;
  }
  function feeds(s, library) {
    clearReadout();
    s.library = library;
    const { branch: b, inherited, catalog, messages } = s.view;
    const child = $("branch-child-feed"),
      parent = $("branch-parent-feed");
    $("branch-library").setAttribute("aria-pressed", String(library));
    $("branch-timeline").setAttribute("aria-pressed", String(!library));
    $("branch-composer").hidden = library;
    child.replaceChildren();
    parent.replaceChildren();
    const group = (target, title, rows, renderRow) => {
      target.append(el("h5", title + " · " + rows.length));
      for (const row of rows) target.append(renderRow(row));
    };
    group(child, uiText("继承前史", "Inherited history"), inherited, (i) =>
      entry(s, i, b.life),
    );
    if (library)
      group(child, uiText("独立学习", "Independent learning"), catalog, (i) =>
        entry(s, i, b.life),
      );
    else group(child, uiText("分支对话", "Branch chat"), messages, (m) => line(s, m, b.life));
    if (!library && !messages.length)
      child.append(
        el(
          "p",
          uiText(
            "发送第一条模拟消息，开始独立学习。",
            "Send a simulated message to start independent learning.",
          ),
          "small",
        ),
      );
    const records = library ? store.items : store.messages;
    const draw = library ? (i) => entry(s, i) : (m) => line(s, m);
    group(
      parent,
      library
        ? uiText("主线当前可见资料", "Visible mainline records")
        : uiText("主线当前可见消息", "Visible mainline messages"),
      records,
      draw,
    );
    for (const panel of [child, parent]) panel.scrollTop = library ? 0 : panel.scrollHeight;
  }
  $("branch-timeline").onclick = () => feeds(session, false);
  $("branch-library").onclick = () => feeds(session, true);

  async function render(s, view, life, sent = false) {
    const b = view.branch;
    if (
      b.life !== life ||
      b.parent !== s.parent ||
      b.life === s.parent ||
      !sameScope(s, b.scope) ||
      ![view.inherited, view.catalog, view.messages].every((rows) =>
        rows.every((row) => sameScope(s, row.scope)),
      )
    )
      throw new Error(uiText("分支与当前会话不符。", "The branch does not match this chat."));
    await reload();
    if (!active(s)) return;
    if (open.hidden)
      throw new Error(
        uiText("请回到已授权的主线会话。", "Return to an authorized mainline chat."),
      );
    s.view = view;
    s.data = null;
    $("branch-view-title").textContent =
      b.name + uiText(" · 分支对照", " · Branch comparison");
    replace("branch-origin", checkpoint(b));
    const info = b.personality;
    readout.hidden = !info || info.binding_sha256 !== s.binding;
    $("branch-personality-origin").textContent =
      personalityName(info) +
      (info
        ? uiText(
            ` · 有效父来源 ${info.inherited} 条 · 已撤回 ${info.removed} 条`,
            ` · Active parent sources ${info.inherited} · Withdrawn ${info.removed}`,
          )
        : "") +
      (info && readout.hidden
        ? uiText(
            " · 本机未加载匹配的模型，暂时无法查看状态。",
            " · Load the matching model locally to view the state.",
          )
        : "");
    if (b.removed)
      $("branch-origin").append(
        el(
          "p",
          uiText("因主线资料变化，已移除 ", "Changes to the mainline removed ") +
            b.removed +
            uiText(
              " 条共享前史。",
              b.removed === 1 ? " shared history item." : " shared history items.",
            ),
          "small",
        ),
      );
    $("branch-child-title").textContent =
      uiText("子生命 · ", "Child Life · ") +
      b.name +
      uiText(" · 修订 ", " · Revision ") +
      b.revision;
    $("branch-child-id").textContent = b.life;
    $("branch-parent-title").textContent =
      uiText("父主体 · ", "Parent Life · ") + $("life-name").textContent;
    $("branch-parent-id").textContent = s.parent;
    show("branch-view", sent ? null : "branch-view-title");
    feeds(s, s.library);
    if (sent) {
      input.value = "";
      note(uiText("已更新子生命的模拟会话。", "Updated the child’s simulated chat."));
    }
  }
  function read(life) {
    return run(uiText("正在读取分支…", "Loading branches…"), async (s) => {
      clear();
      s.view = null;
      const view = await api(childPath(s, life));
      if (active(s)) await render(s, view, life);
    });
  }
  input.onkeydown = (e) => {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      $("branch-composer").requestSubmit();
    }
  };
  $("branch-composer").onsubmit = async (e) => {
    e.preventDefault();
    const text = input.value.trim();
    if (text.startsWith("/knowledge")) {
      note(
        uiText(
          "请在主线会话中管理资料授权。",
          "Manage data permissions in the mainline chat.",
        ),
        true,
      );
      input.focus();
      return;
    }
    if (!text || new TextEncoder().encode(text).length > 16384) {
      note(uiText("请输入不超过 16 KiB 的文字。", "Enter up to 16 KiB of text."), true);
      input.focus();
      return;
    }
    const s = session;
    if (!s?.view || s.busy) return;
    const life = s.view.branch.life;
    await run(uiText("正在本机模拟…", "Running a local simulation…"), async () => {
      const view = await api(childPath(s, life) + "/messages", "POST", {
        id: crypto.randomUUID(),
        text,
      });
      if (active(s)) await render(s, view, life, true);
    });
    if (active(s) && s.view) {
      input.focus();
      $("branch-composer").scrollIntoView({ block: "nearest" });
    }
  };
})();
