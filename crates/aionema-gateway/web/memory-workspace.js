"use strict";

// Only the page name enters browser history. All results, search terms and
// version pointers belong to one live, authorized room session.
window.memoryWorkspace = (() => {
  const t = uiText;
  const root = $("memory-workspace");
  const pages = $("library-pages");
  const route = "#/library/memory";
  const pageSize = 30;
  const clock = new Intl.DateTimeFormat(uiLocale(), {
    dateStyle: "medium",
    timeStyle: "short",
  });
  const calendar = new Intl.DateTimeFormat(uiLocale(), { dateStyle: "long" });
  const amount = new Intl.NumberFormat(uiLocale());
  const categories = {
    "": t("全部", "All"),
    timeline: t("时间线", "Timeline"),
    social: t("人物", "People"),
    semantic: t("事实", "Facts"),
    disputed: t("争议", "Disputes"),
    shared: t("共同经历", "Shared experiences"),
    episodic: t("情景", "Episodes"),
    prospective: t("目标与承诺", "Goals & commitments"),
    media: t("媒体", "Media"),
    autobiographical: t("主体自传", "Life history"),
    expressive: t("表达", "Expressions"),
    graph: t("知识图谱", "Knowledge graph"),
  };
  const phases = {
    current: t("当前版本", "Current"),
    disputed: t("有争议", "Disputed"),
    superseded: t("旧版本", "Superseded"),
    pending_review: t("待核实", "Unverified"),
    active: t("活跃", "Active"),
    stable: t("稳定", "Stable"),
    dormant: t("沉睡", "Dormant"),
    archived: t("冷存", "Archived"),
  };
  const origins = {
    message: t("消息", "Message"),
    catalog: t("学习目录", "Catalog"),
    fact: t("事实", "Fact"),
    decision: t("决定", "Decision"),
    delivered: t("已投递", "Delivered"),
    unconfirmed: t("投递未确认", "Delivery unconfirmed"),
    commitment: t("承诺", "Commitment"),
    episode: t("情景", "Episode"),
    review: t("回顾", "Review"),
    picture: t("图片", "Picture"),
  };
  const directions = {
    incoming: t("收件", "Received"),
    decision: t("决定", "Decision"),
    delivery: t("投递", "Delivery"),
    import: t("导入", "Import"),
    revision: t("修订", "Revision"),
    media: t("媒体", "Media"),
    reflection: t("回顾", "Reflection"),
  };
  const provenance = {
    ...catalogBasisLabels,
    hypothesis: t("假设", "Hypothesis"),
    fiction: t("虚构", "Fiction"),
    subject_decision: t("主体决定", "Life decision"),
    confirmed_delivery: t("已确认投递", "Confirmed delivery"),
    visual_description: t("图片描述", "Visual description"),
  };
  const predicates = {
    name: t("姓名", "Name"),
    residence: t("居住地", "Residence"),
    preference: t("偏好", "Preference"),
    skill: t("技能", "Skill"),
    occupation: t("职业", "Occupation"),
    opinion: t("观点", "Opinion"),
    statement: t("陈述", "Statement"),
  };
  const commitments = {
    pending: t("待办", "Pending"),
    unscheduled: t("未排期", "Unscheduled"),
    claimed: t("处理中", "In progress"),
    expired: t("已过期", "Expired"),
    cancelled: t("已取消", "Cancelled"),
    completed: t("已完成", "Completed"),
  };
  const outcomes = {
    reply: t("回复", "Reply"),
    sticker: t("表情包", "Sticker"),
    silence: t("沉默", "Silence"),
    decline: t("拒绝", "Decline"),
    wait: t("等待", "Wait"),
    rest: t("休息", "Rest"),
    unknown: t("投递未知", "Unknown delivery"),
    rejected: t("投递被拒", "Delivery rejected"),
  };
  const relations = {
    participated: t("参与", "Participated in"),
    experienced: t("亲历", "Experienced"),
    mentioned: t("提及", "Mentioned"),
    claimed: t("主张", "Claimed"),
    about: t("涉及", "About"),
    reply_to: t("回复", "Replies to"),
    promises: t("承诺", "Promises"),
    occurred_at: t("发生于", "Occurred at"),
    member_of: t("属于", "Member of"),
    causes: t("导致", "Causes"),
    supports: t("支持", "Supports"),
    refutes: t("反驳", "Refutes"),
    corrects: t("更正", "Corrects"),
    supersedes: t("取代", "Supersedes"),
    precedes: t("先于", "Precedes"),
    similar: t("相似", "Similar to"),
    shared_experience: t("共同经历", "Shared experience"),
    associated: t("关联", "Associated with"),
    evidence_for: t("证明来源", "Evidence for"),
    derived_from: t("源自", "Derived from"),
    media_for: t("相关媒体", "Media for"),
  };
  const entities = {
    life: t("主体", "Life"),
    person: t("人物", "Person"),
    conversation: t("会话", "Chat"),
    message: t("消息", "Message"),
    record: t("记忆", "Memory"),
    action: t("行动", "Action"),
    claim: t("人物主张", "Personal claim"),
    expression: t("表达", "Expression"),
    episode: t("情景", "Episode"),
    fact: t("事实", "Fact"),
    concept: t("概念", "Concept"),
    location: t("地点", "Place"),
    object: t("物件", "Object"),
    goal: t("目标", "Goal"),
    commitment: t("承诺", "Commitment"),
    image: t("图片", "Image"),
    reflection: t("反思", "Reflection"),
  };
  const unknown = t("未知", "Unknown");
  const label = (map, key) => (Object.hasOwn(map, key) ? map[key] : unknown);
  const text = (v) => typeof v === "string" && v.length > 0;
  const integer = (n) => Number.isSafeInteger(n) && n >= 0;
  const keyValid = (key) =>
    text(key?.id) && integer(key?.version) && key.version > 0;
  const keyEqual = (a, b) => a && b && a.id === b.id && a.version === b.version;
  const currentRoom = () => store.rooms.find((r) => r.id === store.room);
  const localTime = (ms, formatter = clock) =>
    Number.isSafeInteger(ms) && Math.abs(ms) <= 8.64e15
      ? formatter.format(ms)
      : unknown;
  const period = (p) =>
    p
      ? localTime(p.from) + (p.until == null ? "" : " – " + localTime(p.until))
      : unknown;
  const join = (values) => values.filter(Boolean).join(" · ");
  const memoryTitle = t("长期记忆", "Long-term memory");
  const catalogTitle = t("学习目录", "Catalog");
  const retryText = t("重新读取", "Reload");
  const unavailable = t(
    "当前会话的记忆已不可用，请重新读取。",
    "Memory is unavailable in this chat. Reload to try again.",
  );
  let current = null;

  function link(name, href) {
    const a = el("a", name);
    a.href = href;
    a.onclick = (e) => {
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button > 0)
        return;
      e.preventDefault();
      if (location.hash !== href) history.pushState(null, "", href);
      navigate("library", false);
      $("library-title").focus();
    };
    return a;
  }
  const catalogPage = link(catalogTitle, "#/library");
  const memoryPage = link(memoryTitle, route);
  pages.setAttribute("aria-label", t("学习页面", "Learning pages"));
  pages.append(catalogPage, memoryPage);

  function available(room) {
    return (
      room &&
      store.dailyReady &&
      !$("workspace").hidden &&
      !store.continuity &&
      !store.research &&
      !room.updatingAccess &&
      ["active", "receive_only"].includes(room.mode) &&
      store.lifecycle !== "terminated"
    );
  }
  function live(s) {
    const room = currentRoom();
    return (
      s &&
      s === current &&
      available(room) &&
      !document.hidden &&
      store.view === "library" &&
      location.hash === route &&
      s.room === room.id &&
      s.version === room.version &&
      s.life === $("life-id").textContent &&
      s.operator === $("operator").textContent &&
      s.generation === store.request &&
      s.maintenance === store.maintenance
    );
  }
  function reset() {
    const old = current;
    current = null;
    if (old) {
      old.read?.abort();
      old.guard.abort();
      clearInterval(old.interval);
    }
    root.replaceChildren();
  }
  function sync() {
    const active = store.view === "library" && location.hash === route;
    const room = currentRoom();
    pages.hidden = !active && !available(room);
    (active ? memoryPage : catalogPage).setAttribute("aria-current", "page");
    (active ? catalogPage : memoryPage).removeAttribute("aria-current");
    $("library-title").textContent = active
      ? memoryTitle
      : t("学习目录", "Learning");
    $("library").classList.toggle("memory-active", active);
    for (const id of ["catalog-types", "catalog-filters", "library-list"])
      $(id).hidden = active;
    root.hidden = !active;
    if (live(current)) return;
    reset();
    if (!active || document.hidden) return;
    if (!available(room)) {
      root.append(
        el(
          "p",
          t(
            "请在已授权的日常会话中查阅长期记忆。",
            "Open an authorized daily chat to read long-term memory.",
          ),
          "meta",
        ),
      );
      return;
    }
    const s = (current = {
      room: room.id,
      version: room.version,
      scope: room.scope,
      generation: store.request,
      life: $("life-id").textContent,
      operator: $("operator").textContent,
      maintenance: store.maintenance,
      base: "/api/rooms/" + encodeURIComponent(room.id),
      guard: new AbortController(),
      view: { kind: "", q: "", history: false, offset: 0 },
      trail: [],
      revision: null,
    });
    controls(s);
    load(s);
    s.interval = setInterval(() => checkAccess(s), 4000);
  }

  function notice(s, message = "", error = false) {
    s.notice.textContent = message;
    s.notice.classList.toggle("feedback", error);
  }
  function invalid() {
    throw new Error(unavailable);
  }
  function sameScope(a, b) {
    return (
      a &&
      b &&
      a.platform === b.platform &&
      a.account === b.account &&
      a.audience === b.audience &&
      a.conversation === b.conversation &&
      (a.topic ?? null) === (b.topic ?? null)
    );
  }
  function validate(s, doc) {
    const r = doc?.record;
    if (
      !keyValid(r?.key) ||
      !sameScope(r.partition?.scope, s.scope) ||
      r.partition.life_id !== s.life ||
      r.partition.branch !== "native" ||
      !["current", "disputed", "superseded", "pending_review"].includes(
        r.status,
      ) ||
      !Array.isArray(r.evidence) ||
      !r.evidence.every(
        (e) => text(e?.event) && integer(e.revision) && e.revision > 0,
      ) ||
      !Array.isArray(r.parents) ||
      !r.parents.every(keyValid) ||
      !Array.isArray(r.participants) ||
      !text(doc.origin?.type) ||
      !integer(r.sequence) ||
      !r.known
    )
      invalid();
  }
  function failed(s, error) {
    if (!live(s)) return;
    if (
      [403, 404, 409].includes(error.status) ||
      error.message === unavailable
    ) {
      reset();
      root.append(el("p", unavailable, "feedback"), button(retryText, sync));
      return;
    }
    s.content.replaceChildren();
    s.index.replaceChildren();
    s.revision = null;
    s.rebuild.disabled = true;
    notice(s, error.message || unavailable, true);
  }

  // Keep the search draft, never a document from a superseded read.
  function refresh(s) {
    const query = s.query.value;
    load(s);
    s.query.value = query;
  }

  // Reuse the conversation cursor. Unchanged rooms need only a head check.
  async function checkAccess(s) {
    if (!live(s)) {
      if (s === current) sync();
      return;
    }
    if (s.polling || s.writing) return;
    if (s.cursor !== dialogueCursor) return refresh(s);
    const before = dialogueCursor;
    s.polling = true;
    try {
      // Grant rotation can leave both the ledger head and chat cursor unchanged.
      if (s.mediaToken || s.view.kind === "media") {
        const previous = s.mediaToken;
        const response = await request(s.base + "/long-term/media-status", "GET", undefined, s.guard.signal);
        const status = await response.json();
        if (!live(s) || previous !== s.mediaToken) return;
        if (previous !== status.media_token) {
          window.visualMemory.reset();
          return refresh(s);
        }
      }
      if (!before) return;
      if (!before) return;
      const response = await request(
        s.base + "/messages?after=" + encodeURIComponent(before),
        "GET",
        undefined,
        s.guard.signal,
      );
      if (response.status === 204) return;
      const data = await response.json();
      if (!live(s) || dialogueCursor !== before) return;
      if (!acceptDialogue(data)) return;
      renderTimeline();
      if (live(s)) refresh(s);
    } catch (error) {
      if (live(s) && error.name !== "AbortError") {
        s.read?.abort();
        if (s.mediaToken) window.visualMemory.reset();
        failed(s, error);
      }
    } finally {
      s.polling = false;
    }
  }

  function controls(s) {
    const form = el("form", undefined, "mem-search");
    s.query = el("input");
    s.query.type = "search";
    s.query.maxLength = 256;
    s.query.autocomplete = "off";
    s.query.placeholder = t(
      "搜索人物、事件或记忆内容",
      "Search people, events or memory text",
    );
    s.query.setAttribute("aria-label", s.query.placeholder);
    const submit = el("button", t("搜索", "Search"), "primary");
    submit.type = "submit";
    const historyLabel = el("label", undefined, "mem-check");
    s.history = el("input");
    s.history.type = "checkbox";
    historyLabel.append(
      s.history,
      document.createTextNode(t("含旧版本", "Include past versions")),
    );
    s.historyLabel = historyLabel;
    s.select = el("select", undefined, "mem-compact");
    s.select.setAttribute("aria-label", t("记忆视图", "Memory view"));
    const filters = el("div", undefined, "mem-filters");
    filters.setAttribute("role", "group");
    filters.setAttribute("aria-label", t("记忆视图", "Memory view"));
    s.choices = [];
    const choose = (kind) => {
      s.trail = [];
      s.view = {
        kind,
        q: s.query.value.trim(),
        history: s.history.checked,
        offset: 0,
      };
      load(s);
    };
    for (const [kind, name] of Object.entries(categories)) {
      const option = el("option", name);
      option.value = kind;
      s.select.append(option);
      const b = button(name, () => choose(kind));
      filters.append(b);
      s.choices.push([kind, b]);
    }
    s.select.onchange = () => choose(s.select.value);
    form.onsubmit = (e) => {
      e.preventDefault();
      choose(s.view.kind);
    };
    s.history.onchange = () => choose(s.view.kind);
    form.append(s.query, submit, historyLabel, s.select);
    const tools = el("div", undefined, "mem-tools");
    s.back = button(
      t("返回上一级", "Back"),
      () => {
        const view = s.trail.pop();
        if (view) {
          s.view = view;
          load(s);
        }
      },
      "source-link",
    );
    s.notice = el("span", undefined, "small");
    s.notice.setAttribute("role", "status");
    s.index = el("details", undefined, "mem-index");
    s.rebuild = button(t("重建本地索引", "Rebuild local index"), () =>
      rebuild(s),
    );
    s.rebuild.hidden = !store.owner || !canManageLife();
    s.rebuild.disabled = true;
    tools.append(
      s.back,
      s.notice,
      button(retryText, () => load(s), "source-link"),
    );
    s.content = el("div", undefined, "mem-content");
    root.append(form, filters, tools, s.index, s.content);
  }

  function view(s, kind, key, historical = false) {
    if (!live(s)) return;
    s.trail.push(s.view);
    if (s.trail.length > 16) s.trail.shift();
    s.view = { kind, q: "", offset: 0, history: historical || kind !== "graph", key };
    load(s);
  }

  async function load(s) {
    if (!live(s) || s.writing) return;
    const v = s.view;
    s.read?.abort();
    const read = (s.read = new AbortController());
    s.cursor = dialogueCursor;
    const graph = v.kind === "graph";
    s.query.value = v.q;
    s.select.value = v.kind;
    s.history.checked = v.history;
    s.historyLabel.hidden = graph || !!v.key;
    s.back.hidden = !s.trail.length;
    for (const [kind, b] of s.choices)
      b.setAttribute("aria-pressed", String(kind === v.kind));
    s.content.replaceChildren();
    s.index.replaceChildren();
    s.index.hidden = true;
    s.rebuild.disabled = true;
    notice(s, t("正在读取…", "Loading…"));
    const params = new URLSearchParams({ q: v.q });
    if (v.key) params.set("id", v.key.id);
    if (graph) {
      if (v.key) params.set("version", String(v.key.version));
      if (v.history) params.set("history", "true");
    } else {
      params.set("kind", v.kind);
      params.set("history", String(v.history));
      params.set("offset", String(v.offset));
      params.set("limit", String(pageSize));
    }
    try {
      const response = await request(
        s.base + "/long-term" + (graph ? "/graph" : "") + "?" + params,
        "GET",
        undefined,
        read.signal,
      );
      const data = await response.json();
      if (!live(s) || s.read !== read || read.signal.aborted) return;
      if (
        data.life !== s.life ||
        data.room !== s.room ||
        !integer(data.revision) ||
        (s.revision !== null && data.revision < s.revision)
      )
        invalid();
      s.revision = data.revision;
      if (s.mediaToken && s.mediaToken !== data.media_token) window.visualMemory.reset();
      if (s.mediaToken && s.mediaToken !== data.media_token) window.visualMemory.reset();
      s.mediaToken = data.media_token ?? null;
      if (graph) drawGraph(s, data);
      else {
        if (
          !integer(data.total) ||
          !Array.isArray(data.items) ||
          data.items.length > pageSize ||
          !data.index
        )
          invalid();
        for (const doc of data.items) {
          validate(s, doc);
          if (v.key && doc.record.key.id !== v.key.id) invalid();
        }
        drawIndex(s, data.index);
        drawList(s, data);
      }
    } catch (error) {
      if (s.read === read && !read.signal.aborted) failed(s, error);
    }
  }

  function drawIndex(s, index) {
    s.index.hidden = false;
    const counts = [
      ["records", t("记录", "Records")],
      ["pending", t("待索引", "Pending")],
      ["archived", t("冷存", "Archived")],
      ["unverified", t("待核实", "Unverified")],
      ["failed", t("失败", "Failed")],
    ];
    const headline = el(
      "summary",
      join([
        t("索引", "Index"),
        Object.keys(index.capacity?.issues ?? {}).length
          ? t("部分索引不可用", "Some indexes unavailable")
          : null,
        index.vector
          ? t("有向量", "Vectors available")
          : t("无向量", "No vectors"),
        ...counts
          .filter(([key]) => index[key] > 0 && key !== "records")
          .map(([key, title]) => title + " " + amount.format(index[key])),
      ]),
    );
    const stats = el("dl", undefined, "mem-meta");
    for (const [key, title] of counts)
      pair(
        stats,
        title,
        integer(index[key]) ? amount.format(index[key]) : unknown,
      );
    pair(stats, t("索引代次", "Index generation"), index.generation ?? unknown);
    const c = index.capacity;
    if (c) {
      const labels = {
        records: t("记录副本", "Record view"),
        fts: t("全文词项", "Full-text terms"),
        graph: t("图谱边", "Graph edges"),
        vectors: t("原始向量", "Original vectors"),
        chunks: t("向量分段", "Vector segments"),
      };
      for (const [field, label] of Object.entries(labels)) {
        const row = c[field];
        if (row && integer(row.rows) && integer(row.bytes))
          pair(stats, label, amount.format(row.rows) + " · " + amount.format(row.bytes) + " B");
      }
      pair(stats, t("全文单批上限", "Full-text batch limit"),
        amount.format(c.max_rows) + t(" 条或 ", " rows or ") + amount.format(c.max_bytes) + " B");
      if (c.partial)
        pair(stats, t("校验范围", "Verification"), t(
          "较大的分区仅汇总占用，实际读取时逐项校验。",
          "Large partitions show totals. Individual entries are checked when read.",
        ));
      const reasons = {
        missing: t("缺少数据", "Missing data"),
        corrupt: t("完整性校验失败", "Integrity check failed"),
        version: t("版本标识无效", "Invalid version"),
        oversize: t("单条记录超出上限", "Record too large"),
        unavailable: t("暂不可用", "Unavailable"),
      };
      for (const [area, reason] of Object.entries(c.issues ?? {}))
        pair(stats, labels[area] ?? t("向量索引", "Vector index"), reasons[reason] ?? unknown);
    }
    s.rebuild.disabled = false;
    s.index.append(headline, stats);
    if (c)
      s.index.append(el("p", t(
        "字节数仅统计本会话的内容，不含 SQLite 页面和日志。重建仅使用本机资料，原始向量损坏时跳过该项。",
        "Byte counts cover this chat’s payloads, excluding SQLite pages and logs. Local rebuilds skip damaged original vectors.",
      ), "small"));
    s.index.append(s.rebuild);
  }

  async function rebuild(s) {
    if (
      !live(s) ||
      s.writing ||
      !store.owner ||
      !canManageLife() ||
      !integer(s.revision)
    )
      return;
    s.writing = s.rebuild.disabled = true;
    notice(s, t("正在重建本地索引…", "Rebuilding the local index…"));
    try {
      const r = await request(
        s.base + "/long-term/rebuild",
        "POST",
        { life: s.life, revision: s.revision },
        s.guard.signal,
      );
      if (r.status !== 204) invalid();
      s.writing = false;
      await load(s);
    } catch (error) {
      failed(s, error);
    } finally {
      s.writing = false;
    }
  }

  function pair(list, term, value) {
    if (value != null && value !== "")
      list.append(el("dt", term), el("dd", String(value)));
  }
  function actor(id) {
    if (id === "operator/deployer") return t("部署者", "Deployer");
    return id?.startsWith("operator/") ? id.slice(9) : id;
  }
  const actionLabels = [
    ["Observed", t("观察到", "Observed")],
    ["Self-report", t("自述", "Self-report")],
    ["Reviewed correction", t("已核实更正", "Reviewed correction")],
    ["Decision recorded", t("已记录决定", "Decision recorded")],
    ["Chose to decline", t("选择拒绝", "Chose to decline")],
    ["Chose silence", t("保持沉默", "Chose silence")],
    ["Chose rest", t("选择休息", "Chose rest")],
    ["Chose to send", t("决定发送", "Chose to send")],
    ["Changed position", t("调整了立场", "Changed position")],
    ["Delivery failed", t("投递失败", "Delivery failed")],
    ["Delivery confirmed", t("确认送达", "Delivery confirmed")],
  ];
  function milestone(line) {
    for (const [prefix, localized] of actionLabels) {
      if (line === prefix) return localized;
      if (line.startsWith(prefix + " ")) {
        const part = line.slice(prefix.length + 1);
        let value = part;
        try {
          const quote = JSON.parse(part);
          if (typeof quote === "string") value = quote;
        } catch { /* A Rust debug string can include non-JSON escapes. */ }
        return join([localized, value]);
      }
    }
    return line;
  }
  function titleOf(doc) {
    const r = doc.record;
    if (r.status === "pending_review") return phases.pending_review;
    if (doc.origin.type === "picture") return origins.picture;
    if (doc.claim)
      return join([
        actor(doc.claim.subject) || t("人物未确认", "Unresolved person"),
        label(predicates, doc.claim.predicate),
      ]);
    if (["message", "decision", "receipt", "commitment"].includes(r.title))
      return label(origins, doc.origin.type);
    if (doc.origin.type === "review" && r.title.startsWith("Week of "))
      return join([t("周回顾", "Week of"), r.title.slice(8)]);
    if (doc.origin.type === "episode" && r.title === "Experience") return t("一段经历", "Experience");
    return r.title || label(categories, r.kind);
  }
  function bodyOf(doc) {
    if (doc.record.status === "pending_review") return "";
    const value = doc.record.body;
    if (doc.origin.type === "picture") return value.replace("\nCaption · ", t("\n配文 · ", "\nCaption · "));
    if (doc.group && ["episode", "review"].includes(doc.origin.type))
      return value.split("\n").map(milestone).join("\n");
    if (["decision", "unconfirmed"].includes(doc.origin.type))
      return label(outcomes, value);
    return value;
  }
  function chips(doc) {
    const r = doc.record;
    const line = el("div", undefined, "mem-tags");
    line.append(
      el("span", "v" + r.key.version),
      el(
        "span",
        label(phases, r.status),
        r.status === "disputed" ? "mem-dispute" : "",
      ),
    );
    if (r.status === "pending_review") return line;
    if (doc.lifecycle) line.append(el("span", label(phases, doc.lifecycle)));
    if (doc.shared) line.append(el("span", categories.shared));
    if (doc.commitment)
      line.append(el("span", label(commitments, doc.commitment)));
    return line;
  }
  function pager(offset, total, size, change) {
    const bar = el("div", undefined, "mem-pager");
    const back = button(t("上一页", "Previous"), () =>
      change(Math.max(0, offset - size)),
    );
    const next = button(t("下一页", "Next"), () => change(offset + size));
    back.disabled = offset === 0;
    next.disabled = offset + size >= total;
    const range = total
      ? amount.format(Math.min(offset + 1, total)) +
        "–" +
        amount.format(Math.min(offset + size, total)) +
        " / " +
        amount.format(total)
      : "0";
    bar.append(back, el("span", range, "small"), next);
    return bar;
  }
  function drawList(s, { items, total }) {
    const v = s.view;
    const title = v.key
      ? t("逐版本历史", "Version history")
      : categories[v.kind];
    notice(s, join([title, amount.format(total) + t(" 条", " records")]));
    if (!items.length)
      s.content.append(
        el(
          "p",
          t(
            "没有符合条件的可见记忆。请更换搜索词或筛选条件。",
            "No visible memories match. Try another search or filter.",
          ),
          "mem-empty",
        ),
      );
    const panes = el("div", undefined, "mem-browser");
    const list = el("div", undefined, "mem-list");
    const detail = el("section", undefined, "mem-detail");
    const cards = [];
    let day = "";
    function choose(i, focus) {
      cards.forEach((card, j) =>
        card.setAttribute("aria-pressed", String(i === j)),
      );
      const back = button(
        t("返回列表", "Back to list"),
        () => {
          panes.classList.remove("mem-show");
          cards[i].focus();
        },
        "mem-compact source-link",
      );
      const article = describe(s, items[i], true);
      detail.replaceChildren(back, article);
      if (focus) {
        panes.classList.add("mem-show");
        article.querySelector("h2").focus();
      }
    }
    for (const [i, doc] of items.entries()) {
      if (v.kind === "timeline") {
        const when = localTime(doc.record.known.from, calendar);
        if (when !== day) list.append(el("h3", (day = when), "mem-day"));
      }
      const card = button("", () => choose(i, true), "mem-card");
      const r = doc.record;
      card.append(
        el(
          "span",
          join([label(categories, r.kind), localTime(r.known.from)]),
          "small",
        ),
        el("strong", titleOf(doc)),
        el("span", bodyOf(doc), "mem-snippet"),
        chips(doc),
      );
      cards.push(card);
      list.append(card);
    }
    if (total > pageSize || v.offset > 0)
      list.append(
        pager(v.offset, total, pageSize, (offset) => {
          s.view = { ...v, offset };
          load(s);
          s.query.focus();
        }),
      );
    panes.append(list);
    if (items.length) {
      panes.append(detail);
      choose(
        Math.max(
          0,
          items.findIndex((doc) => keyEqual(doc.record.key, v.key)),
        ),
        false,
      );
    }
    s.content.append(panes);
  }

  function describe(s, doc, primary = false) {
    const r = doc.record;
    const article = el("article", undefined, "mem-record");
    const heading = el("h2", titleOf(doc));
    heading.tabIndex = -1;
    article.append(chips(doc), heading);
    if (r.status === "pending_review") {
      article.append(
        button(t("打开旧档核实", "Open archive verification"), () =>
          $("archive-review-open").click(),
        ),
      );
      return article;
    }
    article.append(el("p", bodyOf(doc), "mem-body"));
    const actions = el("div", undefined, "mem-actions");
    if (doc.catalog)
      actions.append(
        button(
          store.maintenance
            ? t("检修当前目录条目", "Edit current catalog item")
            : t("查看目录与修订", "View catalog history"),
          () => {
            if (live(s)) inspect(doc.catalog);
          },
        ),
      );
    if (s.view.key?.id !== r.key.id || s.view.kind === "graph")
      actions.append(
        button(t("版本历史", "Versions"), () => view(s, "", r.key)),
      );
    if (s.view.kind !== "graph")
      actions.append(
        button(t("在图谱中展开", "Explore graph"), () =>
          view(s, "graph", r.key, r.status === "superseded"),
        ),
      );
    if (doc.origin.type === "picture")
      actions.append(
        button(store.maintenance ? t("检修图文记忆", "Edit visual memory") : t("查看图文记忆", "Open visual memory"), () => {
          if (live(s)) window.visualMemory.open(r.evidence[0]?.event);
        }),
      );
    article.append(actions);
    const meta = el("dl", undefined, "mem-meta");
    pair(
      meta,
      t("类别", "Kind"),
      join([label(categories, r.kind), label(origins, doc.origin.type)]),
    );
    pair(meta, t("依据", "Provenance"), label(provenance, r.provenance));
    pair(meta, t("适用时间", "Applies"), period(r.valid));
    pair(meta, t("知晓时间", "Known"), period(r.known));
    pair(meta, t("接收顺序", "Receipt order"), amount.format(r.sequence));
    pair(meta, t("参与人", "Participants"), r.participants.map(actor).join(t("、", ", ")));
    pair(meta, t("涉及人物", "Subject"), actor(r.subject));
    pair(
      meta,
      t("主张人", "Claimant"),
      r.claimant === s.life ? lifeName() : actor(r.claimant),
    );
    if (doc.claim) {
      pair(
        meta,
        t("主张", "Claim"),
        join([
          label(predicates, doc.claim.predicate),
          doc.claim.positive ? t("肯定", "Affirmed") : t("否定", "Denied"),
        ]),
      );
      pair(meta, t("观察人", "Observer"), doc.claim.observer === s.life ? lifeName() : actor(doc.claim.observer));
    }
    if (integer(r.confidence))
      pair(
        meta,
        t("置信度", "Confidence"),
        amount.format(r.confidence / 100) + "%",
      );
    article.append(meta);
    if (doc.claim?.conflicts?.length) {
      const disputes = el("div", undefined, "mem-conflicts");
      disputes.append(el("strong", t("冲突主张", "Conflicting claims")));
      for (const ref of doc.claim.conflicts) {
        const entry = store.items.find((item) => item.id === ref.id);
        const summary = join([
          entry?.label,
          "v" + ref.version,
          t("第 ", "Part ") + (ref.part + 1) + t(" 条", ""),
        ]);
        disputes.append(
          entry
            ? button(
                summary,
                () => {
                  if (live(s)) inspect(entry.id);
                },
                "source-link",
              )
            : el("span", summary),
        );
      }
      article.append(disputes);
    }
    if (r.parents.length) {
      const parents = el("details");
      parents.append(
        el(
          "summary",
          t("关联记录", "Related records") + " · " + r.parents.length,
        ),
      );
      for (const [i, key] of r.parents.entries())
        parents.append(
          button(
            t("记录 ", "Record ") + (i + 1) + " · v" + key.version,
            () => view(s, "", key),
            "source-link",
          ),
        );
      article.append(parents);
    }
    article.append(evidence(s, r));
    if (primary && canErase(s, doc)) article.append(eraseControls(s, doc));
    return article;
  }

  function evidence(s, r) {
    const details = el("details", undefined, "mem-evidence");
    const entries = el("div");
    details.append(
      el("summary", t("查看证据", "Evidence") + " · " + r.evidence.length),
      entries,
    );
    details.ontoggle = () => {
      if (!details.open) {
        entries.replaceChildren();
        return;
      }
      if (!live(s)) return;
      entries.replaceChildren(
        ...r.evidence.map((e) => {
          const item = el("div", undefined, "mem-source");
          item.append(
            el(
              "strong",
              join([label(directions, e.direction), "v" + e.revision]),
            ),
            el("code", e.event),
          );
          if (e.span)
            item.append(
              el(
                "span",
                t("原文字节范围 ", "Source byte span ") + e.span.join("–"),
                "small",
              ),
            );
          if (e.media_sha256)
            item.append(el("code", "SHA-256 · " + e.media_sha256));
          if (keyValid(e.amendment))
            item.append(
              button(
                t("查看修订", "View amendment") + " · v" + e.amendment.version,
                () => view(s, "", e.amendment),
                "source-link",
              ),
            );
          if (e.direction === "import")
            item.append(
              button(
                t("查看旧档", "Open archived material"),
                () => $("archive-review-open").click(),
                "source-link",
              ),
            );
          return item;
        }),
      );
      readSources(s, details, entries, r.evidence);
    };
    return details;
  }

  async function readSources(s, details, entries, sources) {
    const read = s.read;
    const first = entries.children[0];
    const before = dialogueCursor;
    try {
      const response = await request(
        s.base + "/messages?after=",
        "GET",
        undefined,
        read.signal,
      );
      const data = await response.json();
      if (
        !live(s) ||
        read !== s.read ||
        !details.open ||
        !details.isConnected ||
        first !== entries.children[0]
      )
        return;
      if (before !== dialogueCursor || s.cursor !== dialogueCursor)
        return refresh(s);
      if (!acceptDialogue(data) || !live(s)) return;
      renderTimeline();
      if (s.cursor !== dialogueCursor) return refresh(s);
      sources.forEach((e, i) => {
        const outgoing = e.direction === "delivery";
        const line = data.messages.find(
          (m) =>
            m.event === e.event &&
            m.from_subject === outgoing &&
            !m.quote_unavailable &&
            sameScope(m.scope, s.scope),
        );
        if (!line) return;
        const part = entries.children[i];
        if (line.text) part.append(el("blockquote", line.text, "mem-body"));
        part.append(
          button(
            t("定位原消息", "Go to original message"),
            () => {
              if (live(s) && !focusChatMessage(e.event, outgoing))
                notice(s, unavailable, true);
            },
            "source-link",
          ),
        );
      });
    } catch (error) {
      if (read === s.read && !read.signal.aborted) failed(s, error);
    }
  }

  function canErase(s, doc) {
    const r = doc.record;
    return (
      live(s) &&
      store.owner &&
      canManageLife() &&
      s.maintenance?.branch &&
      s.maintenance.expires_at > Date.now() &&
      ["current", "disputed"].includes(r.status) &&
      r.known.until == null &&
      !["decision", "receipt", "delivered", "unconfirmed", "review", "episode"].includes(
        doc.origin.type,
      ) &&
      !r.evidence.some((e) => ["decision", "delivery", "revision"].includes(e.direction)) &&
      new Set(r.evidence.map((e) => e.event)).size === 1
    );
  }
  function eraseControls(s, doc) {
    const revision = s.revision;
    const guard = el("details", undefined, "mem-erase");
    const form = el("form");
    const warning = t(
      "将永久擦除这条来源事件及其关联记忆、索引和摘要。此操作无法撤销。外部备份需另行处理。",
      "This permanently erases the source event and its related memories, indexes and summaries. This cannot be undone. External backups must be handled separately.",
    );
    guard.append(el("summary", t("擦除来源", "Erase source")), form);
    const name = el("input");
    const reason = el("textarea");
    const namelabel = el(
      "label",
      t("输入当前主体名 ", "Type the current Life name ") + lifeName(),
    );
    const why = el("label", t("擦除理由", "Reason for erasure"));
    for (const field of [name, reason]) {
      field.required = true;
      field.autocomplete = "off";
    }
    reason.maxLength = 512;
    reason.rows = 2;
    namelabel.append(name);
    why.append(reason);
    const submit = el(
      "button",
      t("确认永久擦除", "Permanently erase"),
      "mem-confirm",
    );
    submit.type = "submit";
    submit.disabled = true;
    const ready = () =>
      canErase(s, doc) &&
      s.revision === revision &&
      !s.writing &&
      !store.busy &&
      !sendsInProgress() &&
      name.value === lifeName() &&
      name.value.length > 0 &&
      reason.value.trim().length > 0;
    form.oninput = () => {
      submit.disabled = !ready();
    };
    guard.ontoggle = () => {
      if (!guard.open) {
        form.reset();
        submit.disabled = true;
      }
    };
    form.append(
      el("p", warning),
      el("code", doc.record.evidence[0].event),
      namelabel,
      why,
      submit,
    );
    form.onsubmit = async (e) => {
      e.preventDefault();
      if (!ready() || !guard.open || !form.isConnected) return;
      const r = doc.record;
      const body = {
        life: s.life,
        revision,
        id: r.key.id,
        version: r.key.version,
        event: r.evidence[0].event,
        confirm_name: name.value,
        reason: reason.value.trim(),
      };
      s.writing = submit.disabled = true;
      try {
        const response = await request(
          s.base + "/long-term/erase",
          "POST",
          body,
        );
        if (response.status !== 204) invalid();
        if (
          s.life === $("life-id").textContent &&
          s.operator === $("operator").textContent
        ) {
          await afterErasure(s, body.event);
        }
      } catch (error) {
        failed(s, error);
      } finally {
        s.writing = false;
      }
    };
    return guard;
  }

  // Drop every open view of the old head before awaiting the replacement.
  // Leave the operator's unsubmitted text and attachments in the composer.
  async function afterErasure(s, event) {
    const draft = roomDrafts.get(s.room);
    if (draft?.quote?.target?.event === event) {
      draft.quote = null;
      draft.retry = null;
    }
    const submissions = submittedChats.get(sendScope(s.room));
    if (submissions) {
      for (const [id, entry] of submissions) {
        if (entry.replyTo?.event === event) submissions.delete(id);
      }
    }
    if (store.room !== s.room) return;
    reset();
    dialogueRead++;
    dialogueCursor = null;
    store.dialogueVersion = null;
    pending = null;
    repair = null;
    bindingFetch++;
    reviewDraft = null;
    clearSources();
    clearFinder();
    for (const dialog of document.querySelectorAll("dialog[open]"))
      dialog.close();
    window.turnTrace.reset();
    window.visualMemory.reset();
    window.chatThreads.close();
    window.chatThreads.clear();
    store.items = [];
    store.messages = [];
    $("search").value = "";
    for (const id of [
      "timeline",
      "library-list",
      "detail-body",
      "recent-items",
      "counts",
      "repair-diff",
      "archive-review-list",
      "archive-review-item",
      "social-list",
      "reflect-list",
      "reflect-sources",
      "probe-output",
      "binding-evidence",
      "binding-projection",
      "binding-prompts",
      "binding-actions",
    ])
      replace(id);
    try {
      await reload();
      if (store.room === s.room && s.life === $("life-id").textContent)
        status(
          t("已擦除来源和关联记忆。", "Source and related memories erased."),
        );
    } catch {
      if (store.room === s.room && s.life === $("life-id").textContent)
        status(
          t(
            "已擦除来源。重新读取会话失败，请刷新。",
            "Source erased. Refresh to reload this chat.",
          ),
        );
    }
  }

  // Show one neighborhood at a time. Every edge in the drawing has a
  // keyboard-readable counterpart with its original direction and evidence.
  function svg(tag, attrs = {}, value) {
    const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
    if (value !== undefined) node.textContent = value;
    return node;
  }
  function shortName(name) {
    let line = "",
      units = 0;
    for (const c of name) {
      units += c.codePointAt(0) > 255 ? 2 : 1;
      if (units > 14) return line + "…";
      line += c;
    }
    return line;
  }
  function neighborhood(center, edges, nodes, select) {
    const height = Math.max(142, edges.length * 68 + 12);
    const canvas = svg("svg", {
      viewBox: "0 0 374 " + height,
      role: "group",
      class: "mem-map",
      "aria-label": t("相邻节点", "Adjacent nodes"),
    });
    const marker = svg("marker", {
      id: "mem-arrow",
      viewBox: "0 0 10 10",
      refX: 9,
      refY: 5,
      markerWidth: 6,
      markerHeight: 6,
      orient: "auto-start-reverse",
    });
    marker.append(svg("path", { d: "M0 0 L10 5 L0 10Z" }));
    const defs = svg("defs");
    defs.append(marker);
    canvas.append(defs);
    const y = height / 2;
    function drawNode(node, x, y, primary) {
      const group = svg("g", {
        transform: "translate(" + x + " " + y + ")",
        class: primary ? "mem-hub" : "mem-neighbor",
        role: "button",
        tabindex: 0,
        "aria-label": node.label,
      });
      group.append(
        svg("title", {}, node.label),
        svg("rect", { y: -24, width: 138, height: 48, rx: 9 }),
        svg("text", { x: 69, y: -5 }, shortName(node.label)),
        svg(
          "text",
          { x: 69, y: 13, class: "mem-node-kind" },
          label(entities, node.kind),
        ),
      );
      group.addEventListener("click", () => select(node));
      group.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          select(node);
        }
      });
      canvas.append(group);
    }
    for (const [i, edge] of edges.entries()) {
      const outward = edge.from === center.id;
      const end = ((i + 0.5) * (height - 12)) / edges.length + 6;
      const connector = svg("path", {
        d: "M146 " + y + " C190 " + y + " 184 " + end + " 228 " + end,
        class: "mem-wire",
      });
      if (edge.directed)
        connector.setAttribute(
          outward ? "marker-end" : "marker-start",
          "url(#mem-arrow)",
        );
      connector.append(svg("title", {}, label(relations, edge.relation)));
      canvas.append(connector);
      drawNode(nodes.get(outward ? edge.to : edge.from), 230, end, false);
    }
    drawNode(center, 6, y, true);
    return canvas;
  }

  function drawGraph(s, data) {
    if (!Array.isArray(data.nodes) || !Array.isArray(data.edges)) invalid();
    const nodes = new Map();
    for (const node of data.nodes) {
      if (
        !text(node.id) ||
        nodes.has(node.id) ||
        !text(node.label) ||
        !text(node.kind) ||
        (node.key != null && !keyValid(node.key))
      )
        invalid();
      if (node.kind === "person") node.label = actor(node.label);
      if (node.kind === "life") node.label = lifeName();
      if (node.kind === "claim" && Object.hasOwn(predicates, node.label)) node.label = predicates[node.label];
      if (!node.key && ["Goal", "Commitment", "Review", "Episode", "Conversation"].includes(node.label)
          && ["goal", "commitment", "reflection", "episode", "conversation"].includes(node.kind)) node.label = entities[node.kind];
      nodes.set(node.id, node);
    }
    const adjacent = new Map([...nodes.keys()].map((id) => [id, []]));
    for (const edge of data.edges) {
      if (
        !nodes.has(edge.from) ||
        !nodes.has(edge.to) ||
        typeof edge.directed !== "boolean"
      )
        invalid();
      validate(s, edge.record);
      if (edge.record.record.status === "pending_review") invalid();
      for (const id of [edge.from, edge.to]) {
        const node = nodes.get(id);
        if (!keyEqual(node.key, edge.record.record.key)) continue;
        const doc = edge.record;
        node.label = doc.claim ? join([label(predicates, doc.claim.predicate), doc.record.body])
          : doc.origin.type === "decision" ? bodyOf(doc)
          : ["message", "picture"].includes(doc.origin.type) ? doc.record.body.slice(0, 48)
          : titleOf(doc);
      }
      adjacent.get(edge.from).push(edge);
      if (edge.to !== edge.from) adjacent.get(edge.to).push(edge);
    }
    notice(
      s,
      t("节点 ", "Nodes ") +
        amount.format(nodes.size) +
        " · " +
        t("关系 ", "Links ") +
        amount.format(data.edges.length),
    );
    if (!nodes.size) {
      s.content.append(
        el(
          "p",
          t("没有符合条件的可见关系。", "No visible links match this search."),
          "mem-empty",
        ),
      );
      return;
    }
    const panes = el("div", undefined, "mem-graph");
    const drawing = el("section", undefined, "mem-drawing");
    const list = el("section", undefined, "mem-relations");
    panes.append(drawing, list);
    s.content.append(panes);
    const chosen = el("select");
    chosen.setAttribute("aria-label", t("展开节点", "Explore a node"));
    for (const node of nodes.values()) {
      const option = el(
        "option",
        join([label(entities, node.kind), node.label]),
      );
      option.value = node.id;
      chosen.append(option);
    }
    const start =
      data.nodes.find((n) => keyEqual(s.view.key, n.key)) ||
      data.nodes.reduce((a, b) =>
        adjacent.get(a.id).length >= adjacent.get(b.id).length ? a : b,
      );
    function show(center, offset = 0, focus = true) {
      if (!live(s)) return;
      const all = adjacent.get(center.id);
      const slice = all.slice(offset, offset + 6);
      chosen.value = center.id;
      drawing.replaceChildren(chosen, el("h2", center.label));
      const go = (node) => {
        if (node.id !== center.id) show(node);
        else if (keyValid(node.key)) view(s, "graph", node.key);
        else chosen.focus();
      };
      if (slice.length) {
        const neighbors = new Set();
        const unique = slice.filter((edge) => {
          const id = center.id === edge.from ? edge.to : edge.from;
          if (neighbors.has(id)) return false;
          neighbors.add(id);
          return true;
        });
        drawing.append(neighborhood(center, unique, nodes, go));
      }
      if (keyValid(center.key)) {
        const actions = el("div", undefined, "mem-actions");
        actions.append(
          button(t("查看记忆", "Open memory"), () => view(s, "", center.key)),
        );
        if (!keyEqual(center.key, s.view.key))
          actions.append(
            button(t("继续展开", "Expand links"), () => go(center)),
          );
        drawing.append(actions);
      }
      if (all.length > 6)
        drawing.append(pager(offset, all.length, 6, (n) => show(center, n)));
      list.replaceChildren(
        el("h2", t("关联证据", "Link evidence") + " · " + all.length),
      );
      if (!slice.length)
        list.append(
          el(
            "p",
            t("当前节点没有可见关系。", "This node has no visible links."),
            "small",
          ),
        );
      for (const edge of slice) {
        const from = nodes.get(edge.from),
          to = nodes.get(edge.to);
        const box = el("details", undefined, "mem-edge");
        const summary = el("summary");
        const arrow = edge.directed ? " → " : " ↔ ";
        const proof = edge.record.record;
        summary.append(
          el("strong", from.label + arrow + to.label),
          el(
            "span",
            join([
              label(relations, edge.relation),
              label(phases, proof.status),
              localTime(proof.known.from),
            ]),
            "small",
          ),
        );
        const other = from.id === center.id ? to : from;
        box.append(
          summary,
          button(
            t("展开节点", "Explore node") + " · " + other.label,
            () => show(other),
            "source-link",
          ),
          describe(s, edge.record),
        );
        list.append(box);
      }
      if (focus) chosen.focus();
    }
    chosen.onchange = () => show(nodes.get(chosen.value));
    show(start, 0, false);
  }

  $("learning-settings-library").addEventListener("click", () => {
    if (location.hash === route) catalogPage.click();
  });
  document.addEventListener("aionema-session-ended", reset);
  document.addEventListener("visibilitychange", () =>
    document.hidden ? reset() : sync(),
  );
  window.addEventListener("pagehide", reset);
  window.addEventListener("pageshow", sync);
  return { sync, reset };
})();
