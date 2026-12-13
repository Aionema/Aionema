"use strict";

(() => {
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
    const result = { mode };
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
  const dialog = node("dialog");
  dialog.id = "appearance-dialog";
  dialog.setAttribute("aria-labelledby", "appearance-title");
  document.body.append(dialog);
  let onSchemeChange;
  // Sign-in can switch languages in place. Build labels in the current locale.
  function openEditor() {
    let draft = preferences(saved);
    const modes = {
      light: t("浅色", "Light"),
      dark: t("深色", "Dark"),
      system: t("跟随系统", "System"),
    };
    const colors = {
      accent: t("强调色", "Accent"),
      background: t("背景色", "Background"),
      sidebar: t("侧栏色", "Sidebar"),
    };
    const form = node("form");
    form.autocomplete = "off";
    const heading = node("header");
    const title = node("h2", t("语言与外观", "Language & theme"));
    title.id = "appearance-title";
    const close = button("×", "close", () => dialog.close());
    close.setAttribute("aria-label", t("关闭", "Close"));
    heading.append(title, close);

    const language = node(
      "label",
      t("界面语言", "Language"),
      "appearance-language",
    );
    const locale = node("select");
    locale.id = "appearance-locale";
    locale.append(new Option("简体中文", "zh-CN"), new Option("English", "en"));
    language.append(locale);
    const reload = node(
      "p",
      t("保存后将刷新页面并切换语言。", "Saving reloads the page in the new language."),
      "small",
    );
    locale.onchange = () => {
      reload.hidden = locale.value === window.uiLocale() || !document.getElementById("login-view").hidden;
    };

    const modeGroup = node("fieldset");
    const switches = node("div", undefined, "appearance-modes");
    const radios = {};
    modeGroup.append(node("legend", t("显示模式", "Display mode")), switches);
    for (const [mode, label] of Object.entries(modes)) {
      const option = node("label"), input = node("input");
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
    for (const [field, label] of Object.entries(colors)) {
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
        if (!hex(value)) return;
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
          code.setCustomValidity(
            t("请输入六位色值，如 #245855。", "Enter a hex color such as #245855."),
          );
          return;
        }
        picker.value = code.value;
        change(code.value);
      };
      row.append(name, picker, code);
      grid.append(row);
      fields[field] = { picker, code };
    }
    function preview() {
      const active = scheme(draft);
      radios[draft.mode].checked = true;
      paletteLabel.textContent =
        active === "dark"
          ? t("深色主题配色", "Dark colors")
          : t("浅色主题配色", "Light colors");
      for (const [field, { picker, code }] of Object.entries(fields)) {
        code.setCustomValidity("");
        code.value = picker.value = draft[active][field];
      }
      apply(draft);
    }
    const error = node("p", undefined, "feedback");
    error.setAttribute("role", "alert");
    const footer = node("footer");
    const reset = button(t("恢复默认主题", "Reset theme"), "reset", () => {
      draft = preferences();
      preview();
    });
    reset.className = "quiet";
    const cancel = button(t("取消", "Cancel"), "cancel", () => dialog.close());
    const save = node("button", t("保存", "Save"), "primary");
    save.id = "appearance-save";
    save.type = "submit";
    footer.append(reset, cancel, save);
    form.append(heading, language, reload, modeGroup, palette, error, footer);
    dialog.replaceChildren(form);
    form.onsubmit = (event) => {
      event.preventDefault();
      const value = preferences(draft);
      try {
        localStorage.setItem(key, JSON.stringify(value));
        saved = value;
        if (locale.value !== window.uiLocale()) window.setUiLocale(locale.value);
      } catch {
        error.textContent = t(
          "浏览器无法保存设置，请检查本地存储权限。",
          "Could not save your settings. Check your browser’s storage settings.",
        );
        return;
      }
      dialog.close();
    };
    locale.value = window.uiLocale();
    reload.hidden = true;
    onSchemeChange = () => {
      if (draft.mode === "system") preview();
    };
    preview();
    dialog.showModal();
    locale.focus();
  }
  dialog.onclose = () => {
    if (dialog.open) return;
    onSchemeChange = null;
    dialog.replaceChildren();
    apply(saved);
  };
  for (const id of ["login-appearance", "workspace-appearance"]) {
    const open = document.getElementById(id);
    open.setAttribute("aria-controls", dialog.id);
    open.onclick = openEditor;
  }
  system.addEventListener("change", () => {
    if (dialog.open) onSchemeChange();
    else if (saved.mode === "system") apply(saved);
  });
  window.addEventListener("storage", (event) => {
    if (event.key !== key && event.key !== null) return;
    saved = read();
    if (!dialog.open) apply(saved);
  });
})();
