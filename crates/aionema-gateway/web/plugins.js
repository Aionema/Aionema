"use strict";

// Only the host talks to registries or runs plugin code. All catalog fields,
// configuration labels and component output are untrusted text.
(() => {
  const market = $("plugins-market"),
    tools = $("plugins-tools"),
    notice = $("plugins-notice"),
    query = $("plugins-query"),
    search = $("plugins-search"),
    source = $("plugins-source"),
    category = $("plugins-category"),
    sort = $("plugins-sort"),
    status = $("plugins-status"),
    compatible = $("plugins-compatible"),
    list = $("plugins-list"),
    count = $("plugins-count"),
    dialog = $("plugin-dialog"),
    feedback = $("plugin-notice"),
    importer = $("plugins-import-dialog"),
    file = $("plugins-file"),
    submitFile = $("plugins-import"),
    fileNote = $("plugins-import-note");
  const statuses = {
    compatible: "本机兼容",
    candidate: "可检查",
    inspected: "可试运行",
    unverified: "未验证",
    incompatible: "不兼容",
    withdrawn: "已撤下",
  };
  const hooks = {
    filter_history: {
      label: "历史筛选",
      permission: "隐藏部分助手历史",
      effect:
        "仅读取历史角色顺序，可让模型在本轮看不到指定的助手回复。原记录保留。",
      input:
        "历史角色（用英文逗号分隔 user 和 assistant，最多 64 项，留空表示无历史）",
    },
    before_plan: {
      label: "规划前提示",
      permission: "追加规划提示",
      effect: "读取当前消息，可向规划模型追加提示，影响是否发言和回复内容。",
      input: "模拟当前消息",
    },
    after_reply: {
      label: "回复后处理",
      permission: "改写或拦截生成的回复",
      effect: "读取模型生成的回复，可改写原意或拦截回复。",
      input: "模拟生成的回复",
    },
    before_send: {
      label: "发送前处理",
      permission: "改写或拦截发送",
      effect:
        "读取待发送文本，群聊中还可能收到群号。可改写内容或拦截整条回复。",
      input: "模拟待发送文本（调试时不提供群号）",
    },
  };
  const isHook = (kind) => Object.hasOwn(hooks, kind);
  const components = { command: "命令", tool: "工具", event: "事件" };
  function componentName(c) {
    const label = isHook(c.kind) ? hooks[c.kind].label : components[c.kind];
    return label + " · " + c.name;
  }
  const categories = new Map(
    Array.from(category.options, (option) => [option.value, option.text]),
  );
  const categoryName = (item) => categories.get(item.category) || "其他";
  const permissions = {
    reply: "在触发命令的会话回复",
    log: "写入插件日志",
    storage: "按来源读写插件数据",
    "config.get": "读取插件配置",
    "send.text": "发送文本",
  };
  const bytes = (text) => new TextEncoder().encode(text).length;
  const sourceName = (item) =>
    item.source === "maibot"
      ? "MaiBot"
      : item.source === "aionema"
        ? "Aionema"
        : "未知来源";
  const permissionText = (values) =>
    values
      .map((v) => {
        if (isHook(v)) return hooks[v].permission;
        return Object.hasOwn(permissions, v) ? permissions[v] : v;
      })
      .join("、") || "未声明";
  let session = null,
    detail = null;

  function authorized() {
    return store.owner && canManageLife() && store.view === "plugins";
  }
  function active(s) {
    return (
      s &&
      s === session &&
      authorized() &&
      !s.waiting &&
      s.life === $("life-id").textContent
    );
  }
  function message(node, text, error = false) {
    node.textContent = text;
    node.classList.toggle("feedback", error);
    if (error && node.tabIndex === -1) node.focus();
  }
  function clearDetail() {
    detail?.invocation?.abort();
    detail = null;
    replace("plugin-body");
    replace("plugin-name");
    replace("plugin-context");
    replace("plugin-notice");
  }
  function clearFile() {
    file.value = "";
    submitFile.disabled = true;
    fileNote.textContent = "";
  }
  function stopSearch(s) {
    clearTimeout(s?.timer);
    s?.query?.abort();
  }
  function reset(preserveFilters = false) {
    stopSearch(session);
    session?.write?.abort();
    session = null;
    dialog.close();
    importer.close();
    clearDetail();
    clearFile();
    if (preserveFilters !== true) query.reset();
    compatible.setAttribute("aria-pressed", "false");
    for (const id of ["room", "notice", "count", "list", "snapshot", "page"])
      replace("plugins-" + id);
    $("plugins-snapshot").removeAttribute("title");
    list.inert = false;
    list.removeAttribute("aria-busy");
    $("plugin-body").removeAttribute("aria-busy");
    tools.hidden =
      market.hidden =
      $("plugins-pages").hidden =
      $("plugins-retry").hidden =
      $("plugins-python").hidden =
        true;
    market.inert = tools.inert = $("plugin-body").inert = false;
    file.disabled = false;
  }
  function enter() {
    if (active(session)) return;
    const life = $("life-id").textContent;
    if (
      store.view !== "plugins" ||
      !store.owner ||
      store.continuity ||
      $("workspace").hidden
    )
      return reset();
    // Keep filters and pagination when only the chat context changes.
    // Discard all previous authorization, configuration and debug data.
    const previous = session?.life === life ? session : null;
    reset(!!previous && !store.research);
    $("plugins-room").textContent = lifeScope();
    if (!store.dailyReady) {
      if (previous)
        session = { life, view: previous.view, page: previous.page, waiting: true };
      return message(notice, "正在核对主体管理权限…");
    }
    if (store.research)
      return message(notice, "请先退出研究模式，再管理该主体的插件。");
    if (store.lifecycle !== "active")
      return message(notice, "唤醒主体后即可管理插件。");
    session = {
      life,
      base: "/api/plugins",
      view: previous?.view || "market",
      page: previous?.page || 1,
      busy: false,
    };
    tools.hidden = market.hidden = false;
    load(session);
  }
  document.addEventListener("aionema-plugins-context", enter);
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);
  dialog.addEventListener("close", () => {
    if (dialog.open) return;
    const key = detail?.item.key;
    clearDetail();
    if (key && active(session)) {
      const card = Array.from(list.children).find(
        (row) => row.dataset.key === key,
      );
      card?.querySelector(".plugin-details")?.focus({ preventScroll: true });
    }
  });
  importer.addEventListener("close", () => {
    if (!importer.open) clearFile();
  });
  $("plugins-retry").onclick = () => {
    if (active(session)) return load(session);
    reset();
    initialize().catch(() => {
      message(notice, "无法重新核对权限，请重新登录。", true);
      $("plugins-retry").hidden = false;
    });
  };

  // Fail closed on a permissions or revision conflict, including an editor
  // session opened in another window. Never reuse the previous version token.
  function stale(error) {
    if (![401, 403, 404, 409].includes(error.status)) return false;
    reset();
    message(
      notice,
      error.status === 409
        ? "插件版本或主体状态已变化，请重新读取后核对。"
        : "该主体的插件管理权限已失效，请重新核对。",
      true,
    );
    $("plugins-retry").hidden = false;
    return true;
  }
  function badge(item) {
    let text = Object.hasOwn(statuses, item.status)
      ? statuses[item.status]
      : "未验证";
    if (item.source === "maibot" && item.status === "compatible") {
      if (isHook(item.hook_kind)) text = hooks[item.hook_kind].label;
      else if (item.simulation_only) text = "工具模拟";
      else if (item.components.some((c) => c.kind === "command"))
        text = "命令兼容";
    }
    const node = el("span", text, "plugin-badge");
    node.classList.toggle("compatible", item.status === "compatible");
    return node;
  }
  function installation(item) {
    if (!item.installed) return "";
    const state = item.enabled ? "已启用" : "已停用";
    return (
      state +
      " · " +
      (item.installed_version || item.version) +
      (item.update
        ? " · 可更新" + (item.update_version ? "至 " + item.update_version : "")
        : "")
    );
  }
  function card(s, item) {
    const row = el("article", undefined, "plugin-card"),
      top = el("div", undefined, "rowhead"),
      actions = el("div", undefined, "rowhead");
    row.dataset.key = item.key;
    top.append(
      el(
        "span",
        sourceName(item) + " · " + categoryName(item),
        "plugin-source",
      ),
      badge(item),
    );
    const summary = el("p", item.description || "暂无说明", "plugin-summary");
    row.append(
      top,
      el("h3", item.name),
      el("code", item.id),
      el("p", [item.author, item.version].filter(Boolean).join(" · "), "small"),
      summary,
    );
    if (item.installed)
      row.append(el("strong", installation(item), "plugin-state"));
    else if (
      item.status === "compatible" &&
      item.source === "maibot" &&
      item.reason
    )
      row.append(el("p", item.reason, "small"));
    else if (item.status !== "compatible" && item.reason)
      row.append(el("p", item.reason, "plugin-reason"));
    else if (item.capabilities.length)
      row.append(el("p", permissionText(item.capabilities), "small"));
    const inspect = button("查看详情", () => show(s, item), "plugin-details");
    inspect.setAttribute("aria-label", "查看详情 · " + item.name);
    actions.append(inspect);
    if (!item.installed && item.status === "compatible" && (s.python || item.source === "aionema"))
      actions.append(
        button(
          "安装",
          () => manage(s, item, "install"),
          "primary plugin-install",
        ),
      );
    row.append(actions);
    return row;
  }
  function display(s, data) {
    s.page = data.page;
    s.python = data.python === true;
    $("plugins-python").hidden = s.python;
    $("plugins-snapshot").textContent = data.refreshed_at
      ? "MaiBot 目录 · " + date(data.refreshed_at)
      : "MaiBot 目录尚未同步";
    $("plugins-snapshot").title = data.revision
      ? "目录版本 " + data.revision
      : "";
    count.textContent = data.total + " 个插件";
    const pages = Math.ceil(data.total / data.page_size);
    $("plugins-prev").disabled = s.page <= 1;
    $("plugins-next").disabled = s.page >= pages;
    $("plugins-page").textContent =
      "第 " + s.page + " / " + Math.max(1, pages) + " 页";
    $("plugins-pages").hidden = pages <= 1;
    list.replaceChildren(...data.items.map((item) => card(s, item)));
    if (!data.items.length) {
      const filtered =
        search.value.trim() ||
        source.value !== "all" ||
        status.value !== "all" ||
        category.value !== "all";
      const empty = el("div", undefined, "plugin-empty");
      empty.append(
        el(
          "h3",
          filtered
            ? "没有匹配的插件"
            : {
                market: "本机目录为空",
                installed: "该主体尚未安装插件",
                updates: "暂无可用更新",
              }[s.view],
        ),
        el(
          "p",
          filtered
            ? "试试其他关键词或重置筛选。"
            : s.view === "market"
              ? "可以同步 MaiBot 目录，或导入本机的原生插件包。"
              : "可以在市场中浏览本机目录。",
        ),
      );
      if (
        filtered &&
        s.view !== "installed" &&
        source.value !== "aionema" &&
        !data.refreshed_at
      )
        empty.append(
          el("p", "要查找更多 MaiBot 插件，请先同步 MaiBot 目录。", "small"),
        );
      list.append(empty);
    }
  }
  function selectView(s) {
    for (const b of $("plugins-views").querySelectorAll("button"))
      b.setAttribute("aria-pressed", String(b.dataset.pluginView === s.view));
    compatible.setAttribute(
      "aria-pressed",
      String(status.value === "compatible"),
    );
  }
  async function load(s, success = "", focus = false) {
    if (!active(s)) return;
    stopSearch(s);
    const controller = new AbortController();
    s.query = controller;
    const valid = () => active(s) && !controller.signal.aborted;
    const params = new URLSearchParams({
      q: search.value.trim(),
      source: source.value,
      status: status.value,
      category: category.value,
      sort: sort.value,
      view: s.view,
      page: String(s.page),
    });
    selectView(s);
    list.inert = true;
    list.setAttribute("aria-busy", "true");
    count.textContent = "正在读取本机目录…";
    $("plugins-pages").hidden = true;
    $("plugins-retry").hidden = true;
    message(notice, "");
    try {
      if (Array.from(search.value.trim()).length > 120)
        throw new Error("搜索词最多 120 个字符。");
      const result = await request(
        s.base + "?" + params,
        "GET",
        undefined,
        controller.signal,
      );
      const data = await result.json();
      if (!valid()) return;
      if (!data.items.length && data.total && s.page > 1) {
        s.page = 1;
        return load(s, success, focus);
      }
      display(s, data);
      if (dialog.open && detail) {
        const updated = data.items.find((v) => v.key === detail.item.key);
        if (updated) show(s, updated, success);
        else dialog.close();
      }
      if (!dialog.open) {
        message(notice, success);
        if (focus) count.focus();
      }
    } catch (error) {
      if (!valid() || stale(error)) return;
      dialog.close();
      clearDetail();
      list.replaceChildren();
      count.textContent = "暂时无法显示结果";
      message(notice, (success ? success + " " : "") + error.message, true);
      $("plugins-retry").hidden = false;
    } finally {
      if (valid()) {
        list.inert = false;
        list.removeAttribute("aria-busy");
      }
    }
  }
  function filter(delay = false) {
    const s = session;
    if (!active(s) || s.busy) return;
    stopSearch(s);
    s.page = 1;
    selectView(s);
    if (!delay) return load(s);
    list.inert = true;
    $("plugins-pages").hidden = true;
    s.timer = setTimeout(() => load(s), 260);
  }
  $("plugins-views").onclick = (event) => {
    const target = event.target.closest("[data-plugin-view]");
    if (!target || !active(session) || session.busy) return;
    session.view = target.dataset.pluginView;
    filter();
  };
  query.onsubmit = (event) => {
    event.preventDefault();
    filter();
  };
  search.oninput = (e) => {
    if (!e.isComposing) filter(true);
  };
  search.oncompositionend = () => filter(true);
  source.onchange =
    category.onchange =
    sort.onchange =
    status.onchange =
      () => filter();
  compatible.onclick = () => {
    status.value = status.value === "compatible" ? "all" : "compatible";
    filter();
  };
  $("plugins-reset").onclick = () => {
    query.reset();
    filter();
  };
  for (const [id, delta] of [
    ["prev", -1],
    ["next", 1],
  ]) {
    $("plugins-" + id).onclick = () => {
      if (!active(session) || session.busy) return;
      session.page = Math.max(1, session.page + delta);
      load(session, "", true);
    };
  }

  function metadata(item) {
    const dl = el("dl", undefined, "plugin-meta");
    const upstream = item.source === "maibot" && !item.installed;
    const pairs = [
      ["插件 ID", item.id],
      ["来源", sourceName(item)],
      ["分类", categoryName(item)],
      ["作者", item.author],
      ["目录版本", item.catalog_version || item.version],
      ["许可证", item.license],
      ["代码仓库", item.repository],
      ["标签", item.tags.join("、")],
      [upstream ? "上游声明" : "所需权限", permissionText(item.capabilities)],
    ];
    if (item.installed) pairs.push(["主体安装状态", installation(item)]);
    if (item.upstream_commit) pairs.push([item.installed ? "已安装提交" : "上游提交", item.upstream_commit]);
    if (item.catalog_commit && item.catalog_commit !== item.upstream_commit)
      pairs.push(["目录提交", item.catalog_commit]);
    if (item.package_sha256)
      pairs.push(["入口文件 SHA-256", item.package_sha256]);
    if (!item.installed && item.settings.length)
      pairs.push([
        "配置项",
        item.settings.map((setting) => setting.label || setting.key).join("、"),
      ]);
    if (item.update && item.update_capabilities)
      pairs.push(["新版权限", permissionText(item.update_capabilities)]);
    for (const [label, value] of pairs)
      dl.append(el("dt", label), el("dd", value || "未提供"));
    if (item.extra_files?.length) {
      const files = el("details", undefined, "plugin-files");
      files.append(
        el("summary", "查看 " + item.extra_files.length + " 个文件的 SHA-256"),
      );
      for (const file of item.extra_files)
        files.append(el("strong", file.name), el("code", file.sha256));
      const row = el("dd");
      row.append(files);
      dl.append(el("dt", "附加模块"), row);
    }
    return dl;
  }
  function hookAccess(body, item) {
    const kinds = Object.keys(hooks).filter(
      (kind) =>
        item.capabilities.includes(kind) ||
        item.components.some((c) => c.kind === kind) ||
        (!item.installed && item.hook_kind === kind),
    );
    if (!kinds.length) return;
    const section = el("section", undefined, "plugin-hooks");
    const effects = el("dl", undefined, "plugin-meta");
    for (const kind of kinds)
      effects.append(el("dt", hooks[kind].label), el("dd", hooks[kind].effect));
    section.append(
      el("h3", "聊天钩子"),
      el(
        "p",
        "启用后自动作用于该人格所有现有和未来的普通群聊与私聊。",
        "small",
      ),
      effects,
    );
    body.append(section);
  }
  function componentList(item) {
    const section = el("section");
    section.append(el("h3", "组件"));
    if (item.components.some((c) => isHook(c.kind)))
      section.append(
        el(
          "p",
          "同一阶段按顺序值从小到大执行（−100 至 100，默认 0）。",
          "small",
        ),
      );
    for (const c of item.components) {
      const row = el("div", undefined, "plugin-component");
      row.append(el("strong", componentName(c)));
      if (isHook(c.kind))
        row.append(el("span", "顺序 " + (c.order ?? 0), "plugin-badge"));
      if (c.kind === "tool" || c.kind === "event")
        row.append(el("span", "仅调试", "plugin-badge"));
      row.append(el("p", c.description, "small"));
      if (c.kind === "command") {
        row.append(el("code", "/" + item.id + ":" + c.name));
        if (!["source", "knowledge"].includes(c.name))
          row.append(el("p", "未重名时可简写为 /" + c.name, "small"));
      }
      section.append(row);
    }
    return section;
  }
  function settings(d) {
    const section = el("section", undefined, "fields");
    section.id = "plugin-settings";
    section.append(el("h3", "主体配置 · 所有现有和未来会话"));
    d.fields = [];
    for (const setting of d.item.settings) {
      const value = Object.hasOwn(d.item.config || {}, setting.key)
        ? d.item.config[setting.key]
        : setting.default;
      const row = el("label");
      const title = el("span", setting.label || setting.key);
      if (setting.label && setting.label !== setting.key)
        title.append(" ", el("code", setting.key, "small"));
      row.append(title);
      const input = el(setting.kind === "strings" ? "textarea" : "input");
      input.autocomplete = "off";
      input.dataset.setting = setting.key;
      if (setting.kind === "boolean") {
        row.className = "source-option";
        input.type = "checkbox";
        input.checked = value === true;
        row.prepend(input);
      } else if (setting.kind === "strings") {
        input.rows = 3;
        input.spellcheck = false;
        input.value = JSON.stringify(value);
        row.append(
          input,
          el(
            "span",
            '填写 JSON 字符串数组，如 ["你好", "早安"]。最多 64 项，每项最多 256 个 UTF-8 字节。清空请填 []。',
            "small",
          ),
        );
      } else {
        if (setting.kind === "integer" || setting.kind === "number") {
          input.type = "number";
          input.required = true;
          if (setting.kind === "integer") {
            input.min = "-2147483648";
            input.max = "2147483647";
            input.step = "1";
          } else input.step = "any";
        }
        input.value = value ?? "";
        row.append(input);
      }
      input.oninput = () => {
        input.setCustomValidity("");
        if (d.consent) {
          d.consent.checked = false;
          d.enable.disabled = true;
        }
      };
      section.append(row);
      d.fields.push({ setting, input });
    }
    return section;
  }
  function config(d) {
    const values = Object.create(null);
    for (const { setting, input } of d.fields || []) {
      let value = input.value;
      input.setCustomValidity("");
      if (setting.kind === "boolean") value = input.checked;
      else if (setting.kind === "integer" || setting.kind === "number") {
        value = input.valueAsNumber;
        if (!Number.isFinite(value))
          input.setCustomValidity("请填写有限数值。");
      } else if (setting.kind === "strings") {
        try {
          value = JSON.parse(input.value);
        } catch {
          value = null;
        }
        if (!Array.isArray(value) || value.some((v) => typeof v !== "string"))
          input.setCustomValidity(
            '请填写 JSON 字符串数组，如 ["你好", "早安"]。',
          );
        else if (value.length > 64)
          input.setCustomValidity("字符串数组最多 64 项。");
        else {
          const index = value.findIndex((v) => bytes(v) > 256);
          if (index >= 0)
            input.setCustomValidity(
              "第 " + (index + 1) + " 项超过 256 个 UTF-8 字节。",
            );
        }
      } else if (setting.kind === "text" && bytes(value) > 1024)
        input.setCustomValidity("每项文本配置最多 1024 字节。");
      if (!input.reportValidity()) return null;
      values[setting.key] = value;
    }
    return values;
  }
  function action(d, key, label, cls) {
    const control = button(
      label,
      () => {
        if (detail === d) manage(d.session, d.item, key);
      },
      cls,
    );
    control.id = "plugin-" + key;
    return control;
  }
  function removal(d) {
    const section = el("section", undefined, "plugin-removal");
    const prompt = el("div");
    const open = button("卸载", () => {
      open.hidden = true;
      prompt.hidden = false;
      cancel.focus();
    });
    open.id = "plugin-remove-open";
    const cancel = button("取消", () => {
      prompt.hidden = true;
      open.hidden = false;
      open.focus();
    });
    const row = el("div", undefined, "rowhead");
    row.append(cancel, action(d, "remove", "确认卸载", "plugin-danger"));
    prompt.append(
      el("p", "确认从 " + lifeLabel() + " 卸载「" + d.item.name +
        "」？该主体所有现有和未来会话都会失去此插件。"),
      row,
    );
    prompt.hidden = true;
    section.append(open, prompt);
    return section;
  }
  function preview(output, kind, input, data) {
    const rows = el("dl", undefined, "plugin-meta");
    const add = (label, text) => rows.append(el("dt", label), el("dd", text));
    let status;
    if (kind === "filter_history") {
      const roles = input ? input.split(",") : [];
      const omitted = new Set(data.omit);
      const kept = roles.filter((_, i) => !omitted.has(i));
      status = omitted.size
        ? "已隐藏 " + omitted.size + " 条助手回复"
        : "未隐藏历史";
      add("筛选前", roles.join(", ") || "无历史");
      if (omitted.size)
        add(
          "隐藏位置",
          [...omitted]
            .map((i) => "第 " + (i + 1) + " 条（下标 " + i + "）")
            .join("、"),
        );
      add("筛选后", kept.join(", ") || "无剩余历史");
    } else if (kind === "before_plan") {
      status = data.text ? "将向规划模型追加提示" : "未追加提示";
      add("当前消息", input || "空");
      add("追加提示", data.text || "无");
    } else if (kind === "after_reply" || kind === "before_send") {
      status = data.blocked
        ? "已拦截"
        : data.text === input
          ? "保留原文"
          : "已改写";
      add("处理前", input || "空");
      add("处理后", data.blocked ? "不发送" : data.text || "空");
    } else {
      status = "调试完成";
      add("返回内容", data.text || "无文本返回");
    }
    add("运行日志", data.logs.join("\n") || "无日志");
    output.replaceChildren(
      el("strong", status, data.blocked ? "feedback" : "plugin-state"),
      rows,
    );
  }
  function debug(d) {
    const box = el("details");
    box.id = "plugin-debug";
    const fields = el("div", undefined, "fields");
    const select = el("select"),
      text = el("textarea"),
      output = el("div");
    select.id = "plugin-component";
    text.id = "plugin-input";
    text.rows = 3;
    text.autocomplete = "off";
    text.spellcheck = false;
    output.id = "plugin-output";
    output.setAttribute("role", "status");
    for (const [i, c] of d.item.components.entries())
      select.append(new Option(componentName(c), String(i)));
    const run = button(
      "运行一次",
      async () => {
        const s = d.session;
        if (!active(s) || detail !== d || d.invocation || s.busy || !box.open)
          return;
        let input = text.value;
        const component = d.item.components[select.selectedIndex];
        const maxBytes = isHook(component.kind) ? 16384 : 4096;
        if (bytes(input) > maxBytes) {
          output.textContent = "模拟输入最多 " + maxBytes + " 字节。";
          return;
        }
        if (component.kind === "filter_history") {
          const roles = input.trim()
            ? input.split(",").map((role) => role.trim())
            : [];
          if (
            roles.length > 64 ||
            roles.some((r) => !["user", "assistant"].includes(r))
          ) {
            output.textContent =
              "最多 64 个角色，用英文逗号分隔，如 user,assistant,user。";
            return;
          }
          input = roles.join(",");
        }
        const controller = new AbortController();
        d.invocation = controller;
        run.disabled = true;
        output.textContent = "正在本机运行…";
        const valid = () =>
          active(s) &&
          dialog.open &&
          detail === d &&
          d.invocation === controller &&
          box.open;
        try {
          const result = await request(
            s.base + "/invoke",
            "POST",
            {
              key: d.item.key,
              version_token: d.item.version_token,
              kind: component.kind,
              name: component.name,
              text: input,
            },
            controller.signal,
          );
          const data = await result.json();
          if (!valid()) return;
          preview(output, component.kind, input, data);
        } catch (error) {
          if (valid() && !stale(error)) output.textContent = error.message;
        } finally {
          if (valid()) {
            d.invocation = null;
            run.disabled = false;
          }
        }
      },
      "primary",
    );
    run.id = "plugin-invoke";
    const erase = () => {
      d.invocation?.abort();
      d.invocation = null;
      run.disabled = false;
      output.textContent = "";
    };
    const componentLabel = el("label", "选择组件"),
      inputLabel = el("label");
    componentLabel.htmlFor = select.id;
    inputLabel.htmlFor = text.id;
    text.oninput = erase;
    select.onchange = () => {
      erase();
      const { kind } = d.item.components[select.selectedIndex];
      inputLabel.textContent = isHook(kind) ? hooks[kind].input : "模拟输入";
      text.value = "";
      text.placeholder = kind === "filter_history" ? "user,assistant,user" : "";
      text.autocapitalize = kind === "filter_history" ? "none" : "sentences";
    };
    select.onchange();
    box.ontoggle = () => {
      if (!box.open) {
        erase();
        text.value = "";
      }
    };
    fields.append(
      el(
        "p",
        "仅运行选中的组件，使用已保存的配置、临时空存储和手工输入。调试不读取实际会话，不发送消息，不保存本轮修改。",
        "small",
      ),
      componentLabel,
      select,
      inputLabel,
      text,
      run,
      output,
    );
    box.append(el("summary", "调试组件"), fields);
    d.stopDebug = erase;
    return box;
  }

  function show(s, item, success = "") {
    if (!active(s)) return;
    clearDetail();
    const d = { session: s, item };
    detail = d;
    const body = $("plugin-body");
    const allowed = item.status === "compatible" || item.status === "inspected";
    const candidate = item.status === "candidate";
    $("plugin-name").textContent = item.name;
    $("plugin-context").textContent = lifeScope();
    message(feedback, success);
    const heading = el("div", undefined, "rowhead");
    heading.append(badge(item), el("span", item.reason, "small"));
    body.append(
      heading,
      el("p", item.description || "暂无说明"),
      metadata(item),
    );
    hookAccess(body, item);
    if (candidate)
      body.append(
        el(
          "p",
          "检查会下载固定提交的清单、入口源码及所需的相对导入模块，在本机分析声明，不执行插件。外部依赖、平台适配器及未适配的钩子可能无法使用。",
          "small",
        ),
      );
    if (allowed || candidate || item.installed)
      body.append(
        el(
          "p",
          "插件在本机运行代码，独立进程不具备安全沙箱的隔离能力。请核对来源和权限，只启用你信任的插件。",
          "plugin-warning",
        ),
      );
    if (!s.python && (allowed || candidate))
      body.append(
        el(
          "p",
          item.source === "maibot" ? "检查、安装和运行 MaiBot 插件需要本机 Python 3.10 或更新版本。" : "未检测到 Python。可先安装原生包，启用和调试需要本机 Python。",
          "feedback",
        ),
      );
    if (item.installed && allowed && item.settings.length) {
      const fields = settings(d);
      fields.append(action(d, "configure", "保存主体配置"));
      body.append(fields);
    }
    const actions = el("div", undefined, "rowhead plugin-actions");
    if (!item.installed && allowed && (s.python || item.source === "aionema"))
      actions.append(action(d, "install", "安装", "primary"));
    if (!item.installed && candidate && s.python)
      actions.append(action(d, "install", "检查并安装", "primary"));
    if (item.installed) {
      if (item.enabled) actions.append(action(d, "disable", "停用"));
      else if (allowed && s.python) {
        const label = el("label", undefined, "plugin-consent");
        const consent = el("input");
        consent.type = "checkbox";
        consent.id = "plugin-consent";
        consent.autocomplete = "off";
        d.consent = consent;
        label.append(
          consent,
          el(
            "span",
            "我信任当前安装版本的代码，授权它在该主体所有现有和未来会话中运行并使用所列权限。",
          ),
        );
        body.append(label);
        d.enable = action(d, "enable", "授权并启用", "primary");
        d.enable.disabled = true;
        consent.onchange = () => {
          d.enable.disabled = !consent.checked;
        };
        actions.append(d.enable);
      }
      if ((allowed || candidate) && item.update && (s.python || item.source === "aionema"))
        actions.append(
          action(
            d,
            "update",
            "更新" + (item.update_version ? "至 " + item.update_version : ""),
          ),
        );
      if (allowed && item.rollback_version)
        actions.append(
          action(d, "rollback", "回退至 " + item.rollback_version),
        );
    }
    if (actions.childElementCount) body.append(actions);
    if (item.installed && allowed && (item.update || item.rollback_version))
      body.append(
        el("p", "更新或回退会在主体的所有会话停用插件并重置插件业务数据，请先核对版本和权限。", "small"),
      );
    if (item.components.length) body.append(componentList(item));
    if (
      allowed &&
      item.installed &&
      item.enabled &&
      s.python &&
      item.components.length
    )
      body.append(debug(d));
    if (item.installed) body.append(removal(d));
    if (!dialog.open) dialog.showModal();
    dialog.scrollTop = 0;
    $("plugin-name").focus({ preventScroll: true });
  }

  const saved = {
    install: "已为该主体安装，尚未授权运行。",
    enable: "已为该主体所有现有和未来会话启用。",
    disable: "已为该主体的全部会话停用。",
    configure: "主体配置已保存，所有现有和未来会话使用同一份配置。",
    remove: "已从该主体的全部会话卸载。",
    update: "已为该主体更新并停用插件，请重新核对权限。",
    rollback: "已为该主体回退版本并停用插件。",
  };
  function manage(s, item, action) {
    if (!active(s) || s.busy) return;
    const data = { key: item.key, version_token: item.version_token, action };
    if (action === "enable" || action === "configure") {
      if (detail?.item !== item || !dialog.open) return;
      if (action === "enable") {
        if (!detail.consent?.checked || !s.python) return;
        data.confirm = true;
      }
      if (detail.fields) {
        data.config = config(detail);
        if (!data.config) return;
      }
    }
    if (action === "remove") data.confirm = true;
    return write(s, "manage", data, saved[action]);
  }
  function busy(s, value) {
    s.busy = value;
    market.inert = tools.inert = $("plugin-body").inert = value;
    file.disabled = value;
    submitFile.disabled = value || !file.files.length;
    $("plugin-body").setAttribute("aria-busy", String(value));
  }
  async function write(s, operation, body, success) {
    if (!active(s) || s.busy) return;
    const interrupted = list.inert;
    stopSearch(s);
    detail?.stopDebug?.();
    if (detail?.consent) {
      detail.consent.checked = false;
      detail.enable.disabled = true;
    }
    busy(s, true);
    const controller = new AbortController();
    s.write = controller;
    const target = () =>
      importer.open ? fileNote : dialog.open ? feedback : notice;
    message(
      target(),
      operation === "refresh" ? "正在同步 MaiBot 目录信息…" : "正在处理…",
    );
    try {
      await request(s.base + "/" + operation, "POST", body, controller.signal);
      if (!active(s)) return;
      if (operation === "import") {
        importer.close();
        clearFile();
        query.reset();
        source.value = "aionema";
        s.view = "market";
        s.page = 1;
      }
      if (operation === "manage" && body.action === "remove") dialog.close();
      await load(s, success);
    } catch (error) {
      if (!active(s) || stale(error)) return;
      if (interrupted) await load(s);
      if (!active(s)) return;
      const prefix =
        operation === "refresh" ? "同步失败，保留上次读取的目录。" : "";
      message(target(), prefix + error.message, true);
    } finally {
      if (active(s)) {
        s.write = null;
        busy(s, false);
        list.inert = false;
        list.removeAttribute("aria-busy");
      }
    }
  }
  $("plugins-sync").onclick = () =>
    write(session, "refresh", {}, "已同步 MaiBot 目录信息。");
  $("plugins-import-open").onclick = () => {
    if (!active(session) || session.busy) return;
    clearFile();
    importer.showModal();
    file.focus();
  };
  file.onchange = () => {
    const selected = file.files[0];
    fileNote.textContent = !selected
      ? ""
      : !selected.name.toLowerCase().endsWith(".aionema-plugin")
        ? "请选择 .aionema-plugin 文件。"
        : !selected.size || selected.size > 512 * 1024
          ? "文件不能为空或超过 512 KiB。"
          : "";
    submitFile.disabled = !selected || !!fileNote.textContent;
  };
  $("plugins-import-form").onsubmit = (event) => {
    event.preventDefault();
    if (!importer.open || submitFile.disabled || !file.files.length) return;
    write(
      session,
      "import",
      file.files[0],
      "已导入本机目录。安装和授权需单独操作。",
    );
  };
  enter();
})();
