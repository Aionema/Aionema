"use strict";

// Only the host talks to registries or runs plugin code. All catalog fields,
// configuration labels and component output are untrusted text.
(() => {
  const market = $("plugins-market"),
    tools = $("plugins-tools"),
    retained = $("plugins-retained"),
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
    catalog = $("plugins-catalog"),
    page = $("plugin-page"),
    feedback = $("plugin-notice"),
    importer = $("plugins-import-dialog"),
    file = $("plugins-file"),
    submitFile = $("plugins-import"),
    fileNote = $("plugins-import-note");
  // Translate only host-supplied catalog notices. Plugin text and output are verbatim.
  const reasons = new Map([
    ["固定默认分支的提交后，可检查并安装。", "Pin a commit from the default branch to inspect and install it."],
    ["此开发版本暂不支持安装。", "This development version uses unsupported features."],
    ["已固定开发提交。检查新的提交不会替换当前安装。", "Checking a new commit leaves the installed version in place."],
    ["开发清单已更新。请固定新提交后核对。", "The development manifest changed. Pin a commit to review it."],
    ["内置原生 SDK 示例。", "Built-in example for the native SDK."],
    ["本机导入的原生插件。", "Native plugin imported on this device."],
    ["恒宇目录收录的原生插件。", "Native plugin listed in the Aionema catalog."],
    ["此插件的所有发布版本均已撤下。", "All releases of this plugin have been withdrawn."],
    ["当前系统没有适用的发布版本。", "No release supports this operating system."],
    ["已安装版本已撤下，请核对可用更新。", "The installed version was withdrawn. Review available updates."],
    [
      "安装时检查依赖和接口。",
      "Aionema checks dependencies and interfaces during installation.",
    ],
    [
      "已安装的发布版本不再匹配目录，已停用。",
      "Disabled because the installed release no longer matches the catalog.",
    ],
    [
      "上游版本已变更，运行已停用。请重新检查并更新。",
      "The upstream version changed. Inspect and update the plugin to run it again.",
    ],
    ["此版本需要其他插件或尚不支持的依赖格式。", "This release needs another plugin or an unsupported dependency format."],
    ["当前目录已不再提供此版本。", "This version is no longer in the catalog."],
    ["当前安装仍在发布目录中。", "The installed version is still listed in the release catalog."],
    [
      "发布包未使用受支持的第 2 版插件清单。",
      "This release needs a supported v2 plugin manifest.",
    ],
    [
      "发布包的提交、插件标识或版本与清单不符。",
      "The release commit, plugin ID or version differs from the manifest.",
    ],
    ["清单需要有效的 MaiBot 宿主版本上下限。", "The manifest needs valid minimum and maximum MaiBot host versions."],
    ["清单需要有效的 MaiBot SDK 版本上下限。", "The manifest needs valid minimum and maximum MaiBot SDK versions."],
    ["宿主版本范围未覆盖已接入的 MaiBot 1.3 或 1.4 版本。", "The host range excludes the supported MaiBot 1.3 and 1.4 versions."],
    ["找不到同时满足宿主和插件要求的 MaiBot SDK 版本。", "No supported MaiBot SDK version meets both the host and plugin requirements."],
    ["上游缺少可核验的发布索引。", "The upstream release index could not be verified."],
    [
      "目录与版本索引中的仓库不一致。",
      "The catalog and release index point to different repositories.",
    ],
    ["无法识别上游的发布版本号。", "Unrecognized upstream release version."],
    ["上游的同一版本有多条记录。", "The upstream index lists this version more than once."],
    [
      "已跳过上游撤回或封禁的版本。此版本尚未在恒宇中验证。",
      "Skipped withdrawn or blocked versions. This release is unverified in Aionema.",
    ],
    [
      "此版本的 SDK、依赖与运行能力尚未在恒宇中验证。",
      "Aionema has yet to verify the SDK, dependencies and runtime capabilities for this version.",
    ],
    [
      "上游已撤回或封禁可选版本。",
      "The upstream project withdrew or blocked the available releases.",
    ],
    ["上游已封禁此版本。", "The upstream project blocked this version."],
    ["上游没有可用的稳定发布包。", "No stable upstream release is available."],
    ["同步 MaiBot 目录，获取适用于当前 SDK 的发布版本。", "Sync the MaiBot catalog to find releases for the current SDK."],
    ["上游已归档此插件。", "The upstream project archived this plugin."],
    [
      "规划时隐藏助手之前的回复，保留用户消息和原始记录。",
      "Hides earlier assistant replies during planning. User messages and original records stay intact.",
    ],
    [
      "发送前按设定概率去掉「属于是」等口头禅。",
      "Uses the configured probability to remove filler phrases such as “属于是” before sending.",
    ],
    [
      "用 /birthday 查询生日。生日当天，模型会收到一条生日提示。",
      "Use /birthday to check birthdays. The model receives a reminder on the day.",
    ],
    [
      "在调试面板中预览 side_reply 生成的旁白。",
      "Preview narration from side_reply in the debugger.",
    ],
  ]);
  function catalogNotice(reason) {
    if (!reason || uiLocale() !== "en") return reason;
    const inspected = "已完成静态检查，组件需在本机试运行。";
    if (reason.startsWith(inspected))
      return (
        "Static checks passed. Test the components locally. " + reason.slice(inspected.length)
      );
    return reasons.get(reason) ?? reason;
  }
  const statuses = {
    compatible: uiText("本机兼容", "Locally compatible"),
    preview: uiText("待固定提交", "Select a commit"),
    candidate: uiText("可检查", "Ready to inspect"),
    inspected: uiText("可试运行", "Ready to test"),
    refresh: uiText("需同步目录", "Sync required"),
    unverified: uiText("未验证", "Unverified"),
    incompatible: uiText("不兼容", "Incompatible"),
    withdrawn: uiText("已撤下", "Withdrawn"),
  };
  const hooks = {
    filter_history: {
      label: uiText("历史筛选", "History filter"),
      permission: uiText("隐藏部分助手历史", "Hide selected assistant replies"),
      effect: uiText(
        "仅读取历史角色顺序，可让模型在本轮看不到指定的助手回复。原记录保留。",
        "Reads the sequence of roles only. The plugin can hide selected assistant replies from the model for this turn. Original records stay intact.",
      ),
      input: uiText(
        "历史角色（用英文逗号分隔 user 和 assistant，最多 64 项，留空表示无历史）",
        "History roles (up to 64 comma-separated user or assistant entries, blank for no history)",
      ),
    },
    filter_recall: {
      label: uiText("检索筛选", "Recall filter"),
      permission: uiText("读取并筛选本轮目录与整理结果", "Read and filter recalled entries"),
      effect: uiText(
        "读取本轮获准条目的类别、来源类型、标签和内容。可让模型本轮跳过部分条目，原话和目录保留。",
        "Reads the category, basis, label and detail of authorized entries. It can hide entries for this turn. Chat text and the catalog stay intact.",
      ),
    },
    filter_learning: {
      label: uiText("学习筛选", "Learning filter"),
      permission: uiText("读取并筛选模型学习提案", "Read and filter learning proposals"),
      effect: uiText(
        "读取通过原文核对的模型提案，可跳过部分提案。自动记录的原话和明确释义保留。",
        "Reads model proposals checked against the source. It can omit proposals. Original messages and directly observed definitions stay intact.",
      ),
    },
    before_plan: {
      label: uiText("规划前提示", "Planning hint"),
      permission: uiText("追加规划提示", "Add a planning hint"),
      effect: uiText(
        "读取当前消息，可向规划模型追加提示，影响是否发言和回复内容。",
        "Reads the current message and can add a hint that influences whether and how the model replies.",
      ),
      input: uiText("模拟当前消息", "Simulated current message"),
    },
    after_reply: {
      label: uiText("回复后处理", "Reply editing"),
      permission: uiText("改写或拦截生成的回复", "Edit or block the generated reply"),
      effect: uiText(
        "读取模型生成的回复，可改写原意或拦截回复。",
        "Reads the generated reply and can change its meaning or block it.",
      ),
      input: uiText("模拟生成的回复", "Simulated generated reply"),
    },
    before_send: {
      label: uiText("发送前处理", "Before sending"),
      permission: uiText("改写或拦截发送", "Edit or block outgoing text"),
      effect: uiText(
        "读取待发送文本，群聊中还可能收到群号。可改写内容或拦截整条回复。",
        "Reads outgoing text and may receive the group ID in group chats. It can edit or block the entire reply.",
      ),
      input: uiText(
        "模拟待发送文本（调试时不提供群号）",
        "Simulated outgoing text (group ID unavailable in the debugger)",
      ),
    },
  };
  const isCandidateFilter = (kind) => kind === "filter_learning" || kind === "filter_recall";
  const isHook = (kind) => Object.hasOwn(hooks, kind);
  const deliveryStatuses = {
    uncertain: uiText("结果未知", "Unknown"),
    delivered: uiText("已送达", "Delivered"),
    rejected: uiText("已拒绝", "Rejected"),
    suppressed: uiText("已拦截", "Blocked"),
  };
  const observers = {
    message_observed: {
      label: uiText("新消息", "New message"),
      permission: uiText("订阅普通消息正文", "Read incoming messages"),
      fields: uiText("本条普通消息的正文", "Text of the current non-command message"),
      input: uiText("模拟普通消息（最多 16 KiB）", "Simulated message (up to 16 KiB)"),
    },
    delivery_recorded: {
      label: uiText("投递回执", "Delivery receipt"),
      permission: uiText("订阅投递状态", "Read delivery status"),
      fields:
        uiText("投递状态（", "Delivery status (") +
        Object.values(deliveryStatuses).join(uiText("、", ", ")) +
        uiText("），不含正文", "), without message text"),
      input: uiText("模拟投递状态", "Simulated delivery status"),
    },
  };
  const isObserver = (kind) => Object.hasOwn(observers, kind);
  const deliveredOnly = (c) => c.kind === "delivery_recorded" && c.delivered_only === true;
  const automatic = { ...hooks, ...observers };
  const trigger = (kind) => (Object.hasOwn(automatic, kind) ? automatic[kind] : null);
  const components = {
    command: uiText("命令", "Command"),
    tool: uiText("工具", "Tool"),
    event: uiText("事件", "Event"),
  };
  function componentName(c) {
    const label = trigger(c.kind)?.label ?? components[c.kind];
    return label + " · " + c.name;
  }
  const categoryName = (item) =>
    Array.from(category.options).find((option) => option.value === item.category)?.text ||
    uiText("其他", "Other");
  const permissions = {
    reply: uiText("在触发命令的会话回复", "Reply in the chat that triggered the command"),
    planner_tool: uiText("允许规划模型调用只读工具", "Let the planner use read-only tools"),
    log: uiText("返回运行日志", "Return runtime logs"),
    storage: uiText("按来源读写插件数据", "Read and write plugin data by source"),
    "config.get": uiText("读取插件配置", "Read plugin settings"),
    "config.get_all": uiText("读取本插件的全部配置", "Read all settings for this plugin"),
    "send.text": uiText("发送文本", "Send text"),
    "send.image": uiText("在触发命令的会话回复一张图片", "Reply with one image in the triggering chat"),
    "send.emoji": uiText("以图片形式回复一个表情", "Reply with one emoji image"),
    "llm.get_available_models": uiText("读取已绑定的模型名称", "Read the assigned model ID"),
    "message.get_recent": uiText("读取触发命令的会话近期文字", "Read recent text in the triggering chat"),
    "message.get_by_id": uiText("按编号查阅本会话中的消息", "Look up a message by ID in this chat"),
    "message.get_by_time_in_chat": uiText("按时间查阅本会话中的消息", "Look up messages by time in this chat"),
    "message.count_new": uiText("统计本会话的新消息", "Count new messages in this chat"),
    "message.build_readable": uiText("将已读取的文字排成对话", "Format the retrieved text as a dialogue"),
    "llm.generate": uiText("用已绑定的模型生成文本", "Generate text with the assigned model"),
  };
  const bytes = (text) => new TextEncoder().encode(text).length;
  const sourceName = (item) =>
    item.source === "maibot"
      ? "MaiBot"
      : item.source === "aionema"
        ? "Aionema"
        : uiText("未知来源", "Unknown source");
  const channels = {
    registry: uiText("已收录", "Registry"),
    builtin: uiText("内置", "Built-in"),
    local: uiText("本机导入", "Local import"),
  };
  function origin(item, card = false) {
    const labels = [sourceName(item)];
    if (card) {
      labels.push(categoryName(item));
      if (item.development || item.installed_development)
        labels.push(uiText("开发分支", "Development"));
    }
    const label = el("span", labels.join(" · "), card ? "plugin-source" : "");
    if (item.source === "aionema" && Object.hasOwn(channels, item.channel))
      label.append(" ", el("span", channels[item.channel], "plugin-channel"));
    return label;
  }
  function installLabel(item) {
    const fresh = item.restorable?.length;
    if (item.publication?.bundled === false)
      return fresh ? uiText("下载并全新安装", "Download & install fresh") : uiText("下载并安装", "Download & install");
    return fresh ? uiText("全新安装", "Install fresh") : uiText("安装", "Install");
  }
  const remoteUpdate = (item) => item.source === "maibot" || item.update_publication?.bundled === false;
  const versionAction = (action) => action === "update" || action === "rollback";
  const reviewExpired = () => uiError("版本预览已失效，请重新检查。");
  const permissionText = (values) =>
    values
      .map((v) => {
        const action = trigger(v);
        if (action) return action.permission;
        return Object.hasOwn(permissions, v) ? permissions[v] : v;
      })
      .join(uiText("、", ", ")) || uiText("未声明", "None declared");
  let session = null,
    detail = null;

  function authorized() {
    return store.owner && canManageLife() && store.view === "plugins";
  }
  function active(s) {
    return (
      s && s === session && authorized() && !s.waiting && s.life === $("life-id").textContent
    );
  }
  function message(node, text, error = false) {
    node.textContent = text;
    node.classList.toggle("feedback", error);
    if (error && node.tabIndex === -1) node.focus();
  }
  function clearDetail() {
    detail?.invocation?.abort();
    detail?.docs?.abort();
    detail?.stopHistory?.();
    discardReview(detail);
    detail = null;
    replace("plugin-body");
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
    showPage(false);
    importer.close();
    clearDetail();
    clearFile();
    clearRetained();
    if (preserveFilters !== true) query.reset();
    compatible.setAttribute("aria-pressed", "false");
    for (const id of ["room", "notice", "count", "list", "snapshot", "registry-snapshot", "page"])
      replace("plugins-" + id);
    $("plugins-snapshot").removeAttribute("title");
    $("plugins-registry-snapshot").removeAttribute("title");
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
  function showPage(open) {
    catalog.hidden = open;
    page.hidden = !open;
    $("plugins").setAttribute("aria-labelledby", open ? "plugin-name" : "plugins-title");
  }
  function requestedKey() {
    if (!location.hash.startsWith("#/plugins?")) return null;
    return new URLSearchParams(location.hash.slice("#/plugins?".length)).get("pluginId") || null;
  }
  function entryUrl(item) {
    return "#/plugins?" + new URLSearchParams({ pluginId: item.key });
  }
  function openPlugin(s, item) {
    if (!active(s) || s.busy || list.inert) return;
    const pluginList = {
      life:s.life, operator:$("operator").textContent, query:search.value, source:source.value,
      category:category.value, status:status.value, sort:sort.value, view:s.view, page:s.page,
      top:window.scrollY, focus:item.key,
    };
    history.replaceState({pluginList}, "", "#/plugins");
    history.pushState({pluginList, fromCatalog:true}, "", entryUrl(item));
    stopSearch(s);
    s.key = item.key;
    show(s, item);
  }
  function restoreList(s) {
    const saved = history.state?.pluginList;
    if (!saved || saved.life !== s.life || saved.operator !== $("operator").textContent) return;
    search.value = saved.query;
    source.value = saved.source;
    category.value = saved.category;
    status.value = saved.status;
    sort.value = saved.sort;
    s.page = saved.page;
    s.view = saved.view;
    s.restore = saved;
  }
  function pageNotice(text, error = false) {
    clearDetail();
    const title = el("h1", uiText("插件详情", "Plugin details"));
    title.id = "plugin-name";
    title.tabIndex = -1;
    $("plugin-body").append(title);
    $("plugin-context").textContent = lifeScope();
    showPage(true);
    message(feedback, text, error);
    if (error)
      $("plugin-body").append(button(uiText("重新读取", "Retry"), () => load(session)));
  }
  function route(s) {
    const key = requestedKey();
    if (s.key === key) return;
    stopSearch(s);
    s.key = key;
    clearDetail();
    showPage(!!key);
    if (key) pageNotice(uiText("正在读取插件详情…", "Loading plugin details…"));
    else restoreList(s);
    load(s);
  }
  $("plugin-back").textContent = uiText("← 返回插件市场", "← Back to marketplace");
  $("plugin-back").onclick = () => {
    if (!active(session)) return;
    if (history.state?.fromCatalog) return history.back();
    history.replaceState(null, "", "#/plugins");
    route(session);
  };

  function enter() {
    if (active(session)) return route(session);
    const life = $("life-id").textContent;
    if (store.view !== "plugins" || !store.owner || store.continuity || $("workspace").hidden)
      return reset();
    // Keep filters and pagination when only the chat context changes.
    // Discard all previous authorization, configuration and debug data.
    const previous = session?.life === life ? session : null;
    reset(!!previous && !store.research);
    $("plugins-room").textContent = lifeScope();
    if (!store.dailyReady) {
      if (previous)
        session = { life, view: previous.view, page: previous.page, waiting: true };
      return message(
        notice,
        uiText("正在核对主体管理权限…", "Checking your access to this Life…"),
      );
    }
    if (store.research)
      return message(
        notice,
        uiText(
          "请先退出研究模式，再管理该主体的插件。",
          "Exit Research mode to manage plugins for this Life.",
        ),
      );
    if (store.lifecycle !== "active")
      return message(
        notice,
        uiText("唤醒主体后即可管理插件。", "Wake this Life to manage plugins."),
      );
    session = {
      life,
      base: "/api/plugins",
      view: previous?.view || "market",
      page: previous?.page || 1,
      busy: false,
    };
    tools.hidden = market.hidden = false;
    route(session);
  }
  document.addEventListener("aionema-plugins-context", enter);
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);
  importer.addEventListener("close", () => {
    if (!importer.open) clearFile();
  });
  $("plugins-retry").onclick = () => {
    if (active(session)) return load(session);
    reset();
    initialize().catch(() => {
      message(
        notice,
        uiText("无法重新核对权限，请重新登录。", "Could not verify access. Sign in again."),
        true,
      );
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
        ? uiText(
            "插件版本或主体状态已变化，请重新读取后核对。",
            "The plugin version or Life status has changed. Refresh and review.",
          )
        : uiText(
            "该主体的插件管理权限已失效，请重新核对。",
            "Your permission to manage plugins for this Life has expired. Check your access again.",
          ),
      true,
    );
    $("plugins-retry").hidden = false;
    return true;
  }
  function badge(item) {
    let text = Object.hasOwn(statuses, item.status)
      ? statuses[item.status]
      : uiText("未验证", "Unverified");
    if (item.source === "maibot" && item.status === "compatible") {
      if (isHook(item.hook_kind)) text = hooks[item.hook_kind].label;
      else if (item.simulation_only) text = uiText("工具模拟", "Tool simulation");
      else if (item.components.some((c) => c.kind === "command"))
        text = uiText("命令兼容", "Command support");
    }
    if (item.maibot_compatibility?.level === "partial") text = uiText("部分支持", "Partial support");
    if (item.installed && item.publication?.withdrawn) text = statuses.withdrawn;
    const node = el("span", text, "plugin-badge");
    node.classList.toggle("compatible", item.status === "compatible");
    return node;
  }
  function installation(item) {
    if (!item.installed) return "";
    const state = item.enabled ? uiText("已启用", "Enabled") : needsPackages(item) && !item.environment
      ? uiText("待准备依赖", "Setup required") : uiText("已停用", "Disabled");
    return (
      state +
      " · " +
      (item.installed_version || item.version) +
      (item.update
        ? uiText(" · 可更新", " · Update available") +
          (item.update_version ? uiText("至 ", " to ") + item.update_version : "")
        : "")
    );
  }
  const healthLabels = {
    unavailable: uiText("版本不可用", "Version unavailable"),
    disabled: uiText("已停用", "Disabled"),
    python: uiText("缺少 Python", "Python unavailable"),
    dependencies: uiText("需准备依赖", "Package setup required"),
    idle: uiText("等待调用", "Idle"),
    healthy: uiText("运行正常", "Healthy"),
    degraded: uiText("运行异常", "Degraded"),
  };
  const callModes = {
    live: uiText("实际调用", "Live"),
    preview: uiText("试运行", "Test run"),
    lifecycle: uiText("管理操作", "Management"),
  };
  const lifecycleLabels = {
    install: uiText("安装", "Install"),
    restore: uiText("安装并恢复", "Install and restore"),
    enable: uiText("启用", "Enable"),
    disable: uiText("停用", "Disable"),
    configure: uiText("保存配置", "Save settings"),
    prepare: uiText("准备依赖", "Prepare packages"),
    update: uiText("更新", "Update"),
    rollback: uiText("回退", "Rollback"),
    clear_data: uiText("清空数据", "Clear data"),
    remove: uiText("卸载", "Uninstall"),
    reload: uiText("重载", "Reload"),
    withdraw: uiText("版本撤下", "Version withdrawal"),
  };
  const callStatus = {
    ok: uiText("完成", "Completed"),
    blocked: uiText("已拦截", "Blocked"),
    timeout: uiText("超时", "Timed out"),
    invalid: uiText("结果无效", "Invalid result"),
    busy: uiText("插件忙", "Busy"),
    stale: uiText("旧结果已丢弃", "Stale result discarded"),
    failed: uiText("失败", "Failed"),
    model: uiText("模型调用失败", "Model request failed"),
    budget: uiText("额度不足", "Insufficient budget"),
    environment: uiText("依赖环境异常", "Package environment error"),
    python: uiText("Python 不可用", "Python unavailable"),
    dropped: uiText("队列丢弃", "Dropped from queue"),
    revoked: uiText("授权已撤销", "Permission revoked"),
  };
  const callAdvice = {
    timeout: uiText("检查组件和模型服务的响应时间。", "Check component and model response times."),
    invalid: uiText("核对组件返回格式和所需权限。", "Check the component’s output format and required permissions."),
    busy: uiText("等待当前调用结束后再试。", "Wait for the current call to finish and try again."),
    failed: uiText("核对配置，用模拟输入试运行组件。", "Check settings and test the component with sample input."),
    model: uiText("在模型服务中检查绑定的规划模型及连接。", "Check the assigned planner and its connection in Models."),
    budget: uiText("在来源与用量中核对主体和会话额度。", "Check Life and chat budgets in Sources & usage."),
    environment: uiText("停用插件后重新准备依赖。", "Disable the plugin and rebuild its packages."),
    python: uiText("安装 Python 3.10 或更新版本，再重启恒宇。", "Install Python 3.10 or later and restart Aionema."),
    dropped: uiText("检查订阅组件耗时和消息频率。", "Check how long subscriptions take and how often messages arrive."),
  };
  const failedCall = (entry) => !["ok", "blocked", "stale", "revoked"].includes(entry.status);
  const needsAttention = (health) =>
    ["unavailable", "python", "dependencies", "degraded"].includes(health.state);
  function cardHealth(line, health) {
    const failure = health.last_failure;
    const parts = health.state === "disabled" ? [] : [healthLabels[health.state]];
    if (failure) parts.push(uiText("最近失败 · ", "Last failure · ") + callStatus[failure.status], date(failure.at));
    line.textContent = parts.join(" · ");
    line.hidden = !parts.length;
    line.classList.toggle("plugin-health-issue", needsAttention(health));
  }
  function callName(entry) {
    if (entry.mode === "lifecycle") return lifecycleLabels[entry.kind] || entry.kind;
    const type = trigger(entry.kind)?.label || components[entry.kind] || entry.kind;
    return [type, entry.component].filter(Boolean).join(" · ");
  }
  function modelUsage(calls, tokens) {
    if (!calls) return "";
    const count = calls + uiText(" 次插件模型请求", calls === 1 ? " plugin model request" : " plugin model requests");
    const usage = tokens == null ? uiText("用量未知", "Usage unknown")
      : uiText("已知 ", "") + tokens.toLocaleString(uiLocale()) + uiText(" tokens", " known tokens");
    return count + " · " + usage;
  }
  function mark(item) {
    const node = el("span", Array.from(item.name.trim())[0] || "✦", "plugin-mark");
    node.setAttribute("aria-hidden", "true");
    node.dataset.category = item.category;
    return node;
  }
  function description(item) {
    return item.publication?.notes?.[uiLocale()] || item.description || uiText("暂无说明", "No description");
  }
  function card(s, item) {
    const row = el("article", undefined, "plugin-card");
    row.dataset.key = item.key;
    const heading = el("h3");
    const link = el("a", item.name, "plugin-details");
    link.href = entryUrl(item);
    link.onclick = (event) => {
      if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || event.button) return;
      event.preventDefault();
      openPlugin(s, item);
    };
    heading.append(link);
    const title = el("div", undefined, "plugin-title");
    title.append(heading, el("span", [item.author, item.version].filter(Boolean).join(" · "), "small"));
    const head = el("div", undefined, "plugin-heading");
    head.append(mark(item), title, badge(item));
    const actions = el("div", undefined, "rowhead");
    actions.append(origin(item, true));
    row.append(head, el("p", description(item), "plugin-summary"));
    if (item.installed) {
      actions.append(el("strong", installation(item), "plugin-state"));
      if (item.health) {
        const line = el("p", undefined, "plugin-health-line small");
        cardHealth(line, item.health);
        row.append(line);
      }
    } else if (item.status === "compatible" && (s.python || item.source === "aionema")) {
      actions.append(button(installLabel(item), () => manage(s, item, "install"), "primary plugin-install"));
    }
    row.append(actions);
    return row;
  }
  function snapshot(id, label, catalog, fallback) {
    const node = $(id);
    const state = catalog?.bundled || catalog?.refreshed_at == null ? fallback : date(catalog.refreshed_at);
    node.textContent = label + " · " + state;
    node.removeAttribute("title");
    if (catalog?.revision && catalog.revision !== "unversioned") {
      const version = uiText("目录版本 ", "Catalog revision ") + catalog.revision;
      node.title = version;
      const short = el("code", " · " + catalog.revision.slice(0, 8));
      short.setAttribute("aria-hidden", "true");
      node.append(short, el("span", " · " + version, "sr"));
    }
  }
  function storageSummary(data) {
    const rooms = data.rooms + uiText(" 个会话", data.rooms === 1 ? " chat" : " chats");
    const size = data.bytes.toLocaleString(uiLocale()) + uiText(" 字节", data.bytes === 1 ? " byte" : " bytes");
    return [rooms, size, data.history ? uiText("关联聊天历史", "Linked to chat history") : ""]
      .filter(Boolean).join(" · ");
  }
  const dataErrors = [
    uiError("请选择保留或清空插件数据。"),
    uiError("来源或读取权限已变化，无法沿用原有插件数据。"),
    uiError("插件状态已更新，剩余数据将在下次启动时清理。"),
  ];
  const retentionNote = uiText(
    "只保留各会话的插件存储，不含插件包、配置和授权。重新安装时，来源、版本和文件都相同才能恢复。",
    "Only per-chat data is kept. The package, settings and permissions are excluded. To restore the data, reinstall the same version and files from the same source.",
  );
  function archiveLabel(archive) {
    const stamp = new Date(archive.saved_at).toLocaleString(uiLocale(), {
      year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
      second: "2-digit", fractionalSecondDigits: 3,
    });
    return [archive.name, archive.version, stamp].join(" · ");
  }
  function archiveInfo(archive) {
    const info = el("span", undefined, "plugin-archive-info");
    const channel = archive.channel === "maibot" ? "MaiBot" : channels[archive.channel];
    info.append(el("strong", archiveLabel(archive)),
      el("span", [archive.id, channel, archive.publisher, archive.repository].filter(Boolean).join(" · "), "small"),
      el("span", storageSummary(archive)));
    return info;
  }
  function confirmation(label, description, commit, id, confirmLabel, style) {
    const box = el("div", undefined, "plugin-confirmation");
    const prompt = el("div");
    prompt.hidden = true;
    const open = button(label, () => {
      open.hidden = true;
      prompt.hidden = false;
      cancel.focus();
    }, style);
    const cancel = button(uiText("取消", "Cancel"), () => {
      prompt.hidden = true;
      open.hidden = false;
      open.focus();
    });
    const confirm = button(confirmLabel, () => {
      if (prompt.hidden) return;
      prompt.hidden = true;
      open.hidden = false;
      commit();
    }, style);
    open.id = id + "-open";
    confirm.id = id + "-confirm";
    const note = el("p", description);
    note.id = id + "-note";
    confirm.setAttribute("aria-describedby", note.id);
    const actions = el("div", undefined, "rowhead");
    actions.append(cancel, confirm);
    prompt.append(note, actions);
    box.append(open, prompt);
    return box;
  }
  function clearControl(label, description, commit, id) {
    const box = confirmation(label, description, commit, id, uiText("确认清空", "Confirm clear"), "plugin-danger");
    box.classList.add("plugin-clear-control");
    return box;
  }
  function clearRetained() {
    retained.ontoggle = null;
    retained.open = false;
    retained.hidden = true;
    replace("plugins-retained-list");
    replace("plugins-retained-summary");
  }
  function renderRetained(s, archives) {
    if (!archives.length) return clearRetained();
    retained.hidden = false;
    $("plugins-retained-summary").textContent =
      uiText("已保留的数据", "Retained data") + " · " + archives.length;
    retained.ontoggle = () => {
      const rows = $("plugins-retained-list");
      rows.replaceChildren();
      if (!retained.open || !active(s)) return;
      rows.append(el("p", retentionNote, "small"));
      for (const [index, archive] of archives.entries()) {
        const row = el("div", undefined, "plugin-archive");
        const description = uiText("永久清空这份数据？", "Permanently clear this copy?") +
          " " + archiveLabel(archive) + " · " + storageSummary(archive);
        const id = "plugin-retained-" + index;
        const clear = clearControl(uiText("清空数据", "Clear data"), description, async () => {
          if (!active(s) || s.busy || !retained.open || retained.inert || !rows.contains(row)) return;
          await write(s, "data/clear", { token: archive.token, confirm: true },
            uiText("已清空这份保留数据。", "Retained data cleared."));
          if (active(s) && page.hidden && !importer.open && !notice.classList.contains("feedback"))
            $(retained.hidden ? "plugins-count" : "plugins-retained-summary").focus();
        }, id);
        const info = archiveInfo(archive);
        info.id = id;
        row.append(info, clear);
        rows.append(row);
        $(id + "-open").setAttribute("aria-describedby", id);
      }
    };
    retained.ontoggle();
  }
  function display(s, data) {
    s.page = data.page;
    s.python = data.python === true;
    renderRetained(s, data.retained || []);
    $("plugins-python").hidden = s.python;
    snapshot("plugins-registry-snapshot", uiText("恒宇目录", "Aionema catalog"),
      data.registry, uiText("内置离线快照", "Bundled offline snapshot"));
    snapshot("plugins-snapshot", uiText("MaiBot 目录", "MaiBot catalog"),
      data, uiText("尚未同步", "Not synced yet"));
    count.textContent =
      data.total + uiText(" 个插件", data.total === 1 ? " plugin" : " plugins");
    const pages = Math.ceil(data.total / data.page_size);
    $("plugins-prev").disabled = s.page <= 1;
    $("plugins-next").disabled = s.page >= pages;
    $("plugins-page").textContent = uiText(
      "第 " + s.page + " / " + Math.max(1, pages) + " 页",
      `Page ${s.page} of ${Math.max(1, pages)}`,
    );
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
            ? uiText("没有匹配的插件", "No matching plugins")
            : {
                market: uiText("本机目录为空", "The local catalog is empty"),
                installed: uiText("该主体尚未安装插件", "This Life has no plugins installed"),
                updates: uiText("暂无可用更新", "No updates available"),
              }[s.view],
        ),
        el(
          "p",
          filtered
            ? uiText(
                "试试其他关键词或重置筛选。",
                "Try a different search or reset the filters.",
              )
            : s.view === "market"
              ? uiText(
                  "同步恒宇或 MaiBot 目录，或从本机导入原生插件包。",
                  "Sync the Aionema or MaiBot catalog, or import a native plugin package from this device.",
                )
              : uiText(
                  "可以在市场中浏览本机目录。",
                  "Browse the local catalog in the marketplace.",
                ),
        ),
      );
      if (
        filtered &&
        s.view !== "installed" &&
        ["all", "maibot"].includes(source.value) &&
        !data.refreshed_at
      )
        empty.append(
          el(
            "p",
            uiText(
              "要查找更多 MaiBot 插件，请先同步 MaiBot 目录。",
              "Sync the MaiBot catalog to find more plugins.",
            ),
            "small",
          ),
        );
      list.append(empty);
    }
  }
  function selectView(s) {
    for (const b of $("plugins-views").querySelectorAll("button"))
      b.setAttribute("aria-pressed", String(b.dataset.pluginView === s.view));
    compatible.setAttribute("aria-pressed", String(status.value === "available"));
  }
  async function load(s, success = "", focus = false, refresh = null) {
    if (!active(s)) return;
    stopSearch(s);
    const controller = new AbortController();
    s.query = controller;
    const valid = () => active(s) && !controller.signal.aborted;
    const key = s.key;
    const params = new URLSearchParams(key ? {key} : {
      q: search.value.trim(),
      source: source.value,
      status: status.value,
      category: category.value,
      sort: sort.value,
      view: s.view,
      page: String(s.page),
    });
    selectView(s);
    retained.inert = list.inert = true;
    list.setAttribute("aria-busy", "true");
    if (!refresh) {
      count.textContent = uiText("正在读取本机目录…", "Loading the local catalog…");
      $("plugins-pages").hidden = true;
      $("plugins-retry").hidden = true;
      message(notice, "");
    }
    try {
      if (key && !/^[0-9a-f]{64}$/.test(key))
        return pageNotice(uiText("插件地址无效。", "Invalid plugin link."), true);
      if (!key && Array.from(search.value.trim()).length > 120)
        throw new Error(uiText("搜索词最多 120 个字符。", "Enter up to 120 characters."));
      const result = await request(s.base + "?" + params, "GET", undefined, controller.signal);
      const data = await result.json();
      if (!valid()) return;
      if (key) {
        const updated = data.items.find((v) => v.key === key);
        if (!updated) return pageNotice(uiText("当前目录没有这个插件。", "This plugin is unavailable in the current catalog."), true);
        s.python = data.python === true;
        if (refresh && detail === refresh && updated.version_token === detail.item.version_token) {
          detail.renderObservers?.(updated);
          detail.renderHealth?.(updated.health);
        } else show(s, updated, success);
        return;
      }
      if (!data.items.length && data.total && s.page > 1) {
        s.page = 1;
        return load(s, success, focus, refresh);
      }
      display(s, data);
      message(notice, success);
      if (focus) count.focus();
      const saved = s.restore;
      s.restore = null;
      if (saved) requestAnimationFrame(() => {
        if (!valid() || s.key) return;
        const row = Array.from(list.children).find((row) => row.dataset.key === saved.focus);
        (row?.querySelector(".plugin-details") || count).focus({preventScroll:true});
        window.scrollTo({top:saved.top});
      });
    } catch (error) {
      if (!valid() || stale(error)) return;
      if (refresh && detail === refresh && !page.hidden) {
        message(feedback, uiError(error.message), true);
        return;
      }
      if (key) return pageNotice(uiError(error.message), true);
      clearDetail();
      clearRetained();
      list.replaceChildren();
      count.textContent = uiText("暂时无法显示结果", "Results unavailable");
      message(notice, (success ? success + " " : "") + uiError(error.message), true);
      $("plugins-retry").hidden = false;
    } finally {
      if (valid()) {
        retained.inert = list.inert = false;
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
    retained.inert = list.inert = true;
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
  source.onchange = category.onchange = sort.onchange = status.onchange = () => filter();
  compatible.onclick = () => {
    status.value = status.value === "available" ? "all" : "available";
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

  function metadataRows(pairs) {
    const dl = el("dl", undefined, "plugin-meta");
    for (const [label, value] of pairs) {
      const field = el("dd");
      field.append(value || uiText("未提供", "Not provided"));
      dl.append(el("dt", label), field);
    }
    return dl;
  }
  function metadata(item) {
    const upstream = item.source === "maibot" && !item.installed;
    const pairs = [
      [uiText("插件 ID", "Plugin ID"), item.id],
      [uiText("来源", "Source"), origin(item)],
      [uiText("分类", "Category"), categoryName(item)],
      [uiText("作者", "Author"), item.author],
      [uiText("目录版本", "Catalog version"), item.catalog_version || item.version],
      [uiText("许可证", "License"), item.license],
      ...(item.publication ? [] : [[uiText("代码仓库", "Repository"), item.repository]]),
      [uiText("标签", "Tags"), item.tags.join(uiText("、", ", "))],
      [
        upstream
          ? uiText("上游声明", "Upstream permissions")
          : uiText("所需权限", "Required permissions"),
        permissionText(item.capabilities),
      ],
    ];
    if (item.installed)
      pairs.push([uiText("主体安装状态", "Installation for this Life"), installation(item)]);
    if (item.upstream_commit)
      pairs.push([
        item.installed
          ? uiText("已安装提交", "Installed commit")
          : item.development ? uiText("已固定提交", "Pinned commit") : uiText("上游提交", "Upstream commit"),
        item.upstream_commit,
      ]);
    if (item.catalog_commit && item.catalog_commit !== item.upstream_commit)
      pairs.push([item.development ? uiText("已固定提交", "Pinned commit")
        : uiText("目录提交", "Catalog commit"), item.catalog_commit]);
    if (item.maibot) {
      const pair = (p) => p.host === "sdk-only" ? "SDK " + p.sdk : "MaiBot " + p.host + " · SDK " + p.sdk;
      pairs.push([uiText("适配版本", "Adapter target"), pair(item.maibot)]);
      pairs.push([uiText("兼容层通信", "Adapter protocol"), "MessagePack RPC · 1.0.0"]);
      if (item.update_maibot)
        pairs.push([uiText("新版适配版本", "Update target"), pair(item.update_maibot)]);
    }
    if (item.runtime) {
      pairs.push([uiText("运行模块 SHA-256", "Runtime SHA-256"), item.runtime.sha256]);
    }
    if (item.update_runtime)
      pairs.push([uiText("新版随包 SDK", "New bundled SDK"), item.update_runtime.version]);
    if (item.package_sha256)
      pairs.push([uiText("入口文件 SHA-256", "Entry file SHA-256"), item.package_sha256]);
    if (!item.installed && item.settings.length)
      pairs.push([
        uiText("配置项", "Settings"),
        item.settings.map((setting) => setting.label || setting.key).join(uiText("、", ", ")),
      ]);
    if (item.update && (needsPackages(item) || item.update_dependencies?.length))
      pairs.push([uiText("新版依赖", "New dependencies"),
        requirementsText(item.update_dependencies || []) || uiText("无", "None")]);
    if (item.update && item.update_capabilities && item.source === "aionema")
      pairs.push([
        uiText("新版声明", "Update manifest permissions"),
        permissionText(item.update_capabilities),
      ]);
    const dl = metadataRows(pairs);
    if (item.extra_files?.length) {
      const files = el("details", undefined, "plugin-files");
      files.append(
        el(
          "summary",
          uiText("查看 ", "View SHA-256 for ") +
            item.extra_files.length +
            uiText(" 个文件的 SHA-256", item.extra_files.length === 1 ? " file" : " files"),
        ),
      );
      for (const file of item.extra_files)
        files.append(el("strong", file.name), el("code", file.sha256));
      const row = el("dd");
      row.append(files);
      dl.append(el("dt", uiText("附加模块", "Additional modules")), row);
    }
    return dl;
  }
  function fileSize(size) {
    if (size < 1024) return size + " B";
    if (size < 1048576) return (size / 1024).toFixed(1) + " KiB";
    return (size / 1048576).toFixed(2) + " MiB";
  }
  function releaseSource({ repository, source_revision: revision }) {
    const source = el("span", undefined, "plugin-release-source");
    const match = typeof repository === "string" &&
      /^https:\/\/github\.com\/([a-zA-Z0-9][a-zA-Z0-9-]{0,38})\/([a-zA-Z0-9_.-]{1,100})$/.exec(repository);
    if (match && !match[1].endsWith("-") && !match[1].includes("--") &&
        ![".", ".."].includes(match[2]) && !match[2].toLowerCase().endsWith(".git") &&
        typeof revision === "string" && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(revision)) {
      const name = match[1] + "/" + match[2];
      const link = el("a", name);
      link.href = "https://github.com/" + name + "/commit/" + revision;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      link.append(el("span", uiText("（在新标签页中查看 GitHub 提交）", " (open GitHub commit in a new tab)"), "sr"));
      source.append(link);
    } else if (repository) source.append(el("span", repository));
    if (revision) source.append(el("code", revision));
    return source;
  }
  const platforms = { linux: "Linux", macos: "macOS", windows: "Windows" };
  function releaseInfo(record, label, acquisition) {
    const entry = el("div", undefined, "plugin-release");
    const header = el("div", undefined, "rowhead");
    const title = el("h4", [label, record.version].filter(Boolean).join(" · "));
    if (record.withdrawn) title.append(el("span", statuses.withdrawn, "plugin-badge"));
    else if (record.available === false)
      title.append(el("span", uiText("不支持当前系统", "Unsupported on this system"), "plugin-badge"));
    const date = el("time", record.released, "small");
    date.dateTime = record.released;
    header.append(title, date);
    const systems = record.platforms.map((key) => Object.hasOwn(platforms, key) ? platforms[key] : key);
    const notes = record.notes[uiLocale()] || record.notes.en || record.notes["zh-CN"];
    entry.append(header, metadataRows([
      [uiText("发布说明", "Release notes"), el("span", notes, "detail-text")],
      [uiText("发布者", "Publisher"), record.publisher],
      [uiText("来源提交", "Source commit"), releaseSource(record)],
      [uiText("支持系统", "Platforms"), systems.join(uiText("、", ", "))],
      [uiText("插件包", "Package"), fileSize(record.bytes) + " · " +
        (record.bundled ? uiText("应用内置文件", "Included with Aionema") : acquisition)],
      [uiText("包 SHA-256", "Package SHA-256"), el("code", record.sha256)],
    ]));
    return entry;
  }
  function publications(item) {
    const panel = el("section", undefined, "plugin-publications");
    panel.append(el("h3", uiText("发布信息", "Release information")));
    const remote = uiText("远程文件", "Remote package");
    if (item.publication) {
      const acquisition = item.installed
        ? uiText("已下载", "Downloaded")
        : item.status === "compatible" ? uiText("安装时下载", "Downloaded on install") : remote;
      panel.append(releaseInfo(
        item.publication,
        item.installed ? uiText("已安装版本", "Installed version") : uiText("目录版本", "Catalog version"),
        acquisition,
      ));
    }
    if (item.update_publication)
      panel.append(releaseInfo(item.update_publication, uiText("可用更新", "Available update"),
        uiText("查看更新时下载", "Downloaded for review")));
    if (item.releases?.length) {
      const history = el("details", undefined, "plugin-release-history");
      history.append(el("summary", uiText("版本历史", "Version history") + " · " + item.releases.length));
      history.addEventListener("toggle", () => {
        if (!history.open || history.childElementCount > 1) return;
        for (const record of item.releases) history.append(releaseInfo(record, "", remote));
      });
      panel.append(history);
    }
    return panel;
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
    section.append(el("h3", uiText("聊天钩子", "Chat hooks")), effects);
    body.append(section);
  }
  // An empty schema declares a zero-argument tool. Omission keeps it manual.
  const isPlannerTool = (item, c) =>
    item.source === "aionema" &&
    item.capabilities.includes("planner_tool") &&
    c.kind === "tool" &&
    Array.isArray(c.parameters);
  const parameterTypes = {
    text: { label: uiText("文本", "Text"), example: uiText("示例", "example") },
    integer: { label: uiText("整数", "Integer"), example: 1 },
    boolean: { label: uiText("布尔值", "Boolean"), example: true },
    number: { label: uiText("数值", "Number"), example: 1.5 },
  };
  function toolAccess(item) {
    const section = el("section");
    section.id = "plugin-planner-tools";
    section.append(
      el("h3", uiText("日常聊天 · 只读工具", "Read-only chat tools")),
      el(
        "p",
        item.capabilities.includes("storage")
          ? uiText(
              "工具可读取模型传入的参数、插件配置和本插件在当前来源的数据。",
              "Tools can read the arguments chosen by the planner, plugin settings and this plugin’s data for the current source.",
            )
          : uiText(
              "工具可读取模型传入的参数和插件配置。",
              "Tools can read the arguments chosen by the planner and the plugin settings.",
            ),
        "small",
      ),
      el(
        "p",
        uiText(
          "在 QQ、Telegram 和管理台中，外部规划模型每轮最多调用一次工具。恒宇将结果发回模型，由它决定是否回复。第二次模型请求可能产生费用。",
          "In QQ, Telegram and console chats, the external planner can use one tool per turn. It receives the result in a second request to decide whether to reply. This request may incur a charge.",
        ),
        "small",
      ),
    );
    return section;
  }
  function toolParameters(parameters) {
    if (!parameters.length) return el("p", uiText("无参数", "No parameters"), "small");
    const fields = el("dl", undefined, "plugin-meta");
    for (const { name, kind, description, required } of parameters) {
      const requirement = required ? uiText("必填", "Required") : uiText("选填", "Optional");
      fields.append(
        el("dt", name),
        el("dd", [parameterTypes[kind].label, requirement, description].join(" · ")),
      );
    }
    return fields;
  }
  function callRow(entry) {
    const row = el("li");
    const top = el("div", undefined, "rowhead");
    const state = el("span", callStatus[entry.status] || entry.status, "plugin-badge");
    state.classList.toggle("plugin-health-issue", failedCall(entry));
    top.append(el("strong", callModes[entry.mode] + " · " + callName(entry)), state);
    const meta = [
      new Date(entry.at).toLocaleString(uiLocale()), entry.version,
      entry.room ? uiText("会话短码 ", "Chat code ") + entry.room : "",
      entry.elapsed_ms.toLocaleString(uiLocale()) + " ms",
      modelUsage(entry.model_calls, entry.tokens),
    ];
    row.append(top, el("p", meta.filter(Boolean).join(" · "), "small"));
    if (failedCall(entry) && callAdvice[entry.status])
      row.append(el("p", callAdvice[entry.status], "small"));
    return row;
  }
  function renderHealth(d, container, health, allowed) {
    const { item } = d;
    container.replaceChildren();
    item.health = health;
    if (!health) return;
    const heading = el("div", undefined, "rowhead");
    const title = el("h3", uiText("运行状态", "Health"));
    const badge = el("span", healthLabels[health.state], "plugin-badge");
    badge.classList.toggle("compatible", health.state === "healthy");
    badge.classList.toggle("plugin-health-issue", needsAttention(health));
    title.append(" ", badge);
    heading.append(title);
    if (allowed && item.enabled && d.session.python && ["idle", "healthy", "degraded"].includes(health.state)) {
      const reload = confirmation(uiText("重载插件", "Reload plugin"), uiText(
        "重载会检查当前安装、配置和依赖。保留插件数据和授权范围，丢弃在途结果并重新计数。历史消息不会重放。",
        "Reloading checks the installation, settings and packages. Data and permissions stay in place. Pending results are discarded and counters restart. Messages are not replayed.",
      ), () => {
        if (item.health === health)
          confirmedAction(d, "reload", {}, uiText("已重载，调用统计已重新计数。", "Plugin reloaded. Call counters restarted."));
      }, "plugin-reload", uiText("确认重载", "Confirm reload"), "quiet");
      heading.append(reload);
    }
    container.append(heading);
    const counts = [
      uiText("当前授权 · 最近实际调用 " + health.calls + " 次",
        "Current authorization · " + health.calls + (health.calls === 1 ? " recent live call" : " recent live calls")),
      uiText("失败 " + health.failures + " 次", health.failures + " failed"),
      modelUsage(health.model_calls, health.known_tokens),
    ];
    container.append(el("p", counts.filter(Boolean).join(" · "), "small"));
    const hint = {
      unavailable: uiText("核对目录状态和可用版本。", "Check the catalog status and available versions."),
      python: callAdvice.python,
      dependencies: item.enabled ? callAdvice.environment
        : uiText("准备此插件的独立依赖后再启用。", "Prepare this plugin’s packages before enabling it."),
    }[health.state];
    if (hint) container.append(el("p", hint, "plugin-health-issue"));
    const last = (label, entry) =>
      [label, date(entry.at), callName(entry), callStatus[entry.status]].join(" · ");
    if (health.last && !failedCall(health.last))
      container.append(el("p", last(uiText("最近调用", "Last live call"), health.last), "small"));
    if (health.last_failure) {
      const entry = health.last_failure;
      const line = el("p", last(uiText("最近失败", "Last failure"), entry), "plugin-health-issue");
      if (!hint && callAdvice[entry.status]) line.append(" ", callAdvice[entry.status]);
      container.append(line);
    }
    if (health.last_preview)
      container.append(el("p", last(uiText("最近试运行", "Last test run"), health.last_preview), "small"));
    const card = Array.from(list.children).find((row) => row.dataset.key === item.key);
    const line = card?.querySelector(".plugin-health-line");
    if (line) cardHealth(line, health);
  }
  function activityPanel(d, allowed) {
    const { item, session: s } = d;
    const section = el("section", undefined, "plugin-activity");
    const health = el("div");
    health.id = "plugin-health";
    d.renderHealth = (value) => renderHealth(d, health, value, allowed);
    d.renderHealth(item.health);
    const box = el("details");
    box.id = "plugin-history";
    const controls = el("div", undefined, "rowhead");
    const filter = el("select");
    filter.id = "plugin-history-filter";
    filter.setAttribute("aria-label", uiText("筛选调用与管理记录", "Filter call and management history"));
    for (const [value, label] of Object.entries({
      all: uiText("全部记录", "All entries"), failures: uiText("仅失败", "Failures only"), ...callModes,
    })) filter.append(new Option(label, value));
    const refresh = button(uiText("刷新记录", "Refresh history"), () => read());
    refresh.id = "plugin-history-refresh";
    controls.append(filter, refresh);
    const note = el("p", undefined, "small");
    const state = el("p", undefined, "small");
    state.setAttribute("role", "status");
    const lost = el("p", undefined, "feedback");
    const rows = el("ol");
    rows.id = "plugin-history-list";
    rows.tabIndex = 0;
    rows.setAttribute("aria-label", uiText("调用与管理记录，最新在前", "Call and management history, newest first"));
    box.append(el("summary", uiText("调用与管理记录", "Call and management history")), controls, note, state, lost, rows);
    section.append(health, box);
    let entries = [];
    function render() {
      const mode = filter.value;
      const visible = entries.filter((entry) => mode === "all" ||
        (mode === "failures" ? failedCall(entry) : entry.mode === mode));
      rows.replaceChildren(...visible.map(callRow));
      rows.hidden = !visible.length;
      message(state, visible.length ? uiText("显示 ", "Showing ") + visible.length + " / " + entries.length
        : entries.length ? uiText("没有匹配的记录", "No matching entries") : uiText("暂无记录", "No history yet"));
    }
    function clear() {
      d.historyQuery?.abort();
      d.historyQuery = null;
      entries = [];
      rows.replaceChildren();
      rows.hidden = true;
      note.textContent = lost.textContent = state.textContent = "";
      rows.removeAttribute("aria-busy");
      refresh.disabled = filter.disabled = false;
    }
    async function read() {
      if (detail !== d || page.hidden || !box.open || d.review || d.historyQuery || !active(s) || s.busy) return;
      clear();
      const controller = new AbortController();
      d.historyQuery = controller;
      const valid = () => active(s) && detail === d && !page.hidden && box.open &&
        d.historyQuery === controller && !controller.signal.aborted;
      refresh.disabled = filter.disabled = true;
      rows.setAttribute("aria-busy", "true");
      message(state, uiText("正在读取记录…", "Loading history…"));
      try {
        const response = await request(s.base + "/history", "POST",
          { key: item.key, version_token: item.version_token }, controller.signal);
        const data = await response.json();
        if (!valid()) return;
        d.renderHealth(data.health);
        entries = data.entries;
        note.textContent = uiText(
          "同一来源最近 " + data.limit + " 条，含旧版本与旧授权。调用完成后的送达情况见发言记录。用量仅含插件直接请求的模型生成。",
          "Latest " + data.limit + " entries from this source, including past versions and authorizations. Check the Reply log for delivery. Usage covers only model generation requested by this plugin.",
        );
        if (data.lost > 0) lost.textContent = uiText(
          "本次启动以来，本机有 " + data.lost + " 条诊断记录未能保存。",
          "Unsaved diagnostic entries on this host since startup · " + data.lost,
        );
        render();
      } catch (error) {
        if (valid() && !stale(error)) message(state, uiError(error.message), true);
      } finally {
        if (valid()) {
          d.historyQuery = null;
          rows.removeAttribute("aria-busy");
          refresh.disabled = filter.disabled = false;
        }
      }
    }
    filter.onchange = render;
    box.ontoggle = () => box.open ? read() : clear();
    d.stopHistory = () => {
      clear();
      box.open = false;
    };
    return section;
  }
  function observerStats(c, records) {
    const record = records?.find((r) => r.kind === c.kind && r.name === c.name);
    if (!record || !(record.completed || record.failed || record.dropped))
      return el("p", uiText("暂无运行记录", "No runs yet"), "small");
    const stats = el("div", undefined, "plugin-observer-stats");
    for (const [label, value] of [
      [uiText("完成", "Completed"), record.completed],
      [uiText("失败", "Failed"), record.failed],
      [uiText("丢弃", "Dropped"), record.dropped],
    ])
      stats.append(el("span", label + " " + value));
    if (record.last_at != null)
      stats.append(el("span", uiText("最近一次 ", "Last run · ") + date(record.last_at)));
    if (Object.hasOwn(deliveryStatuses, record.last_status))
      stats.append(
        el(
          "span",
          uiText("最近回执 · ", "Last receipt · ") + deliveryStatuses[record.last_status],
        ),
      );
    return stats;
  }
  function observerAccess(body, d) {
    const subscriptions = d.item.components.filter((c) => isObserver(c.kind));
    if (!subscriptions.length) return;
    const section = el("section"),
      heading = el("div", undefined, "rowhead"),
      fields = el("dl", undefined, "plugin-meta"),
      rows = el("div");
    section.id = "plugin-observers";
    heading.append(el("h3", uiText("事件订阅", "Event subscriptions")));
    section.append(
      heading,
      el(
        "p",
        uiText(
          "启用后自动接收该主体全部获准会话的事件。订阅只读，不能发送或修改消息，也不能写入插件存储。",
          "When enabled, this plugin receives events from all authorized chats for this Life. Subscriptions are read-only. They cannot send or edit messages or write to plugin storage.",
        ),
        "small",
      ),
      fields,
    );
    fields.append(
      el("dt", uiText("共有字段", "Shared fields")),
      el(
        "dd",
        uiText(
          "平台、会话类型（群聊或私聊）、不透明的事件 ID 和消息 ID",
          "Platform, chat type (group or direct), opaque event ID and message ID",
        ),
      ),
    );
    for (const kind of new Set(subscriptions.map((c) => c.kind))) {
      const restricted = subscriptions.filter((c) => c.kind === kind).every(deliveredOnly);
      fields.append(
        el("dt", observers[kind].label),
        el(
          "dd",
          restricted
            ? uiText("已送达状态，不含正文", "Confirmed delivery only, without message text")
            : observers[kind].fields,
        ),
      );
    }
    if (d.item.enabled) {
      const reload = button(uiText("重新读取", "Refresh"), async () => {
        if (!active(d.session) || detail !== d || d.session.busy) return;
        reload.disabled = true;
        reload.textContent = uiText("读取中…", "Loading…");
        message(feedback, "");
        await load(d.session, "", false, d);
        reload.textContent = uiText("重新读取", "Refresh");
        reload.disabled = false;
      });
      reload.id = "plugin-observers-reload";
      heading.append(reload);
      section.append(
        el(
          "p",
          uiText(
            "运行统计 · 本次服务启动至今 · 当前授权版本",
            "Runs since startup · Current authorization",
          ),
          "small",
        ),
      );
      rows.setAttribute("aria-live", "polite");
    }
    d.renderObservers = (item) => {
      rows.replaceChildren();
      for (const c of subscriptions) {
        const row = el("div", undefined, "plugin-component");
        row.append(el("strong", componentName(c)));
        if (deliveredOnly(c))
          row.append(
            el("span", uiText("仅监听送达", "Confirmed deliveries only"), "plugin-badge"),
          );
        row.append(el("p", c.description, "small"));
        if (item.enabled) row.append(observerStats(c, item.observers));
        rows.append(row);
      }
    };
    d.renderObservers(d.item);
    section.append(rows);
    body.append(section);
  }
  function componentList(body, item) {
    const components = item.components.filter((c) => !isObserver(c.kind));
    if (!components.length) return;
    const section = el("section");
    section.append(el("h3", uiText("组件", "Components")));
    if (components.some((c) => isHook(c.kind)))
      section.append(
        el(
          "p",
          uiText(
            "同一阶段按顺序值从小到大执行（−100 至 100，默认 0）。",
            "Within each stage, lower order values run first (−100 to 100, default 0).",
          ),
          "small",
        ),
      );
    for (const c of components) {
      const row = el("div", undefined, "plugin-component");
      const plannerTool = isPlannerTool(item, c);
      row.append(el("strong", componentName(c)));
      if (isHook(c.kind))
        row.append(el("span", uiText("顺序 ", "Order ") + (c.order ?? 0), "plugin-badge"));
      if (plannerTool)
        row.append(el("span", uiText("规划工具 · 只读", "Planner tool · Read-only"), "plugin-badge"));
      else if (c.kind === "tool" || c.kind === "event")
        row.append(el("span", uiText("仅调试", "Debug only"), "plugin-badge"));
      row.append(el("p", c.description, "small"));
      if (plannerTool) row.append(toolParameters(c.parameters));
      if (c.kind === "command") {
        row.append(el("code", "/" + item.id + ":" + c.name));
        if (!["source", "knowledge"].includes(c.name))
          row.append(
            el(
              "p",
              uiText("未重名时可简写为 /", "When the name is unique, use /") + c.name,
              "small",
            ),
          );
      }
      section.append(row);
    }
    body.append(section);
  }
  function settings(d) {
    const section = el("section", undefined, "fields");
    section.id = "plugin-settings";
    section.append(el("h3", uiText("插件配置", "Plugin settings")));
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
            uiText(
              '填写 JSON 字符串数组，如 ["你好", "早安"]。最多 64 项，每项最多 256 个 UTF-8 字节。清空请填 []。',
              'Enter a JSON array of strings, such as ["你好", "早安"]. Use up to 64 strings of up to 256 UTF-8 bytes each. Enter [] to clear the list.',
            ),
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
          input.setCustomValidity(uiText("请填写有限数值。", "Enter a finite number."));
      } else if (setting.kind === "strings") {
        try {
          value = JSON.parse(input.value);
        } catch {
          value = null;
        }
        if (!Array.isArray(value) || value.some((v) => typeof v !== "string"))
          input.setCustomValidity(
            uiText(
              '请填写 JSON 字符串数组，如 ["你好", "早安"]。',
              'Enter a JSON array of strings, such as ["你好", "早安"].',
            ),
          );
        else if (value.length > 64)
          input.setCustomValidity(uiText("字符串数组最多 64 项。", "Enter up to 64 strings."));
        else {
          const index = value.findIndex((v) => bytes(v) > 256);
          if (index >= 0)
            input.setCustomValidity(
              uiText(
                "第 " + (index + 1) + " 项超过 256 个 UTF-8 字节。",
                `Item ${index + 1} exceeds 256 UTF-8 bytes.`,
              ),
            );
        }
      } else if (setting.kind === "text" && bytes(value) > 1024)
        input.setCustomValidity(
          uiText(
            "每项文本配置最多 1024 字节。",
            "Each text setting can contain up to 1,024 bytes.",
          ),
        );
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

  function dataChoice(group, value, text, type = "radio") {
    const option = el("label");
    const input = el("input");
    input.type = type;
    input.name = group.id;
    input.id = group.id + "-" + value;
    input.value = value;
    input.autocomplete = "off";
    option.append(input, text);
    group.append(option);
    return input;
  }
  function storagePolicy(parent, storage, operation, confirm) {
    if (!storage?.rooms) return () => ({});
    const remove = operation === "remove";
    const canKeep = remove || storage.can_keep === true;
    const group = el("fieldset", undefined, "plugin-data-options");
    group.id = "plugin-" + operation + "-policy";
    group.append(el("legend", uiText("插件数据", "Plugin data")),
      el("p", storageSummary(storage), "small"));
    let keep;
    if (canKeep) {
      keep = dataChoice(group, "keep", remove ? uiText("保留数据", "Keep data for reinstallation")
        : uiText("让目标版本沿用这些数据", "Keep data for the target version"));
      keep.checked = true;
      if (remove) group.append(el("p", retentionNote, "small"));
    } else {
      group.append(el("p", uiError("来源或读取权限已变化，无法沿用原有插件数据。"), "feedback"));
    }
    const clear = dataChoice(group, "clear", uiText("永久清空这些数据", "Permanently clear this data"),
      canKeep ? "radio" : "checkbox");
    if (!canKeep) {
      confirm.disabled = true;
      clear.onchange = () => { confirm.disabled = !clear.checked; };
    }
    parent.append(group);
    return () => {
      if (clear.checked) return { data_policy: "clear" };
      return keep?.checked ? { data_policy: "keep" } : null;
    };
  }
  function confirmedAction(d, action, fields, success) {
    if (detail !== d || page.hidden || d.review || d.session.busy || !active(d.session)) return;
    const { key, version_token } = d.item;
    return write(d.session, "manage", { key, version_token, action, confirm: true, ...fields }, success);
  }
  function pluginStorage(d) {
    const section = el("section", undefined, "plugin-storage");
    const { storage } = d.item;
    section.append(el("h3", uiText("插件数据", "Plugin data")), el("p", storageSummary(storage)),
      el("p", uiText("停用会保留插件数据。", "Disabling this plugin keeps its data."), "small"),
      clearControl(uiText("清空数据并停用", "Clear data and disable"), uiText(
        "确认停用此插件并永久清空它在所有会话中保存的数据？",
        "Disable this plugin and permanently clear its stored data for every chat?",
      ), () => confirmedAction(d, "clear_data", {}, uiText("已清空插件数据并停用。", "Data cleared and plugin disabled.")),
      "plugin-clear-data"));
    return section;
  }
  function restorePanel(d) {
    const panel = el("section", undefined, "plugin-storage");
    const options = el("fieldset", undefined, "plugin-data-options");
    options.id = "plugin-restore-options";
    options.append(el("legend", uiText("恢复已保留的数据", "Restore retained data")),
      el("p", uiText(
        "选择一份与此版本匹配的数据。普通安装从空存储开始，已保留的数据不受影响。",
        "Select a copy matching this version. A regular installation starts with empty storage and leaves retained copies intact.",
      ), "small"));
    const restore = button(uiText("安装并恢复", "Install and restore"), () => {
      const selected = choices.findIndex((choice) => choice.checked);
      if (selected < 0 || restore.disabled) return;
      const archive = d.item.restorable[selected];
      confirmedAction(d, "install", { data_policy: "restore", restore_token: archive.token },
        uiText("已安装并恢复插件数据。请核对权限后启用。", "Plugin installed and data restored. Review permissions before enabling."));
    });
    restore.id = "plugin-restore";
    restore.disabled = true;
    const choices = d.item.restorable.map((archive, index) => {
      const choice = dataChoice(options, String(index), archiveInfo(archive));
      choice.onchange = () => { restore.disabled = !choices.some((input) => input.checked); };
      return choice;
    });
    options.append(restore);
    panel.append(options);
    return panel;
  }

  // The host derives this comparison from the two packages. The catalog's
  // upstream declarations are not grants and never populate this view.
  const permissionEffects = {
    planner_tool: uiText("规划模型可读取工具结果，续答请求可能产生费用。",
      "The planner can read tool results. The follow-up request may incur a charge."),
    "llm.generate": uiText("每条命令可向当前规划模型提交一次文本请求，计入用量并可能产生费用。",
      "Each command can send one text request to the current planner. It counts toward usage and may incur a charge."),
    "message.get_recent": uiText("每条命令可读取本会话过去 24 小时内最多 32 条文字，包括已送达的回复。",
      "Each command can read up to 32 texts from the last 24 hours in this chat, including delivered replies."),
    storage: uiText("数据保存在本机，同一来源的后续调用可以读取。",
      "Later calls from the same chat can read data saved on this device."),
    "send.emoji": uiText("表情以图片形式发送。", "Emoji are delivered as images."),
  };
  function reviewPermissions({ added, removed }) {
    if (!Array.isArray(added) || !Array.isArray(removed) ||
        ![...added, ...removed].every((key) => typeof key === "string" && key))
      throw new TypeError("Invalid permission comparison");
    const box = el("div", undefined, "plugin-review-permissions");
    if (!added.length && !removed.length) {
      box.append(el("strong", uiText("所需权限不变", "Required permissions are unchanged")));
      return box;
    }
    if (added.length) box.classList.add("has-additions");
    for (const [label, items] of [
      [uiText("新增权限", "New permissions"), added],
      [uiText("移除权限", "Removed permissions"), removed],
    ]) {
      if (!items.length) continue;
      const list = el("ul");
      for (const key of items) {
        const row = el("li");
        const action = trigger(key);
        const permission = permissionText([key]);
        if (permission !== key) row.append(el("strong", permission), " ");
        row.append(el("code", key));
        const impact = action?.effect || action?.fields ||
          (Object.hasOwn(permissionEffects, key) && permissionEffects[key]);
        if (items === added && impact) row.append(el("p", impact));
        list.append(row);
      }
      box.append(el("h4", label + " · " + items.length), list);
    }
    return box;
  }
  function comparison(before, after, render) {
    const pair = el("div", undefined, "plugin-review-pair");
    for (const [label, value] of [
      [uiText("当前版本", "Installed"), before],
      [uiText("目标版本", "Target"), after],
    ]) {
      const side = el("div");
      side.append(el("div", label, "small"), render(value));
      pair.append(side);
    }
    return pair;
  }
  function commitLabel(commit, other) {
    // Two development snapshots can have the same version and short SHA.
    const short = commit.slice(0, 8);
    return commit !== other && other?.startsWith(short) ? commit : short;
  }
  function versionLabel(version, other) {
    const label = el("strong", version.version);
    if (version.commit) label.append(" · ", el("code", commitLabel(version.commit, other.commit)));
    return label;
  }
  function versionDetails(version) {
    const rows = [
      [uiText("插件名称", "Plugin name"), version.name],
      [uiText("作者", "Author"), version.author],
      [uiText("许可证", "License"), version.license],
    ];
    if (version.publisher) rows.push([uiText("发布者", "Publisher"), version.publisher]);
    if (version.repository) rows.push([uiText("代码仓库", "Repository"), version.repository]);
    if (version.commit) rows.push([uiText("提交", "Commit"), el("code", version.commit)]);
    rows.push([uiText("内容指纹", "Content fingerprint") + " · SHA-256", el("code", version.sha256)]);
    if (version.runtime) {
      const runtime = version.runtime;
      rows.push(
        [uiText("随包 SDK", "Bundled SDK"),
          runtime.version + uiText(" · 协议 ", " · Protocol ") + runtime.protocol],
        [uiText("运行模块 SHA-256", "Runtime SHA-256"), el("code", runtime.sha256)],
      );
    }
    if (version.maibot) {
      const { host, sdk, host_range, sdk_range } = version.maibot;
      rows.push([uiText("适配版本", "Adapter target"), "MaiBot " + host + " · SDK " + sdk],
        [uiText("宿主范围", "Host range"), range(host_range)],
        [uiText("SDK 范围", "SDK range"), range(sdk_range)]);
    }
    return metadataRows(rows);
  }
  function dependencyChange(dep) {
    const line = el("div");
    line.append(el("code", dep.name), " ", dep.version_spec || uiText("不限版本", "Any version"));
    if (dep.local_only) line.append(uiText(" · 仅本机", " · Local only"));
    return line;
  }
  function componentChange(c) {
    const node = el("div");
    node.append(el("strong", componentName(c)), el("p", c.description));
    if (isHook(c.kind)) node.append(uiText("顺序 ", "Order ") + (c.order ?? 0));
    if (c.kind === "delivery_recorded")
      node.append(deliveredOnly(c) ? uiText("仅监听送达", "Confirmed deliveries only") : observers[c.kind].fields);
    if (Array.isArray(c.parameters)) {
      node.append(el("p", uiText("规划工具参数", "Planner tool parameters")), toolParameters(c.parameters));
      if (c.argument_example) node.append(uiText("调试示例 ", "Test input "), el("code", JSON.stringify(c.argument_example)));
    }
    return node;
  }
  function settingChange(setting) {
    const node = el("div");
    const type = setting.kind === "strings" ? uiText("文本列表", "Text list") : parameterTypes[setting.kind].label;
    node.append(el("strong", setting.label), " ", el("code", setting.key),
      el("p", type + uiText(" · 默认值", " · Default")), el("code", JSON.stringify(setting.default)));
    return node;
  }
  function fileChange(file) {
    const node = el("div");
    node.append(el("strong", file.name), el("code", file.sha256));
    return node;
  }
  function reviewChanges(container, { from, to, changes }) {
    const versions = comparison(from, to, (value) => versionLabel(value, value === from ? to : from));
    versions.classList.add("plugin-review-versions");
    const info = el("details");
    const changed = [];
    if (from.name !== to.name) changed.push(uiText("名称", "Name"));
    if (from.author !== to.author) changed.push(uiText("作者", "Author"));
    if (from.publisher !== to.publisher) changed.push(uiText("发布者", "Publisher"));
    if (from.license !== to.license) changed.push(uiText("许可证", "License"));
    if (from.repository !== to.repository) changed.push(uiText("仓库", "Repository"));
    if (from.runtime?.version !== to.runtime?.version || from.runtime?.sha256 !== to.runtime?.sha256 ||
        from.runtime?.protocol !== to.runtime?.protocol) changed.push(uiText("随包 SDK", "Bundled SDK"));
    if (from.maibot?.host !== to.maibot?.host || from.maibot?.sdk !== to.maibot?.sdk)
      changed.push(uiText("适配版本", "Adapter target"));
    const summary = el("summary", uiText("作者、来源与运行版本", "Author, source and runtime"));
    if (changed.length)
      summary.append(el("span", uiText("变更 · ", "Changed · ") +
        changed.join(uiText("、", ", ")), "small"));
    info.append(summary, comparison(from, to, versionDetails));
    container.append(versions, reviewPermissions(changes.permissions), info);
    const unchanged = [];
    for (const [label, diff, render] of [
      [uiText("代码文件", "Code files") + " · SHA-256", changes.files, fileChange],
      [uiText("Python 依赖", "Python packages"), changes.dependencies, dependencyChange],
      [uiText("组件", "Components"), changes.components, componentChange],
      [uiText("设置定义", "Setting definitions"), changes.settings, settingChange],
    ]) {
      const count = diff.added.length + diff.removed.length + diff.changed.length;
      if (!count) {
        unchanged.push(label);
        continue;
      }
      const box = el("details");
      box.append(el("summary", label + " · " + count));
      for (const [title, items] of [
        [uiText("新增", "Added"), diff.added],
        [uiText("移除", "Removed"), diff.removed],
        [uiText("变更", "Changed"), diff.changed],
      ]) {
        if (!items.length) continue;
        const list = el("ul", undefined, "plugin-review-items");
        for (const item of items) {
          const row = el("li");
          row.append(items === diff.changed ? comparison(item.before, item.after, render) : render(item));
          list.append(row);
        }
        box.append(el("h4", title), list);
      }
      container.append(box);
    }
    if (unchanged.length) container.append(el("p", uiText(
      unchanged.join("、") + "没有变化。", "Unchanged · " + unchanged.join(", ")), "small"));
  }
  function discardReview(d) {
    if (!d?.review) return;
    const review = d.review;
    d.review = null;
    review.id = null;
    clearTimeout(review.timer);
    review.controller.abort();
    review.panel.remove();
    d.body.hidden = false;
  }
  async function reviewVersion(d, operation) {
    const { session: s, item } = d;
    if (!active(s) || s.busy || detail !== d || page.hidden || !item.installed ||
        !versionAction(operation) || !d[operation]) return;
    const rollback = operation === "rollback";
    const expected = rollback ? item.rollback_version : item.update_version;
    const download = !rollback && remoteUpdate(item);
    d.stopDebug?.();
    d.stopHistory?.();
    discardReview(d);
    message(feedback, "");
    const target = { key: item.key, version_token: item.version_token };
    const panel = el("div", undefined, "plugin-review");
    const controller = new AbortController();
    const review = { panel, controller };
    d.review = review;
    const current = () => active(s) && detail === d && !page.hidden && d.review === review &&
      !controller.signal.aborted && d.item.key === target.key && d.item.version_token === target.version_token;
    const heading = el("div", undefined, "rowhead");
    const title = el("h3", rollback ? uiText("回退预览", "Rollback review") : uiText("更新预览", "Update review"));
    title.tabIndex = -1;
    const back = button(uiText("返回详情", "Back to details"), () => {
      if (!current() || s.busy) return;
      discardReview(d);
      d[operation].focus();
    }, "quiet");
    heading.append(title, back);
    const progress = el("p", rollback
      ? uiText("正在检查本机保留的上个版本…", "Checking the previous version on this device…")
      : download ? uiText("正在下载并检查更新…", "Downloading and inspecting the update…")
        : uiText("正在检查更新…", "Inspecting the update…"), "small");
    progress.setAttribute("role", "status");
    progress.id = "plugin-review-status";
    title.setAttribute("aria-describedby", progress.id);
    const content = el("div");
    content.setAttribute("aria-busy", "true");
    panel.append(heading, progress, content);
    d.body.hidden = true;
    $("plugin-body").append(panel);
    window.scrollTo({top:0});
    title.focus({ preventScroll: true });

    function retry(problem) {
      if (!current()) return;
      clearTimeout(review.timer);
      review.id = null;
      content.removeAttribute("aria-busy");
      content.replaceChildren(button(
        download ? uiText("重新下载并检查", "Download and inspect again") : uiText("重新检查", "Review again"),
        () => { if (current()) reviewVersion(d, operation); },
      ));
      progress.tabIndex = -1;
      message(progress, problem, true);
    }

    try {
      const requestBody = rollback ? { ...target, action: operation } : target;
      const response = await request(s.base + "/review", "POST", requestBody, controller.signal);
      const data = await response.json();
      if (!current()) return;
      if (data.from?.version !== item.installed_version || data.to?.version !== expected ||
          (rollback && item.rollback_commit && data.to?.commit !== item.rollback_commit))
        return load(s, reviewExpired());
      if (typeof data.review_id !== "string" || !data.review_id.trim() ||
          !Number.isSafeInteger(data.expires_in_seconds) || data.expires_in_seconds <= 0)
        return retry(reviewExpired());
      const duration = data.expires_in_seconds * 1000;
      const deadline = Date.now() + duration;
      reviewChanges(content, data);
      const impact = el("p", rollback ? uiText(
        "确认回退会停用此插件，恢复上个版本保存的配置。",
        "Rolling back disables this plugin and restores its previous settings.",
      ) : uiText(
        "确认更新会停用此插件并恢复默认设置。",
        "Updating disables this plugin and restores default settings.",
      ), "plugin-review-impact");
      impact.id = "plugin-" + operation + "-impact";
      const next = el("p", rollback ? uiText(
        "如果上个版本的依赖环境损坏，请重新准备依赖。启用前需要重新授权。",
        "Rebuild the previous version’s packages if damaged. Authorize the restored version before enabling it.",
      ) : uiText("重新授权后才能启用新版。", "Authorize the new version before enabling it."), "small");
      next.id = "plugin-" + operation + "-next";
      const actions = el("div", undefined, "rowhead");
      const confirm = button(rollback ? uiText("确认回退", "Confirm rollback") : uiText("确认更新", "Confirm update"), () => {
        if (!current() || s.busy || !review.id) return;
        if (Date.now() >= deadline) return retry(reviewExpired());
        const policy = readPolicy();
        if (!policy) return;
        const review_id = review.id;
        review.id = null;
        clearTimeout(review.timer);
        confirm.disabled = true;
        write(s, "manage", { ...target, action: operation, review_id, confirm: true, ...policy }, saved[operation]);
      }, "primary");
      const readPolicy = storagePolicy(content, data.storage, operation, confirm);
      confirm.id = "plugin-" + operation + "-confirm";
      confirm.setAttribute("aria-describedby", impact.id + " " + next.id);
      actions.append(el("span", uiText("预览有效至 ", "Preview expires at ") +
        new Date(deadline).toLocaleTimeString(uiLocale()), "small"), confirm);
      content.append(impact, next, actions);
      content.removeAttribute("aria-busy");
      review.id = data.review_id;
      review.timer = setTimeout(() => retry(reviewExpired()), duration);
      message(progress, rollback
        ? uiText("上个版本已在本机核对。确认后才会恢复该版本。", "The previous version was checked locally. Confirm to restore it.")
        : uiText("静态检查完成。确认后才会替换当前安装。", "Static checks passed. Confirm to replace the installed version."));
    } catch (error) {
      if (!current()) return;
      if (error.status === 409) return load(s, reviewExpired());
      if (!stale(error)) retry(error.status ? uiError(error.message)
        : uiText("未能读取版本预览，请重试。", "Couldn’t load the version preview. Try again."));
    }
  }
  function removal(d) {
    const section = el("section", undefined, "plugin-removal");
    const prompt = el("div");
    const options = el("div");
    let readPolicy;
    const open = button(uiText("卸载", "Uninstall"), () => {
      options.replaceChildren();
      readPolicy = storagePolicy(options, d.item.storage, "remove", confirm);
      open.hidden = true;
      prompt.hidden = false;
      cancel.focus();
    });
    open.id = "plugin-remove-open";
    const cancel = button(uiText("取消", "Cancel"), () => {
      prompt.hidden = true;
      open.hidden = false;
      open.focus();
    });
    const row = el("div", undefined, "rowhead");
    const confirm = button(uiText("确认卸载", "Confirm uninstall"), () => {
      if (prompt.hidden) return;
      const policy = readPolicy();
      if (!policy) return;
      confirmedAction(d, "remove", policy, policy.data_policy === "keep"
        ? uiText("已卸载。可在“已保留的数据”中查看记录。", "Uninstalled. Find the saved copy under Retained data.")
        : uiText("已卸载。", "Uninstalled."));
    }, "plugin-danger");
    confirm.id = "plugin-remove";
    row.append(cancel, confirm);
    prompt.append(
      el(
        "p",
        uiText(
          "确认从 " +
            lifeLabel() +
            " 卸载「" +
            d.item.name +
            "」？该主体所有现有和未来会话都会失去此插件。",
          `Uninstall “${d.item.name}” from ${lifeLabel()}? This removes the plugin from all current and future chats for this Life.`,
        ),
      ),
      options, row,
    );
    prompt.hidden = true;
    section.append(open, prompt);
    return section;
  }
  function candidateEditor(learning, clearPreview) {
    const limit = learning ? 4 : 9;
    const container = el("div", undefined, "plugin-candidates");
    const list = el("div");
    const label = el("strong");
    const head = el("div", undefined, "rowhead");
    const entries = [];
    function sync() {
      label.textContent = uiText("模拟候选", "Sample candidates") + " · " + entries.length + "/" + limit;
      add.disabled = entries.length >= limit;
      for (const [i, row] of entries.entries()) {
        row.legend.textContent = uiText("候选 ", "Candidate ") + (i + 1);
        row.remove.setAttribute("aria-label", uiText("移除候选 ", "Remove candidate ") + (i + 1));
      }
    }
    function append(name, detail, basis) {
      const fieldset = el("fieldset");
      const legend = el("legend");
      const grid = el("div", undefined, "plugin-candidate-fields");
      const row = { legend };
      function control(text, input) {
        const field = el("label", text);
        field.append(input);
        grid.append(field);
        return input;
      }
      function options(values, value) {
        const input = el("select");
        for (const [key, text] of Object.entries(values))
          input.append(new Option(text, key));
        input.value = value;
        return input;
      }
      row.kind = control(uiText("类别", "Category"), options(
        Object.fromEntries(Object.entries(types).filter(([k]) => !learning || k !== "sticker")),
        "jargon",
      ));
      if (!learning)
        row.basis = control(uiText("来源", "Basis"), options(catalogBasisLabels, basis));
      row.label = control(uiText("标签", "Label"), el("input"));
      row.label.value = name;
      row.detail = control(uiText("内容", "Detail"), el("textarea"));
      row.detail.value = detail;
      row.detail.rows = 2;
      for (const field of [row.label, row.detail]) {
        field.required = true;
        field.autocomplete = "off";
      }
      row.remove = button(uiText("移除", "Remove"), () => {
        const i = entries.indexOf(row);
        if (i < 0) return;
        entries.splice(i, 1);
        fieldset.remove();
        clearPreview();
        sync();
        (entries[i]?.label ?? add).focus();
      }, "quiet");
      fieldset.append(legend, grid, row.remove);
      fieldset.oninput = clearPreview;
      entries.push(row);
      list.append(fieldset);
      sync();
      return row.label;
    }
    const add = button(uiText("添加候选", "Add candidate"), () => {
      if (entries.length >= limit) return;
      clearPreview();
      append("", "", "observation").focus();
    });
    head.append(label, add);
    container.append(head, list);
    append(uiText("星门", "Star gate"), uiText("北坡集合点", "North Ridge meeting point"), "observation");
    if (learning) append(uiText("蓝潮", "Blue tide"), uiText("猜测是夜班", "Tentative name for a night shift"));
    else append(uiText("试用词", "Sandbox"), uiText("临时房间", "Temporary room"), "inference");
    return {
      container,
      read() {
        for (const row of entries) {
          for (const [field, max] of [[row.label, 128], [row.detail, 512]]) {
            const size = Array.from(field.value.trim()).length;
            if (!size || size > max) {
              field.focus();
              field.setCustomValidity(uiText(`请填写 1 至 ${max} 个字符。`, `Enter 1 to ${max} characters.`));
              field.reportValidity();
              field.setCustomValidity("");
              return null;
            }
          }
        }
        return entries.map((row) => ({
          kind: row.kind.value, basis: row.basis?.value ?? "inference",
          label: row.label.value.trim(), detail: row.detail.value.trim(),
        }));
      },
    };
  }
  function preview(output, kind, input, data) {
    const rows = el("dl", undefined, "plugin-meta");
    const add = (label, text) => rows.append(el("dt", label), el("dd", text));
    let status;
    if (isCandidateFilter(kind)) {
      const candidates = JSON.parse(input);
      const omitted = new Set(data.omit);
      const kept = candidates.length - omitted.size;
      status = uiText(`保留 ${kept} 项，跳过 ${omitted.size} 项`, `Kept ${kept}, skipped ${omitted.size}`);
      for (const [i, entry] of candidates.entries()) {
        add(
          (i + 1) + " · " + (omitted.has(i) ? uiText("跳过", "Skip") : uiText("保留", "Keep")),
          entry.label + " · " + entry.detail,
        );
      }
    } else if (kind === "filter_history") {
      const roles = input ? input.split(",") : [];
      const omitted = new Set(data.omit);
      const kept = roles.filter((_, i) => !omitted.has(i));
      status = omitted.size
        ? uiText("已隐藏 ", "Hidden ") +
          omitted.size +
          uiText(" 条助手回复", omitted.size === 1 ? " assistant reply" : " assistant replies")
        : uiText("未隐藏历史", "No history hidden");
      add(
        uiText("筛选前", "Before filtering"),
        roles.join(", ") || uiText("无历史", "No history"),
      );
      if (omitted.size)
        add(
          uiText("隐藏位置", "Hidden positions"),
          [...omitted]
            .map((i) =>
              uiText("第 " + (i + 1) + " 条（下标 " + i + "）", `Entry ${i + 1} (index ${i})`),
            )
            .join(uiText("、", ", ")),
        );
      add(
        uiText("筛选后", "After filtering"),
        kept.join(", ") || uiText("无剩余历史", "No history left"),
      );
    } else if (kind === "before_plan") {
      status = data.text
        ? uiText("将向规划模型追加提示", "A hint will be added to the planning prompt")
        : uiText("未追加提示", "No hint added");
      add(uiText("当前消息", "Current message"), input || uiText("空", "Empty"));
      add(uiText("追加提示", "Added hint"), data.text || uiText("无", "None"));
    } else if (kind === "after_reply" || kind === "before_send") {
      status = data.blocked
        ? uiText("已拦截", "Blocked")
        : data.text === input
          ? uiText("保留原文", "Unchanged")
          : uiText("已改写", "Edited");
      add(uiText("处理前", "Before"), input || uiText("空", "Empty"));
      add(
        uiText("处理后", "After"),
        data.blocked ? uiText("不发送", "Do not send") : data.text || uiText("空", "Empty"),
      );
    } else if (isObserver(kind)) {
      status = uiText("合成事件调试完成", "Synthetic event test complete");
      if (kind === "delivery_recorded")
        add(uiText("投递状态", "Delivery status"), deliveryStatuses[input]);
      else add(uiText("消息文本", "Message text"), input || uiText("空", "Empty"));
    } else {
      status = uiText("调试完成", "Test complete");
      add(uiText("返回内容", "Result"), data.text || uiText("无文本返回", "No text returned"));
    }
    add(
      uiText("运行日志", "Runtime logs"),
      data.logs.join("\n") || uiText("无日志", "No logs"),
    );
    output.replaceChildren(el("strong", status, data.blocked ? "feedback" : "plugin-state"));
    if (data.image) {
      const bytes = Uint8Array.from(atob(data.image.data), (char) => char.charCodeAt(0));
      const image = el("img");
      const source = URL.createObjectURL(new Blob([bytes], { type: data.image.mime }));
      image.alt = data.text || uiText("插件图片预览", "Plugin image preview");
      image.onload = image.onerror = () => {
        URL.revokeObjectURL(source);
        if (image.isConnected && !page.hidden) output.scrollIntoView({ block: "nearest" });
      };
      image.src = source;
      output.append(image);
      add(uiText("图片", "Image"), data.image.mime + " · " + bytes.length.toLocaleString() + " B");
    }
    output.append(rows);
  }
  function historyEditor(clearPreview) {
    const container = el("div", undefined, "plugin-history");
    const list = el("div");
    const heading = el("div", undefined, "rowhead");
    const label = el("strong");
    const entries = [];
    function sync() {
      label.textContent = uiText("模拟对话", "Sample chat") + " · " + entries.length + "/32";
      add.disabled = entries.length >= 32;
      for (const [i, row] of entries.entries()) {
        row.role.setAttribute("aria-label", uiText("说话者 ", "Speaker ") + (i + 1));
        row.text.setAttribute("aria-label", uiText("消息 ", "Message ") + (i + 1));
        row.remove.setAttribute("aria-label", uiText("移除消息 ", "Remove message ") + (i + 1));
      }
    }
    function append(role, value) {
      const row = el("div", undefined, "plugin-history-row");
      const source = el("select");
      source.append(new Option(uiText("成员", "Member"), "user"), new Option(uiText("主体", "Life"), "assistant"));
      source.value = role;
      const note = el("textarea");
      note.autocomplete = "off";
      note.value = value;
      note.rows = 2;
      note.required = true;
      const remove = button(uiText("移除", "Remove"), () => {
        const pos = entries.findIndex((entry) => entry.text === note);
        if (pos < 0) return;
        entries.splice(pos, 1);
        row.remove();
        clearPreview();
        sync();
        (entries[pos]?.text ?? add).focus();
      }, "quiet");
      entries.push({ text: note, role: source, remove });
      row.append(source, note, remove);
      row.oninput = clearPreview;
      list.append(row);
      sync();
      return note;
    }
    const add = button(uiText("添加消息", "Add message"), () => {
      if (entries.length >= 32) return;
      clearPreview();
      append("user", "").focus();
    });
    heading.append(label, add);
    container.append(heading, list);
    append("user", uiText("周六去北坡看星星吗？", "Stargazing on North Ridge this Saturday?"));
    append("assistant", uiText("七点在桥边集合怎么样？", "How about meeting by the bridge at seven?"));
    return {
      container,
      read() {
        let total = 0;
        for (const { text } of entries) {
          total += bytes(text.value);
          if (!text.value.trim() || total > 16384) {
            text.focus();
            text.setCustomValidity(!text.value.trim()
              ? uiText("填写消息或移除这一行。", "Fill in this message or remove it.")
              : uiText("消息合计最多 16 KiB。", "Keep all messages within 16 KiB."));
            text.reportValidity();
            text.setCustomValidity("");
            return null;
          }
        }
        return entries.map((entry) => ({ role: entry.role.value, text: entry.text.value }));
      },
    };
  }
  function debug(d) {
    const box = el("details");
    box.id = "plugin-debug";
    const fields = el("div", undefined, "fields");
    let editor, history;
    const historyPanel = el("div");
    const answerLabel = el("label", uiText("模拟模型回答", "Mock model response"));
    const answer = el("textarea");
    answer.id = "plugin-model-sample";
    answer.autocomplete = "off";
    answer.rows = 2;
    answerLabel.htmlFor = answer.id;
    const candidates = el("div");
    const select = el("select"),
      text = el("textarea"),
      delivery = el("select"),
      hint = el("p", undefined, "small"),
      output = el("div");
    select.id = "plugin-component";
    text.id = "plugin-input";
    text.autocomplete = "off";
    text.spellcheck = false;
    delivery.id = "plugin-delivery-status";
    output.id = "plugin-output";
    output.setAttribute("role", "status");
    for (const [i, c] of d.item.components.entries())
      select.append(new Option(componentName(c), String(i)));
    const run = button(
      uiText("运行一次", "Run once"),
      async () => {
        const s = d.session;
        if (!active(s) || detail !== d || d.invocation || s.busy || !box.open) return;
        const component = d.item.components[select.selectedIndex];
        let input = component.kind === "delivery_recorded" ? delivery.value : text.value;
        if (editor) {
          const values = editor.read();
          if (!values) return;
          input = JSON.stringify(values);
        }
        const services = {};
        if (history) {
          services.history = history.read();
          if (!services.history) return;
        }
        if (!answer.hidden) {
          if (!answer.value.trim() || bytes(answer.value) > 16384) {
            answer.focus();
            output.textContent = uiText("请填写非空的模拟模型回答，最多 16 KiB。", "Enter a mock response of up to 16 KiB.");
            return;
          }
          services.model_response = answer.value;
        }
        const maxBytes = editor ? 65536 :
          isHook(component.kind) || component.kind === "message_observed" ? 16384 : 4096;
        if (bytes(input) > maxBytes) {
          output.textContent =
            uiText("模拟输入最多 ", "Simulated input is limited to ") +
            maxBytes +
            uiText(" 字节。", " bytes.");
          return;
        }
        if (component.kind === "filter_history") {
          const roles = input.trim() ? input.split(",").map((role) => role.trim()) : [];
          if (roles.length > 64 || roles.some((r) => !["user", "assistant"].includes(r))) {
            output.textContent = uiText(
              "最多 64 个角色，用英文逗号分隔，如 user,assistant,user。",
              "Enter up to 64 comma-separated roles, such as user,assistant,user.",
            );
            return;
          }
          input = roles.join(",");
        }
        const controller = new AbortController();
        d.invocation = controller;
        run.disabled = true;
        output.textContent = uiText("正在本机运行…", "Running locally…");
        const valid = () =>
          active(s) && !page.hidden && detail === d && d.invocation === controller && box.open;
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
              ...services,
            },
            controller.signal,
          );
          const data = await result.json();
          if (!valid()) return;
          preview(output, component.kind, input, data);
          output.scrollIntoView({ block: "nearest" });
        } catch (error) {
          if (valid() && !stale(error)) output.textContent = uiError(error.message);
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
    const componentLabel = el("label", uiText("选择组件", "Choose a component")),
      inputLabel = el("label");
    componentLabel.htmlFor = select.id;
    text.oninput = erase;
    answer.oninput = erase;
    delivery.onchange = erase;
    select.onchange = () => {
      erase();
      const component = d.item.components[select.selectedIndex];
      const { kind } = component;
      const plannerTool = isPlannerTool(d.item, component);
      history = kind === "command" && d.item.capabilities.includes("message.get_recent") ? historyEditor(erase) : null;
      historyPanel.hidden = !history;
      historyPanel.replaceChildren(...(history ? [history.container] : []));
      answerLabel.hidden = answer.hidden = kind !== "command" || !d.item.capabilities.includes("llm.generate");
      answer.value = history
        ? uiText("大家在商量周六去北坡看星星，集合时间和地点还没定。", "Saturday stargazing on North Ridge is under discussion. The meeting time and place are open.")
        : uiText("模拟模型回答", "Simulated model response");
      const receipt = kind === "delivery_recorded";
      delivery.hidden = !receipt;
      editor = isCandidateFilter(kind) ? candidateEditor(kind === "filter_learning", erase) : null;
      candidates.hidden = !editor;
      candidates.replaceChildren(...(editor ? [editor.container] : []));
      inputLabel.hidden = !!editor;
      text.hidden = receipt || !!editor;
      delivery.replaceChildren();
      if (receipt) {
        for (const [value, label] of Object.entries(deliveryStatuses))
          if (!deliveredOnly(component) || value === "delivered")
            delivery.append(new Option(label + " · " + value, value));
        delivery.selectedIndex = 0;
      }
      inputLabel.htmlFor = receipt ? delivery.id : text.id;
      inputLabel.textContent = plannerTool
        ? uiText("工具参数（JSON 对象，留空视为 {}）", "Arguments (JSON object, blank for {})")
        : trigger(kind)?.input ?? uiText("模拟输入", "Simulated input");
      hint.textContent = editor
        ? uiText("修改样例后试运行，查看每一项是否保留。调试不会改动目录。", "Edit the examples to see which items the filter keeps. The catalog stays unchanged.")
        : history
        ? uiText("按时间顺序填写示例。试运行只使用下方输入，不会读取真实聊天或调用模型服务。", "Add sample messages in order. This test uses only these inputs, with no live chat or model access.")
        : kind === "command" && d.item.capabilities.includes("llm.generate")
        ? uiText(
            "试运行使用模拟模型和临时空存储，不会向模型服务商发送请求。",
            "This test uses a mock model and empty temporary storage. It makes no provider request.",
          )
        : isObserver(kind)
        ? uiText(
            "用合成事件和已保存的配置调试订阅。",
            "Test the subscription with a synthetic event and your saved settings.",
          )
        : uiText(
            "用已保存的配置和临时空存储试运行。结果仅在这里预览。",
            "Test with saved settings and empty temporary storage. Only this preview shows the result.",
          );
      if (plannerTool) {
        const values = component.parameters.map((p) => [p.name, parameterTypes[p.kind].example]);
        text.value = JSON.stringify(component.argument_example ?? Object.fromEntries(values), null, 2);
        text.rows = Math.min(10, Math.max(3, text.value.split("\n").length));
      } else {
        text.value = "";
        text.rows = 3;
      }
      text.placeholder = kind === "filter_history" ? "user,assistant,user" : "";
      text.autocapitalize = plannerTool || kind === "filter_history" ? "none" : "sentences";
    };
    select.onchange();
    box.ontoggle = () => {
      if (!box.open) select.onchange();
    };
    fields.append(hint, componentLabel, select, historyPanel, inputLabel, text, delivery, candidates, answerLabel, answer, run, output);
    box.append(el("summary", uiText("调试组件", "Test a component")), fields);
    d.stopDebug = erase;
    return box;
  }

  const needsPackages = (item) => (item.dependencies?.length ?? 0) > 0;
  const requirementsText = (specs) =>
    specs.map((spec) => spec.name + (spec.version_spec || "")).join(", ");
  function dependencyPanel(d, allowed) {
    const { item } = d;
    const panel = el("section", undefined, "plugin-dependencies");
    const environment = item.environment;
    const local = item.dependency_source === "local";
    const source = (key) => key === "local" ? uiText("本机 wheel 目录", "Local wheel directory") : "PyPI";
    const heading = el("div", undefined, "rowhead");
    heading.append(el("h3", uiText("独立 Python 依赖", "Private Python packages")));
    if (item.installed) heading.append(el("span",
      environment ? uiText("已准备", "Prepared") : uiText("待准备", "Setup required"),
      "plugin-badge" + (environment ? " compatible" : ""),
    ));
    panel.append(heading);
    const requested = el("ul", undefined, "plugin-requirements");
    for (const dep of item.dependencies) {
      const row = el("li");
      row.append(el("code", dep.name), el("span", dep.version_spec || uiText("不限版本", "Any version")));
      if (dep.local_only) row.append(el("small", uiText("仅本机", "Local only")));
      requested.append(row);
    }
    panel.append(requested);
    if (environment) {
      const expanded = el("details", undefined, "plugin-files");
      const size = fileSize(environment.bytes);
      expanded.append(el("summary",
        uiText("查看已安装的包", "Installed packages") + " · " + environment.packages.length +
        " · " + source(environment.source) + " · " + size,
      ));
      for (const dep of environment.packages) {
        expanded.append(el("strong", dep.name + " " + dep.version), el("code", "SHA-256 " + dep.sha256));
      }
      panel.append(expanded);
    }
    if (!local && item.dependencies.some((dep) => dep.local_only)) {
      panel.append(el("p", uiText(
        "这个插件需要本机 wheel。把 AIONEMA_PLUGIN_WHEELHOUSE 设为存放依赖的目录，再重启恒宇。",
        "This plugin requires local wheels. Set AIONEMA_PLUGIN_WHEELHOUSE to their directory and restart Aionema.",
      ), "small"));
      return panel;
    }
    if (allowed && d.session.python && item.installed && !item.enabled) {
      const prepare = action(d, "prepare",
        environment ? uiText("重新准备依赖", "Rebuild packages") :
          local ? uiText("准备本机依赖", "Prepare local packages") : uiText("从 PyPI 准备依赖", "Prepare from PyPI"),
        environment ? "" : "primary",
      );
      if (!local) {
        const label = el("label", undefined, "plugin-consent");
        const allow = el("input");
        allow.type = "checkbox";
        allow.autocomplete = "off";
        allow.onchange = () => { prepare.disabled = !allow.checked; };
        prepare.disabled = true;
        d.allowIndex = allow;
        label.append(allow, el("span", uiText(
          "允许本次连接 PyPI 下载上述包及其依赖，仅安装到此插件的独立目录。",
          "Allow this request to fetch these packages and their dependencies from PyPI into this plugin’s private directory.",
        )));
        panel.append(label);
      } else {
        panel.append(el("p", uiText(
          "从本机 wheel 目录安装，供这个插件单独使用。准备完成后可查看版本和文件校验值。",
          "Install from local wheels for this plugin only. Review versions and checksums after setup.",
        ), "small"));
      }
      if (environment) panel.append(el("p", uiText(
        "重新准备时会按当前版本范围重新选择依赖。失败时保留原环境。",
        "Rebuilding resolves the declared ranges again. The previous environment stays in place if setup fails.",
      ), "small"));
      panel.append(prepare);
    }
    return panel;
  }

  // Documentation is untrusted. Build only text and a small set of native
  // elements. Images, raw HTML and links outside the allowlist stay inert.
  function externalLink(text, href) {
    if (typeof href !== "string" || !href.startsWith("https://")) return null;
    let url;
    try { url = new URL(href); } catch { return null; }
    if (url.protocol !== "https:" || url.username || url.password || url.port ||
        !["github.com", "docs.github.com", "aionema.chat", "docs.aionema.chat"].includes(url.hostname))
      return null;
    const link = el("a", text);
    link.href = url.href;
    link.rel = "noopener noreferrer";
    link.target = "_blank";
    return link;
  }
  function inlineMarkdown(node, text) {
    let end = 0;
    const spans = /(!?)\[([^\]\n]{0,256})\]\(([^)\s]{1,2048})\)|\x60([^\x60\n]+)\x60|\*\*([^*\n]+)\*\*/g;
    for (const match of text.matchAll(spans)) {
      node.append(text.slice(end, match.index));
      const [full, image, label, href, code, bold] = match;
      if (href) node.append(image ? label : externalLink(label || href, href) || label);
      else if (code) node.append(el("code", code));
      else node.append(el("strong", bold));
      end = match.index + full.length;
    }
    node.append(text.slice(end));
  }
  function markdown(text) {
    const body = el("div", undefined, "plugin-markdown");
    let fence = null, code = [], items = null;
    const flush = () => {
      const pre = el("pre");
      pre.append(el("code", code.join("\n")));
      body.append(pre);
      code = [];
      fence = null;
    };
    for (const line of text.replace(/\r\n?/g, "\n").split("\n")) {
      const delimiter = line.match(/^\s*(\x60{3}|~{3})/);
      if (fence) {
        if (delimiter?.[1] === fence) flush();
        else code.push(line);
        continue;
      }
      const entry = line.match(/^\s*([-*+]|\d+\.)\s+(.+)/);
      if (entry) {
        const type = entry[1].endsWith(".") ? "ol" : "ul";
        if (items?.localName !== type) {
          items = el(type);
          body.append(items);
        }
        const li = el("li");
        inlineMarkdown(li, entry[2]);
        items.append(li);
        continue;
      }
      items = null;
      if (delimiter) { fence = delimiter[1]; continue; }
      if (!line.trim()) continue;
      const title = line.match(/^(#{1,6})\s+(.+)/);
      const quote = line.match(/^>\s?(.*)/);
      const node = el(title ? (title[1].length <= 2 ? "h3" : "h4") : quote ? "blockquote" : "p");
      inlineMarkdown(node, title?.[2] ?? quote?.[1] ?? line);
      body.append(node);
    }
    if (fence) flush();
    return body;
  }
  function docsPanel(d) {
    const {item, session:s} = d;
    const container = el("div", undefined, "plugin-documentation");
    const tabs = el("div", undefined, "plugin-tabs");
    tabs.setAttribute("role", "tablist");
    tabs.setAttribute("aria-label", uiText("插件资料", "Plugin documentation"));
    container.append(tabs);
    d.docs = new AbortController();
    const parts = ["readme", "changelog"];
    const panels = [];
    async function read(section, panel) {
      const fallback = el("div");
      if (section === "readme") {
        fallback.append(el("p", item.description || description(item), "detail-text"));
        if (item.source !== "maibot" || !item.upstream_commit) componentList(fallback, item);
      } else if (item.publication || item.update_publication || item.releases?.length) {
        fallback.append(publications(item));
      } else {
        fallback.append(el("p", uiText("目录未提供更新日志。", "No changelog is available in this catalog."), "small"));
        if (item.upstream_commit) fallback.append(releaseSource({
          repository:item.repository, source_revision:item.upstream_commit,
        }));
      }
      panel.append(fallback);
      if (item.source !== "maibot" || !item.upstream_commit) return;
      const hint = el("p", uiText("正在读取该提交的文档…", "Loading documentation for this commit…"), "small");
      hint.setAttribute("role", "status");
      panel.prepend(hint);
      const current = () => active(s) && detail === d && !d.docs.signal.aborted;
      const params = new URLSearchParams({key:item.key, version_token:item.version_token, section});
      try {
        const response = await request(s.base + "/docs?" + params, "GET", undefined, d.docs.signal);
        const data = await response.json();
        if (!current()) return;
        if (data.key !== item.key || data.version_token !== item.version_token || data.section !== section)
          return hint.remove();
        if (typeof data.content === "string" && data.content.trim()) {
          panel.replaceChildren(markdown(data.content));
          const link = externalLink(uiText("查看原文 ↗", "View source ↗"), data.source_url);
          if (link) panel.append(link);
        } else hint.remove();
      } catch (error) {
        if (!current() || (!s.busy && [401, 403, 409].includes(error.status) && stale(error))) return;
        hint.textContent = uiText("暂时无法读取仓库文档，以下为目录资料。", "Repository documentation is unavailable. Showing catalog information.");
      }
    }
    function select(index, focus) {
      panels.forEach(({tab,panel}, i) => {
        tab.setAttribute("aria-selected", String(index === i));
        tab.tabIndex = index === i ? 0 : -1;
        panel.hidden = index !== i;
      });
      const {tab,panel} = panels[index];
      if (focus) tab.focus();
      if (!panel.hasChildNodes()) void read(parts[index], panel);
    }
    parts.forEach((section, i) => {
      const tab = button(i ? uiText("更新日志", "Changelog") : uiText("插件说明", "README"), () => select(i, true));
      const panel = el("div", undefined, "plugin-doc-panel");
      panel.id = "plugin-" + section;
      tab.id = panel.id + "-tab";
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-controls", panel.id);
      panel.setAttribute("role", "tabpanel");
      panel.setAttribute("aria-labelledby", tab.id);
      panel.tabIndex = 0;
      tab.onkeydown = (event) => {
        const next = {Home:0, End:parts.length - 1, ArrowRight:(i + 1) % parts.length,
          ArrowLeft:(i + parts.length - 1) % parts.length}[event.key];
        if (!Number.isInteger(next)) return;
        event.preventDefault();
        select(next, true);
      };
      panels.push({tab,panel});
      tabs.append(tab);
      container.append(panel);
    });
    select(0, false);
    return container;
  }
  function summary(item) {
    const box = el("div", undefined, "plugin-overview");
    const title = el("h1", item.name);
    title.id = "plugin-name";
    title.tabIndex = -1;
    const heading = el("div", undefined, "plugin-heading");
    heading.append(mark(item), title);
    const tags = el("div", undefined, "plugin-tags");
    tags.append(badge(item), origin(item, true));
    if (item.installed) tags.append(el("strong", installation(item), "plugin-state"));
    else if (item.version) tags.append(el("span", item.version, "plugin-badge"));
    const facts = [
      item.author, item.license, item.publication?.released,
    ].filter(Boolean);
    box.append(heading, tags, el("p", description(item)), el("p", facts.join(" · "), "small"));
    if (item.reason) box.append(el("p", catalogNotice(item.reason), "small"));
    return box;
  }
  function compatibility(item) {
    const info = item.maibot_compatibility;
    const levels = {
      unverified:uiText("尚未验证", "Unverified"),
      candidate:uiText("候选，待检查", "Candidate, inspection required"),
      partial:uiText("仅部分支持", "Partial support"),
      inspected:uiText("已静态检查", "Statically inspected"),
      verified:uiText("已验证", "Verified"),
      refresh:statuses.refresh,
      unavailable:uiText("当前不可用", "Unavailable"),
    };
    const limits = el("div", undefined, "plugin-limits");
    limits.append(el("h3", uiText("MaiBot 兼容性", "MaiBot compatibility")));
    limits.append(el("strong", levels[info.level] || levels.unverified));
    if (info.sdk_only)
      limits.append(el("p", uiText("仅按 SDK 2.x 选择兼容接口。声明的宿主版本尚未接入。",
        "Only SDK 2.x interfaces are matched. The declared host version is outside the supported range.")));
    if (info.unsupported_capabilities?.length)
      limits.append(el("p", uiText("未接入的能力", "Unsupported capabilities")),
        el("code", info.unsupported_capabilities.join(", ")));
    if (info.limitations?.length) {
      const notes = el("ul");
      for (const note of info.limitations) notes.append(el("li", note));
      limits.append(notes);
    }
    return limits;
  }
  function versionPanel(d, controls, actions) {
    const {item} = d;
    const label = el("label", uiText("版本", "Version"));
    const select = el("select");
    select.id = label.htmlFor = "plugin-version";
    const version = item.installed_version || item.version || item.catalog_version;
    select.append(new Option([version, item.installed ? uiText("已安装", "Installed") :
      uiText("目录版本", "Catalog")].filter(Boolean).join(" · "), "current"));
    if (d.update) select.append(new Option(item.update_version + uiText(" · 可更新", " · Update"), "update"));
    if (d.rollback) select.append(new Option(item.rollback_version + uiText(" · 可回退", " · Rollback"), "rollback"));
    const history = (item.releases || []).filter((r) =>
      r.version !== version && r.version !== item.update_version && r.version !== item.rollback_version);
    history.forEach((release, index) => {
      select.append(new Option(release.version + uiText(" · 仅查看", " · View only"), String(index)));
    });
    select.disabled = select.length < 2;
    const preview = el("div", undefined, "plugin-version-notes small");
    preview.setAttribute("role", "status");
    controls.prepend(label, select, preview);
    const options = [...controls.children].slice(3);
    const choose = () => {
      const selected = select.value;
      if (d.consent) {
        d.consent.checked = false;
        d.enable.disabled = true;
      }
      for (const node of options) node.hidden = selected !== "current";
      actions.hidden = !["current", "update", "rollback"].includes(selected);
      for (const control of actions.children) control.hidden = selected !== "current" && d[selected] !== control;
      const publication = selected === "update" ? item.update_publication : history[Number(selected)];
      preview.textContent = "";
      if (publication) {
        preview.textContent = [publication.released, publication.notes?.[uiLocale()] || publication.notes?.en]
          .filter(Boolean).join(" · ");
      } else if (selected === "rollback") {
        preview.textContent = uiText("确认前会预览版本与权限变化。", "Review version and permission changes before confirming.");
      }
      preview.hidden = !preview.textContent;
    };
    select.onchange = choose;
    choose();
    const repo = externalLink(uiText("查看代码仓库 ↗", "View repository ↗"), item.repository || item.publication?.repository);
    if (repo) controls.append(repo);
    const range = (v) => [v.min_version, v.max_version].join(" – ");
    if (item.maibot) controls.append(metadataRows([
      [uiText("宿主范围", "Host range"), range(item.maibot.host_range)],
      [uiText("SDK 范围", "SDK range"), range(item.maibot.sdk_range)],
    ]));
    else if (item.runtime) controls.append(metadataRows([
      [uiText("随包 SDK", "Bundled SDK"), item.runtime.version],
      [uiText("协议", "Protocol"), item.runtime.protocol],
    ]));
  }
  function show(s, item, success = "") {
    if (!active(s) || s.key !== item.key) return;
    clearDetail();
    showPage(true);
    const layout = el("div", undefined, "plugin-layout");
    const controls = el("div", undefined, "plugin-controls");
    const body = el("div", undefined, "plugin-content");
    const sidebar = el("div", undefined, "plugin-sidebar");
    const d = { session: s, item, body: layout };
    detail = d;
    const left = el("div"), right = el("div");
    left.append(summary(item), body);
    right.append(controls, sidebar);
    layout.append(left, right);
    $("plugin-body").append(layout);
    const allowed = item.status === "compatible" || item.status === "inspected";
    const candidate = item.status === "candidate";
    $("plugin-context").textContent = lifeScope();
    message(feedback, success);
    body.append(docsPanel(d));
    if (item.source === "maibot" && item.upstream_commit) componentList(body, item);
    if (item.maibot_compatibility) sidebar.append(compatibility(item));
    if (item.installed || item.has_history) sidebar.append(activityPanel(d, allowed));
    sidebar.append(el("h3", uiText("基本信息", "Basic information")), metadata(item));
    if (item.development) {
      const pin = el("section", undefined, "plugin-pin");
      const heading = el("div", undefined, "rowhead");
      heading.append(el("h3", uiText("开发分支", "Development branch")),
        action(d, "pin", item.catalog_commit
          ? uiText("重新固定最新提交", "Pin latest commit")
          : uiText("固定当前提交", "Pin current commit"), item.catalog_commit ? "quiet" : "primary"));
      pin.append(heading, el("p", item.catalog_commit
        ? uiText("安装时将核对这次提交的清单和源码。重新固定只改变候选版本，已安装的代码保持原样。",
          "Installation checks the pinned manifest and source. Pinning again changes the candidate and leaves the installed code in place.")
        : uiText("从 GitHub 读取默认分支的提交号。核对提交和权限后，再选择检查并安装。",
          "Read the current commit ID from GitHub. Review the commit and permissions before inspecting and installing."),
        "small"));
      body.append(pin);
    }
    if (item.capabilities.some((cap) => cap === "send.image" || cap === "send.emoji"))
      body.append(el("p", uiText(
        "每条命令可回复一张 PNG、JPEG、GIF 或 WebP 图片，最大 2 MiB。试运行只显示预览。",
        "Each command can return one PNG, JPEG, GIF or WebP up to 2 MiB. Test runs only show a preview.",
      ), "small"));
    if (item.capabilities.includes("message.get_recent"))
      body.append(el("p", uiText(
        "每条命令可读取当前会话过去 24 小时内最多 32 条文字，包括已送达的回复。插件不会收到账号标识或附件。",
        "Each command can read up to 32 texts from the last 24 hours in this chat, including delivered replies. Account IDs and attachments are omitted.",
      ), "small"));
    if (item.capabilities.includes("llm.generate"))
      body.append(el("p", uiText(
        "每条插件命令最多调用一次当前人格的规划模型。请求计入模型用量，可能产生费用。",
        "Each command can call this Life’s planner once. Requests count toward model usage and may incur a charge.",
      ), "small"));
    hookAccess(body, item);
    observerAccess(body, d);
    if (candidate && item.source === "maibot" && !item.development)
      body.append(
        el(
          "p",
          uiText(
            "安装前会下载这个版本的清单和源码，在本机检查依赖与接口。",
            "Before installation, Aionema downloads the manifest and source for this version and checks its dependencies and interfaces locally.",
          ),
          "small",
        ),
      );
    if (!s.python && (allowed || candidate))
      body.append(
        el(
          "p",
          item.source === "maibot"
            ? uiText(
                "检查、安装和运行 MaiBot 插件需要本机 Python 3.10 或更新版本。",
                "Install Python 3.10 or later on this device to inspect, install or run MaiBot plugins.",
              )
            : uiText(
                "未检测到 Python。可先安装原生包，启用和调试需要本机 Python。",
                "Python was not detected. You can install native packages now. Enable and test them after installing Python.",
              ),
          "feedback",
        ),
      );
    if (needsPackages(item)) body.append(dependencyPanel(d, allowed));
    if (item.installed && allowed && item.settings.length) {
      const fields = settings(d);
      fields.append(
        action(d, "configure", uiText("保存主体配置", "Save settings for this Life")),
      );
      body.append(fields);
    }
    const access = item.components.some((c) => isPlannerTool(item, c)) ? toolAccess(item) : null;
    if (access) body.append(access);
    const actions = el("div", undefined, "rowhead plugin-actions");
    if (!item.installed && allowed && (s.python || item.source === "aionema")) {
      if (item.publication)
        body.append(el("p", uiText(
          "安装后插件保持停用。授权并启用后，插件才能运行。",
          "The plugin stays disabled after installation. Review permissions and enable it before use.",
        ), "small"));
      actions.append(action(d, "install", installLabel(item), "primary"));
    }
    if (!item.installed && candidate && s.python)
      actions.append(
        action(d, "install", uiText("检查并安装", "Inspect and install"), "primary"),
      );
    if (item.installed) {
      if (item.enabled) actions.append(action(d, "disable", uiText("停用", "Disable")));
      else if (allowed && s.python && (!needsPackages(item) || item.environment)) {
        const label = el("label", undefined, "plugin-consent");
        const consent = el("input");
        consent.type = "checkbox";
        consent.id = "plugin-consent";
        consent.autocomplete = "off";
        if (access) consent.setAttribute("aria-describedby", access.id);
        d.consent = consent;
        const grant = el(
          "span",
          uiText(
            "允许此版本在全部会话中使用所列权限",
            "Allow this version to use the listed permissions in all chats",
          ),
        );
        grant.append(
          el(
            "span",
            uiText(
              "插件以恒宇的系统账号运行，可访问该账号的文件和网络。",
              "Plugins run under Aionema’s system account and can access its files and network.",
            ),
            "small",
          ),
        );
        label.append(consent, grant);
        controls.append(el("p", permissionText(item.capabilities), "small"), label);
        d.enable = action(
          d,
          "enable",
          uiText("授权并启用", "Authorize and enable"),
          "primary",
        );
        d.enable.disabled = true;
        consent.onchange = () => {
          d.enable.disabled = !consent.checked;
        };
        actions.append(d.enable);
      }
      if ((allowed || candidate) && item.update && (s.python || item.source === "aionema")) {
        d.update = button(remoteUpdate(item)
          ? uiText("下载并检查更新", "Download and review update")
          : uiText("查看更新", "Review update"), () => reviewVersion(d, "update"));
        d.update.id = "plugin-update";
        actions.append(d.update);
      }
      // Rollback eligibility belongs to the saved version, even if the current one was withdrawn.
      if (item.rollback_version && !item.rollback_blocked) {
        d.rollback = button(uiText("查看回退", "Review rollback"), () => reviewVersion(d, "rollback"));
        d.rollback.id = "plugin-rollback";
        actions.append(d.rollback);
      }
    }
    controls.append(actions);
    if (!item.installed && actions.childElementCount && item.restorable?.length)
      body.append(restorePanel(d));
    if (d.update) {
      const hint = el("p", uiText(
        "查看更新只检查新版文件和权限，不运行插件。确认更新后才会替换当前版本。",
        "Reviewing checks files and permissions without running the plugin. Confirm to replace the installed version.",
      ), "small");
      hint.id = "plugin-update-hint";
      d.update.setAttribute("aria-describedby", hint.id);
      controls.append(hint);
    }
    if (d.rollback) {
      const current = item.upstream_commit || item.publication?.source_revision;
      const hint = el("p", uiText("本机可回退至 ", "Local rollback target · ") + item.rollback_version, "small");
      if (item.rollback_commit) hint.append(" · ", el("code", commitLabel(item.rollback_commit, current)));
      hint.id = "plugin-rollback-hint";
      d.rollback.setAttribute("aria-describedby", hint.id);
      controls.append(hint);
    } else if (item.installed && item.rollback_blocked)
      body.append(el("p", uiText("上个版本仍保存在本机，当前不符合回退条件。",
        "The previous version is stored locally and is currently ineligible for rollback."), "small"));
    if (allowed && item.installed && item.enabled && s.python && item.components.length)
      body.append(debug(d));
    if (item.installed && item.storage?.rooms > 0) body.append(pluginStorage(d));
    if (item.installed) controls.append(removal(d));
    versionPanel(d, controls, actions);
    window.scrollTo({top:0});
    $("plugin-name").focus({ preventScroll: true });
  }

  const saved = {
    pin: uiText("已固定开发提交。可在详情中核对提交号。", "Development commit pinned. Check the commit ID below."),
    prepare: uiText("依赖已准备。请核对版本后授权。", "Packages prepared. Review the versions before enabling."),
    install: uiText("已安装，授权后即可启用。", "Installed. Review permissions to enable it."),
    enable: uiText("已在全部会话启用。", "Enabled in all chats."),
    disable: uiText("已停用。", "Disabled."),
    configure: uiText("配置已保存。", "Settings saved."),
    update: uiText(
      "已更新，重新授权后即可启用。",
      "Updated. Authorize this version to enable it.",
    ),
    rollback: uiText(
      "已恢复上个版本及其配置。请核对依赖并重新授权。",
      "Previous version and settings restored. Check dependencies and authorize this version.",
    ),
  };
  function manage(s, item, action) {
    if (!active(s) || s.busy || versionAction(action) || detail?.review) return;
    const data = { key: item.key, version_token: item.version_token, action };
    if (action === "enable" || action === "configure") {
      if (detail?.item !== item || page.hidden) return;
      if (action === "enable") {
        if (!detail.consent?.checked || !s.python) return;
        data.confirm = true;
      }
      if (detail.fields) {
        data.config = config(detail);
        if (!data.config) return;
      }
    }
    if (action === "prepare") {
      if (detail?.item !== item || page.hidden || item.enabled || !needsPackages(item)) return;
      if (item.dependency_source !== "local" && !detail.allowIndex?.checked) return;
      data.dependency_source = item.dependency_source;
      data.confirm = true;
    }
    if (action === "pin") {
      if (detail?.item !== item || page.hidden || !item.development) return;
      data.confirm = true;
    }
    const success = action === "disable" && item.storage?.rooms
      ? uiText("已停用，插件数据已保留。", "Disabled. Plugin data kept.")
      : action === "install" && needsPackages(item)
      ? uiText("已安装。准备独立依赖后可启用。", "Installed. Prepare the private packages before enabling.")
      : saved[action];
    return write(s, "manage", data, success);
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
    detail?.stopHistory?.();
    if (detail?.allowIndex) {
      detail.allowIndex.checked = false;
      const prepare = $("plugin-prepare");
      if (prepare) prepare.disabled = true;
    }
    if (detail?.consent) {
      detail.consent.checked = false;
      detail.enable.disabled = true;
    }
    busy(s, true);
    const controller = new AbortController();
    s.write = controller;
    const target = () => (importer.open ? fileNote : !page.hidden ? feedback : notice);
    message(
      target(),
      operation === "registry" ? uiText("正在同步恒宇目录…", "Syncing the Aionema catalog…")
        : operation === "refresh" ? uiText("正在同步 MaiBot 目录信息…", "Syncing the MaiBot catalog…")
        : body.action === "pin" ? uiText("正在读取默认分支的提交号…", "Reading the default branch commit…")
        : body.action === "reload" ? uiText("正在检查安装、配置和依赖…", "Checking the installation, settings and dependencies…")
        : body.action === "prepare" ? uiText("正在准备独立依赖，最长 120 秒…", "Preparing private packages. This can take up to 120 seconds…")
        : uiText("正在处理…", "Working…"),
    );
    try {
      await request(s.base + "/" + operation, "POST", body, controller.signal);
      if (!active(s)) return;
      if (operation === "import") {
        importer.close();
        clearFile();
        query.reset();
        source.value = "local";
        s.view = "market";
        s.page = 1;
      }
      if (operation === "manage" && body.action === "remove" && s.key === body.key) {
        history.replaceState({pluginList:history.state?.pluginList}, "", "#/plugins");
        clearDetail();
        showPage(false);
        s.key = null;
        restoreList(s);
      }
      await load(s, success);
    } catch (error) {
      if (!active(s)) return;
      if (versionAction(body.action) && error.status === 409) {
        await load(s, reviewExpired());
        return;
      }
      if (stale(error)) return;
      // Storage may have changed since inspection, or the state change may
      // already have committed with cleanup deferred until the next startup.
      if (dataErrors.includes(uiError(error.message))) {
        await load(s, uiError(error.message));
        if (active(s) && $("plugins-retry").hidden)
          message(target(), uiError(error.message), true);
        return;
      }
      if (versionAction(body.action)) discardReview(detail);
      if (interrupted) await load(s);
      if (!active(s)) return;
      const prefix =
        operation === "refresh"
          ? uiText("同步失败，保留上次读取的目录。", "Sync failed. Keeping the last catalog. ")
          : "";
      message(target(), prefix + uiError(error.message), true);
    } finally {
      if (active(s)) {
        s.write = null;
        busy(s, false);
        retained.inert = list.inert = false;
        list.removeAttribute("aria-busy");
      }
    }
  }
  $("plugins-registry-sync").onclick = () =>
    write(
      session,
      "registry",
      {},
      uiText("已同步恒宇目录。", "Aionema catalog synced."),
    );
  $("plugins-sync").onclick = () =>
    write(
      session,
      "refresh",
      {},
      uiText("已同步 MaiBot 目录信息。", "MaiBot catalog synced."),
    );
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
        ? uiText("请选择 .aionema-plugin 文件。", "Choose an .aionema-plugin file.")
        : !selected.size || selected.size > 512 * 1024
          ? uiText("文件不能为空或超过 512 KiB。", "Choose a nonempty file of up to 512 KiB.")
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
      uiText("已导入，可在市场中安装。", "Imported. You can install it from the marketplace."),
    );
  };
  enter();
})();
