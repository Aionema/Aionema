"use strict";

window.appearancePage = (() => {
  const key = "aionema.appearance.v1";
  const root = document.documentElement;
  const system = matchMedia("(prefers-color-scheme: dark)");
  const t = window.uiText;
  const defaults = {
    light: { accent: "#245855", background: "#f5f7f4", sidebar: "#162a3d" },
    dark: { accent: "#8cd7c7", background: "#111c28", sidebar: "#0b1420" },
  };
  const hex = (v) => typeof v === "string" && /^#[a-f0-9]{6}$/i.test(v);
  const scheme = (value) =>
    value.mode === "system" ? (system.matches ? "dark" : "light") : value.mode;

  // Keep the palettes independent when following the device appearance.
  function preferences(input) {
    const mode =
      ["light", "dark", "system"].includes(input?.mode)
        ? input.mode
        : "light";
    const result = {
      mode,
      density: input?.density === "compact" ? "compact" : "comfortable",
      font: ["system", "serif"].includes(input?.font) ? input.font : "default",
      size: input?.size === "large" ? "large" : "standard",
    };
    for (const name of Object.keys(defaults)) {
      result[name] = { ...defaults[name] };
      for (const field of Object.keys(defaults[name])) {
        const value = input?.[name]?.[field];
        if (hex(value)) result[name][field] = value.toLowerCase();
      }
    }
    return result;
  }
  function read() {
    try {
      return preferences(JSON.parse(localStorage.getItem(key)));
    } catch {
      return preferences();
    }
  }

  const black = "#000000";
  const white = "#ffffff";
  function rgb(color) {
    return [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16));
  }
  function mix(a, b, weight) {
    const target = rgb(b);
    const bytes = rgb(a).map((v, i) => Math.round(v + weight * (target[i] - v)));
    return "#" + bytes.map((v) => v.toString(16).padStart(2, "0")).join("");
  }
  function luminance(color) {
    const [r, g, b] = rgb(color).map((byte) => {
      const v = byte / 255;
      return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  }
  const opposite = (color) => color === black ? white : black;
  const foreground = (color) => luminance(color) > 0.179 ? black : white;

  // Keep the chosen base colors. Adjust derived tones towards a common
  // contrast endpoint, including when a user picks a mid-tone background.
  function readable(seed, backgrounds, endpoint, minimum = 4.5) {
    const levels = backgrounds.map(luminance);
    const fits = (value) => {
      const y = luminance(value);
      return levels.every((bg) =>
        (Math.max(y, bg) + 0.05) / (Math.min(y, bg) + 0.05) >= minimum,
      );
    };
    if (fits(seed)) return seed;
    let low = 0, high = 1;
    for (let i = 0; i < 9; i++) {
      const mid = (low + high) / 2;
      if (fits(mix(seed, endpoint, mid))) high = mid;
      else low = mid;
    }
    return mix(seed, endpoint, high);
  }
  function mainColors({ background: paper, accent }) {
    if (paper === defaults.light.background && accent === defaults.light.accent)
      return {};
    const text = foreground(paper);
    const dark = text === white;
    const tone = (color) => readable(color, [text], opposite(text));
    const surface = tone(mix(paper, white, dark ? 0.055 : 0.85));
    const well = tone(mix(surface, text, 0.055));
    const field = tone(mix(surface, paper, 0.65));
    const hover = tone(mix(surface, accent, 0.09));
    const pale = tone(mix(surface, accent, dark ? 0.19 : 0.13));
    const notice = tone(mix(surface, "#e29c49", 0.18));
    const grounds = [paper, surface, well, field, hover, pale, notice];
    const ink = (seed) => readable(seed, grounds, text);
    const onAccent = foreground(accent);
    const danger = ink(dark ? "#ffac96" : "#8c4026");
    return {
      paper, surface, well, field, hover, pale, notice, accent, danger,
      ink: ink(dark ? "#eff5fa" : "#172a38"),
      muted: ink(dark ? "#b1c2cf" : "#526570"),
      action: ink(accent),
      "on-accent": onAccent,
      "accent-hover": mix(accent, opposite(onAccent), 0.16),
      star: ink(mix(accent, text, 0.1)),
      line: mix(surface, text, 0.17),
      "line-hover": mix(surface, text, 0.44),
      "field-line": readable(mix(surface, text, 0.32), [surface], text, 3),
      "danger-line": mix(surface, danger, 0.65),
      "notice-ink": ink(dark ? "#ffd099" : "#694621"),
      "notice-line": mix(notice, text, 0.32),
    };
  }
  function railColors(sidebar) {
    if (sidebar === defaults.light.sidebar) return {};
    const text = foreground(sidebar);
    const tone = (fraction) =>
      readable(mix(sidebar, text, fraction), [text], opposite(text));
    const active = tone(0.14), hover = tone(0.08);
    const ink = (color) => readable(color, [sidebar, active, hover], text);
    return {
      sky: sidebar,
      "rail-active": active,
      "rail-hover": hover,
      "rail-line": mix(sidebar, text, 0.24),
      "rail-ink": ink(mix(sidebar, text, 0.96)),
      "rail-muted": ink(mix(sidebar, text, 0.78)),
      "rail-icon": ink(mix(sidebar, text, 0.66)),
      online: ink("#a0c9ad"),
      offline: ink("#b3aaa1"),
      warm: ink("#d6aa76"),
    };
  }
  let applied = {};
  function apply(value) {
    const palette = value[scheme(value)];
    const next = { ...mainColors(palette), ...railColors(palette.sidebar) };
    // Only fixed property names and validated or generated hex values enter CSSOM.
    for (const name of Object.keys(applied))
      if (!Object.hasOwn(next, name)) root.style.removeProperty("--" + name);
    for (const [name, color] of Object.entries(next))
      if (color !== applied[name]) root.style.setProperty("--" + name, color);
    applied = next;
    root.dataset.theme = scheme(value);
    root.dataset.uiFont = value.font;
    root.dataset.uiSize = value.size;
    root.dataset.uiDensity = value.density;
    root.style.colorScheme =
      foreground(palette.background) === white ? "dark" : "light";
    document.querySelector('meta[name="theme-color"]').content = palette.sidebar;
  }

  let saved = read();
  apply(saved);
  function node(tag, text, className) {
    const el = document.createElement(tag);
    if (text) el.textContent = text;
    if (className) el.className = className;
    return el;
  }
  function button(label, id, action) {
    const control = node("button", label);
    control.id = "appearance-" + id;
    control.type = "button";
    control.onclick = action;
    return control;
  }
  const login = document.getElementById("login-view");
  const signIn = login.querySelector(".login-main");
  const loginButton = document.getElementById("login-appearance");
  const entryPage = node("main");
  entryPage.id = "login-preferences";
  entryPage.hidden = true;
  signIn.after(entryPage);
  loginButton.removeAttribute("aria-haspopup");
  loginButton.setAttribute("aria-controls", entryPage.id);
  let editor = null;

  function close() {
    if (!editor) return;
    const { entry, container, skipTarget, skipLabel } = editor;
    editor = null;
    container.replaceChildren();
    apply(saved);
    if (!entry) return;
    entryPage.hidden = true;
    signIn.hidden = false;
    loginButton.hidden = false;
    const skip = document.getElementById("skip");
    if (skip.getAttribute("href") === "#appearance-title") {
      skip.href = skipTarget;
      skip.textContent = skipLabel;
    }
  }

  function returnToEntry() {
    close();
    if (!login.hidden) loginButton.focus();
  }

  function selectField(parent, id, label, options) {
    const row = node("label", label, "appearance-field");
    const control = node("select");
    control.id = "appearance-" + id;
    for (const [value, text] of Object.entries(options)) control.append(new Option(text, value));
    row.append(control);
    parent.append(row);
    return control;
  }

  function sample() {
    const view = node("aside", undefined, "appearance-preview");
    const title = node("h2", t("即时预览", "Live preview"));
    const canvas = node("div", undefined, "appearance-example");
    canvas.setAttribute("aria-hidden", "true");
    const rail = node("div", "✦  Aionema", "appearance-rail");
    const area = node("div", undefined, "appearance-conversation");
    area.append(
      node("strong", t("会话", "Chat")),
      node("p", t("今晚一起看星星吗？", "Shall we watch the stars tonight?"), "appearance-bubble"),
      node("p", t("好啊，天黑后见。", "Yes, see you after sunset."), "appearance-bubble appearance-answer"),
    );
    const controls = node("div", undefined, "appearance-example-compose");
    controls.append(node("span", t("输入消息…", "Message…")), node("strong", t("发送 ↗", "Send ↗")));
    area.append(controls);
    canvas.append(rail, area);
    view.append(title, canvas, node("p", t(
      "预览采用示例文字。设置保存在当前浏览器中。",
      "This preview uses sample text. Settings are saved in this browser.",
    ), "small"));
    return view;
  }

  function openEditor(entry) {
    if (editor?.entry === entry) return;
    close();
    const skip = document.getElementById("skip");
    const container = entry ? entryPage : document.getElementById("preferences-editor");
    const state = editor = {
      entry, container, skipTarget: skip.getAttribute("href"), skipLabel: skip.textContent,
    };
    const title = entry ? node("h1") : document.getElementById("preferences-title");
    title.textContent = t("WebUI 配置", "Web interface");
    title.tabIndex = -1;
    if (entry) {
      // Keep the existing login/setup controls in place, including the draft name.
      const naming = !document.getElementById("setup-view").hidden || !document.getElementById("password-form").hidden;
      const back = button(naming ? t("← 返回首次设置", "← Back to setup") :
        t("← 返回登录", "← Back to sign in"), "back", returnToEntry);
      back.className = "quiet";
      title.id = "appearance-title";
      entryPage.append(back, title);
      entryPage.setAttribute("aria-labelledby", title.id);
      signIn.hidden = loginButton.hidden = true;
      entryPage.hidden = false;
      skip.href = "#appearance-title";
      skip.textContent = t("跳到界面配置", "Skip to interface settings");
    }

    let draft = preferences(saved);
    const form = node("form", undefined, "appearance-form");
    form.autocomplete = "off";
    const general = node("section", undefined, "appearance-block");
    general.append(node("h2", t("语言与排版", "Language and layout")));
    const layout = node("div", undefined, "appearance-layout");
    const locale = selectField(layout, "locale", t("界面语言", "Language"),
      { "zh-CN": "简体中文", en: "English" });
    const font = selectField(layout, "font", t("字体", "Typeface"), {
      default: t("默认字体", "Default"), system: t("系统字体", "System"), serif: t("衬线字体", "Serif"),
    });
    const size = selectField(layout, "size", t("正文大小", "Body text"), {
      standard: t("标准", "Standard"), large: t("较大", "Large"),
    });
    const density = selectField(layout, "density", t("间距", "Spacing"), {
      comfortable: t("舒展", "Comfortable"), compact: t("紧凑", "Compact"),
    });
    const reload = node("p", t("保存时会刷新页面以切换语言。",
      "The page reloads when you save a language change."), "small");
    general.append(layout, reload);

    const theme = node("section", undefined, "appearance-block");
    theme.append(node("h2", t("主题", "Theme")));
    const modeGroup = node("fieldset");
    const switches = node("div", undefined, "appearance-modes");
    const radios = {};
    modeGroup.append(node("legend", t("显示模式", "Display mode")), switches);
    for (const [mode, label] of Object.entries({
      light: t("浅色", "Light"), dark: t("深色", "Dark"), system: t("跟随系统", "System"),
    })) {
      const option = node("label");
      const input = node("input");
      input.type = "radio";
      input.name = "appearance-mode";
      input.id = "appearance-" + mode;
      input.value = mode;
      input.onchange = () => {
        if (input.checked) {
          draft.mode = mode;
          preview();
        }
      };
      option.append(input, label);
      switches.append(option);
      radios[mode] = input;
    }

    const palette = node("fieldset");
    const paletteLabel = node("legend");
    const grid = node("div", undefined, "appearance-colors");
    palette.append(paletteLabel, grid);
    const fields = {};
    for (const [field, label] of Object.entries({
      accent: t("强调色", "Accent"), background: t("背景色", "Background"), sidebar: t("侧栏色", "Sidebar"),
    })) {
      const row = node("div");
      const name = node("label", label);
      const picker = node("input"), code = node("input");
      picker.type = "color";
      picker.id = "appearance-" + field;
      name.htmlFor = picker.id;
      code.id = picker.id + "-hex";
      code.setAttribute("aria-label", label + " HEX");
      code.required = true;
      code.spellcheck = false;
      code.maxLength = 7;
      code.autocapitalize = "none";
      const change = (value) => {
        code.setCustomValidity("");
        draft[scheme(draft)][field] = value.toLowerCase();
        apply(draft);
      };
      picker.oninput = () => {
        code.value = picker.value;
        change(picker.value);
      };
      code.oninput = () => {
        if (!hex(code.value)) {
          code.setCustomValidity(t("请输入六位色值，如 #245855。", "Enter a hex color such as #245855."));
          return;
        }
        picker.value = code.value;
        change(code.value);
      };
      row.append(name, picker, code);
      grid.append(row);
      fields[field] = { picker, code };
    }
    theme.append(modeGroup, palette);

    const feedback = node("p", undefined, "appearance-feedback");
    feedback.setAttribute("role", "status");
    function preview() {
      const active = scheme(draft);
      radios[draft.mode].checked = true;
      font.value = draft.font;
      size.value = draft.size;
      density.value = draft.density;
      paletteLabel.textContent = active === "dark" ? t("深色主题配色", "Dark colors") : t("浅色主题配色", "Light colors");
      for (const [field, { picker, code }] of Object.entries(fields)) {
        code.setCustomValidity("");
        code.value = picker.value = draft[active][field];
      }
      apply(draft);
    }
    function syncLocale() {
      reload.hidden = locale.value === window.uiLocale() ||
        (entry && (!!document.getElementById("token").value || !document.getElementById("setup-view").hidden));
    }
    locale.onchange = syncLocale;
    for (const [key, input] of Object.entries({ font, density, size })) {
      input.onchange = () => {
        draft[key] = input.value;
        apply(draft);
      };
    }
    form.oninput = () => { feedback.textContent = ""; };
    const footer = node("footer");
    const reset = button(t("恢复默认外观", "Reset appearance"), "reset", () => {
      draft = preferences();
      preview();
      feedback.textContent = t("正在预览默认外观。", "Previewing the default appearance.");
      feedback.classList.remove("feedback");
    });
    reset.className = "quiet";
    const cancel = button(t("取消", "Cancel"), "cancel", () => {
      if (entry) return returnToEntry();
      draft = preferences(saved);
      locale.value = window.uiLocale();
      syncLocale();
      preview();
      feedback.classList.remove("feedback");
      feedback.textContent = t("已还原上次保存的配置。", "Restored your saved settings.");
    });
    const save = node("button", t("保存", "Save"), "primary");
    save.id = "appearance-save";
    save.type = "submit";
    footer.append(reset, cancel, save);
    const controls = node("div", undefined, "appearance-controls");
    controls.append(general, theme);
    form.append(controls, sample(), feedback, footer);
    container.append(form);
    form.onsubmit = (event) => {
      event.preventDefault();
      if (editor !== state || !form.reportValidity()) return;
      const value = preferences(draft);
      try {
        localStorage.setItem(key, JSON.stringify(value));
        saved = value;
        if (locale.value !== window.uiLocale()) window.setUiLocale(locale.value);
      } catch {
        feedback.classList.add("feedback");
        feedback.textContent = t("浏览器无法保存设置，请检查本地存储权限。",
          "Could not save your settings. Check your browser’s storage settings.");
        return;
      }
      if (entry) return returnToEntry();
      feedback.classList.remove("feedback");
      feedback.textContent = t("已保存界面配置。", "Interface settings saved.");
    };
    state.onSchemeChange = () => {
      if (draft.mode === "system") preview();
    };
    locale.value = window.uiLocale();
    syncLocale();
    preview();
    title.focus();
  }

  function open() {
    if (!document.getElementById("preferences").hidden && login.hidden) openEditor(false);
  }
  loginButton.onclick = () => {
    if (!login.hidden && !loginButton.disabled) openEditor(true);
  };
  new MutationObserver(() => {
    if (login.hidden && editor?.entry) close();
  }).observe(login, { attributes: true, attributeFilter: ["hidden"] });
  system.addEventListener("change", () => {
    if (editor) editor.onSchemeChange();
    else if (saved.mode === "system") apply(saved);
  });
  window.addEventListener("storage", (event) => {
    if (event.key !== key && event.key !== null) return;
    saved = read();
    if (!editor) apply(saved);
  });
  document.addEventListener("aionema-session-ended", close);
  return { open, close };
})();
