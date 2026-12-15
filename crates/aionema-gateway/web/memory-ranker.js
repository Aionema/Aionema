"use strict";

window.memoryRanker = (() => {
  const panel = $("memory-ranker-panel");
  const t = uiText;
  const path = "/api/memory-ranker";
  const modes = {
    disabled: t("关闭 · 基础排序", "Off · Base ranking"),
    rules: t("规则微调", "Rule adjustment"),
    observe: t("仅观察", "Observe only"),
  };
  const hints = {
    disabled: t(
      "按相关性和证据排序，保留当前人格设置。",
      "Rank by relevance and evidence. Keep the current personality settings.",
    ),
    rules: t(
      "根据情感变化、重要程度和记忆活跃度轻微调序。人物身份、更正、时间和承诺优先。",
      "Make small adjustments using changes in affect, importance and accessibility. Identity, corrections, dates and commitments keep priority.",
    ),
    observe: t(
      "仅为与本机缓存匹配的获准记忆计算本轮诊断分。回复沿用基础排序。",
      "Score approved memories that match the local cache for this turn. Replies keep the base ranking.",
    ),
  };
  const reasons = {
    structured: t(
      "当前为结构化人格，使用基础排序。启用 Ethos5M 后可选择其他模式。",
      "Structured personality uses base ranking. Enable Ethos5M to choose another mode.",
    ),
    unsupported: t(
      "此版本使用基础排序。其他模式需要支持 Ethos5M 的版本。",
      "This build uses base ranking. Other modes require Ethos5M support.",
    ),
    assets_missing: t(
      "本机缺少可用的 Ethos5M 或 E5 文件，使用基础排序。",
      "Base ranking is active. Ethos5M or E5 files are unavailable locally.",
    ),
    binding_mismatch: t(
      "本机模型与已授权版本不符，使用基础排序。",
      "Base ranking is active because the installed model differs from the authorized version.",
    ),
    planner_missing: t(
      "使用基础排序。请先绑定外部规划模型。",
      "Base ranking is active. Select an external planner first.",
    ),
    waiting: t(
      "等待首条获准观察。人格缓存就绪前沿用基础排序。",
      "Waiting for the first approved observation. Base ranking remains active until the cache is ready.",
    ),
    cache_missing: t(
      "本机尚无与当前观察匹配的人格缓存，暂用基础排序。",
      "Base ranking is active until the local personality cache matches the current observations.",
    ),
    ready: t(
      "仅在本轮授权和人格缓存匹配时生效。",
      "Requires matching permission and cached personality state for this turn.",
    ),
  };
  const weights = {
    unsupported: t(
      "此版本不支持独立排序器。",
      "This build does not support a separate ranker.",
    ),
    missing: t(
      "缺少本机权重或特征清单，无法观察。",
      "Local weights or the feature manifest are missing. Observation is unavailable.",
    ),
    assets_missing: t(
      "等待 Ethos5M 与 E5 文件。",
      "Waiting for Ethos5M and E5 assets.",
    ),
    mismatch: t(
      "指纹不匹配，已停用观察。",
      "Fingerprint mismatch. Observation is off.",
    ),
    invalid: t(
      "权重包或特征清单校验失败，已停用观察。",
      "Package or feature validation failed. Observation is off.",
    ),
    uncalibrated: t(
      "验证通过，分数尚未校准，仅可用于本机观察。",
      "Validation passed. Scores are uncalibrated and available for local observation only.",
    ),
  };
  let session;
  function reset() {
    session?.controller.abort();
    session = null;
    panel.hidden = true;
    panel.replaceChildren();
  }
  function active(s) {
    return (
      s === session &&
      store.view === "models" &&
      !$("model-memory").hidden &&
      canManageLife() &&
      s.life === $("life-id").textContent &&
      s.operator === $("operator").textContent &&
      s.generation === store.request &&
      !s.controller.signal.aborted
    );
  }
  function notice(s, text, error = false) {
    s.notice.textContent = text;
    s.notice.classList.toggle("feedback", error);
  }
  async function load(s, update) {
    if (!active(s) || s.busy) return;
    s.busy = true;
    s.reload.disabled = true;
    s.body.inert = true;
    notice(s, update ? t("正在保存…", "Saving…") : t("正在读取…", "Loading…"));
    try {
      const response = await request(
        path,
        update ? "POST" : "GET",
        update,
        s.controller.signal,
      );
      const data = await response.json();
      if (!active(s)) return;
      if (
        data.life !== s.life ||
        !Object.hasOwn(modes, data.mode) ||
        !Object.hasOwn(modes, data.effective) ||
        !Object.hasOwn(reasons, data.availability) ||
        !Object.hasOwn(weights, data.weights) ||
        ![data.version, data.model_version, data.personality_version].every(
          (v) => Number.isSafeInteger(v) && v >= 0,
        ) ||
        (update &&
          (data.version <= update.version || data.mode !== update.mode))
      ) {
        throw new Error(
          t("请重新读取排序设置。", "Reload memory ranking settings."),
        );
      }
      show(s, data);
      notice(s, update ? t("已保存本机设置。", "Local settings saved.") : "");
    } catch (error) {
      if (!active(s)) return;
      s.body.replaceChildren();
      notice(
        s,
        error.status === 409
          ? t(
              "人格或模型设置已变化，请重新读取。",
              "Personality or model settings changed. Reload to continue.",
            )
          : error.message,
        true,
      );
    } finally {
      if (active(s)) {
        s.busy = s.reload.disabled = s.body.inert = false;
        if (update) s.notice.focus();
      }
    }
  }
  function show(s, data) {
    const ranker = el(
      "p",
      t("独立排序器 · ", "Separate ranker · ") + weights[data.weights],
      "small",
    );
    const status = el("p", reasons[data.availability]);
    const current = el(
      "strong",
      t("当前 · ", "Current · ") + modes[data.effective],
    );
    s.body.replaceChildren(current, status, ranker);
    if (data.stale)
      s.body.append(
        el(
          "p",
          t(
            "授权或模型版本已变化。请重新选择模式并保存。",
            "Permission or model versions changed. Select a mode and save it again.",
          ),
          "ranker-changed",
        ),
      );
    if (!store.owner || data.can_change !== true) {
      s.body.append(
        el(
          "p",
          t(
            "只有部署者可以更改排序模式。",
            "Only the deployer can change this setting.",
          ),
          "small",
        ),
      );
      return;
    }
    const form = el("form");
    const choices = el("fieldset");
    choices.append(el("legend", t("本机排序模式", "Local ranking mode"), "sr"));
    const ready = ["ready", "waiting", "cache_missing"].includes(data.availability);
    const submit = el(
      "button",
      t("保存排序设置", "Save ranking settings"),
      "primary",
    );
    submit.type = "submit";
    submit.disabled = !data.stale;
    let selected = data.stale ? "disabled" : data.mode;
    for (const [key, title] of Object.entries(modes)) {
      const label = el("label");
      const input = el("input");
      input.type = "radio";
      input.name = "ranking-mode";
      input.value = key;
      input.checked = key === selected;
      input.disabled =
        key !== "disabled" &&
        (!ready || (key === "observe" && data.weights !== "uncalibrated"));
      input.onchange = () => {
        if (!active(s) || input.disabled || !input.checked) return;
        selected = key;
        submit.disabled = !data.stale && key === data.mode;
        notice(s, "");
      };
      const caption = el("span");
      caption.append(el("strong", title), el("span", hints[key], "small"));
      label.append(input, caption);
      choices.append(label);
    }
    form.append(choices, submit);
    form.onsubmit = (e) => {
      e.preventDefault();
      if (submit.disabled || !active(s) || !store.owner) return;
      const { life, version, model_version, personality_version } = data;
      load(s, {
        life,
        version,
        model_version,
        personality_version,
        mode: selected,
        package_token: data.package_token,
        confirm: true,
      });
    };
    s.body.append(form);
  }
  function render() {
    reset();
    if (store.view !== "models" || $("model-memory").hidden || !canManageLife())
      return;
    const s = (session = {
      controller: new AbortController(),
      life: $("life-id").textContent,
      operator: $("operator").textContent,
      generation: store.request,
      body: el("div"),
      notice: el("p"),
    });
    const heading = el(
      "h2",
      t("人格与记忆排序", "Personality in memory ranking"),
    );
    heading.id = "memory-ranker-title";
    panel.setAttribute("aria-labelledby", heading.id);
    s.reload = button(t("重新读取", "Reload"), () => load(s), "quiet");
    s.notice.setAttribute("role", "status");
    s.notice.tabIndex = -1;
    const head = el("div", undefined, "rowhead");
    head.append(heading, s.reload);
    panel.append(head, el("p", lifeScope(), "small"), s.body, s.notice);
    panel.hidden = false;
    load(s);
  }
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);
  window.addEventListener("pageshow", (e) => {
    if (e.persisted) render();
  });
  return { render, reset };
})();
