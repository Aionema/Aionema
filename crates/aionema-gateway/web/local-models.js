"use strict";

// Life-wide controls share the same operator and request lifetime. A change
// of account, workspace or active Life retires both reads and confirmations.
window.localModels = (() => {
  const t = uiText;
  const panels = [];
  const stamp = (at) =>
    new Date(at).toLocaleString(document.documentElement.lang);
  const number = (v) =>
    (v / 1e6).toFixed(6).replace(/0+$/, "").replace(/\.$/, "");
  const scopeName = (s) =>
    [
      s.platform,
      s.account,
      s.audience === "group" ? t("群聊", "Group") : t("私聊", "Direct"),
      s.conversation,
      s.topic,
    ]
      .filter(Boolean)
      .join(" · ");

  function section(title, open = false) {
    const node = el("details");
    node.open = open;
    node.append(el("summary", title));
    return node;
  }

  function row(title, detail, action) {
    const line = el("div", undefined, "local-model-row");
    const words = el("div");
    words.append(el("strong", title));
    if (detail) words.append(el("p", detail, "small"));
    line.append(words);
    if (action) line.append(action);
    return line;
  }

  function panel(id, title, path, draw) {
    const box = $(id);
    let active;
    function reset() {
      active?.abort();
      active = null;
      box.hidden = true;
      box.replaceChildren();
    }
    function render() {
      reset();
      if (
        store.view !== "models" ||
        $("model-memory").hidden ||
        !canManageLife()
      )
        return;
      const task = (active = new AbortController());
      const life = $("life-id").textContent;
      const user = $("operator").textContent;
      const generation = store.request;
      const current = () =>
        active === task &&
        !task.signal.aborted &&
        generation === store.request &&
        user === $("operator").textContent &&
        life === $("life-id").textContent &&
        store.view === "models" &&
        !$("model-memory").hidden &&
        canManageLife();
      const reload = button(t("刷新", "Refresh"), () => read(), "quiet");
      const heading = el("h2", title);
      heading.id = id + "-title";
      box.setAttribute("aria-labelledby", heading.id);
      const top = el("div", undefined, "rowhead");
      top.append(heading, reload);
      const body = el("div");
      const note = el("p", "", "small");
      note.setAttribute("role", "status");
      const confirm = el("div", undefined, "local-model-confirm");
      confirm.hidden = true;
      let busy = false;
      function dismiss() {
        confirm.hidden = true;
        confirm.replaceChildren();
      }
      function offer(detail, label, action) {
        if (!current() || busy) return;
        const apply = button(label, () => read(action));
        const cancel = button(t("取消", "Cancel"), dismiss, "quiet");
        confirm.replaceChildren(el("p", detail), cancel, apply);
        confirm.hidden = false;
        cancel.focus();
      }
      async function read(update) {
        if (!current() || busy) return;
        dismiss();
        busy = body.inert = reload.disabled = true;
        note.className = "small";
        note.textContent = update
          ? t("正在保存…", "Saving…")
          : t("正在读取…", "Loading…");
        try {
          const response = await request(
            path,
            update ? "POST" : "GET",
            update,
            task.signal,
          );
          const data = await response.json();
          if (!current()) return;
          if (data.life !== life)
            throw new Error(t("请刷新当前主体。", "Reload this Life."));
          const opened = new Set(
            [...body.querySelectorAll("details[open]")]
              .map((e) => e.dataset.section)
              .filter(Boolean),
          );
          body.replaceChildren();
          draw(body, data, offer, read);
          if (update && id === "identity-panel")
            panels.find((p) => p.id === "compute-panel")?.render();
          for (const elem of body.querySelectorAll("details"))
            if (opened.has(elem.dataset.section)) elem.open = true;
          note.textContent = update
            ? t("设置已更新。", "Settings updated.")
            : "";
        } catch (error) {
          if (!current()) return;
          body.replaceChildren();
          note.className = "feedback";
          note.textContent =
            error.status === 409
              ? t(
                  "设置已变化，请刷新后重试。",
                  "Settings changed. Refresh and try again.",
                )
              : error.message;
        } finally {
          if (current()) busy = body.inert = reload.disabled = false;
        }
      }
      box.append(top, body, confirm, note);
      box.hidden = false;
      read();
    }
    panels.push({ id, render, reset });
  }

  const reasons = {
    abstained: t("尚未形成判断", "No conclusion yet"),
    invalid_evidence: t("证据无法完整核对", "Incomplete evidence"),
    undelivered: t("尚未确认送达", "Delivery unconfirmed"),
    induced: t("发现外部诱导", "Possible outside pressure"),
    counterevidence: t("有待核对的反例", "Conflicting evidence"),
    insufficient_roots: t("独立经历不足", "Too few independent experiences"),
    insufficient_span: t(
      "观察时间不足 24 小时",
      "Less than 24 hours of observations",
    ),
    missing_feedback: t("缺少后续反馈", "No linked follow-up"),
    no_new_support: t("没有新的独立依据", "No new independent evidence"),
    clock_rollback: t("时钟回拨", "Clock moved backwards"),
    invalid_charge: t("额度记录异常", "Invalid budget record"),
    daily_limit: t("达到 24 小时上限", "24-hour limit reached"),
    monthly_limit: t("达到 30 天上限", "30-day limit reached"),
  };

  function identity(body, d, offer) {
    const edit = store.owner && d.can_change;
    const change = (a) => ({ life: d.life, token: d.token, change: a });
    const label = d.controlled
      ? t("冻结更新", "Freeze updates")
      : t("开启自主反思", "Enable reflection");
    const mode = button(
      label,
      () =>
        offer(
          d.controlled
            ? t(
                "保留现有身份，暂停新更新。恢复后只收集新的经历。",
                "Keep the current identity and pause updates. On resume, only new experiences qualify.",
              )
            : t(
                "在后台维护时评估获准的经历。每个来源需要单独授权，更新对整个人格生效。",
                "Review approved experiences during maintenance. Each source needs permission. Updates affect the whole Life.",
              ),
          label,
          change({ action: "mode", controlled: !d.controlled }),
        ),
      d.controlled ? "quiet" : "",
    );
    mode.disabled = !d.controlled && (!d.ready || !d.interval_seconds);
    const description = !d.interval_seconds
      ? t(
          "后台维护已暂停。将 AIONEMA_REFLECTION_INTERVAL_SECONDS 设为正数后重启。",
          "Maintenance is paused. Set AIONEMA_REFLECTION_INTERVAL_SECONDS above zero and restart.",
        )
      : !d.ready
        ? t(
            "绑定外部规划模型并启用 Ethos5M 后可用。",
            "Select an external planner and enable Ethos5M to use reflection.",
          )
        : d.controlled
          ? t(
              "在获准来源中核对选择和后续反馈，至少需要 3 次独立经历，跨度达到 24 小时。",
              "Checks decisions and follow-up in approved sources. Requires at least 3 independent experiences spanning 24 hours.",
            )
          : t(
              "普通聊天不会改写身份。冻结期间保留已有的合法更新。",
              "Ordinary chat leaves identity unchanged. Freezing preserves previously approved updates.",
            );
    body.append(
      row(
        d.controlled ? t("已开启", "Enabled") : t("已冻结", "Frozen"),
        description,
        edit && mode,
      ),
    );
    if (!d.ready && !d.applied && !d.controlled && !d.history.length) return;
    if (d.preparing)
      body.append(
        el("p", t("正在复核一项候选。", "Checking a proposal."), "small"),
      );
    if (d.signals?.status === "rebuilding")
      body.append(
        el(
          "p",
          t(
            "状态将在下次获准推理时重建。",
            "The next authorized inference will rebuild the state.",
          ),
          "small",
        ),
      );
    const grants = section(
      t("可用于反思的来源", "Reflection sources") +
        " · " +
        d.sources.filter((s) => s.enabled).length +
        " / " +
        d.sources.length,
    );
    grants.dataset.section = "sources";
    grants.append(
      el(
        "p",
        t(
          "授权后，这里的新经历可用于自主反思和长期身份更新。消息原文的使用范围保持不变。",
          "New experiences here may inform reflection and persistent identity. Access to the original messages stays unchanged.",
        ),
        "small",
      ),
    );
    for (const s of d.sources) {
      const name = scopeName(s.scope);
      const enabled = s.enabled;
      const desc = enabled
        ? t("已授权 · ", "Approved · ") + stamp(s.after_ms)
        : !s.available
          ? t("来源未启用", "Source inactive")
          : t("未授权", "Not approved");
      const allow = t("授权", "Allow");
      const revoke = t("撤销授权", "Revoke");
      const grant = button(
        enabled ? revoke : allow,
        () =>
          offer(
            enabled
              ? t(
                  "移除这个来源对身份的影响。",
                  "Remove this source’s influence on identity.",
                ) +
                  " " +
                  name
              : t(
                  "允许这个来源今后的经历影响整个人格。",
                  "Allow future experiences in this source to affect the entire Life.",
                ) +
                  " " +
                  name,
            enabled ? revoke : allow,
            change({ action: "source", scope: s.scope, enabled: !enabled }),
          ),
        "quiet",
      );
      grant.disabled = !enabled && (!s.available || !d.controlled || !d.ready);
      grants.append(row(name, desc, edit && grant));
    }
    const log = section(t("更新记录", "Update history") + " · " + d.applied);
    log.dataset.section = "log";
    log.append(
      el(
        "p",
        t("累计写入额度", "Cumulative cap") +
          "  ·  24 h " +
          number(d.day_ppm) +
          " / 0.001  ·  30 d " +
          number(d.month_ppm) +
          " / 0.005",
        "small",
      ),
    );
    if (!d.history.length && !d.last_checks.length)
      log.append(el("p", t("尚无反思记录。", "No reflections yet."), "small"));
    for (const c of d.last_checks)
      log.append(
        row(
          reasons[c.reason] ?? c.reason,
          [
            scopeName(c.scope),
            stamp(c.at),
            t("支持 ", "Supporting ") + c.support,
            t("反例 ", "Conflicting ") + c.counter,
          ].join(" · "),
        ),
      );
    const choices = {
      reply: t("回应", "Reply"),
      silence: t("沉默", "Silence"),
      decline: t("婉拒", "Decline"),
      rest: t("休息", "Rest"),
    };
    for (const entry of d.history) {
      const e = entry.effect;
      const line = section(
        stamp(entry.at) +
          " · " +
          (e ? choices[e.proposition] : t("已撤销", "Revoked")),
      );
      line.append(
        el("p", t("写入上限 ", "Cap ") + number(entry.cap_ppm), "small"),
      );
      if (e) {
        const remove = t("撤销这次更新", "Revoke update");
        line.append(
          row(
            scopeName(e.scope),
            t("实际位移 ", "Actual displacement ") +
              e.actual_delta.toPrecision(4),
            edit &&
              button(
                remove,
                () =>
                  offer(
                    t(
                      "将从有效经历重建状态，保留原始投递记录。",
                      "Rebuild from valid experiences and preserve past delivery records.",
                    ),
                    remove,
                    change({ action: "revoke", revision: entry.revision }),
                  ),
                "quiet",
              ),
          ),
        );
        line.append(
          el(
            "p",
            t("支持来源 ", "Supporting events ") + e.evidence.join(" · "),
            "small",
          ),
        );
        line.append(
          el(
            "p",
            t("修订 ", "Revision ") +
              entry.revision +
              " · " +
              e.feature +
              " · " +
              d.policy,
            "small",
          ),
        );
        line.append(el("code", e.previous + " → " + e.result));
      }
      log.append(line);
    }
    body.append(grants, log);
  }
  panel(
    "identity-panel",
    t("自主反思与身份", "Reflection and identity"),
    "/api/personality/identity",
    identity,
  );

  const names = {
    auto: t("自动选择", "Automatic"),
    cuda: "NVIDIA CUDA",
    rocm: "AMD ROCm",
    opencl: "OpenCL",
    oneapi: "Intel oneAPI / SYCL",
    mps: "Apple Metal / MPS",
  };
  const faults = {
    unsupported: t(
      "当前系统不支持这个后端。",
      "This backend is unavailable on this system.",
    ),
    runtime_unavailable: t(
      "未找到对应的驱动运行库。",
      "The matching GPU runtime was not found.",
    ),
    no_gpu: t(
      "没有找到可用的 GPU，请检查驱动或容器设备。",
      "No GPU is visible. Check the driver or container devices.",
    ),
    initialization: t("驱动初始化失败。", "The device could not start."),
    build: t(
      "驱动无法编译计算内核。",
      "The driver could not compile the kernel.",
    ),
    allocation: t("设备可用内存不足。", "Insufficient device memory."),
    execution: t("设备执行失败。", "Device execution failed."),
    invalid_shape: t(
      "矩阵尺寸超出本机上限。",
      "Matrix dimensions exceed the device limit.",
    ),
    non_finite: t("检测到非有限值。", "Non-finite value detected."),
    verification: t("设备未通过数值校验。", "Device verification failed."),
  };
  function hardware(body, d, offer, update) {
    const title = d.last?.fallback
      ? t("已回退 CPU", "CPU fallback")
      : d.last?.gpu_ops
        ? names[d.last.backend]
        : !d.enabled
          ? "CPU"
          : d.probe?.failure
            ? t("使用 CPU", "Using CPU")
            : d.probe?.name || t("等待本机推理", "Awaiting local inference");
    const detail = d.last?.fallback
      ? faults[d.last.fallback]
      : d.last?.gpu_ops
        ? [
            d.probe?.backend === d.last.backend && d.probe?.name,
            stamp(d.last.at),
            d.last.gpu_ops + t(" 次 GPU 矩阵运算", " GPU operations"),
          ]
            .filter(Boolean)
            .join(" · ")
        : d.probe?.failure
          ? faults[d.probe.failure]
          : !d.enabled
            ? t(
                "本机模型使用 CPU。外部模型由供应商运行。",
                "Local models use the CPU. Remote models run at the provider.",
              )
            : d.probe
              ? t(
                  "设备检查通过，等待首次模型推理。",
                  "Device verified. Waiting for the first model inference.",
                )
              : t(
                  "下一次本机推理将尝试选定的设备。",
                  "The next local inference will try the selected backend.",
                );
    body.append(row(title, detail));
    if (d.mps_bridge && (d.backend === "mps" || d.probe?.backend === "mps")) {
      body.append(el("p", d.probe?.failure || d.last?.fallback
        ? t("请在 Mac 上启动 MPS 服务，并确认容器挂载了配套的客户端证书。", "Start the MPS bridge on the Mac and mount its matching client certificates in the container.")
        : t("本机矩阵计算通过加密连接交给 Mac 上的 Metal 服务。", "Matrix operations use the Mac’s Metal service over an encrypted connection."), "small"));
    }
    if (!d.supported || !d.backends.length) {
      body.append(
        el(
          "p",
          t(
            "此构建未包含本机 GPU 推理。",
            "This build has no local GPU backend.",
          ),
          "small",
        ),
      );
      return;
    }
    if (d.canonical_identity)
      body.append(
        el(
          "p",
          t(
            "为保持身份重放一致，持续人格使用 CPU。记忆排序和本机 E5 文字向量可使用 GPU。",
            "Persistent personality uses the CPU for reproducible identity replay. Memory ranking and local E5 text embeddings can use the GPU.",
          ),
          "small",
        ),
      );
    if (!store.owner || !d.can_change) return;
    const form = el("form", undefined, "device-form");
    const label = el("label", undefined, "device-toggle");
    const use = el("input");
    use.type = "checkbox";
    use.setAttribute("role", "switch");
    use.checked = d.enabled;
    label.append(use, el("span", t("使用 GPU", "Use GPU")));
    const select = el("select");
    select.setAttribute("aria-label", t("推理后端", "Inference backend"));
    for (const id of ["auto", ...d.backends]) {
      const o = el("option", id === "mps" && d.mps_bridge ? t("Apple MPS（Mac 主机）", "Apple MPS (Mac host)") : names[id] || id);
      o.value = id;
      o.selected = id === d.backend;
      select.append(o);
    }
    const save = el("button");
    save.type = "submit";
    function changed() {
      select.disabled = !use.checked;
      save.disabled = !use.checked && !d.enabled;
      save.textContent = use.checked
        ? t("保存并检测", "Save and check")
        : t("保存", "Save");
    }
    use.onchange = changed;
    changed();
    form.onsubmit = (e) => {
      e.preventDefault();
      if (!save.disabled && store.owner)
        update({
          life: d.life,
          version: d.version,
          enabled: use.checked,
          backend: select.value,
        });
    };
    form.append(label, select, save);
    body.append(form);
  }
  panel(
    "compute-panel",
    t("本机推理设备", "Local inference device"),
    "/api/local-compute",
    hardware,
  );

  function render() {
    panels.forEach((p) => p.render());
  }
  function reset() {
    panels.forEach((p) => p.reset());
  }
  document.addEventListener("aionema-session-ended", reset);
  window.addEventListener("pagehide", reset);
  window.addEventListener("pageshow", (e) => {
    if (e.persisted) render();
  });
  return { render, reset };
})();
