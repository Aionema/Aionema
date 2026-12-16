"use strict";

window.memoryRanker = (() => {
  const panel = $("memory-ranker-panel");
  const t = uiText;
  const path = "/api/memory-ranker";
  const maxBytes = 64 * 1024 * 1024;
  const digest = /^[a-f0-9]{64}$/i;
  const modes = {
    disabled: t("关闭 · 基础排序", "Off · Base ranking"),
    rules: t("规则微调", "Rule adjustment"),
    observe: t("4M · 只读观察", "4M · Observe"),
    apply: t("4M · 应用", "4M · Apply"),
  };
  const hints = {
    disabled: t(
      "按相关性和证据排序，保留当前人格设置。",
      "Rank by relevance and evidence. Keep the current personality settings.",
    ),
    rules: t(
      "依据 Ethos5M 的情感变化、重要程度和记忆活跃度轻微调序。",
      "Adjust ordering using Ethos5M affect changes, importance and accessibility.",
    ),
    observe: t(
      "在回忆过程中查看 4M 的预估选择。回复沿用基础排序。",
      "Preview 4M picks in the recall trace. Replies keep the base ranking.",
    ),
    apply: t(
      "让 4M 在获准候选中选择记忆，必要证据仍优先。不可用时回到基础排序。",
      "Let 4M select eligible memories. Required evidence takes priority. Base ranking remains the fallback.",
    ),
  };
  const reasons = {
    structured: t(
      "结构化人格可使用 4M，不使用人格信号。规则微调需启用 Ethos5M。",
      "4M can run with structured personality, without personality signals. Rules require Ethos5M.",
    ),
    unsupported: t(
      "当前版本仅支持基础排序。",
      "This build supports base ranking only.",
    ),
    assets_missing: t(
      "请先在本机安装并验证 Ethos5M 和 E5 文件。",
      "Install and verify Ethos5M and E5 locally first.",
    ),
    binding_mismatch: t(
      "本机模型与已授权版本不符。",
      "Local model files differ from the approved version.",
    ),
    planner_missing: t(
      "请先选择外部规划模型。",
      "Select an external planner first.",
    ),
    waiting: t(
      "等待首条获准观察。人格缓存就绪前沿用基础排序。",
      "Waiting for the first approved observation. Base ranking stays active until the cache is ready.",
    ),
    cache_missing: t(
      "等待与当前观察匹配的人格缓存，暂用基础排序。",
      "Base ranking is active until the personality cache matches the current observations.",
    ),
    ready: t(
      "每轮都会复核证据版本和读取权限。",
      "Evidence and permissions are checked again on every turn.",
    ),
  };
  const weights = {
    unsupported: t("此版本不可用", "Unavailable in this build"),
    missing: t("未找到本机模型包", "Local package not found"),
    assets_missing: t("等待 Ethos5M 和 E5", "Waiting for Ethos5M and E5"),
    mismatch: t(
      "校验值或模型指纹不匹配",
      "Checksum or model fingerprint mismatch",
    ),
    invalid: t("模型包格式或内容无效", "Invalid package format or contents"),
    golden: t("参考数值校验失败", "Reference calculations failed"),
    ready: t("本机校验通过", "Verified locally"),
  };
  const errors = {
    ranker4m_request: t(
      "安装请求无效，请重新读取。",
      "Invalid package request. Reload the settings.",
    ),
    ranker4m_format: t(
      "请选择原始 ZIP 文件。",
      "Choose the original ZIP file.",
    ),
    ranker4m_limit: t(
      "请选择不超过 64 MiB 的非空 ZIP 文件。",
      "Select a nonempty ZIP up to 64 MiB.",
    ),
    ranker4m_digest: t(
      "请核对 ZIP 的 64 位 SHA-256。",
      "Check the 64-character SHA-256 of the ZIP.",
    ),
    ranker4m_timeout: t("上传超时，请重试。", "Upload timed out. Try again."),
    ranker4m_directory: t(
      "无法访问本机模型目录。",
      "Cannot access the local model directory.",
    ),
    ranker4m_conflict: t(
      "本机已有同名文件，内容不符。请检查模型目录。",
      "An existing package has different contents. Check the model directory.",
    ),
    ranker4m_assets: reasons.assets_missing,
  };
  const stale = t(
    "正在安装，或设置已变化。请稍后重新读取。",
    "Installation in progress or settings changed. Reload shortly.",
  );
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
  function busy(s, on) {
    s.busy = s.reload.disabled = s.body.inert = on;
    s.body.setAttribute("aria-busy", String(on));
  }
  async function load(s, update, installed) {
    if (!active(s) || s.busy) return;
    busy(s, true);
    const downloading = update?.download === true;
    const planned = s.download;
    let timer;
    if (downloading && planned) {
      s.progress.hidden = false;
      s.progress.max = planned.bytes + planned.prerequisite_bytes;
      s.progress.value = 0;
      notice(s, t("正在准备本机模型…", "Preparing local models…"));
      const report = async () => {
        if (!active(s) || !s.busy || s.progress.hidden) return;
        try {
          const result = await request(
            path + "/transfer",
            "GET",
            undefined,
            s.controller.signal,
          );
          const data = await result.json();
          if (
            !active(s) ||
            data.life !== s.life ||
            !s.busy ||
            s.progress.hidden
          )
            return;
          const done =
            Math.min(data.prerequisite, planned.prerequisite_bytes) +
            Math.min(data.bytes, planned.bytes);
          s.progress.value = done;
          notice(
            s,
            done === s.progress.max
              ? t(
                  "正在校验模型与参考数值…",
                  "Verifying weights and reference outputs…",
                )
              : t("正在下载 ", "Downloading ") +
                  (done / 1048576).toFixed(1) +
                  " / " +
                  (s.progress.max / 1048576).toFixed(1) +
                  " MiB",
          );
        } catch {
          /* The installation request carries the final result. */
        }
        if (active(s) && s.busy && !s.progress.hidden)
          timer = setTimeout(report, 1000);
      };
      timer = setTimeout(report, 500);
    } else
      notice(
        s,
        update
          ? t("正在保存…", "Saving…")
          : t("正在检查本机设置…", "Checking local settings…"),
      );
    try {
      const result = await request(
        path,
        update ? "POST" : "GET",
        update,
        s.controller.signal,
      );
      const data = await result.json();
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
        (data.weights === "ready" &&
          (!digest.test(data.package_token) ||
            !digest.test(data.manifest_sha256))) ||
        (update &&
          (data.version !== update.version + (downloading ? 2 : 1) ||
            data.mode !== update.mode)) ||
        (installed &&
          (installed.version !== data.version ||
            data.mode !== "disabled" ||
            installed.sha256 !== data.package_token))
      ) {
        throw new Error(stale);
      }
      show(s, data);
      notice(
        s,
        installed
          ? t(
              "4M 已安装，当前使用基础排序。请选择模式并保存。",
              "4M installed. Base ranking is active. Choose a mode and save it.",
            )
          : update
            ? t("已保存本机设置。", "Local settings saved.")
            : "",
      );
    } catch (error) {
      if (!active(s)) return;
      s.body.replaceChildren();
      notice(s, error.status === 409 ? stale : error.message, true);
    } finally {
      clearTimeout(timer);
      if (active(s)) {
        s.progress.hidden = true;
        busy(s, false);
        if (update || installed) s.notice.focus();
      }
    }
  }

  // Raw binary only. The browser does not extract any member or send a path.
  function transfer(s, file, query, progress) {
    return new Promise((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      const abort = () => xhr.abort();
      xhr.open("POST", path + "/package?" + query);
      xhr.setRequestHeader("X-Aionema-Request", "console");
      xhr.setRequestHeader("Content-Type", "application/octet-stream");
      xhr.responseType = "json";
      xhr.timeout = 180000;
      xhr.upload.onprogress = (e) => {
        if (!active(s) || !e.lengthComputable) return;
        progress.max = e.total;
        progress.value = e.loaded;
      };
      xhr.upload.onload = () => {
        if (!active(s)) return;
        progress.removeAttribute("value");
        notice(
          s,
          t(
            "正在校验模型包、权重与参考数值…",
            "Verifying the package, weights and reference calculations…",
          ),
        );
      };
      xhr.onload = () => {
        if (xhr.status === 401 && active(s)) loginView();
        if (xhr.status === 200) return resolve(xhr.response);
        const reason = xhr.response?.error;
        const message =
          xhr.status === 409
            ? stale
            : xhr.status === 413
              ? errors.ranker4m_limit
              : Object.hasOwn(errors, reason)
                ? errors[reason]
                : Object.hasOwn(weights, reason)
                  ? weights[reason]
                  : uiError(reason) ||
                    t(
                      "安装失败，请重新读取。",
                      "Installation failed. Reload the settings.",
                    );
        reject(new Error(message));
      };
      xhr.onerror = () =>
        reject(
          new Error(
            t(
              "连接中断，请重新读取安装状态。",
              "Connection lost. Reload the installation status.",
            ),
          ),
        );
      xhr.ontimeout = () => reject(new Error(errors.ranker4m_timeout));
      xhr.onabort = () => reject(new Error(stale));
      xhr.onloadend = () =>
        s.controller.signal.removeEventListener("abort", abort);
      s.controller.signal.addEventListener("abort", abort, { once: true });
      xhr.send(file);
    });
  }

  function installer(s, data) {
    const form = el("form", undefined, "ranker-install");
    const file = el("input");
    file.type = "file";
    file.accept = ".zip,application/zip";
    file.required = true;
    file.setAttribute("aria-label", t("4M 模型包", "4M package"));
    const hash = el("input");
    hash.type = "text";
    hash.maxLength = 64;
    hash.autocomplete = "off";
    hash.spellcheck = false;
    hash.required = !window.crypto?.subtle;
    const label = el(
      "label",
      hash.required
        ? t("ZIP 的 SHA-256（必填）", "ZIP SHA-256 (required)")
        : t(
            "ZIP 的 SHA-256（可选，留空将自动计算）",
            "ZIP SHA-256 (optional, calculated if blank)",
          ),
    );
    label.append(hash);
    const install = el(
      "button",
      data.weights === "ready"
        ? t("验证并替换模型包", "Verify and replace package")
        : t("验证并安装", "Verify and install"),
      "quiet",
    );
    install.type = "submit";
    install.disabled = true;
    const check = () => {
      const selected = file.files[0];
      const invalid =
        selected &&
        (!selected.size ||
          selected.size > maxBytes ||
          !/\.zip$/i.test(selected.name));
      const wrongHash = hash.value.trim() && !digest.test(hash.value.trim());
      install.disabled =
        !selected ||
        !!invalid ||
        !!wrongHash ||
        (hash.required && !hash.value.trim());
      notice(
        s,
        invalid
          ? errors.ranker4m_limit
          : wrongHash
            ? errors.ranker4m_digest
            : "",
        !!(invalid || wrongHash),
      );
    };
    hash.oninput = file.onchange = check;
    form.append(
      el(
        "p",
        t(
          "选择 4M.zip（最多 64 MiB）。安装成功后会关闭当前排序模式，需重新确认。",
          "Choose 4M.zip (up to 64 MiB). Installation resets this Life to base ranking until you confirm a mode.",
        ),
        "small",
      ),
      file,
      label,
      install,
    );
    form.onsubmit = async (e) => {
      e.preventDefault();
      if (install.disabled || s.busy || !active(s) || !store.owner) return;
      const selected = file.files[0];
      if (!selected || !selected.size || selected.size > maxBytes) return;
      busy(s, true);
      s.progress.hidden = false;
      s.progress.removeAttribute("value");
      let installed;
      try {
        let sha256 = hash.value.trim().toLowerCase();
        if (!sha256 && window.crypto?.subtle) {
          notice(s, t("正在本机计算 SHA-256…", "Computing SHA-256 locally…"));
          const bytes = await window.crypto.subtle.digest(
            "SHA-256",
            await selected.arrayBuffer(),
          );
          sha256 = Array.from(new Uint8Array(bytes), (v) =>
            v.toString(16).padStart(2, "0"),
          ).join("");
        }
        if (!digest.test(sha256)) throw new Error(errors.ranker4m_digest);
        if (!active(s)) return;
        notice(s, t("正在上传模型包…", "Uploading package…"));
        const query = new URLSearchParams({
          life: data.life,
          version: data.version,
          sha256,
        });
        const response = await transfer(s, selected, query, s.progress);
        if (
          response?.installed !== true ||
          response.activated !== false ||
          response.life !== s.life ||
          response.version !== data.version + 1 ||
          response.sha256 !== sha256
        )
          throw new Error(stale);
        installed = response;
      } catch (error) {
        if (active(s)) notice(s, error.message, true);
      } finally {
        if (active(s)) {
          s.progress.hidden = true;
          busy(s, false);
        }
      }
      if (installed && active(s)) await load(s, null, installed);
    };
    return form;
  }

  function show(s, data) {
    const current = el(
      "strong",
      t("当前生效 · ", "Active · ") + modes[data.effective],
    );
    s.body.replaceChildren(
      current,
      el("p", reasons[data.availability], "small"),
    );
    if (data.mode !== data.effective)
      s.body.append(
        el("p", t("已保存 · ", "Saved · ") + modes[data.mode], "small"),
      );
    if (data.stale)
      s.body.append(
        el(
          "p",
          t(
            "授权、模型版本或本机文件已变化。请检查设置并重新确认模式。",
            "Permissions, model versions or local files changed. Check the settings and confirm the mode again.",
          ),
          "ranker-changed",
        ),
      );

    const canEdit = store.owner && data.can_change === true;
    const caption = "MemoryRanker4M · " + weights[data.weights];
    const box = el("details", undefined, "ranker-package");
    s.download =
      canEdit && digest.test(data.download?.sha256 || "")
        ? data.download
        : null;
    box.open =
      !s.download && data.weights !== "ready" && data.can_upload === true;
    if (s.download) {
      const amount =
        ((s.download.bytes + s.download.prerequisite_bytes) / 1048576).toFixed(
          1,
        ) + " MiB";
      s.body.append(
        el(
          "p",
          t(
            "首次启用时从 Hugging Face 下载 ",
            "The first activation downloads ",
          ) +
            (s.download.prerequisite_bytes
              ? t(
                  "4M 和基础模型文件",
                  "4M and the prerequisite models from Hugging Face",
                )
              : t("4M 权重", "4M weights from Hugging Face")) +
            " · " +
            amount +
            " · " +
            s.download.repo,
          "small",
        ),
      );
    }
    box.append(el("summary", caption));
    if (data.weights === "ready") {
      const info = el("dl");
      for (const [label, value] of [
        [t("模型版本", "Revision"), data.package_revision],
        ["ZIP SHA-256", data.package_token],
        [t("清单 SHA-256", "Manifest SHA-256"), data.manifest_sha256],
      ])
        info.append(el("dt", label), el("dd", value));
      box.append(info);
    }
    if (data.managed)
      box.append(
        el(
          "p",
          t(
            "模型包由主机环境配置。修改文件或校验值后请重新读取。",
            "The host manages this package. Reload after changing the file or checksum.",
          ),
          "small",
        ),
      );
    else if (canEdit && data.can_upload === true)
      box.append(installer(s, data));
    else if (data.weights !== "ready")
      box.append(
        el(
          "p",
          canEdit
            ? reasons[data.availability]
            : t(
                "仅部署者可在此主机安装模型包。",
                "Only the deployer can install a package on this host.",
              ),
          "small",
        ),
      );
    s.body.append(box);

    if (!canEdit) {
      s.body.append(
        el(
          "p",
          t(
            "只有部署者可以更改排序模式。",
            "Only the deployer can change ranking mode.",
          ),
          "small",
        ),
      );
      return;
    }
    const form = el("form");
    const choices = el("fieldset");
    choices.append(el("legend", t("本机排序模式", "Local ranking mode"), "sr"));
    const submit = el(
      "button",
      t("保存排序设置", "Save ranking settings"),
      "primary",
    );
    submit.type = "submit";
    const consent = el("label", undefined, "ranker-confirm");
    const check = el("input");
    check.type = "checkbox";
    const consentText = el("span");
    consent.append(check, consentText);
    let selected = data.stale ? "disabled" : data.mode;
    const enabled = (key) =>
      key === "disabled" ||
      (key === "rules"
        ? data.rules_ready
        : data.ranker_ready || !!s.download) === true;
    const update = () => {
      const changed = data.stale || selected !== data.mode;
      const needsConsent = changed && ["observe", "apply"].includes(selected);
      consent.hidden = !needsConsent;
      if (needsConsent) {
        const action =
          selected === "apply"
            ? t(
                "确认允许 4M 改变本主体的记忆选择",
                "Allow 4M to change memory selection for this Life",
              )
            : t(
                "确认仅观察本主体的 4M 选择结果",
                "Preview this Life’s 4M selections without applying them",
              );
        consentText.textContent =
          action +
          " · " +
          (data.package_revision || "4M FP32") +
          " · SHA-256 " +
          (data.package_token || s.download?.sha256 || "").slice(0, 12) +
          "…";
      }
      submit.textContent =
        needsConsent && s.download
          ? t("下载并启用", "Download and enable")
          : t("保存排序设置", "Save ranking settings");
      submit.disabled =
        !changed || !enabled(selected) || (needsConsent && !check.checked);
    };
    check.onchange = update;
    for (const [key, title] of Object.entries(modes)) {
      const label = el("label");
      const input = el("input");
      input.type = "radio";
      input.name = "ranking-mode";
      input.value = key;
      input.checked = key === selected;
      input.disabled = !enabled(key);
      input.onchange = () => {
        if (!active(s) || input.disabled || !input.checked) return;
        selected = key;
        check.checked = false;
        update();
        notice(s, "");
      };
      const caption = el("span");
      caption.append(el("strong", title), el("span", hints[key], "small"));
      label.append(input, caption);
      choices.append(label);
    }
    update();
    form.append(choices, consent, submit);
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
        package_token: data.package_token ?? s.download?.sha256 ?? null,
        confirm: true,
        download: !!s.download && ["observe", "apply"].includes(selected),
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
      progress: el("progress"),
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
    s.progress.hidden = true;
    s.progress.setAttribute(
      "aria-label",
      t("安装模型包", "Installing package"),
    );
    const head = el("div", undefined, "rowhead");
    head.append(heading, s.reload);
    panel.append(
      head,
      el("p", lifeScope(), "small"),
      s.body,
      s.progress,
      s.notice,
    );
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
