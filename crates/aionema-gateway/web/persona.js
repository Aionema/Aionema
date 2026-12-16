"use strict";

// Initial settings and learned preferences have separate sources. Only fields
// in the initial profile can enter either write request.
window.lifePersona = (() => {
  const t = window.uiText;
  const panel = $("life-persona");
  const prose = ["description", "behavior", "style", "group_guidance", "direct_guidance"];
  const preferences = ["likes", "dislikes"];
  const lists = ["aliases", ...preferences];
  const names = {
    description: ["人物设定", "Persona"],
    aliases: ["别名", "Aliases"],
    behavior: ["行为习惯", "Habits"],
    style: ["说话风格", "Speaking style"],
    group_guidance: ["群聊中的相处方式", "In group chats"],
    direct_guidance: ["私聊中的相处方式", "In direct chats"],
    likes: ["喜欢", "Likes"],
    dislikes: ["不喜欢", "Dislikes"],
  };
  const hints = {
    aliases: ["小星\n星星", "Sunny\nSunbeam"],
    description: ["例如，喜欢观星的图书管理员，安静又好奇。", "A quiet, curious librarian who loves stargazing."],
    behavior: ["遇到有趣的问题，先记下来再慢慢研究。", "Keeps a notebook of questions to explore later."],
    style: ["用简短的句子，偶尔开个小玩笑。", "Short sentences with a little dry humor."],
    group_guidance: ["先听大家聊，有新想法时再加入。", "Listens first and joins in with a fresh idea."],
    direct_guidance: ["聊到烦心事时，先听对方说完。", "Gives people time to talk through a difficult day."],
    likes: ["晴朗的夜空\n旧书店", "Clear night skies\nUsed bookstores"],
    dislikes: ["剧透\n打断别人", "Spoilers\nInterruptions"],
  };
  const keys = ["description", "aliases", ...prose.slice(1), ...preferences];
  const empty = () => ({
    description: "", behavior: "", style: "", group_guidance: "", direct_guidance: "",
    aliases: [], likes: [], dislikes: [], evolve_preferences: true,
  });
  const distinct = (text) => {
    const labels = new Map();
    for (const raw of text.split("\n")) {
      const label = raw.trim(), key = label.toLowerCase();
      if (key && !labels.has(key)) labels.set(key, label);
    }
    return [...labels.values()];
  };
  const same = (left, right) => left.evolve_preferences === right.evolve_preferences &&
    prose.every((key) => left[key] === right[key]) &&
    lists.every((key) => sameList(left[key], right[key]));
  const sameList = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);

  function fields(box, prefix, profile, compact) {
    const inputs = {}, errors = {}, counters = {};
    box.replaceChildren(el("legend", t("初始设定", "Initial settings"), "sr"));
    const more = el("details", undefined, "persona-fold");
    more.append(el("summary", t("别名、习惯、说话风格与偏好", "Aliases, habits, speaking style & preferences")));
    function field(key) {
      const area = el("div", undefined, key === "aliases" ? "persona-field persona-aliases" : "persona-field");
      const head = el("div", undefined, "persona-field-head");
      const label = el("label", t(...names[key]));
      const input = inputs[key] = el("textarea");
      input.id = prefix + "-" + key.replaceAll("_", "-");
      input.rows = key === "description" ? (compact ? 3 : 4) : preferences.includes(key) ? 3 : 2;
      input.placeholder = t(...hints[key]);
      input.value = lists.includes(key) ? profile[key].join("\n") : profile[key];
      input.autocomplete = "off";
      input.dir = "auto";
      label.htmlFor = input.id;
      if (key === "description" && compact)
        label.append(el("span", t("可选", "Optional"), "persona-optional"));
      const count = counters[key] = el("small", "", "persona-count");
      const error = errors[key] = el("small", "", "persona-error");
      error.id = input.id + "-error";
      count.id = input.id + "-count";
      input.setAttribute("aria-describedby", [count.id, error.id,
        ...(preferences.includes(key) ? [prefix + "-list-hint"] : []),
        ...(key === "aliases" ? [prefix + "-aliases-hint"] : [])].join(" "));
      head.append(label, count);
      area.append(head, input, error);
      if (key === "aliases") {
        const help = el("small", t(
          "每行一个，最多 16 个，每个 1 至 64 个字符。Planner 会结合语境判断大家是否在叫这个名字或别名。",
          "Enter one alias per line, up to 16, with 1–64 characters each. Planner uses context to decide whether someone is addressing this Life by name or alias.",
        ), "small");
        help.id = prefix + "-aliases-hint";
        area.append(help);
      }
      return area;
    }
    const grid = el("div", undefined, "persona-grid");
    const notes = el("p", t(
      "每行一项，每项最多 64 个字符。两边各可填 24 项。",
      "One per line. Up to 24 items per list, 64 characters each.",
    ), "small persona-list-hint");
    notes.id = prefix + "-list-hint";
    grid.append(field("aliases"), ...prose.slice(1).map(field), notes, ...preferences.map(field));
    const evolve = el("input");
    evolve.type = "checkbox";
    evolve.id = prefix + "-evolve";
    evolve.checked = profile.evolve_preferences;
    const label = el("label", undefined, "persona-toggle");
    label.htmlFor = evolve.id;
    const words = el("span");
    words.append(
      el("strong", t("让偏好随经历变化", "Let preferences evolve with experience")),
      el("small", t(
        "关闭后保留已有偏好，暂停积累新经历。",
        "Turn this off to keep the current scores and stop recording new experiences.",
      )),
    );
    label.append(evolve, words);
    grid.append(label);
    box.append(field("description"));
    if (compact) {
      more.append(grid);
      box.append(more);
    } else box.append(grid);

    function read(focus = false) {
      const data = empty();
      let first;
      for (const key of keys) {
        const input = inputs[key], text = input.value.trim();
        let problem = "";
        if (lists.includes(key)) {
          const values = data[key] = distinct(text);
          const max = key === "aliases" ? 16 : 24;
          counters[key].textContent = values.length + " / " + max;
          if (values.length > max)
            problem = t("请保留最多 " + max + " 项。", "Keep up to " + max + " items.");
          else if (values.some((v) => Array.from(v).length > 64 || /\p{Cc}/u.test(v)))
            problem = t("每项最多 64 个字符，请去掉控制字符。", "Use up to 64 characters per item and remove control characters.");
          else if (key === "dislikes") {
            const likes = new Set(data.likes.map((v) => v.toLowerCase()));
            const both = values.find((v) => likes.has(v.toLowerCase()));
            if (both) problem = t("“" + both + "”已列在喜欢中，请只保留一处。", "“" + both + "” is also in Likes. Choose one list.");
          }
        } else {
          data[key] = text;
          const max = key === "description" ? 4000 : 2000;
          const length = Array.from(text).length;
          counters[key].textContent = length + " / " + max;
          if (length > max)
            problem = t("请精简至 " + max + " 个字符以内。", "Shorten this to " + max + " characters.");
          else if (/\p{Cc}/u.test(text.replace(/[\n\t]/g, "")))
            problem = t("请去掉控制字符。", "Remove control characters.");
        }
        errors[key].textContent = problem;
        if (problem) {
          input.setAttribute("aria-invalid", "true");
          first ||= input;
        } else input.removeAttribute("aria-invalid");
      }
      data.evolve_preferences = evolve.checked;
      if (first && focus) {
        if (compact && first !== inputs.description) more.open = true;
        first.focus();
      }
      return first ? null : data;
    }
    read();
    return { inputs, evolve, more, read };
  }

  const setupBox = $("setup-persona");
  let setup;
  function resetSetup() {
    setup = fields(setupBox, "setup-persona", empty(), true);
  }
  setupBox.oninput = () => {
    setup.read();
    setupNotice("");
  };
  resetSetup();
  document.addEventListener("aionema-entry-locale", () => {
    // The setup screen stays mounted on language changes. Preserve even
    // incomplete input in memory, without persisting it in browser storage.
    const previous = setup;
    resetSetup();
    for (const key of keys) setup.inputs[key].value = previous.inputs[key].value;
    setup.evolve.checked = previous.evolve.checked;
    setup.more.open = previous.more.open;
    setup.read();
  });
  function payload(data) {
    if (data.aliases.length) return data;
    const { aliases, ...profile } = data;
    return profile;
  }
  function setupProfile() {
    const data = setup.read(true);
    if (!data) return null;
    return same(data, empty()) ? undefined : payload(data);
  }

  let current = null;
  const signed = (n) => (n > 0 ? "+" : "") + n;
  function active(s) {
    return current === s && store.view === "life-archive" && !$("life-archive").hidden &&
      !$("workspace").hidden && s.life === $("life-id").textContent &&
      s.operator === $("operator").textContent && !s.controller.signal.aborted;
  }
  function close() {
    current?.controller.abort();
    current = null;
    panel.replaceChildren();
    panel.removeAttribute("aria-busy");
  }
  function canWrite(s) {
    return active(s) && s.data?.can_change === true && !store.continuity;
  }
  function status(s, message = "", error = false) {
    s.notice.textContent = message;
    s.notice.classList.toggle("archive-error", error);
    s.notice.hidden = !message;
  }
  function focus(node) {
    if (!panel.hidden) node.focus();
  }
  function preference(item) {
    const row = el("li");
    const title = el("div", undefined, "persona-row");
    title.append(el("strong", item.label), el("b", signed(item.score)));
    const track = el("div", undefined, "persona-track");
    track.setAttribute("aria-hidden", "true");
    const mark = (value) => (100 + value) / 2 + "%";
    track.style.setProperty("--origin", mark(item.initial));
    track.style.setProperty("--current", mark(item.score));
    track.append(el("i"));
    const delta = item.score - item.initial;
    const change = delta === 0 ? t("未变", "Unchanged")
      : delta > 0 ? t("上升 ", "Up ") + delta : t("下降 ", "Down ") + -delta;
    const start = item.initial === 0
      ? t("自主形成", "From experience")
      : t("初始 ", "Initial ") + signed(item.initial);
    const summary = el("div", undefined, "persona-row small");
    const count = item.experiences;
    summary.append(
      el("span", start + " · " + change),
      el("span", count + t(" 次经历", count === 1 ? " experience" : " experiences")),
    );
    row.append(title, track, summary);
    return row;
  }
  function progress(data) {
    const side = el("aside", undefined, "life-archive-section persona-progress");
    const heading = el("div", undefined, "persona-row");
    const evolves = data.profile.evolve_preferences;
    heading.append(
      el("h2", t("偏好变化", "How preferences change")),
      el("small", evolves ? t("发展中", "Active") : t("已暂停", "Paused"), "persona-state"),
    );
    side.append(heading);
    if (data.current.length) {
      const rows = el("ul", undefined, "persona-trends");
      rows.append(...data.current.map(preference));
      side.append(el("p", t("−100 最不喜欢，+100 最喜欢。", "From −100 (strong dislike) to +100 (strong liking)."), "small"), rows);
    } else {
      side.append(el("p", t("还没有偏好记录。可以先写下喜欢和不喜欢的事物。", "No preferences yet. You can start with a few likes and dislikes."), "small"));
    }
    const explanation = el("details", undefined, "persona-fold");
    explanation.append(
      el("summary", t("偏好如何变化", "How it works")),
      el("p", t(
        "喜欢从 +40 开始，不喜欢从 −40 开始，自主形成的偏好从 0 开始。",
        "Likes start at +40 and dislikes at −40. Preferences formed through experience start at 0.",
      ), "small"),
      el("p", t(
        "同一主题每天最多计入一次。至少两个不同的 UTC 日期都有独立且获准的经历后，分值才会小幅变化。",
        "Each topic counts at most once per UTC day. Scores can shift gradually after independent, authorized experiences on at least two different days.",
      ), "small"),
    );
    side.append(explanation);
    return side;
  }

  function syncPrompts() {
    const note = $("persona-prompts-status");
    if (note) note.textContent = store.systemPromptsCustom
      ? t("系统 Prompt · 自定义", "System prompts · Custom")
      : t("系统 Prompt · 默认", "System prompts · Default");
  }

  function overview(s) {
    const data = s.data, profile = data.profile;
    const sheet = el("section", undefined, "life-archive-section persona-profile");
    const header = el("header", undefined, "persona-row");
    const title = el("div");
    const caption = [t("初始设定", "Initial settings")];
    if (data.imported) caption.push(t("来自 MaiBot", "Imported from MaiBot"));
    title.append(el("p", caption.join(" · "), "small"), el("h2", data.name));
    header.append(title);
    if (canWrite(s)) {
      const edit = button(t("编辑人设", "Edit persona"), () => editProfile(s), "primary");
      edit.id = "persona-edit";
      header.append(edit);
    } else header.append(el("small", t("只读", "Read only"), "persona-state"));
    sheet.append(header);
    const details = el("dl", undefined, "persona-values");
    for (const key of keys) {
      const value = profile[key];
      if (!value.length) continue;
      const content = el("dd");
      if (lists.includes(key)) {
        const labels = el("ul", undefined, "persona-labels");
        labels.append(...value.map((text) => el("li", text)));
        content.append(labels);
      } else content.textContent = value;
      details.append(el("dt", t(...names[key])), content);
    }
    if (details.childElementCount) sheet.append(details);
    else sheet.append(el("p", t(
      "还没有填写人设。可以写下性格、习惯和说话风格，也可以分别设置群聊和私聊中的相处方式。",
      "No persona yet. You can describe their character, habits and voice, and how they interact in group and direct chats.",
    ), "persona-empty"));
    const foot = el("footer", undefined, "persona-meta small");
    if (data.ethos_seeded)
      foot.append(el("p", t(
        "启用 Ethos5M 时，会读取一次初始人设。",
        "Ethos5M reads the initial persona once when enabled.",
      )));
    const promptStatus = el("p");
    promptStatus.id = "persona-prompts-status";
    foot.append(promptStatus);
    const stamps = [t("版本 ", "Version ") + data.version];
    if (data.updated_at != null)
      stamps.push(new Date(data.updated_at).toLocaleString(uiLocale(), { dateStyle: "medium", timeStyle: "short" }));
    if (data.operator) stamps.push(data.operator);
    const record = el("div", undefined, "persona-row");
    const refresh = button(t("重新读取", "Reload"), () => load(s), "quiet");
    refresh.id = "persona-refresh";
    record.append(el("p", stamps.join(" · ")), refresh);
    foot.append(record);
    sheet.append(foot);
    s.body.replaceChildren(sheet, progress(data));
    syncPrompts();
  }

  function editProfile(s) {
    if (!canWrite(s) || s.busy) return;
    status(s);
    const original = s.data.profile;
    const form = el("form", undefined, "life-archive-section persona-editor");
    form.id = "persona-form";
    form.autocomplete = "off";
    form.noValidate = true;
    const heading = el("h2", t("编辑初始设定", "Edit initial settings"));
    heading.id = "persona-editor-title";
    form.setAttribute("aria-labelledby", heading.id);
    const controls = el("fieldset", undefined, "persona-fields");
    const draft = fields(controls, "persona", original, false);
    const resetHint = el("p", t(
      "改动列表会让相应主题从新的初始值重新开始。",
      "Changing a list restarts the affected preferences at their initial scores.",
    ), "persona-change small");
    const footer = el("footer", undefined, "persona-footer");
    const cancel = button(t("取消", "Cancel"), () => {
      if (!active(s) || s.busy) return;
      if (s.stale) return load(s);
      status(s);
      overview(s);
      focus($("persona-edit") || $("persona-refresh"));
    });
    cancel.id = "persona-cancel";
    const save = el("button", t("保存人设", "Save persona"), "primary");
    save.type = "submit";
    save.id = "persona-save";
    const feedback = el("p", "", "small");
    feedback.setAttribute("role", "status");
    footer.append(feedback, cancel, save);
    form.append(heading, el("p", s.data.name + t(" · 所有群聊和私聊", " · All group and direct chats"), "small"), controls, resetHint, footer);
    function update() {
      const profile = draft.read();
      resetHint.hidden = !profile || preferences.every((key) => sameList(profile[key], original[key]));
      save.disabled = s.busy || s.stale || !canWrite(s) || (!!profile && same(profile, original));
      cancel.disabled = controls.disabled = s.busy;
      if (s.stale) {
        cancel.textContent = t("放弃草稿并重新读取", "Discard draft and reload");
        feedback.textContent = t(
          "设定或编辑权限已更新。草稿仍在这里，请复制要保留的内容后再重新读取。",
          "The settings or your access changed. Your draft is still here. Copy any edits you want to keep before reloading.",
        );
      }
    }
    form.oninput = () => {
      if (!s.stale) {
        feedback.textContent = "";
        feedback.classList.remove("archive-error");
      }
      update();
    };
    form.onsubmit = async (event) => {
      event.preventDefault();
      if (!canWrite(s) || s.busy || s.stale) return;
      const profile = draft.read(true);
      if (!profile || same(profile, original)) return;
      s.busy = true;
      feedback.classList.remove("archive-error");
      feedback.textContent = t("正在保存…", "Saving…");
      update();
      try {
        const data = await fetchProfile(s, { life: s.life, version: s.data.version, profile: payload(profile) });
        if (!active(s)) return;
        s.data = data;
        overview(s);
        status(s, t("人设已保存。", "Persona saved."));
        focus($("persona-edit") || $("persona-refresh"));
      } catch (error) {
        if (!active(s)) return;
        s.stale = error.status === 403 || error.status === 409;
        feedback.textContent = error.message;
        feedback.classList.add("archive-error");
      } finally {
        if (active(s)) {
          s.busy = false;
          if (form.isConnected) update();
        }
      }
    };
    s.body.replaceChildren(form);
    update();
    focus(draft.inputs.description);
  }

  async function fetchProfile(s, update) {
    const response = await request("/api/persona", update ? "POST" : "GET", update, s.controller.signal);
    const data = await response.json();
    const profile = data?.profile;
    if (profile && !Object.hasOwn(profile, "aliases")) profile.aliases = [];
    const validScore = (n) => Number.isInteger(n) && Math.abs(n) <= 100;
    if (!profile || data.life !== s.life || typeof data.name !== "string" ||
        !Number.isSafeInteger(data.version) || data.version < 0 ||
        !prose.every((key) => typeof profile[key] === "string") ||
        !lists.every((key) => Array.isArray(profile[key]) &&
          profile[key].every((label) => typeof label === "string")) ||
        typeof profile.evolve_preferences !== "boolean" ||
        !Array.isArray(data.current) || !data.current.every((row) =>
          typeof row?.label === "string" && validScore(row.initial) && validScore(row.score) &&
          Number.isSafeInteger(row.experiences) && row.experiences >= 0))
      throw new Error(t("暂时无法确认这份人设，请重新读取。", "Could not verify this persona. Reload to try again."));
    return data;
  }

  async function load(s) {
    if (!active(s) || s.busy) return;
    s.busy = true;
    panel.setAttribute("aria-busy", "true");
    status(s, t("正在读取人设…", "Loading persona…"));
    try {
      const data = await fetchProfile(s);
      if (!active(s)) return;
      s.data = data;
      s.stale = false;
      status(s);
      overview(s);
    } catch (error) {
      if (!active(s)) return;
      status(s, error.message, true);
      if (!s.data) s.body.replaceChildren(button(t("重新读取", "Reload"), () => load(s)));
    } finally {
      if (active(s)) {
        s.busy = false;
        panel.removeAttribute("aria-busy");
      }
    }
  }

  function open() {
    if (current && active(current)) return;
    close();
    const s = current = {
      controller: new AbortController(),
      life: $("life-id").textContent,
      operator: $("operator").textContent,
      notice: el("p", "", "persona-notice small"),
      body: el("div", undefined, "persona-layout"),
      busy: false,
      stale: false,
    };
    s.notice.tabIndex = -1;
    s.notice.setAttribute("role", "status");
    panel.append(s.notice, s.body);
    void load(s);
  }

  return { open, close, resetSetup, setupProfile, syncPrompts };
})();
