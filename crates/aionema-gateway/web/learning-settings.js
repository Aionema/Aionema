"use strict";

(() => {
  const dialog = $("learning-settings-dialog");
  const title = $("learning-settings-title");
  const feedback = $("learning-settings-status");
  const reloadButton = $("learning-settings-reload");
  const form = $("learning-settings-form");
  const reset = $("learning-settings-default");
  const save = $("learning-settings-save");
  const path = "/api/learning-settings";
  const kinds = ["expression", "jargon", "sticker", "person", "memory"];
  const actions = [
    ["learn", uiText("自动学习", "Learn automatically")],
    ["use", uiText("回复时推荐", "Suggest for replies")],
  ];
  const controls = [];
  let current = null;
  const t = uiText;
  const tabs = ["catalog", "memory", "planning"].map((key) => ({
    tab: $("learning-tab-" + key),
    panel: $("learning-panel-" + key),
  }));
  const errorNote = $("learning-memory-error");
  const preview = $("learning-memory-preview");
  const planPreview = $("learning-planning-preview");
  const balanced = $("learning-balanced"), immediate = $("learning-immediate");
  const definitions = [
    {
      key: "interpretation_threshold", topLevel: true, panel: "catalog", min: 1, max: 100, initial: 3,
      title: t("黑话与表达的推断门槛", "Uses needed to interpret slang and expressions"),
      help: (uses) => t(
        "开启自动学习后，每积累 " + uses + " 条用例就在后台推断含义或用法。优先使用学习整理模型，未绑定时使用规划模型。每条消息对同一条目最多计一次。",
        "With automatic learning on, the Learner reviews context after " +
          (uses === 1 ? "each new use" : "every " + uses + " new uses") +
          ". The Planner model handles this in the background if no Learner is assigned. Each message counts at most once per entry."),
      units: t("条", "uses"), singular: t("条", "use"),
    },
    {
      key: "planning_round_limit", topLevel: true, min: 1, max: 32, initial: 8,
      title: t("思考轮数上限", "Planner round limit"),
      help: t("私聊和群聊均生效。群聊短读、首次完整规划和每次重新规划各算一轮。到达上限仍未决定停止或回复时，本次处理结束。最后一轮选定的回复仍可交给回复模型撰写。",
        "Applies to direct and group chats. A batch review, the first full plan and each replan count as one round each. Processing ends at the limit if the Planner has yet to stop or reply. The Replyer can still write a reply chosen in the final round."),
      units: t("轮", "rounds"), singular: t("轮", "round"),
    },
    {
      key: "history_limit", min: 0, max: 128, initial: 12,
      title: t("近期上下文", "Recent context"),
      help: t("规划时带入的近期消息条数。设为 0 时省略历史消息和引用链。",
        "Recent messages sent to the planner. Zero omits history and quoted threads."),
      units: t("条", "lines"),
    },
    {
      key: "min_messages", group: true, pair: "size", min: 1, max: 16, initial: 2,
      title: t("每批目标条数下限", "Minimum batch target"), units: t("条", "messages"),
    },
    {
      key: "max_messages", group: true, pair: "size", min: 1, max: 16, initial: 5,
      title: t("每批目标条数上限", "Maximum batch target"), units: t("条", "messages"),
    },
    {
      key: "min_probability", group: true, pair: "chance", min: 0, max: 100, initial: 60,
      title: t("送审概率下限", "Minimum review probability"), units: "%",
    },
    {
      key: "max_probability", group: true, pair: "chance", min: 0, max: 100, initial: 100,
      title: t("送审概率上限", "Maximum review probability"), units: "%",
    },
    {
      key: "wait_ms", group: true, min: 0, max: 5000, initial: 800,
      title: t("最长等待时间", "Maximum wait"),
      help: t("时间到就处理已有消息。设为 0 时不等后续消息。",
        "Process the batch when time runs out. Set to 0 to skip waiting for more messages."),
      units: t("毫秒", "ms"),
    },
    {
      key: "recent_messages", group: true, min: 0, max: 128, initial: 3,
      title: t("短读时参考的近期消息", "Recent messages for the brief review"),
      help: t("受该会话的历史上限约束。设为 0 时只看本批。完整规划沿用原有上下文设置。",
        "The chat’s history limit applies. Set to 0 to read only the batch. Full planning keeps its usual context."),
      units: t("条", "messages"),
    },
    {
      key: "preview_chars", group: true, min: 64, max: 4096, initial: 384, allowZero: true,
      title: t("每条消息的预览字数", "Preview length per message"),
      help: t("限制短读时每条消息的字符数。设为 0 时阅读完整原文。",
        "Limits each message in the brief review. Set to 0 to read the full text."),
      units: t("字符", "characters"),
    },
    {
      key: "learning_threshold", min: 1, max: 5, initial: 1,
      title: t("自动联想的证据门槛", "Evidence needed for recall"),
      help: t("按独立有效证据计数。门槛只影响自动联想，不决定事实真伪。",
        "Counts independent, valid sources. This affects automatic recall only and does not determine truth."),
      units: t("份", "sources"),
    },
    {
      key: "half_life_days", min: 1, max: 3650, initial: 14,
      title: t("事件记忆半衰期", "Event memory half-life"),
      help: t("数值越大，记忆衰减越慢。其他类型按比例调整，原文会保留。",
        "Longer periods slow decay. Other memory types scale proportionally. Source text stays intact."),
      units: t("天", "days"),
    },
    {
      key: "recall_limit", min: 0, max: 4, initial: 4,
      title: t("每轮自动联想上限", "Automatic recall per turn"),
      help: t("设为 0 时仅在明确查找时检索。", "Zero limits retrieval to explicit requests."),
      units: t("条", "items"),
    },
    {
      key: "cooldown_minutes", min: 0, max: 1440, initial: 10,
      title: t("重复联想间隔", "Recall cooldown"),
      help: t("间隔内避免反复想起同一件事。明确查找不受限，0 表示关闭间隔。",
        "Avoid recalling the same item again during this time. Explicit requests bypass it. Zero disables the cooldown."),
      units: t("分钟", "min"),
    },
  ];

  const section = (settings, setting) => setting.topLevel
    ? settings : settings?.[setting.group ? "group_planning" : "preferences"];
  const panel = (setting) => setting.panel ?? (setting.group ? "planning" : "memory");
  const rangeText = ({ min, max, allowZero }) =>
    (allowZero ? t("0 或 ", "0 or ") : "") + min + "–" + max;

  function showTab(index, focus = false) {
    tabs.forEach(({ tab, panel }, i) => {
      tab.setAttribute("aria-selected", String(index === i));
      tab.tabIndex = index === i ? 0 : -1;
      panel.hidden = index !== i;
    });
    if (focus) tabs[index].tab.focus();
  }

  tabs.forEach(({ tab }, i) => {
    tab.onclick = () => showTab(i);
    tab.onkeydown = (event) => {
      const positions = {
        ArrowRight: (i + 1) % tabs.length, ArrowLeft: (i + tabs.length - 1) % tabs.length,
        Home: 0, End: tabs.length - 1,
      };
      if (!Object.hasOwn(positions, event.key)) return;
      event.preventDefault();
      showTab(positions[event.key], true);
    };
  });

  for (const setting of definitions) {
    const { key, title, min, max, units, help } = setting;
    const label = el("label", title);
    const input = setting.input = el("input");
    input.id = "learning-" + key.replaceAll("_", "-");
    label.htmlFor = input.id;
    input.name = key;
    input.type = "number";
    input.autocomplete = "off";
    input.inputMode = "numeric";
    input.required = true;
    input.min = String(setting.allowZero ? 0 : min);
    input.max = String(max);
    input.step = "1";
    input.oninput = () => {
      setFeedback("");
      drawChanges();
    };
    if (setting.pair) {
      const bound = key.startsWith("min_") ? t("下限", "Min") : t("上限", "Max");
      label.textContent = bound + (units === "%" ? " %" : "");
      input.setAttribute("aria-label", title);
      input.setAttribute("aria-describedby", "learning-" + setting.pair + "-note");
      const box = el("div", undefined, "learning-memory-value");
      box.append(label, input);
      $("learning-" + setting.pair + "-fields").append(box);
      continue;
    }
    const row = el("div", undefined, "learning-memory-field");
    const text = el("div");
    const note = setting.note = el("p", typeof help === "function" ? "" : help, "meta");
    note.id = input.id + "-hint";
    const range = el("span", rangeText(setting) + " " + units, "meta");
    range.id = input.id + "-range";
    input.setAttribute("aria-describedby", range.id + " " + note.id);
    text.append(label, note);
    const value = el("div", undefined, "learning-memory-value");
    value.append(input, range);
    row.append(text, value);
    $("learning-" + panel(setting) + "-fields").append(row);
  }

  function valid(setting, value) {
    return Number.isInteger(value) && ((setting.allowZero && value === 0) ||
      (value >= setting.min && value <= setting.max));
  }

  function orderError(batch) {
    if (batch.min_messages > batch.max_messages) return "size";
    if (batch.min_probability > batch.max_probability) return "chance";
    return "";
  }

  function updateMemory() {
    const invalid = definitions.filter((setting) => {
      const { input } = setting;
      input.disabled = current.busy || current.stale;
      const bad = !valid(setting, input.valueAsNumber);
      if (typeof setting.help === "function")
        setting.note.textContent = bad ? "" : setting.help(input.valueAsNumber);
      input.setAttribute("aria-invalid", String(bad));
      return bad;
    });
    const first = invalid[0], settings = draft();
    const pair = orderError(settings.group_planning);
    if (pair) {
      for (const setting of definitions)
        if (setting.pair === pair) setting.input.setAttribute("aria-invalid", "true");
    }
    errorNote.hidden = !first && !pair;
    if (first) {
      const tab = $("learning-tab-" + panel(first)).textContent;
      errorNote.textContent = t(
        "请检查「" + tab + "」中的「" + first.title + "」，可填整数 " + rangeText(first) + "。",
        "In " + tab + ", enter a whole number for “" + first.title + "” (" + rangeText(first) + ").",
      );
    } else errorNote.textContent = pair ? t(
      "「群聊节奏」中的" + $("learning-" + pair + "-label").textContent + "下限不能大于上限。",
      "In Group chat pacing, the minimum for " + $("learning-" + pair + "-label").textContent.toLowerCase() + " cannot exceed the maximum.",
    ) : "";
    preview.hidden = planPreview.hidden = !!first || !!pair;
    if (first || pair) return false;
    const { history_limit: history, recall_limit: limit, learning_threshold: threshold,
      cooldown_minutes: cooldown } = settings.preferences;
    const recent = history
      ? t("最近 " + history + " 条消息", "Last " + history + (history === 1 ? " message" : " messages"))
      : t("省略近期消息", "No recent messages");
    const recall = limit
      ? t("每轮最多联想 " + limit + " 条", "Up to " + limit + (limit === 1 ? " memory" : " memories") + " per turn")
      : t("仅明确查找", "Explicit requests only");
    const rounds = settings.planning_round_limit;
    const planning = t("最多思考 " + rounds + " 轮", "Up to " + rounds + (rounds === 1 ? " Planner round" : " Planner rounds"));
    preview.replaceChildren(el("strong", t("默认效果", "Default behavior")), el("span", [planning, recent, recall].join(" · ")));
    if (limit) {
      const evidence = t("至少 " + threshold + " 份独立证据",
        "At least " + threshold + " independent " + (threshold === 1 ? "source" : "sources"));
      const interval = cooldown
        ? t("同一条间隔 " + cooldown + " 分钟", cooldown + " min between repeats")
        : t("不限重复间隔", "No cooldown");
      preview.append(el("small", [evidence, interval].join(" · ")));
    }
    const batch = settings.group_planning;
    const span = (low, high) => low === high ? String(low) : low + "–" + high;
    const amount = span(batch.min_messages, batch.max_messages);
    const probability = span(batch.min_probability, batch.max_probability) + "%";
    const wait = batch.wait_ms
      ? t("最长等待 " + batch.wait_ms + " 毫秒", "Wait up to " + batch.wait_ms + " ms")
      : t("不等待", "No wait");
    const lines = Math.min(history, batch.recent_messages);
    const length = batch.preview_chars
      ? t("每条最多 " + batch.preview_chars + " 字符", "up to " + batch.preview_chars + " characters per message")
      : t("阅读原文", "full text");
    planPreview.replaceChildren(
      el("strong", t("普通群消息", "Group messages")),
      el("span", t("每批目标 " + amount + " 条 · 送审概率 " + probability,
        "Target " + amount + " per batch · " + probability + " review probability")),
      el("small", wait),
    );
    if (batch.max_messages > 1) planPreview.append(el("small",
      t("按默认上限，短读最多参考最近 " + lines + " 条 · ",
        "With the default limit, review up to " + lines + (lines === 1 ? " recent message · " : " recent messages · ")) + length));
    return true;
  }

  for (const kind of kinds) {
    const row = el("div", undefined, "learning-policy-row");
    const name = el("strong", types[kind]);
    name.id = "learning-settings-" + kind;
    row.setAttribute("role", "group");
    row.setAttribute("aria-labelledby", name.id);
    row.append(name);

    for (const [action, label] of actions) {
      const wrapper = el("label", undefined, "learning-switch");
      const input = el("input", undefined, "sr");
      input.type = "checkbox";
      input.setAttribute("role", "switch");
      input.setAttribute("aria-label", types[kind] + " · " + label);
      input.onchange = () => {
        setFeedback("");
        drawChanges();
      };
      const track = el("span", undefined, "learning-track");
      track.setAttribute("aria-hidden", "true");
      wrapper.append(input, track, el("span", label));
      row.append(wrapper);
      controls.push({ kind, action, label, input });
    }

    $("learning-settings-rows").append(row);
  }

  $("learning-settings-rows").after(el("p", t(
    "表情包可单独学习和推荐。启用图文记忆后可识别画面，在学习目录查看心情和释义。私聊和动图首帧需在图文记忆中授权。",
    "Control sticker learning and suggestions separately. Enable visual memory to interpret images. Review moods and meanings in Learning. Direct chats and animation previews need visual permission.",
  ), "small"));

  function isCurrent(session) {
    return (
      current === session &&
      dialog.open &&
      canManageLife() &&
      session.life === $("life-id").textContent
    );
  }

  function setFeedback(message, error = false) {
    feedback.textContent = message;
    feedback.classList.toggle("feedback", error);
  }

  function describe(settings) {
    const changes = controls.filter(
      ({ kind, action, input }) => input.checked !== settings[kind][action],
    );
    const list = changes.map(({ kind, label, input }) =>
      el(
        "li",
        types[kind] +
          " · " +
          label +
          (input.checked
            ? uiText("由关闭改为开启", " · Off → On")
            : uiText("由开启改为关闭", " · On → Off")),
      ),
    );
    for (const setting of definitions) {
      const { input, key, title, units } = setting;
      const value = input.valueAsNumber;
      const saved = section(settings, setting)[key];
      if (valid(setting, value) && value !== saved) {
        const unit = value === 1 && setting.singular ? setting.singular : units;
        list.push(el("li", title + " · " + saved + " → " + value + " " + unit));
      }
    }
    return list;
  }

  function draft() {
    const settings = Object.fromEntries(kinds.map((kind) => [kind, {}]));
    for (const { kind, action, input } of controls) {
      settings[kind][action] = input.checked;
    }
    settings.preferences = {};
    settings.group_planning = {};
    for (const setting of definitions)
      section(settings, setting)[setting.key] = setting.input.valueAsNumber;
    return settings;
  }

  function drawChanges() {
    if (!current?.saved) return;
    const ready = updateMemory();
    const changes = describe(current.saved.settings);
    replace("learning-settings-diff", ...changes);
    $("learning-settings-impact").hidden = !changes.length;
    for (const { input } of controls) {
      input.disabled = current.busy || current.stale;
    }
    immediate.disabled = balanced.disabled = current.busy || current.stale;
    reset.disabled =
      current.busy || current.stale ||
      (controls.every(({ input }) => input.checked) &&
        definitions.every(({ input, initial }) => input.valueAsNumber === initial));
    save.disabled = current.busy || current.stale || !ready || !changes.length;
  }

  function drawSaved(response) {
    if (response.life !== current.life || !Number.isSafeInteger(response.version))
      throw new Error(
        uiText(
          "主体或学习设置版本已变化，请重新读取。",
          "The Life or its learning settings have changed. Refresh to continue.",
        ),
      );
    if (!definitions.every((setting) => valid(setting, section(response.settings, setting)?.[setting.key])) ||
        orderError(response.settings.group_planning) ||
        !controls.every(({kind, action}) => typeof response.settings?.[kind]?.[action] === "boolean")) {
      throw new Error(t("学习设置不完整，请重新读取。", "Incomplete learning settings. Refresh to retry."));
    }
    current.saved = response;
    current.stale = false;
    for (const { kind, action, input } of controls) {
      input.checked = response.settings[kind][action];
    }
    for (const setting of definitions)
      setting.input.value = section(response.settings, setting)[setting.key];
    $("learning-settings-version").textContent =
      response.version === 0
        ? uiText("当前生效 · 内置默认", "Active · Defaults")
        : uiText("当前生效 · 版本 ", "Active · Version ") + response.version;
    form.hidden = false;
  }

  async function load(session, reread = false) {
    form.hidden = true;
    reloadButton.hidden = true;
    setFeedback(uiText("正在读取主体学习设置…", "Loading learning settings…"));
    try {
      const response = await api(path);
      if (!isCurrent(session)) return;
      drawSaved(response);
      drawChanges();
      setFeedback(
        reread
          ? uiText(
              "已重新读取。请核对后再修改设置。",
              "Refreshed. Review the settings before editing.",
            )
          : "",
      );
      if (reread) feedback.focus();
    } catch (error) {
      if (!isCurrent(session)) return;
      setFeedback(uiError(error.message), true);
      reloadButton.hidden = false;
      reloadButton.focus();
    }
  }

  function open() {
    if (!canManageLife()) return;
    const session = { life: $("life-id").textContent, saved: null, busy: false, stale: false };
    current = session;
    $("learning-settings-scope").textContent = lifeScope();
    showTab(0);
    dialog.showModal();
    title.focus();
    load(session);
  }

  $("chat-learning-settings").onclick = $("library-learning-settings").onclick = open;
  reloadButton.onclick = () => load(current, true);
  function fill(overrides = {}) {
    if (!current?.saved || current.busy || current.stale || !isCurrent(current)) return;
    for (const { key, group, input, initial } of definitions)
      if (group) input.value = overrides[key] ?? initial;
    setFeedback(t("已填入群聊数值。保存后生效。", "Group chat values filled in. Save to apply."));
    drawChanges();
  }
  balanced.onclick = () => fill();
  immediate.onclick = () => fill({
    min_messages: 1, max_messages: 1, min_probability: 100, max_probability: 100, wait_ms: 0,
  });
  reset.onclick = () => {
    for (const { input } of controls) input.checked = true;
    for (const { input, initial } of definitions) input.value = initial;
    setFeedback(uiText("已选内置默认。保存后生效。", "Defaults selected. Save to apply."));
    drawChanges();
    feedback.focus();
  };
  $("learning-settings-library").onclick = () => {
    dialog.close();
    navigate("library");
    $("library-title").focus();
  };
  function clear() {
    current = null;
    form.hidden = true;
    for (const { input } of controls) input.checked = false;
    for (const { input } of definitions) input.value = "";
    preview.replaceChildren();
    planPreview.replaceChildren();
    errorNote.hidden = true;
    replace("learning-settings-diff");
    $("learning-settings-version").textContent = "";
    $("learning-settings-scope").textContent = "";
    setFeedback("");
  }
  dialog.addEventListener("close", () => {
    if (!dialog.open) clear();
  });
  document.addEventListener("aionema-session-ended", clear);

  form.onsubmit = async (event) => {
    event.preventDefault();
    const session = current;
    if (!session?.saved || !isCurrent(session) || save.disabled) return;
    if (!updateMemory()) return;
    const payload = { version: session.saved.version, settings: draft() };
    session.busy = true;
    drawChanges();
    setFeedback(uiText("正在保存主体学习设置…", "Saving learning settings…"));
    try {
      const response = await api(path, "POST", payload);
      if (!isCurrent(session)) return;
      drawSaved(response);
      setFeedback(
        uiText(
          "已保存全局设置。会话单独设置的上下文长度保持不变。",
          "Saved for this Life. Chats with custom context lengths keep their own values.",
        ),
      );
      feedback.focus();
    } catch (error) {
      if (!isCurrent(session)) return;
      session.stale = error.status === 409;
      if (session.stale) {
        setFeedback(
          uiText(
            "当前设置无法按此版本保存。请重新读取后再核对变更。",
            "These settings have changed. Refresh and review your changes before saving.",
          ),
          true,
        );
        reloadButton.hidden = false;
        reloadButton.focus();
      } else {
        setFeedback(uiError(error.message), true);
        feedback.focus();
      }
    } finally {
      if (isCurrent(session)) {
        session.busy = false;
        drawChanges();
      }
    }
  };
})();
