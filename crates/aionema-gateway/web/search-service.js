"use strict";

// Keep provider credentials out of the model registry and all display state.
window.searchService = (() => {
  const path = "/api/model-tasks/search";
  const providers = {tavily:"Tavily", keenable:"Keenable", deepseek:"DeepSeek"};
  const t = (zh, en) => uiText(zh, en);

  function card(session) {
    const box = el("section", undefined, "model-task");
    box.id = "model-task-search";
    box.setAttribute("aria-labelledby", "search-service-title");
    const title = el("h3", t("联网搜索", "Web search"));
    title.id = "search-service-title";
    const note = el("div", undefined, "model-task-feedback");
    note.id = "search-service-status";
    note.setAttribute("role", "status");
    let state, busy = false;
    const active = () => box.isConnected && !session.controller.signal.aborted &&
      store.view === "models" && store.owner && canManageLife() &&
      session.life === $("life-id").textContent && session.operator === $("operator").textContent;
    const notify = (text, failed = false) => {
      note.classList.toggle("feedback", failed);
      note.textContent = text;
    };
    const usage = () => t("今日请求次数（UTC） · ", "Requests today (UTC) · ") + state.used +
      (state.binding ? " / " + state.binding.daily_limit : "");
    function control(id, label, action, style) {
      const node = button(label, () => {
        if (active() && !busy && node.isConnected) action();
      }, style);
      node.id = "search-service-" + id;
      node.setAttribute("aria-label", label + " · " + title.textContent);
      return node;
    }
    function summary() {
      box.className = "model-task";
      const policy = state.binding;
      const heading = el("div", undefined, "rowhead");
      heading.append(title, el("span", policy ? t("已应用", "Active") : t("未配置", "Not configured"),
        "model-task-badge" + (policy ? " active" : "")));
      const task = el("p", t(
        "由规划模型按需查找公开网页。群聊与私聊共用此设置。",
        "The Planner can look up public web pages in group and direct chats.",
      ), "small");
      const service = el("strong", policy ? providers[policy.provider] : t("未指定服务", "No service assigned"), "model-task-name");
      const values = el("p", policy
        ? t("每轮最多 " + policy.max_rounds + " 次 · 每次最多 " + policy.max_results + " 条结果",
            "Searches per turn · " + policy.max_rounds + " / Results per search · " + policy.max_results)
        : t("绑定后，规划模型可选择联网搜索。", "Assign a service to make search available to the Planner."), "model-task-values");
      const footer = el("div", undefined, "model-task-footer");
      footer.append(control("settings", t("设置", "Settings"), edit));
      box.replaceChildren(heading, task, service, values, footer, note);
      if (policy) {
        values.append(el("br"), usage());
        const test = control("probe", t("试测当前服务", "Test service"), () => run("probe"));
        test.disabled = state.used >= policy.daily_limit;
        test.setAttribute("aria-describedby", "search-test-note");
        const info = el("p", t(
          "试测仅搜索“Rust programming language”，占用一次额度，服务商可能收费。",
          "Testing searches for “Rust programming language”. It counts as one request and may incur a charge.",
        ), "small");
        info.id = "search-test-note";
        footer.append(test);
        box.append(info);
      }
    }

    function edit() {
      box.className = "model-task-editor";
      notify("");
      const back = control("back", t("← 返回分工", "← Back to tasks"), () => {
        key.value = "";
        summary();
        $("search-service-settings").focus();
      }, "quiet");
      const fields = el("form", undefined, "fields");
      fields.autocomplete = "off";
      function field(name, label, node) {
        const heading = el("label", label);
        heading.htmlFor = node.id = "search-service-" + name;
        fields.append(heading, node);
        return node;
      }
      const policy = state.binding;
      const provider = field("provider", t("服务商", "Provider"), el("select"));
      for (const [id,label] of Object.entries(providers)) provider.append(new Option(label,id));
      provider.value = policy?.provider || "tavily";
      const key = field("key", t("API 密钥", "API key"), el("input"));
      key.type = "password";
      key.autocomplete = "new-password";
      key.maxLength = 4096;
      key.spellcheck = false;
      function limit(name, label, value, max) {
        const input = field(name, label, el("input"));
        Object.assign(input,{type:"number", required:true, min:1, max, step:1, value});
        return input;
      }
      const rounds = limit("rounds", t("每轮最多搜索次数（1–5）", "Searches per turn (1–5)"), policy?.max_rounds ?? 3, 5);
      const results = limit("results", t("每次最多结果数（1–5）", "Results per search (1–5)"), policy?.max_results ?? 3, 5);
      const daily = limit("daily", t("每日请求上限（1–1000）", "Daily request limit (1–1000)"), policy?.daily_limit ?? 50, 1000);
      const effect = el("p", undefined, "model-task-notice");
      effect.id = "search-service-effect";
      provider.onchange = () => {
        key.value = "";
        key.required = policy?.provider !== provider.value;
        key.placeholder = key.required ? t("请输入该服务的密钥", "Enter a key for this provider")
          : t("已保存，留空沿用", "Saved. Leave blank to reuse.");
        const name = providers[provider.value];
        effect.textContent = t(
          "群聊和私聊共用此设置。规划模型可将公开查询词和搜索参数发给 " + name + "。密钥保存在本机，切换服务商会清除原密钥。每次请求都计入额度，可能产生费用。",
          "The Planner may send public search terms and options to " + name + " in group and direct chats. The key is stored locally and cleared when you change providers. Each request counts and may incur charges.",
        );
      };
      provider.onchange();
      const actions = el("div", undefined, "model-task-controls");
      const apply = el("button", t("应用", "Apply"), "primary");
      apply.id = "search-service-apply";
      apply.type = "submit";
      apply.setAttribute("aria-describedby", effect.id);
      actions.append(apply);
      if (policy) actions.append(control("disable", t("解绑并清除密钥", "Unassign and clear key"),
        () => { key.value = ""; run("bind", {binding:null}); }, "quiet"));
      fields.append(el("p", usage(), "small"), effect, actions);
      fields.onsubmit = (e) => {
        e.preventDefault();
        if (!active() || busy || !fields.isConnected || !fields.reportValidity()) return;
        const binding = {provider:provider.value, max_rounds:rounds.valueAsNumber,
          max_results:results.valueAsNumber, daily_limit:daily.valueAsNumber};
        const secret = key.value.trim();
        key.value = "";
        if (key.required && !secret) return key.reportValidity();
        run("bind", {binding, key:secret || undefined});
      };
      const heading = el("div",undefined,"rowhead");
      heading.append(title,back);
      box.replaceChildren(heading,fields,note);
      provider.focus();
    }

    async function run(operation, fields = {}) {
      if (!active() || busy) return;
      busy = box.inert = true;
      box.setAttribute("aria-busy","true");
      notify(operation === "probe" ? t("正在试测…", "Testing…") :
        operation === "bind" ? t("正在保存…", "Saving…") : t("正在读取设置…", "Loading settings…"));
      try {
        const body = operation ? {life:session.life, version:state.version, ...fields} : undefined;
        const response = await request(operation ? path + "/" + operation : path,
          operation ? "POST" : "GET",body,session.controller.signal);
        const data = await response.json();
        if (!active()) return;
        if (data.life !== session.life) {
          throw Object.assign(new Error(t("主体已变化，请刷新。", "The Life changed. Refresh to continue.")), {status:409});
        }
        state = data;
        summary();
        if (data.probe) {
          const failure = data.probe.failure;
          const errors = {
            credentials:t("服务商拒绝了密钥，请重新核对。", "The provider rejected the API key."),
            rate_limit:t("服务商已限流，请稍后重试。", "The provider is rate limiting requests. Try again later."),
            timeout:t("搜索服务响应超时。", "The search service timed out."),
            response:t("服务商返回了无法识别的结果。", "The provider returned an unsupported response."),
          };
          notify(failure ? errors[failure] || t("试测失败，请检查搜索服务。", "Test failed. Check the search service.")
            : t("试测成功 · " + data.probe.results + " 条结果", "Test passed · Results " + data.probe.results) +
              " · " + data.probe.latency_ms + " ms", !!failure);
        } else notify(operation ? (state.binding ? t("已应用", "Applied") : t("已解绑并清除密钥", "Unassigned and key cleared")) : "");
      } catch (error) {
        if (!active()) return;
        if (!state || operation === "probe" || error.status === 409 || error.status === 403) {
          box.replaceChildren(title, control("reload",t("重新读取", "Refresh"), () => run()), note);
        }
        notify(uiError(error.message),true);
      } finally {
        busy = box.inert = false;
        box.removeAttribute("aria-busy");
        if (active() && operation) box.querySelector("#search-service-settings, #search-service-reload")?.focus({preventScroll:true});
      }
    }
    box.append(title,note);
    queueMicrotask(() => run());
    return box;
  }
  return {card};
})();
