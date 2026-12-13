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
          ? "主线或分支资料已变化，请重新读取后再操作。"
          : e.message,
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
    if (!info) return "结构化人格";
    return info.mode === "birth" ? birth.text : fork.text;
  }
  function personalityImpact(info) {
    if (!info) return "使用结构化人格，不继承父主体的神经状态。";
    const source =
      info.mode === "birth"
        ? "从初态开始，只用子生命自己的新消息更新人格。"
        : "按顺序延续父检查点的全部 " +
          info.inherited +
          " 条获准观察，再随子生命的新消息更新。";
    return (
      source +
      "只用本机已加载的模型比较状态，回复仍由本机规则模拟，不更改主线人格。"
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
    "正向情绪",
    "负向情绪",
    "激活水平",
    "压力",
    "社交接近",
    "社交回避",
    "目标投入",
    "疲劳",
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
    readingStatus.textContent = "正在本机读取子生命状态…";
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
          (v) =>
            Array.isArray(v) && v.length === axes.length && v.every(Number.isFinite),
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
      readingStatus.textContent =
        "有效父来源 " +
        result.inherited +
        " 条 · 已撤回 " +
        result.removed +
        " 条 · 子生命新消息 " +
        result.own +
        " 条";
      replace("branch-personality-rows", ...rows);
      $("branch-personality-table").hidden = false;
    } catch (error) {
      if (reading !== controller || !active(s)) return;
      if ([403, 404, 409].includes(error.status)) {
        clear();
        s.data = s.preview = s.view = null;
        note("分支授权、修订或来源已变化，请重新读取。", true);
      } else {
        readingStatus.textContent = "暂时无法读取子生命的人格状态，请稍后刷新。";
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
    if (!life) return media(ref, "主线图片");
    const img = el("img", undefined, "media");
    img.alt = "分支图片";
    img.src = childPath(s, life) + "/media/" + encodeURIComponent(ref.digest);
    return img;
  }
  function entry(s, item, life) {
    const row = el("span", undefined, "branch-entry");
    row.append(
      el(
        "small",
        types[item.kind] + " · v" + item.version + " · " + date(item.at),
        "small",
      ),
      el("strong", item.label),
    );
    if (item.detail && item.detail !== item.label)
      row.append(el("span", item.detail));
    if (item.media) row.append(image(s, item.media, life));
    return row;
  }
  function checkpoint(info) {
    const details = el("details", undefined, "branch-checkpoint");
    details.append(
      el(
        "summary",
        "分叉点 · 主线修订 " +
          info.checkpoint +
          (info.created_at
            ? " · " +
              new Date(info.created_at).toLocaleString("zh-CN", {
                hour12: false,
              })
            : ""),
      ),
      el("small", "检查点 SHA-256"),
      el("code", info.checkpoint_hash),
      el("small", "前史 SHA-256"),
      el("code", info.sources_hash),
    );
    if (info.personality)
      details.append(
        el("small", "人格模型绑定 SHA-256"),
        el("code", info.personality.binding_sha256),
      );
    return details;
  }
  function home(focus = true) {
    return run("正在读取分支…", async (s) => {
      clear();
      s.data = s.preview = s.view = null;
      s.library = false;
      const data = await api(s.base);
      if (!active(s)) return;
      if (
        data.parent !== s.parent ||
        !data.sources.every((item) => sameScope(s, item.scope)) ||
        !data.branches.every(
          (b) => b.parent === s.parent && sameScope(s, b.scope),
        )
      )
        throw new Error("分支来源与当前主体或会话不符。");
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
              " · 分叉于修订 " +
              b.checkpoint +
              " · 共享 " +
              b.inherited +
              " 条 · 对话 " +
              b.turns +
              " 轮",
            "small",
          ),
          el("code", b.life, "branch-id"),
        );
        list.append(row);
      }
      if (!data.branches.length)
        list.append(el("p", "本会话还没有独立分支。", "small"));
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
    return Array.from(
      $("branch-sources").querySelectorAll("input:checked"),
      (n) => n.value,
    );
  }
  function count() {
    const selected = selection();
    $("branch-count").textContent = "已选 " + selected.length + " / 64 条";
    const info = session.data.personality;
    const extending = origin.value === "branch";
    const missing = extending && !fork.disabled
      ? info.required_items.filter((id) => !selected.includes(id)).length
      : 0;
    for (const label of $("branch-sources").querySelectorAll(".branch-required"))
      label.hidden = !extending;
    effect.classList.toggle("incomplete", missing > 0);
    if (!info) {
      effect.textContent =
        "本机未加载可用的 Ethos5M 模型。这里不会下载模型或启用主线人格。";
    } else if (extending) {
      effect.textContent =
        "须覆盖父检查点全部 " +
        info.observations +
        " 条获准观察，且都须来自你在当前本机会话中有权共享的资料。" +
        (missing
          ? "还需勾选 " + missing + " 条标为「延续必选」的资料。"
          : "已选齐延续所需的资料。") +
        "只在本机比较状态，不更改主线。";
    } else {
      effect.textContent =
        personalityImpact(origin.value === "birth" ? { mode: "birth" } : null) +
        (fork.disabled
          ? "只有父主体的全部获准观察都来自你在当前本机会话中有权共享的资料，才能延续父检查点。不能只复制其中一部分。"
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
          note("每个分支最多共享 64 条资料。", true);
        } else note("");
        count();
      };
      const source = entry(s, item);
      if (!fork.disabled && required.has(item.id))
        source.append(el("small", "延续必选", "branch-required"));
      label.append(box, source);
      container.append(label);
    }
    if (!s.data.sources.length)
      container.append(
        el("p", "暂无可共享的资料，可以创建空白分支。", "small"),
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
        (fork.disabled ||
          !info.required_items.every((id) => spec.items.includes(id)))
      ) {
        note("请先选齐延续父检查点所需的全部资料。", true);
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
      note("请使用 1 至 80 个字符的新名字，避免与已有主体重名。", true);
      name.focus();
      return;
    }
    run("正在核对共享前史…", async (s) => {
      const preview = await api(s.base + "/preview", "POST", spec);
      if (!active(s)) return;
      if (
        !preview.receipt ||
        preview.parent !== s.parent ||
        preview.name !== spec.name ||
        !matchesPersonality(
          preview.personality,
          spec.personality,
          info?.observations,
        ) ||
        !sameScope(s, preview.scope) ||
        preview.items.length !== spec.items.length ||
        !preview.items.every(
          (i, index) => spec.items[index] === i.id && sameScope(s, i.scope),
        )
      )
        throw new Error("预览与当前选择不符。");
      s.preview = { ...spec, receipt: preview.receipt };
      $("branch-review-title").textContent = "预览 · " + preview.name;
      replace(
        "branch-preview-content",
        el("p", "父主体 · " + $("life-name").textContent),
        el("code", s.parent, "branch-id"),
        checkpoint(preview),
        el("h4", "人格起点 · " + personalityName(preview.personality)),
        el("p", personalityImpact(preview.personality), "small"),
        el(
          "h4",
          preview.items.length
            ? "将共享 " + preview.items.length + " 条前史"
            : "空白分支 · 不继承任何前史",
        ),
        ...preview.items.map((i) => entry(s, i)),
      );
      show("branch-review", "branch-review-title");
    });
  };
  $("branch-create").onclick = () => {
    if (!session?.preview || $("branch-review").hidden) return;
    run("正在创建独立生命…", async (s) => {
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
        throw new Error("子生命的人格起点与预览不符，请重新读取。");
      clear();
      await render(s, view, view.branch.life);
    });
  };

  function line(s, message, life) {
    const row = el(
      "div",
      undefined,
      "branch-line" + (message.from_subject ? "" : " own"),
    );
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
    group(child, "继承前史", inherited, (i) => entry(s, i, b.life));
    if (library) group(child, "独立学习", catalog, (i) => entry(s, i, b.life));
    else group(child, "分支对话", messages, (m) => line(s, m, b.life));
    if (!library && !messages.length)
      child.append(el("p", "发送第一条模拟消息，开始独立学习。", "small"));
    const records = library ? store.items : store.messages;
    const draw = library ? (i) => entry(s, i) : (m) => line(s, m);
    group(
      parent,
      library ? "主线当前可见资料" : "主线当前可见消息",
      records,
      draw,
    );
    for (const panel of [child, parent])
      panel.scrollTop = library ? 0 : panel.scrollHeight;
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
      throw new Error("分支与当前会话不符。");
    await reload();
    if (!active(s)) return;
    if (open.hidden) throw new Error("请回到已授权的主线会话。");
    s.view = view;
    s.data = null;
    $("branch-view-title").textContent = b.name + " · 分支对照";
    replace("branch-origin", checkpoint(b));
    const info = b.personality;
    readout.hidden = !info || info.binding_sha256 !== s.binding;
    $("branch-personality-origin").textContent =
      personalityName(info) +
      (info ? " · 有效父来源 " + info.inherited + " 条 · 已撤回 " + info.removed + " 条" : "") +
      (info && readout.hidden ? " · 本机未加载匹配的模型，暂时无法查看状态。" : "");
    if (b.removed)
      $("branch-origin").append(
        el(
          "p",
          "因主线资料变化，已移除 " + b.removed + " 条共享前史。",
          "small",
        ),
      );
    $("branch-child-title").textContent =
      "子生命 · " + b.name + " · 修订 " + b.revision;
    $("branch-child-id").textContent = b.life;
    $("branch-parent-title").textContent =
      "父主体 · " + $("life-name").textContent;
    $("branch-parent-id").textContent = s.parent;
    show("branch-view", sent ? null : "branch-view-title");
    feeds(s, s.library);
    if (sent) {
      input.value = "";
      note("已更新子生命的模拟会话。");
    }
  }
  function read(life) {
    return run("正在读取分支…", async (s) => {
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
      note("请在主线会话中管理资料授权。", true);
      input.focus();
      return;
    }
    if (!text || new TextEncoder().encode(text).length > 16384) {
      note("请输入不超过 16 KiB 的文字。", true);
      input.focus();
      return;
    }
    const s = session;
    if (!s?.view || s.busy) return;
    const life = s.view.branch.life;
    await run("正在本机模拟…", async () => {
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
