"use strict";

// Account status is refreshed independently of the editor. Credentials live
// only in the password input until a test or save request is submitted.
window.platformConnections = (() => {
  const root = document.getElementById("platform-list");
  const t = window.uiText;
  const platforms = { onebot: "QQ · OneBot v11", telegram: "Telegram Bot API" };
  const defaults = { onebot: "ws://127.0.0.1:3001", telegram: "https://api.telegram.org" };
  const clients = { auto: t("自动识别", "Detect automatically"), snowluma: "SnowLuma",
    napcat: "NapCat", onebot_v11: "OneBot v11" };
  const transports = { websocket: "WebSocket", polling: t("长轮询", "Long polling"),
    http: t("HTTP 回调", "HTTP callback"), webhook: "Webhook" };
  const origins = { empty: t("待设置", "Not configured"), environment: t("环境变量", "Environment"),
    console: t("管理台", "Console") };
  const states = {
    idle: t("待接入", "Not connected"), disabled: t("已停用", "Disabled"),
    connecting: t("连接中", "Connecting"), online: t("在线", "Online"),
    retrying: t("正在重连", "Reconnecting"), callback: t("回调已配置", "Callback configured"),
    error: t("连接异常", "Connection error"),
  };
  const errors = {
    connection: t("无法建立连接。请核对服务地址、端口和网络。", "Connection failed. Check the service address, port and network."),
    auth: t("认证失败。请核对令牌和平台端的认证设置。", "Authentication failed. Check the token and the platform’s authentication settings."),
    account: t("连接的账号与预期不符。请核对客户端登录的账号。", "The account differs from the expected ID. Check which account the client is using."),
    webhook: t("请先在 Telegram 取消已有的 Webhook，再开始长轮询。", "Remove the existing Telegram webhook before starting long polling."),
    protocol: t("请核对客户端类型、服务地址和协议。", "Check the client type, service address and protocol."),
    offline: t("平台账号离线。请先在客户端登录。", "The account is offline. Sign in on the client first."),
    polling: t("长轮询中断。请检查网络以及是否有其他实例在轮询此账号。", "Polling stopped. Check the network and whether another instance is polling this account."),
    token_required: t("请输入令牌。更改服务地址后需要重新填写。", "Enter a token. Changing the service address requires entering it again."),
    endpoint: t("请核对服务地址。地址中不能包含登录凭据、查询参数或片段。", "Check the service address. Omit credentials, query parameters and fragments."),
    fields: t("请核对连接参数和数值范围。", "Check the connection settings and numeric limits."),
    stale: t("配置已在其他页面更改。请重新读取后再操作。", "Settings changed in another window. Refresh them before continuing."),
  };
  let session = null;
  function current(s) {
    return s && s === session && store.view === "platforms" && !store.continuity &&
      !$("workspace").hidden && s.life === $("life-id").textContent &&
      s.operator === $("operator").textContent && s.owner === store.owner;
  }
  function notice(node, value = "", error = false) {
    node.textContent = value;
    node.classList.toggle("feedback", error);
    node.hidden = !value;
  }
  function problem(error) {
    const code = /^adapter\.([a-z_]+)$/.exec(error.message)?.[1];
    if (error.status === 409) return errors.stale;
    return Object.hasOwn(errors, code) ? errors[code] :
      t("无法完成操作，请检查管理台连接并重试。", "Couldn’t complete the request. Check the console connection and try again.");
  }
  function control(label, id, action, cls) {
    const node = button(label, action, cls);
    node.id = "connection-" + id;
    return node;
  }
  function registered(item) {
    return store.rooms.filter(({ scope }) =>
      scope.platform === item.platform && scope.account === item.account).length;
  }
  function accountLabel(item) {
    return [item.display_name, item.account].filter(Boolean).join(" · ") || t("尚未识别账号", "Account not identified");
  }
  function implementation(id) {
    if (id === "telegram") return "Telegram";
    return Object.hasOwn(clients, id) ? clients[id] : id;
  }
  function stateBadge(item) {
    const badge = el("span", states[item.status] || states.error, "connection-state");
    badge.dataset.state = item.status;
    return badge;
  }
  function accountCard(s, item) {
    const id = item.platform;
    const card = s.owner
      ? control("", id, () => { if (current(s) && !s.busy) showDetail(s, id); }, "connection-card")
      : el("article", undefined, "connection-card");
    card.dataset.platform = id;
    const top = el("span", undefined, "connection-line");
    const name = el("span", undefined, "connection-name");
    const mark = el("span", id === "onebot" ? "QQ" : "TG", "connection-mark");
    mark.setAttribute("aria-hidden", "true");
    name.append(mark, el("strong", platforms[id]));
    top.append(name, s.owner ? stateBadge(item) : el("span", item.account
      ? t("已配置", "Configured") : t("待配置", "Not configured"), "small"));
    const sub = el("span", undefined, "connection-account");
    sub.textContent = item.account || item.display_name ? accountLabel(item)
      : !s.owner ? t("等待部署者配置", "Awaiting setup by the deployer")
      : id === "onebot" ? t("连接 OneBot 客户端", "Connect a OneBot client")
        : t("使用 Bot Token 接入", "Connect with a bot token");
    const info = [];
    if (s.owner) info.push(transports[item.transport], origins[item.origin]);
    if (item.account) {
      const count = registered(item);
      info.push(t("已登记 " + count + " 个会话", count + (count === 1 ? " chat" : " chats")));
    }
    if (item.pending?.length) info.push(t("待添加 ", "Pending · ") + item.pending.length);
    const foot = el("span", undefined, "connection-line small");
    foot.append(el("span", info.filter(Boolean).join(" · ")));
    if (s.owner) {
      const arrow = el("span", "→", "connection-arrow");
      arrow.setAttribute("aria-hidden", "true");
      foot.append(arrow);
    }
    card.append(top, sub, foot);
    return card;
  }
  function listAccounts(s, focus) {
    const items = Object.keys(platforms).map((id) => s.items[id]);
    const view = JSON.stringify(items.map((item) => [item.platform, item.status, item.enabled, item.account,
      item.display_name, item.transport, item.origin, item.pending?.length, registered(item)]));
    if (!s.editor && !focus && s.view === view) return;
    const previous = focus || document.activeElement?.dataset?.platform;
    clearEditor(s);
    s.view = view;
    if (s.back) s.back.hidden = true;
    s.body.replaceChildren();
    for (const enabled of [true, false]) {
      const group = items.filter((item) => item.enabled === enabled);
      if (!group.length) continue;
      const section = el("section", undefined, "connection-group");
      const heading = el("h2", enabled ? t("已启用", "Enabled") : t("未启用", "Inactive"));
      if (!s.owner) heading.textContent = enabled ? t("已配置", "Configured") : t("待配置", "Not configured");
      const cards = el("div", undefined, "connection-cards");
      cards.append(...group.map((item) => accountCard(s, item)));
      section.append(heading, cards);
      s.body.append(section);
    }
    if (previous && s.owner) $("connection-" + previous)?.focus({ preventScroll: true });
  }
  function clearEditor(s) {
    if (s.editor) s.editor.fields.token.value = "";
    s.editor = null;
  }
  function close() {
    const s = session;
    session = null;
    if (s) {
      clearTimeout(s.timer);
      s.controller?.abort();
      clearEditor(s);
    }
    root.replaceChildren();
    root.removeAttribute("aria-busy");
  }
  function schedule(s) {
    clearTimeout(s.timer);
    if (current(s) && s.owner && !document.hidden)
      s.timer = setTimeout(() => refresh(s), 8000);
  }
  function accept(s, data, action) {
    if (data.life !== s.life) {
      close();
      root.append(el("p", t("主体已切换，请刷新管理台。", "The Life changed. Reload the console."), "feedback"));
      return;
    }
    const items = Object.create(null);
    for (const item of data.items) {
      if (!Object.hasOwn(platforms, item.platform) || items[item.platform] ||
          !Number.isSafeInteger(item.version) || item.version < 0 || !item.config || !Array.isArray(item.pending))
        throw new Error("adapter.protocol");
      items[item.platform] = item;
    }
    if (Object.keys(items).length !== Object.keys(platforms).length) throw new Error("adapter.protocol");
    s.items = items;
    for (const item of data.items)
      store.platforms[item.platform] = ["online", "callback"].includes(item.status) ? item.account : null;
    notice(s.problem);
    s.checked.textContent = t("状态更新于 ", "Checked at ") + new Date().toLocaleTimeString(uiLocale());
    const d = s.editor;
    if (!d) return listAccounts(s);
    const item = items[d.platform];
    if (d.reload) return showDetail(s, d.platform);
    if (["save", "connect", "forget"].includes(action)) return showDetail(s, d.platform);
    if (action) d.version = item.version;
    if (item.version !== d.version) {
      if (!d.dirty && !d.eventsDirty && !d.fields.token.value) return showDetail(s, d.platform);
      markStale(s, d);
    }
    updateStatus(s, d);
  }
  function denied(s, error) {
    if (!current(s)) return true;
    if (error.status !== 403 && error.status !== 401) return false;
    close();
    root.append(el("p", t("管理权限已变更，请刷新管理台。", "Your access changed. Reload the console."), "feedback"));
    return true;
  }
  async function refresh(s) {
    if (!current(s) || !s.owner || s.busy || s.controller) return;
    clearTimeout(s.timer);
    const controller = new AbortController();
    s.controller = controller;
    s.refresh.setAttribute("aria-disabled", "true");
    try {
      const result = await request("/api/connections", "GET", undefined, controller.signal);
      const data = await result.json();
      if (current(s) && s.controller === controller) accept(s, data);
    } catch (error) {
      if (s.controller === controller && !denied(s, error)) {
        if (s.editor) s.editor.reload = false;
        if (!s.view) s.checked.textContent = t("状态未知", "Status unknown");
        notice(s.problem, problem(error), true);
      }
    } finally {
      if (current(s) && s.controller === controller) {
        s.controller = null;
        s.refresh.removeAttribute("aria-disabled");
        schedule(s);
      }
    }
  }
  function open() {
    if (store.view !== "platforms" || store.continuity || $("workspace").hidden) return close();
    if (current(session) && session.owner) return refresh(session);
    close();
    const s = session = {
      life: $("life-id").textContent, operator: $("operator").textContent, owner: store.owner,
      items: {}, body: el("div"), problem: el("p", undefined, "connection-notice"),
    };
    s.problem.setAttribute("role", "status");
    s.problem.hidden = true;
    if (!s.owner) {
      for (const platform of Object.keys(platforms)) {
        const account = store.platforms?.[platform] || null;
        s.items[platform] = { platform, account, enabled: !!account };
      }
      root.append(el("p", t("由部署者管理平台连接。", "The deployer manages platform connections."), "small"), s.body);
      listAccounts(s);
      return;
    }
    const header = el("div", undefined, "connection-toolbar");
    s.back = control(t("← 返回账号列表", "← Back to accounts"), "back", () => {
      if (current(s) && s.editor && !s.busy) listAccounts(s, s.editor.platform);
    }, "quiet");
    s.back.hidden = true;
    s.checked = el("span", t("正在读取连接状态…", "Loading connection status…"), "small");
    s.refresh = control(t("刷新状态", "Refresh status"), "refresh", () => refresh(s), "quiet");
    header.append(s.back, s.checked, s.refresh);
    root.append(header, s.problem, s.body);
    return refresh(s);
  }

  function field(d, group, id, label, value, options = {}) {
    const row = el("label", undefined, "connection-field");
    const input = el(options.items ? "select" : options.lines ? "textarea" : "input");
    input.id = "connection-" + id;
    input.autocomplete = "off";
    if (options.items) {
      for (const [key, name] of Object.entries(options.items)) input.append(new Option(name, key));
    } else if (options.lines) input.rows = options.lines;
    else if (options.range) {
      input.type = "number";
      input.inputMode = "numeric";
      [input.min, input.max] = options.range;
      input.step = "1";
      input.required = true;
    } else {
      input.type = options.type || "text";
      input.required = !!options.required;
    }
    if (!options.items) {
      input.spellcheck = false;
      input.autocapitalize = "none";
      if (options.placeholder) input.placeholder = options.placeholder;
    }
    if (id === "token") input.autocomplete = "new-password";
    else input.value = value;
    d.fields[id] = input;
    row.append(el("span", label), input);
    if (options.hint) row.append(el("small", options.hint, "small"));
    group.append(row);
    return input;
  }
  function fieldsRow(group) {
    const row = el("div", undefined, "connection-fields");
    group.append(row);
    return row;
  }
  function qqEndpoint(d, group, config) {
    const endpoint = new URL(config.endpoint || defaults.onebot);
    const row = fieldsRow(group);
    row.classList.add("connection-endpoint");
    field(d, row, "protocol", t("协议", "Protocol"), endpoint.protocol.slice(0, -1), {
      items: { ws: "WS", wss: "WSS" },
    });
    field(d, row, "host", t("主机", "Host"), endpoint.hostname, { required: true });
    field(d, row, "port", t("端口", "Port"), endpoint.port || (endpoint.protocol === "wss:" ? 443 : 80),
      { range: [1, 65535] });
    const identity = fieldsRow(group);
    field(d, identity, "client", t("客户端类型", "Client type"), config.client_type || "auto", { items: clients });
    const expected = field(d, identity, "expected", t("校验 QQ 号（可选）", "Expected QQ ID (optional)"),
      config.expected_account || "", { placeholder: t("留空自动识别", "Detect automatically") });
    expected.inputMode = "numeric";
    expected.pattern = "[0-9]+";
  }
  function editorForm(s, d, item) {
    const qq = item.platform === "onebot";
    const config = item.origin === "console" ? item.config : {};
    d.stored = config.token_set === true;
    d.endpoint = config.endpoint || defaults[item.platform];
    d.pollTimeout = config.poll_timeout || 25;
    const form = el("form", undefined, "connection-panel connection-form");
    form.autocomplete = "off";
    const title = el("h3", t("连接参数", "Connection settings"));
    const intro = qq
      ? t("填写 OneBot v11 客户端开放的正向 WebSocket 服务地址。", "Use the forward WebSocket server exposed by your OneBot v11 client.")
      : t("使用 Bot API 长轮询接收消息。每个机器人只需一个轮询实例。", "Receive messages by long polling the Bot API. Use one poller per bot.");
    form.append(title, el("p", intro, "small"));
    if (item.origin === "environment") form.append(el("p", t(
      "当前账号由环境变量配置。保存后改用管理台设置，请在这里单独填写令牌。",
      "This account uses environment settings. Saving switches it to the console configuration. Enter any token separately here.",
    ), "connection-alert"));
    const group = d.group = el("fieldset");
    group.append(el("legend", title.textContent, "sr"));
    if (qq) qqEndpoint(d, group, config);
    else field(d, group, "api", t("Bot API 地址", "Bot API base URL"), d.endpoint, {
      type: "url", required: true,
      hint: t("使用 HTTPS。本机服务也可用回环地址的 HTTP。", "Use HTTPS, or HTTP for a local loopback address."),
    });
    const token = field(d, group, "token", qq ? t("访问令牌", "Access token") : "Bot Token", "", {
      type: "password",
      placeholder: d.stored ? t("留空沿用已保存的令牌", "Leave blank to keep the saved token")
        : qq ? t("未启用认证时可留空", "Optional if authentication is off") : t("输入 Bot Token", "Enter bot token"),
      hint: d.stored ? t("更改地址后需重新输入令牌。", "Enter the token again if you change the address.") : "",
    });
    if (qq && d.stored) {
      const clear = d.clearToken = el("input");
      clear.type = "checkbox";
      clear.id = "connection-clear-token";
      clear.autocomplete = "off";
      clear.onchange = () => {
        if (clear.checked) token.value = "";
        token.disabled = clear.checked;
      };
      const label = el("label", undefined, "connection-clear");
      label.append(clear, t("清除已保存的令牌", "Clear the saved token"));
      group.append(label);
    }
    const times = fieldsRow(group);
    field(d, times, "reconnect-seconds", t("断线重试（秒）", "Retry delay (seconds)"),
      config.reconnect_seconds || 5, { range: [1, 300], hint: "1 – 300" });
    if (!qq) field(d, times, "poll-timeout", t("轮询超时（秒）", "Poll timeout (seconds)"),
      d.pollTimeout, { range: [1, 50], hint: "1 – 50" });
    if (qq) {
      const advanced = el("details");
      advanced.append(el("summary", t("高级设置 · 媒体来源", "Advanced · Media sources")));
      field(d, advanced, "media", t("允许读取媒体的来源地址", "Allowed media origins"),
        (config.media_origins || []).join("\n"), {
          lines: 3, placeholder: "https://media.example.org",
          hint: t("默认通过 OneBot 和 QQ 图片地址读取，单张上限 2 MiB。额外可信来源每行一个，最多 16 个，只填协议、主机和可选端口。",
            "OneBot and QQ image servers work by default, up to 2 MiB per image. Add up to 16 trusted origins, one per line, with protocol, host and optional port."),
        });
      group.append(advanced);
    }
    const actions = el("div", undefined, "connection-actions");
    const test = el("button", t("测试连接", "Test connection"));
    test.id = "connection-test";
    test.type = "submit";
    actions.append(test, control(t("保存为停用", "Save disabled"), "save", () => submit(s, d, "save")),
      control(t("保存并连接", "Save and connect"), "connect", () => submit(s, d, "connect"), "primary"));
    group.append(actions, el("small", t("测试只检查连接和账号，不保存设置。",
      "Testing checks the connection and account without saving."), "small"));
    form.onsubmit = (event) => {
      event.preventDefault();
      submit(s, d, "test");
    };
    form.oninput = form.onchange = () => {
      d.dirty = true;
      notice(d.action);
      notice(d.result);
    };
    form.append(group, d.result);
    return form;
  }
  function invalid(input, code) {
    if (input.tagName === "TEXTAREA") input.closest("details").open = true;
    input.focus();
    throw new Error("adapter." + code);
  }
  function address(input, raw, media = false) {
    let url;
    try { url = new URL(raw); } catch { invalid(input, "endpoint"); }
    if (url.username || url.password || /[\s?#\\]/u.test(raw)) invalid(input, "endpoint");
    if (media) {
      if (!["http:", "https:"].includes(url.protocol) || url.pathname !== "/") invalid(input, "endpoint");
      return url.origin;
    }
    const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
    if ((url.protocol !== "https:" && !(local && url.protocol === "http:")) ||
        url.port === "0" || /:|%3a/i.test(url.pathname)) invalid(input, "endpoint");
    return url.pathname === "/" ? url.origin : url.href;
  }
  function readConfig(d) {
    const f = d.fields;
    const qq = d.platform === "onebot";
    let endpoint;
    if (qq) {
      let host = f.host.value.trim();
      if (!host || /[\s/?#@\\]/u.test(host)) invalid(f.host, "endpoint");
      if (host.includes(":") && !host.startsWith("[")) host = "[" + host + "]";
      endpoint = f.protocol.value + "://" + host + ":" + f.port.valueAsNumber;
      try { new URL(endpoint); } catch { invalid(f.host, "endpoint"); }
    } else endpoint = address(f.api, f.api.value.trim());
    const config = {
      endpoint,
      client_type: qq ? f.client.value : "auto",
      expected_account: qq ? f.expected.value.trim() : "",
      reconnect_seconds: f["reconnect-seconds"].valueAsNumber,
      poll_timeout: qq ? d.pollTimeout : f["poll-timeout"].valueAsNumber,
      media_origins: qq ? f.media.value.split(/\r?\n/).map((v) => v.trim()).filter(Boolean)
        .map((v) => address(f.media, v, true)) : [],
    };
    if (config.media_origins.length > 16) invalid(f.media, "fields");
    if (qq && d.clearToken?.checked) config.token = "";
    else if (f.token.value) config.token = f.token.value;
    else if ((!qq && !d.stored) || (d.stored && new URL(endpoint).href !== new URL(d.endpoint).href))
      invalid(f.token, "token_required");
    return config;
  }

  function addRoom(s, d, account, pending) {
    if (!current(s) || s.editor !== d || s.busy || d.stale || !canManageLife()) return;
    const item = s.items[d.platform];
    if (!account || item.account !== account || item.version !== d.version) return;
    const target = { platform: d.platform, account };
    if (pending) {
      const { conversation, direct, topic } = pending;
      if (!item.pending.some((v) => v.conversation === conversation && v.direct === direct && v.topic === topic)) return;
      Object.assign(target, { conversation, direct, topic });
    }
    window.openPlatformRoom(target);
  }
  function updateRooms(s, d, item) {
    const count = registered(item);
    const editable = canManageLife();
    const key = JSON.stringify([count, item.account, item.pending, editable, store.research?.branch]);
    if (key === d.roomKey) return;
    d.roomKey = key;
    const banner = el("div", undefined, "connection-line");
    banner.append(el("h3", t("会话接入", "Chat access")));
    if (item.account && editable) banner.append(control(t("手动添加", "Add manually"), "add-room",
      () => addRoom(s, d, item.account), "quiet"));
    d.rooms.replaceChildren(banner);
    d.rooms.append(el("p", item.platform === "onebot" ? t(
      "首次收到消息后，群聊和私聊会自动出现在侧栏，默认仅接收。在对应会话中启用回复与学习，或在“来源与用量”调整权限。",
      "Groups and direct chats appear in the sidebar with their first message. They start in receive-only mode. Enable replies and learning in the chat or adjust permissions in Sources & usage.",
    ) : t(
      "未登记的会话不会写入记忆。添加时选择接收模式，之后可在“来源与用量”调整。",
      "Unregistered chats stay out of memory. Choose a receiving mode when adding a chat. Adjust it later in Sources & usage.",
    ), "small"));
    if (!item.account) {
      d.rooms.append(el("p", t("识别账号后可添加会话。", "Add chats once the account is identified."), "connection-empty"));
      return;
    }
    d.rooms.append(el("p", t("已登记 " + count + " 个会话", count + (count === 1 ? " registered chat" : " registered chats")) +
      " · " + t("待添加 ", "Pending · ") + item.pending.length));
    if (!editable) d.rooms.append(el("p", store.research
      ? t("退出研究模式后可添加会话。", "Exit Research mode to add chats.")
      : t("唤醒主体后可添加会话。", "Resume this Life to add chats."), "small"));
    if (!item.pending.length) return;
    const list = el("ul", undefined, "connection-pending");
    list.id = "connection-pending";
    list.setAttribute("aria-label", t("待添加会话", "Pending chats"));
    for (const [index, pending] of item.pending.entries()) {
      const row = el("li");
      const label = pending.direct ? t("私聊", "Direct") : t("群聊", "Group");
      const topic = pending.topic ? t("话题 ", "Topic ") + pending.topic : "";
      const info = el("div");
      info.append(el("span", [label, topic].filter(Boolean).join(" · "), "small"), el("code", pending.conversation));
      row.append(info);
      if (editable) {
        const add = control(t("添加会话", "Add chat"), "add-" + index,
          () => addRoom(s, d, item.account, pending));
        add.setAttribute("aria-label", [add.textContent, label, pending.conversation, topic].filter(Boolean).join(" · "));
        row.append(add);
      }
      list.append(row);
    }
    d.rooms.append(list);
  }
  const qqEvents = {
    poke: t("戳一戳", "Pokes"),
    recall: t("消息撤回通知", "Message withdrawal notices"),
    face: t("普通 QQ 表情", "QQ faces in messages"),
    reaction: t("消息表态与取消", "Reactions and removals"),
    mute: t("群内禁言与解禁通知", "Group mute and unmute notices"),
  };
  function updateEvents(s, d, item) {
    if (!d.eventPanel) return;
    const policy = item.event_policy;
    const ready = item.account && policy && ["online", "callback"].includes(item.status);
    const key = JSON.stringify([item.account, policy?.revision]);
    if (d.eventKey === key) {
      if (d.eventControls) d.eventControls.disabled = !ready;
      return;
    }
    if (d.eventsDirty) return markStale(s, d);
    d.eventKey = key;
    d.eventControls = null;
    const title = t("QQ 事件转发", "QQ event forwarding");
    d.eventPanel.replaceChildren(el("h3", title));
    if (!item.account || !policy) {
      d.eventPanel.append(el("p", t("连接并确认 QQ 账号后可单独设置。", "Connect a QQ account to configure its events."), "small"));
      return;
    }
    const fields = d.eventControls = el("fieldset");
    fields.disabled = !ready;
    fields.append(el("legend", title, "sr"));
    d.eventInputs = {};
    for (const [kind, name] of Object.entries(qqEvents)) {
      const row = el("label", undefined, "connection-clear");
      const input = d.eventInputs[kind] = el("input");
      input.type = "checkbox";
      input.id = "connection-event-" + kind;
      input.checked = policy.events[kind] === true;
      row.append(input, name);
      fields.append(row);
    }
    const save = control(t("保存事件设置", "Save event settings"), "events", () => submit(s, d, "events"));
    save.disabled = true;
    fields.onchange = () => {
      d.eventsDirty = Object.keys(qqEvents).some((name) => d.eventInputs[name].checked !== policy.events[name]);
      save.disabled = !d.eventsDirty;
      notice(d.action);
    };
    fields.append(save);
    d.eventPanel.append(el("p", t(
      "仅对账号 " + item.account + " 的已授权会话生效。勾选后，规划模型可感知这些事件。",
      "Allow the planner to see these events in authorized chats for account " + item.account + ".",
    ), "small"), fields, el("p", t(
      "关闭表情转发仍保留文字。已撤回的原文始终停止使用。本账号被禁言时暂停向该群发送消息。",
      "Turning off faces keeps the text. Withdrawn content stays excluded. A muted account cannot send to that group.",
    ), "small"));
  }
  function updateStatus(s, d) {
    const item = s.items[d.platform];
    const format = (at) => at == null ? "—" : new Date(at).toLocaleString(uiLocale());
    const status = JSON.stringify([item.status, item.transport, item.origin, item.account, item.display_name,
      item.implementation, item.connected_at, item.last_event_at, item.error_code]);
    if (status !== d.lastStatus) {
      d.lastStatus = status;
      d.badge.replaceChildren(stateBadge(item));
      const metrics = [
        [t("平台账号", "Account"), accountLabel(item)],
        [t("连接方式", "Transport"), [transports[item.transport], implementation(item.implementation)].filter(Boolean).join(" · ")],
        [t("连接时间", "Connected at"), format(item.connected_at)],
        [t("最近事件", "Last event"), format(item.last_event_at)],
      ];
      d.metrics.replaceChildren();
      for (const [label, value] of metrics) {
        const pair = el("div");
        pair.append(el("dt", label), el("dd", value));
        d.metrics.append(pair);
      }
      notice(d.error, item.error_code ? errors[item.error_code] || errors.connection : "", true);
    }
    d.runtime.hidden = item.origin !== "console";
    d.disconnect.hidden = !item.enabled;
    updateRooms(s, d, item);
    updateEvents(s, d, item);
  }
  function setBusy(s, value) {
    s.busy = value;
    s.refresh.removeAttribute("aria-disabled");
    s.refresh.disabled = s.back.disabled = value;
    root.setAttribute("aria-busy", String(value));
    const d = s.editor;
    if (!d) return;
    d.group.disabled = value || d.stale;
    d.runtime.inert = d.rooms.inert = value || d.stale;
    if (d.eventPanel) d.eventPanel.inert = value || d.stale;
    if (d.remove) d.remove.inert = value || d.stale;
  }
  function markStale(s, d) {
    d.stale = true;
    d.conflict.hidden = false;
    setBusy(s, s.busy);
  }
  function forgetPanel(s, d) {
    const remove = el("details", undefined, "connection-forget");
    const summary = el("summary", t("移除管理台配置", "Remove console configuration"));
    const actions = el("div", undefined, "connection-actions");
    actions.append(control(t("取消", "Cancel"), "cancel-forget", () => {
      remove.open = false;
      summary.focus();
    }), control(t("确认移除", "Confirm removal"), "forget", () => {
      if (remove.open) submit(s, d, "forget");
    }, "connection-danger"));
    remove.append(summary, el("p", t(
      "移除后会删除管理台保存的连接参数和令牌，改用环境变量配置。未设置环境变量时，此平台将停止接入。",
      "This deletes the console settings and token and restores the environment configuration. With no environment configuration, the platform will be disconnected.",
    ), "small"), actions);
    return remove;
  }
  function showDetail(s, platform) {
    clearEditor(s);
    const item = s.items[platform];
    const d = s.editor = { platform, version: item.version, fields: {}, stale: false, dirty: false };
    const heading = el("div", undefined, "connection-line");
    const title = el("h2", platforms[platform]);
    title.tabIndex = -1;
    d.badge = el("span");
    d.badge.setAttribute("role", "status");
    const identity = el("div", undefined, "connection-name");
    identity.append(title, d.badge);
    d.runtime = el("div", undefined, "connection-actions");
    d.disconnect = control(t("停用", "Disable"), "disconnect", () => submit(s, d, "disconnect"));
    const reconnect = control(t("重新连接", "Reconnect"), "reconnect", () => submit(s, d, "reconnect"));
    reconnect.title = t("用已保存的参数重连", "Reconnect with the saved settings");
    d.runtime.append(reconnect, d.disconnect);
    heading.append(identity, d.runtime);
    const overview = el("section", undefined, "connection-panel connection-overview");
    d.metrics = el("dl", undefined, "connection-metrics");
    d.error = el("p", undefined, "connection-notice");
    d.error.setAttribute("role", "status");
    d.action = el("p", undefined, "connection-notice");
    d.action.setAttribute("role", "status");
    d.action.tabIndex = -1;
    d.action.hidden = true;
    d.result = el("p", undefined, "connection-notice");
    d.result.setAttribute("role", "status");
    d.result.tabIndex = -1;
    d.result.hidden = true;
    d.conflict = el("div", undefined, "connection-alert");
    d.conflict.hidden = true;
    const warning = el("p", errors.stale);
    warning.setAttribute("role", "alert");
    d.conflict.append(warning, control(t("放弃草稿并重新读取", "Discard edits and refresh"), "discard", () => {
      if (!current(s) || s.editor !== d || s.busy) return;
      d.reload = true;
      refresh(s);
    }));
    overview.append(heading, el("p", t("配置来源 · ", "Configuration · ") + origins[item.origin], "small"),
      d.metrics, d.error, d.action, d.conflict);
    if (store.lifecycle === "suspended") overview.append(el("p", t(
      "主体已暂停。你仍可管理连接，唤醒后按会话授权处理消息。",
      "This Life is paused. You can manage connections now. Chat permissions apply when the Life resumes.",
    ), "small"));
    const grid = el("div", undefined, "connection-layout");
    const side = el("div", undefined, "connection-side");
    d.rooms = el("section", undefined, "connection-panel connection-rooms");
    d.form = editorForm(s, d, item);
    if (platform === "onebot") {
      d.eventPanel = el("section", undefined, "connection-panel connection-event-panel");
      side.append(d.eventPanel);
    }
    side.append(d.rooms);
    if (item.origin === "console") {
      d.remove = forgetPanel(s, d);
      side.append(d.remove);
    }
    grid.append(d.form, side);
    s.back.hidden = false;
    s.body.replaceChildren(overview, grid);
    updateStatus(s, d);
    title.focus();
  }

  const saved = {
    events: t("已更新当前 QQ 账号的事件设置。", "Event settings saved for this QQ account."),
    save: t("设置已保存，连接已停用。", "Settings saved. Connection disabled."),
    connect: t("设置已保存，已请求连接。", "Settings saved. Connection requested."),
    reconnect: t("已请求使用保存的设置重新连接。", "Reconnecting with the saved settings."),
    disconnect: t("连接已停用，已保留设置。", "Connection disabled. Settings kept."),
    forget: t("已移除管理台配置。", "Console configuration removed."),
  };
  async function submit(s, d, action) {
    if (!current(s) || !s.owner || s.editor !== d || d.stale || s.busy) return;
    const item = s.items[d.platform];
    if (item.version !== d.version) return markStale(s, d);
    const editing = ["test", "connect", "save"].includes(action);
    const events = action === "events";
    if (!events && !editing && (item.origin !== "console" || (action === "disconnect" && !item.enabled))) return;
    let body = { life: s.life, version: d.version, action };
    if (events) {
      if (!d.eventsDirty || !item.event_policy || d.eventControls.disabled) return;
      if (d.eventKey !== JSON.stringify([item.account, item.event_policy.revision])) return markStale(s, d);
      body = { life: s.life, version: d.version, account: item.account, revision: item.event_policy.revision,
        events: Object.fromEntries(Object.keys(qqEvents).map((name) => [name, d.eventInputs[name].checked])) };
    }
    if (editing) {
      if (!d.form.reportValidity()) return;
      try { body.config = readConfig(d); }
      catch (error) { notice(d.result, problem(error), true); return; }
    }
    clearTimeout(s.timer);
    s.controller?.abort();
    const controller = s.controller = new AbortController();
    notice(d.action);
    notice(d.result);
    const output = editing ? d.result : d.action;
    notice(output, action === "test" ? t("正在测试连接…", "Testing connection…") : t("正在处理…", "Working…"));
    setBusy(s, true);
    try {
      const route = events ? "onebot/events" : d.platform;
      const response = await request("/api/connections/" + route, "POST", body, controller.signal);
      const data = await response.json();
      if (!current(s) || s.editor !== d || s.controller !== controller) return;
      if (action === "test") {
        notice(d.result, [t("测试成功", "Test passed"), accountLabel(data), implementation(data.implementation)].filter(Boolean).join(" · "));
        d.result.focus();
      } else {
        if (events) d.eventsDirty = false;
        accept(s, data, action);
        if (current(s)) {
          notice(s.editor.action, saved[action]);
          s.editor.action.focus();
        }
      }
    } catch (error) {
      if (s.controller !== controller || denied(s, error)) return;
      if (error.status === 409 || error.message === "adapter.stale") markStale(s, d);
      notice(output, problem(error), true);
      output.focus();
    } finally {
      if (current(s) && s.controller === controller) {
        s.controller = null;
        setBusy(s, false);
        schedule(s);
      }
    }
  }
  document.addEventListener("aionema-session-ended", close);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) clearTimeout(session?.timer);
    else if (current(session)) refresh(session);
  });
  window.addEventListener("pagehide", close);
  return { open, close };
})();
