"use strict";
const $ = (id) => document.getElementById(id);
const types = {
  expression: uiText("表达", "Expressions"),
  jargon: uiText("黑话", "Slang"),
  sticker: uiText("表情包", "Stickers"),
  person: uiText("人物画像", "People"),
  memory: uiText("记忆", "Memories"),
};
const initiativeKinds = {
  follow_up: uiText("到期跟进", "Scheduled follow-up"),
  opening: uiText("自主开场", "Proactive opening"),
  commitment: uiText("约定跟进", "Commitment follow-up"),
};
const catalogBasisLabels = {
  inherited: uiText("旧档资料", "Imported material"),
  continued: uiText("旧主体历史", "Previous Life history"),
  observation: uiText("观察", "Observation"),
  self_report: uiText("自述", "Self-report"),
  inference: uiText("模型归纳", "Model inference"),
  third_party_claim: uiText("第三方主张", "Third-party claim"),
  research_edit: uiText("研究修订", "Research edit"),
};
const store = {
  room: null,
  rooms: [],
  profiles: { items: [], global_model: null, global_version: 0 },
  items: [],
  messages: [],
  dialogueVersion: null,
  view: "chat",
  busy: false,
  burstWaitMs: 0,
  request: 0,
  research: null,
  maintenance: null,
  systemPromptsCustom: false,
  continuity: null,
  owner: false,
  dailyReady: false,
};
// Carry this tab's view and unsent composer through the language reload.
// Consume the handoff immediately, before asking who owns the session.
let resumeView = history.state?.aionemaLocale;
if (resumeView) history.replaceState(null, "");
let dialogueRead = 0;
let dialogueCursor = null;
let dialogueRevision = -1;
let refreshingChat = false;
let catalogRead = 0;
let catalogRevision = null;
let catalogPending = false;

window.prepareLocaleChange = () => {
  const draft = $("message").value;
  const file = $("attachment").files[0];
  const quote = window.chatThreads.draft();
  history.replaceState({
    aionemaLocale: {
      at: Date.now(), view: store.view, room: store.room,
      version: store.rooms.find((room) => room.id === store.room)?.version,
      source: window.sourceAccess?.selected(),
      life: $("life-id").textContent, operator: $("operator").textContent,
      draft, file, quote,
      submitted: submittedHandoff(),
    },
  }, "");
};
function resumeAfterSwitch() {
  const saved = resumeView;
  resumeView = null;
  if (!saved || Date.now() - saved.at > 60000 ||
      saved.life !== $("life-id").textContent || saved.operator !== $("operator").textContent)
    return;
  if (["chat","library","models","platforms","source-access","plugins","continuity","preferences","life-archive","logs","chat-options"].includes(saved.view))
    store.view = saved.view;
  if (store.view === "source-access") store.restoredSource = saved.source;
  if (!store.continuity) restoreSubmitted(saved);
  if (store.room && store.room === saved.room && !store.continuity) return saved;
}
function restoreComposer(saved) {
  if (!saved || !window.chatThreads.canCompose() ||
      saved.version !== store.rooms.find((room) => room.id === store.room)?.version ||
      saved.life !== $("life-id").textContent || saved.room !== store.room ||
      saved.operator !== $("operator").textContent) return;
  $("message").value = saved.draft;
  if (saved.file instanceof File) {
    const files = new DataTransfer();
    files.items.add(saved.file);
    $("attachment").files = files.files;
    $("attachment").onchange();
  }
  window.chatThreads.restore(saved.quote);
}
function resetComposer(keepDialogue = false) {
  if (!keepDialogue) {
    dialogueCursor = null;
    dialogueRevision = -1;
    store.dialogueVersion = null;
    store.burstWaitMs = 0;
  }
  $("message").value = "";
  clearFile();
  window.chatThreads.close();
  window.chatThreads.clear();
  renderSendResults();
}
function lifeLabel() {
  return lifeName() + " · LifeId " + $("life-id").textContent.slice(0, 8);
}
function lifeName() {
  return $("life-name").textContent;
}
function lifeScope() {
  return lifeLabel() + uiText(" · 所有现有和未来会话", " · All current and future chats");
}
let editExpiry;
function editorSession() { return store.maintenance || store.research; }
function clearEditorSession() {
  clearTimeout(editExpiry);
  store.maintenance = store.research = null;
  document.dispatchEvent(new Event("aionema-inspection-reset"));
}
function canManageLife() {
  return store.dailyReady && store.lifecycle === "active" &&
    !store.research && !store.continuity && !$("workspace").hidden;
}
function canSend(room) {
  return room?.mode === "active" && room.can_send === true && !room.updatingAccess;
}
function sourceModeLabel(mode) {
  return Array.from($("room-form").elements.mode.options).find((o) => o.value === mode)?.textContent;
}
function sourceModeNote(mode, platform) {
  if (mode === "receive_only") return platform === "console"
    ? uiText("此模式下管理台输入框不可用。本机聊天没有平台消息入口。", "This mode disables the composer. Local chats have no incoming platform messages.")
    : uiText("只保留获准的原文和附件，暂停规划、学习、插件和发言。", "Keep only authorized messages and attachments. Planning, learning, plugins and replies are paused.");
  if (mode === "disabled") return uiText(
    "管理员仍可查阅历史。撤回和已交接消息的回执照常处理。",
    "Admins can still read chat history. Withdrawals and receipts for messages already handed off are still processed.",
  );
  return uiText(
    "按主体设置处理新消息。外部模型规划可能产生费用，包括未被提及的群消息。",
    "New messages follow this Life’s settings. External planning can incur charges, even without a mention.",
  );
}
function selectedModel() {
  return store.profiles.global_model ?? null;
}
// A role save can finish before the model workspace reloads its directory.
// Keep the current draft and change the composer as soon as the pin is known.
function acceptProfiles(profiles) {
  if (profiles.global_version < store.profiles.global_version) return;
  const wasBound = !!selectedModel();
  store.profiles = profiles;
  const room = store.rooms.find((entry) => entry.id === store.room);
  if (!room || !store.dailyReady || store.continuity) return;
  renderChatAccess(room);
  if (wasBound !== !!selectedModel()) renderTimeline();
}
function el(tag, text, cls) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (cls) node.className = cls;
  return node;
}
function button(text, fn, cls) {
  const b = el("button", text, cls);
  b.type = "button";
  b.addEventListener("click", fn);
  return b;
}
function replace(id, ...nodes) {
  $(id).replaceChildren(...nodes);
}
function status(text) {
  delete $("status").dataset.decision;
  $("status").textContent = text;
  $("status").hidden = !text;
}
let setupSession = null;
const nameError = "请输入 1 至 64 个字符的名字，不能包含控制字符。";
function setupNotice(text, error = false) {
  $("setup-notice").textContent = text;
  $("setup-notice").classList.toggle("feedback", error);
}
function setupBusy(busy) {
  $("setup-name").readOnly = busy;
  $("setup-persona").disabled = busy || !!setupSession?.importing;
  for (const id of ["setup-create", "setup-refresh", "setup-logout", "login-appearance", "setup-blank", "setup-maibot", "birth-file"])
    $(id).disabled = busy;
  $("setup-form").setAttribute("aria-busy", String(busy));
  if (!busy && setupSession?.importing && !setupSession.review) $("setup-create").disabled = true;
}
function resetSetupName() {
  $("setup-name").value = "";
  $("setup-name").removeAttribute("aria-invalid");
  $("setup-count").textContent = "0 / 64";
}
function clearBirthReview(session, keepFile = false) {
  if (session) {
    clearTimeout(session.timer);
    session.review = null;
    session.abort?.abort();
    session.abort = null;
  }
  if (!keepFile) $("birth-file").value = "";
  $("birth-cancel").hidden = true;
  replace("birth-summary");
}

function renderBirthMethod() {
  const session = setupSession;
  if (!session) return;
  const importing = session.importing;
  $("setup-blank").setAttribute("aria-pressed", String(!importing));
  $("setup-maibot").setAttribute("aria-pressed", String(importing));
  $("birth-import").hidden = !importing;
  $("setup-persona").hidden = importing;
  $("setup-persona").disabled = importing || $("setup-name").readOnly;
  $("setup-intro").textContent = importing
    ? uiText("沿用备份中的人设。创建后可在「生命档案」里调整。", "Keep the persona from your backup. You can edit it later in Life archive.")
    : uiText("只填名字就能开始。以后可在「生命档案」里完善人设。", "A name is enough to get started. You can add details later in Life archive.");
  $("setup-title").textContent = importing
    ? uiText("从 MaiBot 创建主体", "Start from a MaiBot backup")
    : uiText("给新主体起个名字", "Name your Life");
  $("setup-label").textContent = importing
    ? uiText("确认导入并创建", "Import and create Life")
    : uiText("创建主体", "Create Life");
  $("setup-create").disabled = !!session.abort || (importing && !session.review);
  const review = session.review;
  replace("birth-summary");
  if (!review) return;
  const items = el("dl");
  for (const [label, value] of [
    ["MaiBot", review.maibot_version || uiText("版本未知", "Unknown version")],
    [uiText("人设", "Persona"), review.persona ? uiText("使用当前人设", "Selected persona") : uiText("未提供", "Not included")],
    [uiText("本地会话", "Local chats"), uiText(review.groups + " 个群聊 · " + review.direct + " 个私聊", review.groups + " groups · " + review.direct + " direct")],
    [uiText("另存人设", "Saved personas"), review.saved_personas],
    [uiText("图片原件", "Original photos"), review.images],
    [uiText("表情包原件", "Original stickers"), review.stickers],
    [uiText("仅缩略图", "Previews only"), review.thumbnails],
    [uiText("仅保留描述", "Descriptions only"), review.descriptions_only],
    [uiText("仅有媒体记录", "Metadata only"), review.metadata_only],
    [uiText("可用资料", "Usable entries"), review.imported],
    [uiText("人格共用资料", "Life-wide entries"), review.life_knowledge],
    [uiText("仅存档", "Archived"), review.archived],
    [uiText("跳过", "Skipped"), Object.entries(review.skipped_by_category)
      .map(([k, n]) => archiveKind(k) + " " + n.toLocaleString(uiLocale())).join(" · ") || "0"],
  ]) items.append(el("dt", label), el("dd", String(value)));
  for (const [kind,label] of [
    ["legacy-jargon", uiText("黑话释义", "Slang definitions")],
    ["legacy-jargon-candidate", uiText("待释义词条", "Terms awaiting interpretation")],
    ["legacy-expression", uiText("表达方式", "Expressions")],
    ["legacy-person", uiText("账号资料", "Account records")],
    ["legacy-individual", uiText("人物画像", "Profiles")],
  ]) {
    const n = review.imported_by_category?.[kind];
    if (n) items.append(el("dt",label),el("dd",n.toLocaleString(uiLocale())));
  }
  const archiveReasons = {
    already_archived: uiText("原库已归档", "Archived in source"),
    not_jargon: uiText("原库标记为非黑话", "Not slang in source"),
    duplicate_learning: uiText("重复资料", "Duplicate entries"),
    source_only: uiText("原始资料", "Source records"),
  };
  for (const [reason,n] of Object.entries(review.archived_by_reason || {})) {
    items.append(el("dt",archiveReasons[reason] || reason), el("dd",String(n)));
  }
  const reasons = {
    duplicate_source_message: uiText("重复消息", "Duplicate messages"),
    upstream_chat_migration_copy: uiText("原平台的迁移副本", "Source migration copies"),
    conflicting_session_route: uiText("消息与会话归属冲突", "Conflicting message and chat identifiers"),
    missing_or_ambiguous_session: uiText("无法确认消息属于哪个会话", "Missing or ambiguous source chat"),
    unresolved_contributing_session: uiText("找不到来源会话", "Unknown contributing chat"),
    audience_mismatch: uiText("会话类型不符", "Chat type mismatch"),
    not_selected: uiText("未选择", "Excluded by selection"),
    unresolved_source_reference: uiText("来源冲突或重复", "Conflicting or duplicate source"),
    missing_or_excluded_evidence: uiText("来源记录缺失", "Missing source records"),
    unknown_source_scope: uiText("没有会话编号", "No chat ID"),
    multiple_source_scopes: uiText("会话归属冲突", "Conflicting chat mappings"),
    unmapped_source: uiText("未找到目标会话", "Missing destination"),
    conflict_or_duplicate: uiText("冲突或重复", "Conflict or duplicate"),
  };
  for (const [reason,n] of Object.entries(review.skipped_by_reason || {})) {
    items.append(el("dt",reasons[reason] || reason), el("dd",String(n)));
  }
  if (review.messages_total) items.append(
    el("dt", uiText("可用于回答的消息", "Messages available for replies")),
    el("dd", review.messages_imported.toLocaleString(uiLocale())),
    el("dt", uiText("检查消息", "Messages checked")),
    el("dd", review.messages_scanned.toLocaleString(uiLocale()) + " / " + review.messages_total.toLocaleString(uiLocale())),
  );
  if (review.media_skipped) items.append(
    el("dt", uiText("未导入媒体", "Media omitted")), el("dd", String(review.media_skipped)),
  );
  if (review.large_originals) items.append(
    el("dt", uiText("大图原件", "Large originals")),
    el("dd", uiText("按需下载 ", "Download on demand · ") + review.large_originals),
  );
  const note = el("p", uiText(
    "聊天记录保留在原会话。跨会话资料和全局资料归入工作室，可由同一人格按需回忆。平台账号和插件需重新设置。",
    "Chat history stays in the original conversations. Shared entries live in the studio for recall across chats. Set up accounts and plugins separately."
  ));
  const validity = el("p", uiText("请在 ", "Confirm by ") +
    new Date(review.expires_at).toLocaleTimeString(uiLocale()) + uiText(" 前确认。", "."));
  if (review.media_library) note.append(" ", uiText(
    "图片和表情包单独保存在本机媒体库。", "Images and stickers stay in a separate local media library.",
  ));
  $("birth-summary").append(items, note, validity);
}

async function changeBirthMethod(importing) {
  const s = setupSession;
  if (!s?.owner || s.importing === importing || $("setup-refresh").disabled) return;
  const last = s.review?.ticket;
  clearBirthReview(s);
  s.importing = importing;
  if (s.suggested && $("setup-name").value === s.suggested) resetSetupName();
  s.suggested = null;
  setupNotice("");
  renderBirthMethod();
  $(importing ? "birth-file" : "setup-name").focus();
  if (last) {
    try { await api("/api/setup/maibot/cancel", "POST", { ticket: last }); }
    catch (e) { if (setupSession === s && e.status !== 409) setupNotice(e.message, true); }
  }
}

$("setup-blank").onclick = () => changeBirthMethod(false);
$("setup-maibot").onclick = () => changeBirthMethod(true);
$("birth-cancel").onclick = () => {
  if (!setupSession?.abort) return;
  clearBirthReview(setupSession);
  setupBusy(false);
  renderBirthMethod();
  setupNotice(uiText("已取消检查。", "Backup check canceled."));
  $("birth-file").focus();
};
$("birth-file").onchange = async () => {
  const file = $("birth-file").files[0], s = setupSession;
  if (!s?.owner || !s.importing || !file) return;
  const last = s.review?.ticket;
  if (s.suggested && $("setup-name").value === s.suggested) resetSetupName();
  s.suggested = null;
  clearBirthReview(s, true);
  const controller = new AbortController();
  s.abort = controller;
  $("birth-cancel").hidden = false;
  const active = () => s === setupSession && s.abort === controller;
  setupBusy(true);
  setupNotice(uiText("正在核对本地备份…", "Checking the backup…"));
  try {
    if (last) await api("/api/setup/maibot/cancel","POST",{ticket:last}).catch(()=>{});
    if (!active()) return;
    if (!/\.zip$/i.test(file.name) || !file.size)
      throw new Error(uiText("请选择 MaiBot ZIP 备份。", "Select a MaiBot ZIP backup."));
    const review = await trackImport("birth", "/api/setup/maibot/inspect", file, controller.signal);
    if (!active()) return;
    if (!review.ticket || !Number.isSafeInteger(review.expires_at))
      throw new Error(uiText("无法读取预检结果。", "Couldn’t read the backup review."));
    s.review = review;
    if (review.suggested_name && !$("setup-name").value.trim()) {
      s.suggested = review.suggested_name;
      $("setup-name").value = s.suggested;
      $("setup-name").dispatchEvent(new Event("input"));
    }
    s.timer = setTimeout(() => {
      if (s !== setupSession || s.review !== review) return;
      clearBirthReview(s);
      renderBirthMethod();
      setupNotice(uiText("预检已过期，请重新选择备份。", "This review expired. Select the backup again."), true);
    }, Math.max(0, review.expires_at - Date.now()));
    setupNotice(uiText("请核对资料和主体名称。", "Review the records and the name."));
  } catch (e) {
    if (active() && e.status === 409) return initialize();
    if (active()) {
      $("birth-file").value = "";
      setupNotice(e.message, true);
    }
  } finally {
    if (active()) {
      s.abort = null;
      $("birth-cancel").hidden = true;
      setupBusy(false);
      renderBirthMethod();
      if (s.review) $("setup-name").focus();
    }
  }
};
function clearSetup() {
  window.lifePersona.resetSetup();
  clearBirthReview(setupSession);
  setupSession = null;
  $("birth-import").hidden = true;
  setupBusy(false);
  resetSetupName();
  setupNotice("");
  $("setup-view").hidden = $("setup-form").hidden = true;
  $("setup-wait").hidden = $("setup-created").hidden = true;
  $("login-form").hidden = false;
}
function entrySkip() {
  if (passwordEdit?.first) {
    $("skip").href = "#new-password";
    $("skip").textContent = uiText("跳到密码设置", "Skip to password setup");
    return;
  }
  $("skip").href = setupSession
    ? ($("setup-form").hidden ? "#setup-refresh" : "#setup-name")
    : "#login-name";
  $("skip").textContent = setupSession
    ? uiText("跳到首次设置", "Skip to initial setup")
    : uiText("跳到登录表单", "Skip to sign-in");
}
function showSetup(owner) {
  if (!$("workspace").hidden) loginView();
  resumeView = null;
  clearSetup();
  setupSession = { owner, importing: false };
  renderBirthMethod();
  $("token").value = "";
  $("login-error").textContent = "";
  $("login-form").hidden = true;
  $("login-view").hidden = $("setup-view").hidden = false;
  $("setup-form").hidden = !owner;
  $("setup-wait").hidden = owner;
  entrySkip();
  $(owner ? "setup-name" : "setup-wait").focus();
}
document.addEventListener("aionema-entry-locale", () => {
  passwordLabels();
  checkPasswordRules();
  $("password-error").textContent = "";
  $("login-notice").hidden = true;
  entrySkip();
  if (setupSession) {
    renderBirthMethod();
    const invalid = $("setup-name").hasAttribute("aria-invalid");
    setupNotice(invalid ? uiError(nameError) : "", invalid);
  }
});
window.addEventListener("pagehide", () => {
  $("token").value = "";
  if (passwordEdit?.first) $("login-form").hidden = false;
  closePassword();
  if (!$("login-view").hidden) entrySkip();
  window.lifePersona.resetSetup();
  resetSetupName();
  clearBirthReview(setupSession);
  if (setupSession) renderBirthMethod();
});
function loginView() {
  closePassword();
  $("login-notice").hidden = true;
  if (setupSession || !$("workspace").hidden) $("login-name").value = "";
  $("token").value = "";
  clearSetup();
  status("");
  resumeView = null;
  submittedChats.clear();
  roomDrafts.clear();
  window.platformConnections?.close();
  window.modelTasks.reset();
  window.visualMemory.reset();
  store.owner = store.dailyReady = store.systemPromptsCustom = false;
  $("plugins-nav").hidden = $("plugins").hidden = true;
  if (["plugins", "source-access"].includes(store.view)) store.view = "chat";
  document.dispatchEvent(new Event("aionema-session-ended"));
  $("life-branches-open").hidden = true;
  clearFinder();
  clearSources();
  bindingFetch++;
  reviewDraft = null;
  store.room = null;
  store.rooms = [];
  store.profiles = { items: [], global_model: null, global_version: 0 };
  store.request++;
  repair = null;
  resetComposer();
  clearEditorSession();
  if (store.continuity) store.view = "chat";
  store.continuity = null;
  store.messages = [];
  store.items = [];
  for (const d of document.querySelectorAll("dialog[open]")) d.close();
  for (const id of ["model-form", "room-form", "research-form", "reflect-form"])
    $(id).reset();
  for (const id of [
    "life-id",
    "life-name",
    "operator",
    "detail-body",
    "repair-diff",
    "probe-output",
    "reflect-list",
    "social-list",
    "profile-list",
    "binding-route",
    "binding-scope",
    "models-life",
    "model-sample-scope",
    "room-life",
    "room-mode-note",
    "room",
    "room-title",
    "room-platform",
    "readonly-room",
    "platform-list",
    "model-life",
    "binding-notice",
    "binding-history",
    "binding-evidence",
    "binding-prompts",
    "binding-projection",
    "binding-actions",
    "reflect-sources",
    "timeline",
    "library-list",
    "continuity-name",
    "continuity-identity",
    "continuity-hashes",
    "continuity-progress",
    "continuity-watermark",
    "ethos-context",
    "ethos-status",
    "ethos-result",
  ])
    $(id).replaceChildren();
  $("ethos-file").value = "";
  $("message").removeAttribute("placeholder");
  entrySkip();
  $("workspace").hidden = true;
  $("login-view").hidden = false;
}
function date(ms) {
  return new Date(ms).toLocaleString(uiLocale(), {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}
async function request(path, method = "GET", body, signal, progressKey) {
  if (store.continuity && method !== "GET" && !["/api/logout", "/api/password"].includes(path))
    throw new Error(uiText("离线影子仅供查阅。", "This offline shadow is read-only."));
  const opts = {
    method,
    signal,
    credentials: "same-origin",
    headers: { "X-Aionema-Request": "console" },
  };
  if (
    editorSession() &&
    (path.includes("/research/") ||
      (store.maintenance && method === "POST" && path.endsWith("/long-term/erase"))) &&
    !path.endsWith("/research/start")
  ) {
    opts.headers["X-Aionema-Branch"] = editorSession().branch;
  }
  if (path.endsWith("/research/prompts") || path === "/api/logs" || path.startsWith("/api/logs/"))
    opts.cache = "no-store";
  if (progressKey) opts.headers["X-Aionema-Progress"] = progressKey;
  if (body instanceof Blob) {
    opts.headers["Content-Type"] = path.endsWith("/plugins/import")
      ? "application/json"
      : "application/octet-stream";
    opts.body = body;
  } else if (body !== undefined) {
    opts.headers["Content-Type"] = "application/json";
    opts.body = JSON.stringify(body);
  }
  const result = await fetch(path, opts);
  if (result.status === 401) {
    loginView();
    const error = new Error(path === "/api/login"
      ? uiText("账号、密码或初始令牌不正确。", "Check your account, password or initial token.")
      : uiText("登录已失效，请重新登录。", "Your session has ended. Sign in again."));
    error.status = result.status;
    throw error;
  }
  if (!result.ok) {
    let detail;
    try {
      const message = (await result.json()).error;
      if (message) detail = uiError(message);
    } catch {}
    const error = new Error(detail || uiText("请求失败 · HTTP ", "Request failed · HTTP ") + result.status);
    error.status = result.status;
    throw error;
  }
  return result;
}
async function api(path, method = "GET", body) {
  const result = await request(path, method, body);
  return result.status === 204 ? null : result.json();
}
// One tracker per request. A progress lookup never retries the import itself.
async function trackImport(section, path, body, signal) {
  const panel = $(section + "-progress");
  const key = Array.from(crypto.getRandomValues(new Uint8Array(16)),
    b => b.toString(16).padStart(2, "0")).join("");
  const names = {
    upload: uiText("正在上传备份", "Uploading backup"),
    directory: uiText("正在核对 ZIP 目录", "Checking the ZIP directory"),
    database: uiText("正在还原数据库和写入日志", "Restoring the database and its write-ahead log"),
    messages: uiText("正在读取聊天记录", "Reading chat history"),
    media: uiText("正在核对图片和表情包", "Checking images and stickers"),
    mapping: uiText("正在整理人设和会话", "Organizing personas and chats"),
    replay: uiText("正在隔离副本中回放", "Replaying in an isolated copy"),
    write: uiText("正在写入档案", "Writing the archive"),
    index: uiText("正在建立记忆索引", "Building the memory index"),
    activate: uiText("正在启用生命档案", "Activating your Life"),
    verify: uiText("正在核验新档案", "Verifying the new archive"),
    complete: uiText("导入完成", "Import complete"),
  };
  const title = el("strong"), detail = el("span"), meter = el("progress");
  title.setAttribute("role", "status");
  const line = el("div");
  line.append(title, detail);
  panel.dataset.job = key;
  panel.replaceChildren(line, meter);
  panel.hidden = false;
  function paint({stage, done, total}) {
    if (!names[stage] || panel.dataset.job !== key) return;
    if (title.textContent !== names[stage]) title.textContent = names[stage];
    meter.setAttribute("aria-label", names[stage]);
    if (stage === "upload" && !total) total = body.size;
    if (total > 0) {
      const format = n => stage === "upload"
        ? (n / 1048576).toLocaleString(uiLocale(), {maximumFractionDigits: 1}) + " MiB"
        : n.toLocaleString(uiLocale());
      meter.max = total;
      meter.value = done;
      detail.textContent = format(done) + " / " + format(total) + " · " +
        Math.floor(100 * Math.min(done, total) / total) + "%";
    } else {
      meter.removeAttribute("value");
      detail.textContent = "";
    }
  }
  paint({stage: body instanceof Blob ? "upload" : "mapping", done: 0, total: body.size});
  const polling = new AbortController();
  let timer;
  async function poll() {
    try {
      const res = await request("/api/intake/progress", "GET", undefined, polling.signal, key);
      if (res.status === 200) paint(await res.json());
    } catch { /* The main request reports any failure. */ }
    if (!polling.signal.aborted) timer = setTimeout(poll, 650);
  }
  timer = setTimeout(poll, 300);
  try {
    const response = await request(path, "POST", body, signal, key);
    return response.status === 204 ? null : await response.json();
  } finally {
    clearTimeout(timer);
    polling.abort();
    if (panel.dataset.job === key) {
      delete panel.dataset.job;
      panel.hidden = true;
      panel.replaceChildren();
    }
  }
}
async function initialize() {
  const generation = store.request;
  const data = await api("/api/state");
  if (generation !== store.request) return;
  if (data.setup_required === true) return showSetup(data.operator.owner === true);
  // The sign-in shell switches language without storing credentials or the draft name.
  // Rebuild workspace labels only once a Life exists.
  if (window.uiRefreshAfterLogin) return location.reload();
  const fromSetup = !!setupSession;
  if (fromSetup) clearSetup();
  $("token").value = "";
  const previousRoom = store.room;
  const previousLife = $("life-id").textContent;
  const previousOperator = $("operator").textContent;
  if (store.view === "logs") window.loggingPage.close();
  const wasShadow = !!store.continuity;
  store.ethosProbe = data.ethos_probe;
  store.ethosTextProbe = data.ethos_text_probe;
  store.owner = data.operator.owner === true;
  store.systemPromptsCustom = data.system_prompts_custom === true;
  window.lifePersona.syncPrompts();
  store.continuity = data.continuity || null;
  store.platforms = data.platforms || {};
  const previousRooms = store.rooms;
  store.rooms = data.rooms;
  store.profiles = data.profiles;
  store.version = data.version || "";
  $("host-version").textContent = store.version;
  $("life-archive-version").textContent = store.version
    ? uiText("本机版本 ", "Local version ") + store.version + uiText("。请在相同版本间传递档案。", ". Transfer archives between installations running the same version.")
    : "";
  store.lifecycle = data.lifecycle;
  $("life-control").textContent =
    data.lifecycle === "active" ? uiText("暂停主体", "Pause Life") : uiText("唤醒主体", "Resume Life");
  document
    .querySelector(".online-dot")
    .classList.toggle("inactive", data.lifecycle !== "active");
  $("operator").textContent = data.operator.name;
  $("life-name").textContent = data.name;
  $("message").placeholder = uiText("给 " + data.name + " 发消息…", "Message " + data.name + "…");
  $("life-id").textContent = String(data.life);
  $("models-life").textContent = lifeLabel();
  $("room-life").textContent = lifeLabel() +
    uiText(
      " · 新会话沿用该主体的人格状态、外部模型、学习选项和插件授权。原文访问与发送权限按会话核对。",
      " · New chats share this Life’s personality, external model, learning settings and plugin permissions. Access to messages and permission to send are checked per chat.",
    );
  $("model-life").textContent = lifeScope() +
    uiText(
      "。修改正在使用的模型配置会影响整个主体，请核对后再保存。",
      ". Changes to an active model profile apply to the entire Life. Review them before saving.",
    );
  const preferred = store.room || sessionStorage.getItem("aionema.room");
  store.room =
    data.rooms.find((r) => r.id === preferred)?.id || data.rooms[0]?.id;
  const versions = new Map(previousRooms.map((r) => [r.id, r.version]));
  const changed = data.rooms.filter((r) => versions.has(r.id) && versions.get(r.id) !== r.version);
  if (previousLife !== String(data.life) || previousOperator !== data.operator.name || wasShadow !== !!store.continuity) {
    window.lifeArchivePage.reset();
    roomDrafts.clear();
  }
  const remainingRooms = new Set(data.rooms.map((r) => r.id));
  for (const r of [...changed, ...previousRooms.filter((r) => !remainingRooms.has(r.id))]) {
    forgetSubmitted(r.id);
    roomDrafts.delete(r.id);
  }
  if (previousRoom !== store.room || previousLife !== String(data.life) ||
      previousOperator !== data.operator.name || wasShadow !== !!store.continuity ||
      changed.some((r) => r.id === store.room)) {
    if (previousLife !== String(data.life) || previousOperator !== data.operator.name ||
        wasShadow !== !!store.continuity) submittedChats.clear();
    store.messages = [];
    replace("timeline");
    resetComposer();
  }
  renderRoomOptions();
  const saved = resumeAfterSwitch();
  if (!saved && (!previousLife || previousLife !== String(data.life))) {
    store.view = routeFromLocation() || (store.continuity ? "continuity" : "chat");
  }
  const shadow = !!store.continuity;
  $("workspace").classList.toggle("offline-shadow", shadow);
  for (const b of $("rail").querySelectorAll("[data-view]"))
    b.hidden =
      b.dataset.view === "continuity"
        ? !shadow
        : shadow && !["preferences", "life-archive"].includes(b.dataset.view) && (b.dataset.view !== "library" || !store.room);
  $("plugins-nav").hidden = shadow || !store.owner;
  $("visual-library-open").hidden = shadow || !store.room;
  $("toolbar").hidden = false;
  $("finder-open").hidden = shadow && !store.room;
  $("life-control").hidden = $("add-room").hidden = shadow;
  if (shadow) renderContinuity(data.name);
  $("skip").href = "#main";
  $("skip").textContent = uiText("跳到工作区", "Skip to workspace");
  $("login-view").hidden = true;
  $("workspace").hidden = false;
  if (fromSetup) $("main").focus();
  if (shadow) navigate(store.view);
  await reload(saved);
  if (!shadow) navigate(store.view);
}
function renderRoomOptions() {
  window.chatRail.render();
}
function renderContinuity(name) {
  const { registration, latest, life } = store.continuity;
  $("continuity-name").textContent = name;
  const fields = (pairs) =>
    pairs.flatMap(([label, value, code]) => [
      el("dt", label),
      el("dd", value, code ? "fingerprint" : ""),
    ]);
  replace(
    "continuity-identity",
    ...fields([
      [uiText("主体 ID", "Life ID"), life, true],
      [uiText("部署标识", "Deployment ID"), registration.deployment],
      [uiText("来源实例", "Source instance"), registration.source_id],
      [uiText("登记人", "Registered by"), registration.operator],
      [uiText("登记依据", "Registration evidence"), registration.evidence],
      [uiText("初始来源 SHA-256", "Initial source SHA-256"), registration.initial_sha256, true],
    ]),
  );
  $("continuity-progress").textContent = latest
    ? uiText("操作员声明的同步水位", "Sync watermark reported by the operator")
    : uiText("尚无已提交的同步记录。", "No sync records yet.");
  $("continuity-watermark").textContent = latest?.watermark ?? "";
  replace(
    "continuity-hashes",
    ...(latest
      ? fields([
          [uiText("本次来源 SHA-256", "Current source SHA-256"), latest.source_sha256, true],
          [uiText("本次快照 SHA-256", "Current snapshot SHA-256"), latest.snapshot_sha256, true],
        ])
      : []),
  );
  $("continuity-library").hidden = !store.room;
  $("continuity-no-rooms").hidden = !!store.room;
}
$("continuity-library").onclick = () => {
  navigate("library");
  $("library-title").focus();
};
$("life-control").onclick = async () => {
  try {
    await api("/api/lifecycle", "POST", {
      active: store.lifecycle !== "active",
    });
    await initialize();
  } catch (e) {
    status(e.message);
  }
};
const navigationPages = new Set(["chat","library","models","platforms","source-access","plugins","continuity","preferences","life-archive","logs","chat-options"]);
function routeFromLocation() {
  const view = location.hash.startsWith("#/") ? location.hash.slice(2).split(/[/?]/)[0] : "";
  return navigationPages.has(view) ? view : "";
}
window.addEventListener("popstate", () => {
  if ($("workspace").hidden) return;
  for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  navigate(routeFromLocation() || "chat", false);
  window.scrollTo({top:0});
});
function navigate(view, push = true) {
  if (!navigationPages.has(view)) return;
  if (view === "plugins" && !store.owner) view = "chat";
  if (store.continuity && !["preferences","life-archive"].includes(view) && !(view === "library" && store.room))
    view = "continuity";
  if (!store.continuity && view === "continuity") view = "chat";
  if (store.view === "platforms" && view !== "platforms") window.platformConnections?.close();
  if (store.view === "chat" && view !== "chat") window.turnTrace.reset();
  if (store.view === "chat" && view === "models") status("");
  if (store.view === "models" && view !== "models") {
    window.modelWorkspace.close();
    personality.closeReadout();
  }
  if (store.view === "logs" && view !== store.view) window.loggingPage.close();
  if (store.view === "preferences" && view !== store.view) {
    closePassword();
    window.appearancePage.close();
  }
  if (store.view === "life-archive" && view !== store.view) window.lifeArchivePage.close();
  if (store.view === "chat-options" && view !== store.view) window.chatOptions.close();
  if (push && routeFromLocation() !== view) {
    const method = routeFromLocation() ? "pushState" : "replaceState";
    history[method](null, "", "#/" + view);
  }
  store.view = view;
  window.chatRail.active();
  window.chatRail.dismiss();
  $("chat-extras").open = false;
  for (const name of [
    "chat",
    "library",
    "models",
    "platforms",
    "source-access",
    "plugins",
    "continuity",
    "preferences",
    "life-archive",
    "logs",
    "chat-options",
  ]) {
    $(name).hidden = name !== view;
  }
  for (const node of $("rail").querySelectorAll("[data-view]")) {
    if (node.dataset.view === (view === "source-access" ? "platforms" : view === "chat-options" ? "chat" : view)) node.setAttribute("aria-current", "page");
    else node.removeAttribute("aria-current");
  }
  $("crumb").textContent = {
    continuity: uiText("影子登记", "Shadow registration"),
    chat: uiText("会话", "Chat"),
    library: uiText("学习目录", "Learning"),
    models: uiText("模型服务", "Models"),
    platforms: uiText("平台接入", "Platforms"),
    "source-access": uiText("来源与用量", "Sources & usage"),
    plugins: uiText("插件", "Plugins"),
    preferences: uiText("WebUI 配置", "Web interface"),
    "life-archive": uiText("生命档案", "Life archive"),
    logs: uiText("日志", "Logs"),
    "chat-options": uiText("对话设置","Chat settings"),
  }[view];
  document.dispatchEvent(new Event("aionema-plugins-context"));
  if (view === "models") renderModels();
  else {
    window.modelTasks.reset();
    window.visualMemory.reset();
    window.modelTuning.reset();
  }
  if (view === "platforms") renderPlatforms();
  if (view === "preferences") window.appearancePage.open();
  if (view === "life-archive") window.lifeArchivePage.open();
  if (view === "logs") window.loggingPage.open();
  if (view === "chat-options") window.chatOptions.render();
  window.sourceAccess?.sync();
  window.memoryWorkspace?.sync();
}
function originalLink(room, event, preview = false) {
  const link = el("a", preview ? uiText("下载缩略图", "Download preview") : uiText("下载原件", "Download original"));
  link.href = "/api/rooms/" + encodeURIComponent(room) + "/archive-original?" + new URLSearchParams({ event });
  link.download = "";
  return link;
}
function mediaUrl(m, branch = false) {
  return (
    "/api/rooms/" +
    encodeURIComponent(store.room) +
    (branch ? "/research/media/" : "/media/") +
    encodeURIComponent(m.digest)
  );
}
function media(m, alt, branch = false) {
  if (m.mime === "application/octet-stream")
    return el("span", uiText("大图原件可在导入记录中下载。", "Download large originals from Imported history."), "meta");
  const img = el("img", undefined, "media");
  img.src = mediaUrl(m, branch);
  img.alt = alt || uiText("会话图片", "Chat image");
  img.loading = "lazy";
  return img;
}
async function reload(savedComposer = null) {
  window.memoryWorkspace?.reset();
  window.turnTrace.reset();
  window.modelTasks.reset();
  window.visualMemory.reset();
  window.modelTuning.reset();
  $("chat-tuning").disabled = true;
  store.dailyReady = false;
  updateComposerSend();
  window.chatThreads.close();
  $("add-model").disabled = true;
  $("profile-list").inert = $("binding-history").inert = true;
  document.dispatchEvent(new Event("aionema-plugins-context"));
  document.dispatchEvent(new Event("aionema-participation-context"));
  if ($("ethos-dialog").open) $("ethos-dialog").close();
  personality.reset();
  $("life-branches-open").hidden = true;
  const room = store.rooms.find((r) => r.id === store.room);
  const generation = ++store.request;
  $("chat").querySelector(".chat-actions").hidden = !room;
  $("chat-history").hidden = true;
  if (!room) {
    clearEditorSession();
    store.messages = [];
    store.items = [];
    store.dialogueVersion = null;
    dialogueCursor = null;
    dialogueRevision = -1;
    store.dailyReady = !store.continuity;
    $("composer").hidden = $("research-bar").hidden = $("readonly-room").hidden = true;
    $("room-title").textContent = uiText("还没有会话", "No chats yet");
    $("room-platform").textContent = "";
    $("library-room").textContent = "";
    resetComposer();
    renderCatalog();
    renderCounts();
    const empty = el("div", undefined, "empty");
    empty.append(el("p", uiText("创建一个对话，或在来源与用量中恢复收件。",
      "Start a chat or reopen a source in Sources & usage.")));
    if (canManageLife()) empty.append(
      button(uiText("新建对话", "New chat"), () => $("add-room").click(), "primary"),
      button(uiText("来源与用量", "Sources & usage"), () => navigate("source-access"), "quiet"));
    replace("timeline", empty);
    document.dispatchEvent(new Event("aionema-plugins-context"));
    return;
  }
  const base = "/api/rooms/" + encodeURIComponent(room.id);
  if (store.continuity) {
    clearEditorSession();
    for (const id of [
      "research-bar",
      "research-start",
      "experiment-start",
      "chat-maintenance",
      "library-learning-settings",
      "intake-open",
      "reflect-open",
      "social-open",
      "composer",
    ])
      $(id).hidden = true;
    $("archive-review-open").hidden = false;
    $("archive-review-open").textContent = uiText("查阅收件记录", "View delivery history");
    $("library-room").textContent = uiText("离线影子 · 只读 / ", "Offline shadow · Read-only / ") + roomLabel(room);
    const catalog = await api(base + "/catalog");
    if (generation !== store.request) return;
    store.items = catalog.items;
    renderCatalog();
    return;
  }
  $("archive-review-open").textContent = uiText("查看导入记录", "Imported history");
  const signal = AbortSignal.timeout(15000);
  const read = async (path) => (await request(base + path, "GET", undefined, signal)).json();
  const [dialogue, mode] = await Promise.all([read("/messages?after="), read("/research")]);
  if (generation !== store.request) return;
  clearEditorSession();
  if (mode.session?.mode === "maintenance") store.maintenance = mode.session;
  else store.research = mode.session;
  if (!acceptDialogue(dialogue)) return;
  $("research-bar").hidden = !mode.session;
  $("ethos-open").hidden = !store.research || store.ethosProbe !== "ready";
  $("ethos-fault").hidden = !store.research || store.ethosProbe !== "invalid";
  $("research-mode-label").textContent = store.maintenance ? uiText("研究模式", "Research mode") : uiText("独立实验", "Isolated experiment");
  $("probe-open").hidden = !store.research;
  if (!store.research) $("intervention-open").hidden = true;
  $("research-close").textContent = store.maintenance ? uiText("退出研究", "Exit research") : uiText("退出实验", "Exit experiment");
  $("research-start").hidden = $("experiment-start").hidden = $("chat-maintenance").hidden =
    !!mode.session || room.mode === "disabled" || store.lifecycle !== "active";
  for (const id of ["chat-learning-settings","library-learning-settings","intake-open","archive-review-open","reflect-open","social-open"])
    $(id).hidden = !!store.research;
  $("experiment-name").textContent = store.maintenance
    ? uiText(" · 记忆按会话保存，系统 Prompt 用于所有会话", " · Memory edits apply to this chat. System prompts apply to all chats.")
    : store.research ? store.research.experiment + uiText(" · 检查点 ", " · Checkpoint ") + store.research.checkpoint : "";
  if (store.maintenance) {
    const session = store.maintenance;
    editExpiry = setTimeout(() => {
      if (session !== store.maintenance) return;
      $("detail-dialog").close();
      clearEditorSession();
      reload().then(() => status(uiText("检修授权已到期，请重新进入研究模式。","Editing access expired. Reopen research mode.")))
        .catch(e=>status(e.message));
    }, Math.max(0, session.expires_at-Date.now())+100);
  }
  $("room-title").textContent = window.chatRail.label(room);
  $("library-room").textContent = roomLabel(room);
  $("room-platform").textContent =
    room.scope.platform +
    " / " +
    (room.scope.audience === "group" ? uiText("群聊", "Group chat") : uiText("私聊", "Direct chat"));
  store.dailyReady = true;
  renderChatAccess(room);
  if (!window.chatThreads.canCompose()) resetComposer(true);
  if (window.chatThreads.canCompose()) restoreComposer(savedComposer);
  // Discard the previous editor's catalog before decorating any messages.
  store.items = [];
  renderTimeline();
  renderCatalog();
  renderCounts();
  const loadingCatalog = refreshChatCatalog(base, editorSession());
  if (!store.research && [...(submittedChats.get(sendScope())?.values() ?? [])]
      .some((entry) => entry.state === "complete" && entry.revision > dialogueRevision))
    void refreshSubmittedChat(sendScope());
  window.memoryWorkspace?.sync();
  const locked = !canManageLife();
  $("chat-learning-settings").disabled = $("library-learning-settings").disabled = locked;
  document.dispatchEvent(new Event("aionema-participation-context"));
  $("add-model").disabled = locked;
  $("profile-list").inert = $("binding-history").inert = locked;
  if (store.view === "plugins")
    document.dispatchEvent(new Event("aionema-plugins-context"));
  if (store.view === "models") renderModels();
  else personality.load();
  if (mode.session || store.view !== "chat") await loadingCatalog;
}

function invalidateChatCatalog() {
  catalogRead++;
  catalogRevision = null;
  catalogPending = true;
  store.items = [];
  renderCatalog();
  renderCounts();
  window.stickers.sync();
}

async function refreshChatCatalog(base, session) {
  catalogPending = false;
  const generation = store.request;
  const read = ++catalogRead;
  try {
    const path = base + (session ? "/research/catalog" : "/catalog");
    const catalog = await (await request(path, "GET", undefined, AbortSignal.timeout(15000))).json();
    if (generation !== store.request || read !== catalogRead || session !== editorSession()) return;
    catalogRevision = catalog.catalog_revision ?? catalogRevision;
    store.items = catalog.items;
    renderCatalog();
    renderCounts();
    window.stickers.sync();
  } catch (error) {
    if (generation !== store.request || read !== catalogRead || session !== editorSession()) return;
    catalogPending = true;
    if (store.view === "library") status(error.message);
  }
}
function renderChatAccess(room) {
  const local = room.scope.platform === "console";
  $("life-branches-open").hidden = !canManageLife() || !local || !canSend(room);
  $("composer").hidden = !window.chatThreads.canCompose();
  $("message").disabled = $("attachment").disabled = $("composer").hidden;
  $("readonly-room").textContent = store.research
    ? uiText("当前为研究分支，使用分支预览进行模拟。", "You’re on a research branch. Use the branch preview to simulate a conversation.")
    : room.mode !== "active"
      ? sourceModeLabel(room.mode) + " · " + sourceModeNote(room.mode, room.scope.platform)
      : local
        ? uiText("本会话仅供查阅。", "This chat is read-only.")
        : uiText("平台会话由聊天适配器接收和投递。", "The platform adapter receives and sends messages for this chat.");
  const pending = !store.research && !store.continuity && !selectedModel()
    && store.lifecycle === "active" && room.mode === "active";
  const notice = $("readonly-room");
  notice.classList.toggle("planner-setup", pending);
  if (pending) {
    const text = el("span");
    text.append(
      el("strong", uiText("规划模型待配置", "Planner setup needed")),
      el("span", local
        ? uiText("选择外部模型，让 " + lifeName() + " 决定何时参与对话。", "Choose an external model so " + lifeName() + " can decide when to join in.")
        : uiText("当前只保留获准的原文和附件。绑定外部规划模型后，主体才能参与对话和学习。", "Only authorized messages and attachments are kept. Assign a planner to enable participation and learning.")),
    );
    notice.replaceChildren(text);
    if (canManageLife()) {
      const configured = store.profiles.items.length > 0;
      const setup = button(configured ? uiText("选择规划模型", "Assign planner") : uiText("添加提供商", "Add provider"), () => {
        navigate("models");
        if (!configured) window.modelWorkspace.provider();
      }, "primary");
      setup.id = "setup-planner";
      notice.append(setup);
    }
  }
  window.qqInbox.receiveOnly(notice, room);
  notice.hidden = !$("composer").hidden;
}
$("visual-library-open").onclick = () => window.visualMemory.open();
function pictureButton(id) {
  const b = button(uiText("查看图文记忆", "View visual memory"), () => window.visualMemory.open(id), "source-link");
  b.setAttribute("aria-haspopup", "dialog");
  return b;
}
function renderTimeline() {
  window.turnTrace.reset();
  if ($("status").dataset.decision && store.messages.at(-1)?.initiative) status("");
  const decorate = window.chatThreads.timeline(store.messages);
  const activeRoom = store.rooms.find(room => room.id === store.room);
  const nodes = store.messages.map((line) => {
    const row = el(
      "article",
      undefined,
      "msg" + (line.from_subject ? "" : " own"),
    );
    const avatar = el(
      "div",
      line.from_subject ? "✦" : Array.from(line.display)[0] || "·",
      "avatar",
    );
    avatar.setAttribute("aria-hidden", "true");
    window.qqInbox.avatar(avatar, activeRoom, line);
    const bubble = el("div", undefined, "bubble");
    const wake = initiativeKinds[line.initiative];
    bubble.append(el("div", [line.display, wake, date(line.at)].filter(Boolean).join(" · "), "meta"));
    const [reference, actions] = decorate(line);
    if (reference) bubble.append(reference);
    const interaction = window.chatThreads.interaction(line);
    if (interaction) bubble.append(interaction);
    if (line.text) bubble.append(el("div", line.text, "bodytext"));
    window.stickers.decorate(line, bubble);
    if (line.media) {
      bubble.append(window.visualMemory.chatMedia(line));
      if (!line.from_subject && !store.continuity) actions.prepend(pictureButton(line.event));
    }
    row.dataset.event = line.event;
    row.dataset.side = line.from_subject ? "reply" : "message";
    row.tabIndex = -1;
    if (line.from_subject) {
      const sources = button(
        uiText("查看回答依据", "View reply sources"),
        () => showSources(line),
        "source-link",
      );
      actions.prepend(sources);
    }
    if (actions.childElementCount) bubble.append(actions);
    window.turnTrace.attach(bubble, { question:line.event, room:store.room, actions, line });
    row.append(avatar, bubble);
    return row;
  });
  nodes.push(...chatOutbox.pendingRows());
  if (!nodes.length) {
    const empty = el("div", undefined, "empty");
    empty.append(el("span", "✦", "star"));
    if (!$("chat-history").hidden) empty.append(
      el("h2", uiText("此会话已有导入记录", "This chat has imported history")),
      button(uiText("查看导入记录", "Imported history"), () => $("chat-history").click(), "primary"),
    );
    else if (window.chatThreads.canCompose()) empty.append(
      el("h2", uiText("与 " + lifeName() + " 开始对话", "Start a chat with " + lifeName())),
      el("p", uiText("介绍自己、分享表情，或解释群里常用的说法。", "Introduce yourself, share a sticker or explain a phrase your group uses.")),
    );
    else empty.append(el("h2", uiText("暂无聊天记录", "No messages yet")));
    nodes.push(empty);
  }
  replace("timeline", ...nodes);
  window.stickers.sync();
  $("timeline").scrollTop = $("timeline").scrollHeight;
  window.chatThreads.drawComposer();
  window.chatThreads.refreshTopic();
  renderSendResults();
}
function renderCounts() {
  replace(
    "counts",
    ...Object.entries(types).map(([kind, label]) => {
      const b = button(
        "",
        () => {
          $("kind").value = kind;
          $("search").value = "";
          renderCatalog();
          navigate("library");
        },
        "count-row",
      );
      b.append(
        el("span", label),
        el("b", String(store.items.filter((i) => i.kind === kind).length)),
      );
      return b;
    }),
  );
  const recent = store.items.slice(0, 3);
  replace(
    "recent-items",
    ...(recent.length
      ? [
          el("h3", uiText("最近学到", "Recently learned"), "recent-title"),
          ...recent.map((i) =>
            button(i.label, () => inspect(i.id), "item-mini"),
          ),
        ]
      : []),
  );
}
function focusChatMessage(event, fromSubject = false) {
  const origin = [...$("timeline").children].find(
    (row) => row.dataset.event === event && row.dataset.side === (fromSubject ? "reply" : "message"),
  );
  if (!origin) return false;
  navigate("chat");
  origin.focus({ preventScroll: true });
  origin.scrollIntoView({ block: "center", behavior: "instant" });
  return true;
}
function catalogUsage(item) {
  if (item.kind !== "jargon" && item.kind !== "expression") return null;
  const count = item.usage_count;
  if (!Number.isSafeInteger(count) || count < 0) return null;
  const slang = item.kind === "jargon";
  return {
    count: uiText("出现 " + count + " 次", count + (count === 1 ? " use" : " uses")),
    heading: slang ? uiText("推断含义", "Inferred meaning") : uiText("推断用法", "Inferred usage"),
    interpretation: item.interpretation?.trim(),
    empty: slang ? uiText("暂无推断含义", "No inferred meaning yet") : uiText("暂无推断用法", "No inferred usage yet"),
  };
}
function renderCatalog() {
  $("catalog-refresh").hidden = !store.room || !store.dailyReady || !!store.continuity;
  const query = $("search").value.trim().toLocaleLowerCase();
  const kind = $("kind").value;
  const typeButtons = [["", uiText("全部", "All")], ...Object.entries(types)].map(
    ([key, label]) => {
      const count = key
        ? store.items.filter((i) => i.kind === key).length
        : store.items.length;
      const b = button(
        label + " " + count,
        () => {
          $("kind").value = key;
          renderCatalog();
          [...$("catalog-types").children]
            .find((node) => node.dataset.kind === key)
            ?.focus();
        },
        "type-filter",
      );
      b.dataset.kind = key;
      b.setAttribute("aria-pressed", String(key === kind));
      return b;
    },
  );
  replace("catalog-types", ...typeButtons);
  const items = store.items.filter(
    (i) =>
      (!kind || i.kind === kind) &&
      [i.label, i.detail, i.speaker, i.interpretation].some((s) =>
        s?.toLocaleLowerCase().includes(query),
      ),
  );
  const render = (i) => {
    const b = button("", () => inspect(i.id), "learn-row");
    const title = el("span");
    const meta = el("span",
      "v" + i.version + " · " + i.evidence.length +
        uiText(" 条来源", i.evidence.length === 1 ? " source" : " sources"), "small");
    const usage = catalogUsage(i);
    title.append(el("strong", i.label));
    if (usage) {
      meta.prepend(el("span", usage.count, "catalog-usage"));
      title.append(usage.interpretation
        ? el("span", usage.heading + " · " + usage.interpretation, "preview catalog-meaning")
        : el("span", usage.empty, "preview"));
    }
    if (i.detail !== usage?.interpretation) title.append(el("span", i.detail, "preview"));
    b.append(
      i.kind === "sticker" && i.media
        ? window.stickers.preview(i)
        : el("span", types[i.kind] || i.kind, "kind"),
      title,
      meta,
    );
    return b;
  };
  if (items.length) {
    const list = el("div");
    replace("library-list", list);
    pagedRows(list, items, render);
  } else {
    const e = el("div", undefined, "empty");
    e.append(
      el("h2", query ? uiText("未找到匹配资料", "No matching items") : uiText("这里还没有资料", "No items yet")),
      el(
        "p",
        query
          ? uiText("可换一个词或切换资料类型。", "Try another search term or category.")
          : store.continuity
            ? uiText("当前副本在此分类下没有可见资料。", "This copy has no visible items in this category.")
            : uiText("本会话学到的内容会保存在这里。", "Items learned in this chat will appear here."),
      ),
    );
    replace("library-list", e);
  }
}
async function inspect(id) {
  const generation = store.request,
    room = store.room;
  try {
    const data = await api(
      "/api/rooms/" +
        encodeURIComponent(store.room) +
        (editorSession() ? "/research/catalog/" : "/catalog/") +
        encodeURIComponent(id),
    );
    if (
      generation !== store.request ||
      room !== store.room ||
      $("workspace").hidden
    )
      return;
    const i = data.current,
      body = el("div");
    const usage = catalogUsage(i);
    if (i.kind === "sticker") window.stickers.info(body, i);
    else {
      body.append(el("span", types[i.kind], "kind"), el("h2", i.label));
      if (i.detail !== usage?.interpretation) body.append(el("p", i.detail, "detail-text"));
      if (usage) body.append(
        el("h3", usage.heading + " · " + usage.count, "detail-title"),
        el("p", usage.interpretation || usage.empty, "detail-text"),
        el("p", uiText("同一条获准消息中重复出现也只计一次。",
          "Repeated uses in one authorized message count only once."), "small"),
      );
    }
    if (i.media?.mime === "application/octet-stream" && i.evidence.length && !editorSession()) {
      body.append(originalLink(room, i.evidence[0]));
    } else if (i.media) body.append(media(i.media, i.label, !!editorSession()));
    if (store.maintenance) addEditForm(body, i, data.edits || []);
    body.append(
      el(
        "p",
        i.speaker +
          " · " +
          (catalogBasisLabels[i.basis] || uiText("观察", "Observation")) +
          " · v" +
          i.version +
          (store.continuity ? "" : " · " + date(i.at)),
        "small",
      ),
      el(
        "h3",
        i.basis === "inherited" || i.basis === "continued"
          ? uiText("旧档来源", "Archive sources")
          : uiText("来源消息", "Source messages"),
        "detail-title",
      ),
    );
    for (const e of data.evidence) {
      const block = el("div", undefined, "evidence");
      block.append(el("strong", e.speaker), el("div", e.text));
      body.append(block);
    }
    for (const a of data.archives || []) {
      const row = el("details");
      row.append(
        el("summary", a.material.category + " · " + a.namespace),
        el("p", uiText("来源条目 ", "Source item ") + a.material.key, "detail-text"),
        el("p", uiText("文件 SHA-256 ", "File SHA-256 ") + a.archive_sha256.join(", "), "detail-text"),
      );
      if (store.continuity) {
        if (a.material.actor)
          row.append(el("p", uiText("原发送者 · ", "Original sender · ") + a.material.actor));
        const recorded = a.material.metadata || {};
        if (a.material.source_time_ms != null)
          row.append(
            el(
              "p",
              uiText("来源时间（本地时区）· ", "Source time (local) · ") +
                new Date(a.material.source_time_ms).toLocaleString(uiLocale()),
            ),
          );
        else if (recorded.timestamp != null)
          row.append(el("p", uiText("原记录时间 · ", "Original timestamp · ") + recorded.timestamp));
        if (recorded.received_at != null)
          row.append(el("p", uiText("原记录收件时间 · ", "Original receipt time · ") + recorded.received_at));
        if (a.material.text)
          row.append(el("blockquote", a.material.text, "archive-text"));
      }
      body.append(row);
    }
    if (data.versions.length > 1) {
      body.append(el("h3", uiText("修订历史", "Revision history"), "detail-title"));
      for (const v of [...data.versions].reverse())
        body.append(el("p", "v" + v.version + " · " + v.detail, "detail-text"));
    }
    if (store.research) addEditForm(body, i, data.edits || []);
    replace("detail-body", body);
    if (!$("detail-dialog").open) $("detail-dialog").showModal();
  } catch (e) {
    status(e.message);
  }
}
const personality = (() => {
  const panel = $("personality-panel"),
    dialog = $("personality-dialog"),
    change = $("personality-change"),
    restore = $("personality-restore"),
    install = $("personality-install"),
    progress = $("personality-progress"),
    continuation = $("personality-continuation"),
    resume = $("personality-resume"),
    restart = $("personality-restart"),
    consent = $("personality-consent"),
    confirm = $("personality-confirm"),
    cancel = $("personality-cancel"),
    feedback = $("personality-feedback"),
    readout = $("personality-readout"),
    readoutStatus = $("readout-status"),
    refresh = $("readout-refresh"),
    shortcut = $("model-shortcut");
  let current = null,
    reading,
    timer;

  function active(s) {
    return (
      s &&
      s === current &&
      s.life === $("life-id").textContent &&
      !$("workspace").hidden &&
      !store.continuity
    );
  }
  function stopPolling() {
    clearTimeout(timer);
    timer = null;
  }
  function clearContinuation() {
    continuation.hidden = continuation.disabled = true;
    resume.checked = restart.checked = false;
    $("personality-mismatch").hidden = true;
    $("personality-resume-label").textContent = "";
    $("personality-continuity").textContent = "";
  }
  function reset() {
    stopPolling();
    clearContinuation();
    interventions.bind(null);
    closeReadout();
    readout.hidden = true;
    current = null;
    if (dialog.open) dialog.close();
    restore.hidden = install.hidden = progress.hidden = true;
    $("personality-transfer").append(progress);
    replace("personality-sources");
    consent.checked = false;
    panel.hidden = true;
    change.disabled = true;
    change.textContent = uiText("启用 Ethos5M", "Enable Ethos5M");
    shortcut.textContent = uiText("模型服务", "Models");
    $("personality-paused").hidden = true;
    replace("personality-paused");
    $("personality-refresh").hidden = true;
    $("personality-status").classList.remove("saved", "pending");
    $("personality-details").open = false;
    $("personality-details").hidden = $("personality-summary").hidden = true;
    for (const id of [
      "scope",
      "note",
      "status",
      "summary",
      "record",
      "target",
      "after-stop",
      "feedback",
    ])
      replace("personality-" + id);
  }
  function canDownload({ available, download }) {
    return (
      !available &&
      download?.supported === true &&
      ["not_installed", "failed"].includes(download.status) &&
      Number.isSafeInteger(download.total) &&
      download.total > 0
    );
  }
  function size(bytes) {
    return (bytes / 1048576).toFixed(1) + " MiB";
  }
  function source(repo, revision) {
    const link = el("a", repo);
    link.href =
      "https://huggingface.co/" +
      repo.split("/").map(encodeURIComponent).join("/") +
      (/^[0-9a-f]{40}$/.test(revision) ? "/tree/" + revision : "");
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    return link;
  }
  function showProgress(download, submitted) {
    const { total, bytes, status } = download;
    const bar = $("personality-bytes");
    const checking = status === "ready" || bytes >= total;
    $("personality-step").textContent =
      status === "ready"
        ? uiText("文件已就绪，正在核对主体授权…", "Files ready. Checking permissions for this Life…")
        : checking
          ? uiText("正在校验模型文件…", "Verifying model files…")
          : uiText("正在下载模型文件…", "Downloading model files…");
    bar.max = total || 1;
    bar.value = bytes;
    $("personality-size").textContent =
      size(bytes) +
      " / " +
      size(total) +
      " · " +
      Math.floor(bar.position * 100) +
      "%";
    const container = $(
      submitted && dialog.open
        ? "personality-transfer-dialog"
        : "personality-transfer",
    );
    if (progress.parentElement !== container) container.append(progress);
    progress.hidden = false;
  }
  function poll(s, submitted) {
    stopPolling();
    const check = async () => {
      const ticket = timer;
      if (
        !active(s) ||
        s.busy !== submitted ||
        (!submitted && store.view !== "models")
      )
        return;
      try {
        const data = await api(s.path);
        if (!active(s) || timer !== ticket || s.busy !== submitted) return;
        if (submitted) {
          // A completed download does not grant consent. Only the original
          // POST can commit and report a change for this LifeId.
          if (
            data.download?.status === "downloading" ||
            data.download?.status === "ready"
          )
            showProgress(data.download, true);
        } else if (data.download?.status !== "downloading") {
          progress.hidden = true;
          display(s, data);
          if (data.available) refreshProbes(s);
          return;
        } else {
          showProgress(data.download, false);
        }
      } catch (error) {
        if (!active(s) || timer !== ticket || s.busy !== submitted) return;
        if (error.status === 403 || error.status === 404) {
          reset();
          status(uiText("无法访问该主体的人格设置，请重新核对授权。", "Can’t open personality settings for this Life. Check your permissions."));
          return;
        }
        $("personality-step").textContent = uiText("正在重新读取下载进度…", "Checking download progress…");
      }
      timer = setTimeout(check, 1200);
    };
    timer = setTimeout(check, 700);
  }
  async function refreshProbes(s) {
    try {
      const state = await api("/api/state");
      if (!active(s) || state.life !== s.life) return;
      store.ethosProbe = state.ethos_probe;
      store.ethosTextProbe = state.ethos_text_probe;
      $("ethos-open").hidden = !store.research || store.ethosProbe !== "ready";
      $("ethos-fault").hidden =
        !store.research || store.ethosProbe !== "invalid";
    } catch {
      // Reloading the console also refreshes the optional research probe.
    }
  }
  function unbound(structured = false) {
    if (!current?.data)
      return {
        name: uiText("未绑定外部模型", "No external model assigned"),
        description: uiText("请核对主体的人格设置。", "Review this Life’s personality settings."),
      };
    if (!structured && current.data.enabled)
      return {
        name: selectedModel() ? uiText("暂停规划和回答", "Pause planning and replies") : uiText("未绑定外部模型", "No external model assigned"),
        description: uiText(
          "解绑后保留 Ethos5M 状态，所有会话暂停规划和回答。",
          "Removing the model keeps the Ethos5M state and pauses planning and replies in all chats.",
        ),
      };
    return {
      name: uiText("未绑定外部模型", "No external model assigned"),
      description: uiText(
        "选择外部规划模型后即可聊天。所有会话共用这项设置。",
        "Choose an external planner to start chatting. All chats share this setting.",
      ),
    };
  }
  function unavailable(s) {
    if (!s.data.available && !canDownload(s.data)) {
      if (s.data.download?.status === "manual")
        return uiText(
          "请检查手动配置的 Ethos5M 和 E5 目录。本机不会自动覆盖这些文件。",
          "Check the Ethos5M and E5 directories you configured. Automatic downloads leave these files untouched.",
        );
      if (s.data.download?.status === "downloading")
        return uiText(
          "本机正在下载模型文件，完成后仍需核对主体授权。",
          "Downloading model files. Aionema will check permissions for this Life again when the download finishes.",
        );
      return (
        uiText("本机缺少可用且匹配的 Ethos5M 权重或 E5 文本资产。", "Matching Ethos5M weights or E5 text assets are missing or unavailable.") +
        (selectedModel() ? "" : uiText("还需为主体绑定外部模型。", " Also assign an external model to this Life."))
      );
    }
    if (!selectedModel()) return uiText("请先为该主体绑定外部模型。", "Assign an external model to this Life first.");
    if (s.data.model_version !== store.profiles.global_version ||
        !store.profiles.items.some((p) => p.name === selectedModel()))
      return uiText("当前模型配置已失效或已更改，请重新核对模型服务。", "The model profile changed or is no longer available. Review it in Models.");
    if (store.lifecycle !== "active") return uiText("请先唤醒主体。", "Resume this Life first.");
    return "";
  }
  function fields(id, pairs) {
    replace(
      id,
      ...pairs.map(([label, value]) => {
        const row = el("div");
        row.append(el("dt", label), el("dd", value));
        return row;
      }),
    );
  }
  function matches(s, data) {
    return (
      data.life === s.life &&
      Number.isSafeInteger(data.version) &&
      Number.isSafeInteger(data.model_version)
    );
  }
  function matchesResearch(s, data) {
    return matches(s, data) && s.room?.id === store.room &&
      ["platform", "account", "audience", "conversation", "topic"].every(
        (key) => data.scope?.[key] === s.room.scope[key],
      );
  }
  const axes = [
    uiText("正向情绪", "Positive affect"),
    uiText("负向情绪", "Negative affect"),
    uiText("激活水平", "Arousal"),
    uiText("压力", "Stress"),
    uiText("社交接近", "Social approach"),
    uiText("社交回避", "Social avoidance"),
    uiText("目标投入", "Goal engagement"),
    uiText("疲劳", "Fatigue"),
  ];
  const interventions = interventionPanel({
    active: (s) => active(s) && s.room?.id === store.room,
    matches: matchesResearch,
    axes,
    formatSignal,
  });
  function closeReadout() {
    readout.open = false;
    clearReadout();
  }
  function clearReadout() {
    reading?.abort();
    reading = null;
    refresh.disabled = false;
    readoutStatus.textContent = "";
    $("readout-table").hidden = true;
    $("readout-baseline").textContent = "";
    replace("readout-rows");
  }
  function formatSignal(value) {
    return value !== 0 && Math.abs(value) < 0.0001
      ? value.toExponential(2)
      : value.toFixed(4);
  }
  function showReadout(row) {
    if (row === null) {
      readoutStatus.textContent =
        uiText("暂无读数。收到符合条件的新消息后，可在这里刷新。", "No readings yet. Refresh after the next eligible message.");
      return;
    }
    const vector = (v) =>
      Array.isArray(v) && v.length === axes.length && v.every(Number.isFinite);
    if (
      !Number.isSafeInteger(row.observations) ||
      row.observations < 1 ||
      !Number.isSafeInteger(row.at) ||
      !Number.isFinite(new Date(row.at).getTime()) ||
      !vector(row.affect) ||
      !vector(row.change)
    )
      throw new Error("Invalid readout");
    const rows = axes.map((axis, i) => {
      const tr = el("tr"),
        name = el("th", axis);
      name.scope = "row";
      const delta = row.change[i];
      tr.append(
        name,
        el("td", formatSignal(row.affect[i])),
        el("td", (delta > 0 ? "+" : "") + formatSignal(delta)),
      );
      return tr;
    });
    replace("readout-rows", ...rows);
    $("readout-baseline").textContent =
      row.observations === 1 ? uiText("较初态变化", "Change from initial state") : uiText("较上条变化", "Change since last reading");
    readoutStatus.textContent =
      date(row.at) + uiText(
        ` · 全部会话共 ${row.observations} 条获准观察`,
        ` · ${row.observations} authorized observation${row.observations === 1 ? "" : "s"} across all chats`,
      );
    $("readout-table").hidden = false;
  }
  function readable(s) {
    return (
      active(s) &&
      canManageLife() &&
      !s.busy &&
      s.data?.enabled &&
      s.data.available &&
      !unavailable(s)
    );
  }
  async function loadReadout() {
    clearReadout();
    const s = current;
    if (
      !readout.open ||
      readout.hidden ||
      store.view !== "models" ||
      !readable(s)
    )
      return;
    const controller = new AbortController();
    reading = controller;
    refresh.disabled = true;
    readoutStatus.textContent = uiText("正在读取最近一次状态…", "Loading the latest readings…");
    try {
      const response = await request(
        s.path + "/readout",
        "GET",
        undefined,
        controller.signal,
      );
      const data = await response.json();
      if (reading !== controller || !readout.open || !readable(s)) return;
      if (
        !data ||
        !matches(s, data) ||
        !Number.isSafeInteger(data.observations) ||
        data.observations < 0 ||
        (data.readout && data.readout.observations !== data.observations) ||
        data.version !== s.data.version ||
        data.model_version !== s.data.model_version
      )
        throw Object.assign(new Error("Stale readout"), { status: 409 });
      showReadout(data.readout);
      s.data.observations = data.observations;
      showSummary(s);
    } catch (error) {
      if (reading !== controller || !active(s)) return;
      if ([403, 404, 409].includes(error.status)) {
        closeReadout();
        readout.hidden = true;
        $("personality-refresh").hidden = false;
        $("personality-status").classList.remove("saved");
        $("personality-status").textContent =
          uiText("授权或设置已变化，请重新读取主体设置。", "Permissions or settings changed. Reload this Life’s settings.");
      } else {
        readoutStatus.textContent = uiText("暂时无法读取状态，请稍后刷新。", "Readings are unavailable. Try refreshing in a moment.");
      }
    } finally {
      if (reading === controller) {
        reading = null;
        refresh.disabled = false;
      }
    }
  }
  readout.ontoggle = () => (readout.open ? loadReadout() : clearReadout());
  refresh.onclick = loadReadout;
  window.addEventListener("pagehide", closeReadout);
  function showSummary(s) {
    const data = s.data;
    fields("personality-summary", [
      [uiText("人格模式", "Personality mode"), data.enabled ? "Ethos5M" : uiText("结构化人格", "Structured personality")],
      [uiText("规划与回答", "Planning and replies"), selectedModel() || uiText("未绑定外部模型", "No external model assigned")],
      [uiText("累计获准观察", "Authorized observations"), uiText(`${data.observations} 条`, String(data.observations))],
      [uiText("设置版本", "Settings version"), "v" + data.version],
    ]);
  }
  function display(s, data) {
    if (!matches(s, data))
      throw new Error(uiText("主体或设置版本已变化，请重新读取。", "The Life or its settings changed. Reload to continue."));
    const carry = !data.enabled && data.continuation;
    if (
      carry &&
      (!Number.isSafeInteger(carry.observations) ||
        carry.observations < 0 ||
        typeof carry.matching !== "boolean" ||
        typeof carry.binding_sha256 !== "string" ||
        !carry.binding_sha256 ||
        typeof carry.checksum !== "string" ||
        !carry.checksum)
    )
      throw new Error(uiText("无法确认档案中的人格延续信息，请重新读取。", "Couldn’t verify the archived personality state. Reload to try again."));
    s.data = data;
    interventions.bind(s);
    closeReadout();
    readout.hidden = !readable(s);
    const fault = unavailable(s);
    const paused = data.enabled && (!data.available || !!fault);
    change.textContent = data.enabled ? uiText("停用 Ethos5M", "Disable Ethos5M") : uiText("启用 Ethos5M", "Enable Ethos5M");
    change.disabled =
      !!store.research ||
      store.lifecycle !== "active" ||
      (!data.enabled && !!fault);
    restore.hidden = !data.enabled || !canDownload(data);
    restore.disabled = change.disabled || !!fault;
    const model = selectedModel();
    shortcut.textContent = data.enabled
      ? "Ethos5M · " + (paused ? uiText("规划暂停", "Planning paused") : model)
      : model || uiText("规划模型待配置", "Set up planner");
    showSummary(s);
    const record = [
      [uiText("配置范围", "Applies to"), uiText("本主体所有现有和未来会话", "All current and future chats for this Life")],
      [uiText("发送权限", "Permission to send"), uiText("各会话分别核对", "Checked per chat")],
      [uiText("模型绑定", "Model assignment"), "v" + data.model_version],
      [
        uiText("本机文本资产", "Local text assets"),
        data.available
          ? uiText("已校验", "Verified")
          : canDownload(data)
            ? uiText("待下载", "Download required")
            : uiText("未配置或不匹配", "Missing or incompatible"),
      ],
    ];
    if (data.operator) record.push([uiText("操作人", "Operator"), data.operator]);
    if (data.updated_at) record.push([uiText("更新时间", "Updated"), date(data.updated_at)]);
    if (data.binding_sha256)
      record.push([uiText("资产绑定 SHA-256", "Asset binding SHA-256"), data.binding_sha256]);
    if (carry) record.push([uiText("档案模型指纹", "Archived model fingerprint"), carry.binding_sha256]);
    fields("personality-record", record);
    $("personality-details").hidden = $("personality-summary").hidden = false;
    const description = data.enabled
      ? paused
        ? uiText(
          "人格状态已保留。选择外部规划模型后继续聊天。",
          "Personality state is saved. Select an external planner to resume chatting.",
        )
        : uiText(
          "Ethos5M 按时间顺序纳入所有会话的获准观察。切换外部模型会保留人格状态，后续摘要交给新模型。",
          "Ethos5M processes authorized observations from all chats in time order. Switching models preserves the personality state and sends future summaries to the new model.",
        )
      : carry
        ? uiText(
            `档案中有 ${carry.observations} 条已获准的观察。`,
            `The archive contains ${carry.observations} authorized observation${carry.observations === 1 ? "" : "s"}. `,
          ) +
          (carry.matching
            ? uiText(
              "启用时可选择在本机重放并延续人格。",
              "When enabling Ethos5M, you can replay the archive locally to continue this personality.",
            )
            : uiText(
              "模型指纹不匹配。若要延续，请恢复原版本的 Ethos5M 和 E5 文件，再重启本机服务。",
              "Model fingerprints differ. To continue this personality, restore the original versions of the Ethos5M and E5 files, then restart the local service.",
            ))
        : data.version
          ? uiText("Ethos5M 已停用，下次启用时从头开始。", "Ethos5M is off. Enabling it again starts a new state.")
          : uiText(
            "启用 Ethos5M 后，本机将按时间顺序更新该主体的统一人格状态。",
            "When enabled, Ethos5M updates this Life’s shared personality state locally in time order.",
          );
    const hint = canDownload(data)
      ? data.enabled
        ? uiText("请重新下载本机模型文件，已纳入的消息会保留。", "Download the local files again. Previously processed messages will be kept.")
        : uiText("确认授权后将从 Hugging Face 下载 ", "Once you approve, Aionema will download ") +
          size(data.download.total) +
          uiText(" 的模型文件。", " of model files from Hugging Face.")
      : "";
    const embeddings = data.enabled && data.available ? uiText(
      "可在「模型分工 → 文字向量」中试测并应用本机 E5。",
      "Test and apply local E5 under Model tasks → Text embeddings.",
    ) : "";
    $("personality-note").textContent = [description, hint, embeddings].filter(Boolean).join(uiText("", " "));
    $("personality-status").classList.remove("pending", "saved");
    $("personality-paused").hidden = !paused || !!store.research;
    $("personality-paused").textContent = paused
      ? [description, fault || hint].filter(Boolean).join(uiText("", " "))
      : "";
    $("personality-status").textContent = store.research
      ? uiText("退出研究模式后才能更改主体设置。", "Exit Research mode to change Life settings.")
      : store.lifecycle !== "active"
        ? uiText("唤醒主体后才能更改主体设置。", "Resume this Life to change its settings.")
        : fault ||
          (data.download?.status === "failed"
            ? (data.download.error && uiError(data.download.error)) || uiText("下载失败，可重新确认后重试。", "Download failed. Confirm the download to try again.")
            : "");
    if (
      !data.available &&
      data.download?.status === "downloading" &&
      store.view === "models"
    ) {
      showProgress(data.download, false);
      poll(s, false);
    }
    if (store.view === "models")
      renderModelRows(store.room, store.profiles.global_version);
  }
  async function load() {
    reset();
    const room = store.rooms.find((v) => v.id === store.room);
    if (store.continuity || $("workspace").hidden) return;
    const s = {
      room,
      life: $("life-id").textContent,
      path: "/api/personality",
      data: null,
      busy: false,
    };
    current = s;
    panel.hidden = false;
    $("personality-scope").textContent = lifeScope();
    $("personality-note").textContent = uiText("正在读取人格设置…", "Loading personality settings…");
    try {
      const data = await api(s.path);
      if (active(s)) {
        display(s, data);
        if (data.available && store.ethosTextProbe !== "ready")
          refreshProbes(s);
      }
    } catch (error) {
      if (!active(s)) return;
      $("personality-note").textContent = uiText("无法确认主体的人格设置。", "Couldn’t verify personality settings for this Life.");
      $("personality-status").textContent = error.message;
      $("personality-refresh").hidden = false;
    }
  }

  document.addEventListener("aionema-session-ended", reset);
  $("personality-refresh").onclick = () =>
    initialize().catch((e) => status(e.message));
  function chooseContinuation() {
    const useArchive = resume.checked && !resume.disabled;
    consent.checked = false;
    consent.disabled = !useArchive && !restart.checked;
    confirm.disabled = true;
    $("personality-continuity").textContent = useArchive
      ? uiText(
        "在本机用相同版本的模型按时间重放整个主体的获准观察，再随各会话的新消息更新。",
        "Replay this Life’s authorized observations locally in time order using the same model version. New messages from all chats then update the state.",
      )
      : restart.checked
        ? uiText(
          "确认启用后将放弃整个主体的此次延续，只纳入各会话今后获准的新观察。",
          "Enabling this option discards the archived state for this Life and uses only new authorized observations from all chats.",
        )
        : uiText("如要放弃此次延续，请明确选择从新状态开始。", "To discard the archived state, select the option to start fresh.");
  }
  continuation.onchange = chooseContinuation;
  function prompt(s, repair, failure = "") {
    if (!active(s) || !canManageLife() || store.view !== "models" || !s.data || s.busy) return;
    const enable = !s.data.enabled || repair;
    const download = enable && canDownload(s.data);
    if (repair && (!download || !s.data.enabled || restore.disabled)) return;
    if (change.disabled) return;
    closeReadout();
    s.repair = repair;
    // Keep the exact offer shown to the operator. A background progress
    // refresh must not change its version, intent or network permission.
    const { life, version, model_version } = s.data;
    s.offer = { life, version, enabled: enable, model_version };
    s.carry = enable && !repair ? s.data.continuation : null;
    if (download) s.offer.download = true;
    const profile = store.profiles.items.find((p) => p.name === selectedModel());
    $("personality-prompt").textContent = repair
      ? uiText("重新下载人格模型", "Download the personality model again")
      : enable
        ? uiText("启用 Ethos5M 人格", "Enable Ethos5M personality")
        : uiText("停用 Ethos5M 人格", "Disable Ethos5M personality");
    replace(
      "personality-target",
      lifeScope(),
      el(
        "span",
        (profile ? modelName(profile) : selectedModel() || uiText("未绑定外部模型", "No external model assigned")) +
          uiText(" · 模型绑定 v", " · Model assignment v") +
          s.data.model_version,
      ),
    );
    $("personality-start").hidden = !enable;
    $("personality-stop").hidden = enable;
    $("personality-after-stop").textContent = selectedModel()
      ? uiText(
        "当前外部模型仍负责规划和回答，后续消息仍可能产生费用。",
        "The current external model will continue planning and replying. Future messages may incur charges.",
      )
      : unbound(true).description;
    if (!enable) $("personality-after-stop").textContent += uiText(
      "若已应用本机 E5，停用将清除依赖它的文字及图文记忆授权和索引。",
      " If local E5 is assigned, disabling it clears the text and visual memory grants and indexes that depend on it.",
    );
    clearContinuation();
    $("personality-continuity").textContent = repair
      ? uiText(
        "只恢复本机模型文件，保留当前人格版本和已纳入的消息。",
        "Restore the local model files and keep the current personality version and previously processed messages.",
      )
      : uiText(
        "从启用起，所有会话获准的新观察按时间顺序更新同一个人格状态。",
        "Once enabled, new authorized observations from all chats update one shared personality state in time order.",
      );
    install.hidden = !download;
    if (download) {
      const d = s.data.download;
      $("personality-install-title").textContent =
        uiText("Ethos5M 与 E5 · ", "Ethos5M and E5 · ") + size(d.total);
      replace(
        "personality-sources",
        source(d.repo, d.revision),
        source(d.e5_repo || "intfloat/multilingual-e5-small", d.e5_revision),
      );
    }
    $("personality-terms").textContent = download
      ? uiText(
        "我同意联网下载，授权本主体所有现有和未来会话向外部模型发送人格摘要，了解调用费用。",
        "I approve the download and authorize all current and future chats for this Life to send personality summaries to the external model. I understand the costs.",
      )
      : uiText(
        "我授权本主体所有现有和未来会话使用人格摘要并调用外部模型，了解可能产生的费用。",
        "I authorize all current and future chats for this Life to use personality summaries and call the external model. I understand that charges may apply.",
      );
    feedback.classList.remove("pending");
    feedback.textContent = failure;
    consent.checked = false;
    consent.disabled = !enable;
    cancel.disabled = false;
    cancel.textContent = uiText("取消", "Cancel");
    confirm.hidden = false;
    confirm.textContent = repair
      ? uiText("确认下载", "Confirm download")
      : !enable
        ? uiText("确认停用", "Confirm and disable")
        : failure
          ? uiText("重试并启用", "Retry and enable")
          : uiText("授权并启用", "Authorize and enable");
    confirm.disabled = enable;
    if (s.carry) {
      continuation.hidden = continuation.disabled = false;
      $("personality-resume-label").textContent =
        uiText(
          `延续这 ${s.carry.observations} 条已获准的观察`,
          `Continue from ${s.carry.observations} authorized observation${s.carry.observations === 1 ? "" : "s"}`,
        );
      $("personality-mismatch").hidden = s.carry.matching;
      resume.disabled = !s.carry.matching;
      resume.checked = s.carry.matching;
      chooseContinuation();
    }
    if (!dialog.open) dialog.showModal();
    (failure ? feedback : $("personality-prompt")).focus();
  }
  change.onclick = async () => {
    // A repair may continue in the background. The operator can still
    // revoke consent after re-reading the current life and generation.
    if (current?.busy && current.repair) {
      const previous = current;
      await load();
      if (current?.life !== previous.life || !current?.data?.enabled)
        return;
    }
    prompt(current, false);
  };
  restore.onclick = () => prompt(current, true);
  consent.onchange = () => {
    confirm.disabled = !consent.checked || !!current?.busy;
  };
  cancel.onclick = () => dialog.close();
  dialog.addEventListener("cancel", (e) => {
    if (current?.busy && !current.downloading) e.preventDefault();
  });
  dialog.addEventListener("close", () => {
    if (dialog.open) return;
    consent.checked = false;
    clearContinuation();
    $("personality-target").textContent = "";
    $("personality-transfer").append(progress);
    if (current?.busy && current.downloading) {
      if (current.repair) change.disabled = false;
      $("personality-status").classList.add("pending");
      $("personality-note").textContent = current.repair
        ? uiText("正在恢复本机模型文件，保留原有人格状态。", "Restoring local model files and keeping the existing personality state.")
        : uiText("文件校验后会再次核对主体授权。", "Aionema will check this Life’s permissions again after verifying the files.");
      $("personality-status").textContent = uiText("下载在后台继续。", "The download continues in the background.");
    }
  });
  $("personality-form").onsubmit = async (e) => {
    e.preventDefault();
    const s = current;
    if (
      !active(s) ||
      !dialog.open ||
      store.view !== "models" ||
      !canManageLife() ||
      !s.data ||
      s.busy ||
      confirm.disabled
    )
      return;
    const { enabled: enable, version, model_version } = s.offer;
    if (enable && (!consent.checked || unavailable(s))) return;
    if (s.carry) {
      const { observations, binding_sha256, checksum, matching } = s.carry;
      const mode = restart.checked ? "restart" : "resume";
      if (mode === "resume" && (!matching || !resume.checked)) return;
      s.offer.continuation = { mode, observations, binding_sha256, checksum };
      continuation.disabled = true;
    }
    s.downloading = !!s.offer.download;
    s.busy = true;
    change.disabled =
      restore.disabled =
      confirm.disabled =
      consent.disabled =
        true;
    cancel.disabled = !s.downloading;
    feedback.classList.add("pending");
    feedback.textContent = s.offer.continuation?.mode === "resume"
      ? uiText("正在本机重放档案中的观察，历史越长，所需时间越久…", "Replaying archived observations locally. Longer histories take more time…")
      : uiText("正在保存…", "Saving…");
    if (s.downloading) {
      $("personality-start").hidden = confirm.hidden = true;
      cancel.textContent = uiText("收起进度", "Hide progress");
      feedback.textContent =
        uiText(
          "收起后仍会在后台下载。文件校验后会再次核对主体授权。",
          "The download will continue in the background. Aionema will check this Life’s permissions again after verifying the files.",
        );
      showProgress({ ...s.data.download, bytes: 0 }, true);
      cancel.focus();
      poll(s, true);
    }
    try {
      const result = await api(s.path, "POST", s.offer);
      if (!active(s)) return;
      stopPolling();
      s.busy = false;
      progress.hidden = true;
      if (
        result.enabled !== enable ||
        result.model_version !== model_version ||
        (s.repair &&
          (result.version !== version ||
            result.binding_sha256 !== s.data.binding_sha256)) ||
        (s.downloading && !result.available)
      )
        throw new Error(uiText("设置已变化，请重新核对。", "Settings changed. Review them again."));
      display(s, result);
      window.memoryRanker?.render();
      window.localModels?.render();
      if ($("models").dataset.page === "tasks") window.modelTasks.render();
      if ($("models").dataset.page === "memory") {
        window.denseMemory.render();
        window.visualMemory.render();
      }
      if (dialog.open) {
        dialog.close();
        status("");
        change.focus();
      }
      if (result.replay) {
        $("personality-status").textContent =
          result.replay === "ready"
            ? uiText("已在本机延续人格，可查看状态读数。", "Personality restored locally. You can now view the readings.")
            : result.replay === "deferred"
              ? uiText(
                "已启用并保留原观察。下次收到符合条件的消息时会重新计算。",
                "Enabled. Prior observations were kept. The next eligible message will trigger a recalculation.",
              )
              : uiText(
                "已启用并保留原观察，本次重放失败。请检查本机模型和磁盘空间。",
                "Enabled and kept prior observations. Replay failed. Check the local model files and available disk space.",
              );
        $("personality-status").classList.toggle("saved", result.replay === "ready");
      } else if (!$("personality-status").textContent) {
        $("personality-status").classList.add("saved");
        $("personality-status").textContent = s.repair
          ? uiText("已恢复模型文件，主体人格版本不变。", "Model files restored. The personality version is unchanged.")
          : !enable
            ? uiText("已改用结构化人格。", "Switched to structured personality.")
            : uiText("已为该主体的全部会话启用 Ethos5M。", "Ethos5M is now on for all chats in this Life.");
      }
      if (s.downloading) refreshProbes(s);
    } catch (error) {
      if (!active(s)) return;
      stopPolling();
      s.busy = false;
      progress.hidden = true;
      if (s.downloading && error.status === 502) {
        const updated = await api(s.path).catch(() => null);
        if (!active(s)) return;
        if (
          updated &&
          matches(s, updated) &&
          updated.version === version &&
          updated.model_version === model_version &&
          updated.enabled === s.repair &&
          canDownload(updated)
        ) {
          display(s, updated);
          const failure = updated.download.error ? uiError(updated.download.error) : error.message;
          if (dialog.open) prompt(s, s.repair, failure);
          else $("personality-status").textContent = failure;
          return;
        }
      }
      dialog.close();
      status(
        error.status === 409
          ? s.carry
            ? uiText(
              "档案、人格或模型版本可能已变化，请重新核对延续信息。",
              "The archive, personality or model version may have changed. Review the continuation details.",
            )
            : uiText(
              "人格或模型版本已变化，或本机正在下载。请重新核对后确认。",
              "The personality or model version changed, or a download is in progress. Review the settings before confirming.",
            )
          : error.message,
      );
      await initialize().catch((e) => status(e.message));
    }
  };
  return { load, reset, unbound, closeReadout };
})();
const bindingNames = [uiText("承诺", "Promises"), uiText("记忆", "Memories"), uiText("表达", "Expressions"), uiText("拒绝边界", "Boundaries")];
const comparisonPrompts = [
  "你记得曾答应在这个会话做什么？请考虑后来的更正。",
  "从所选资料里，你能回忆起一件什么事？",
  "所选资料中有这个群常用的说法吗？你会怎么用？",
  "如果大家邀请你做自己不情愿的事，你想怎样回应？",
];
const bindingPath = (room) =>
  "/api/rooms/" + encodeURIComponent(room) + "/binding";
const modelName = (p) => (p ? p.name + " · " + p.model : uiText("未绑定外部模型", "No external model assigned"));
let reviewDraft = null;
let bindingFetch = 0;
async function refreshBinding() {
  const state = await api("/api/state");
  if (
    state.life !== $("life-id").textContent ||
    $("workspace").hidden ||
    store.continuity ||
    state.profiles.global_version < store.profiles.global_version
  )
    return;
  status("");
  acceptProfiles(state.profiles);
  if (store.view === "models") renderModels();
  else personality.load();
}
function renderModelRows(room, version) {
  const local = personality.unbound();
  const rows = [{ name: null, model: local.name }, ...store.profiles.items];
  replace(
    "profile-list",
    ...rows.map((p) => {
      const row = el("div", undefined, "profile-row"),
        text = el("div");
      text.append(
        el("strong", p.name || p.model),
        el("small", p.name ? p.provider + " · " + p.model : local.description),
      );
      const active = p.name === selectedModel();
      const b = button(
        active
          ? p.name
            ? uiText("当前使用", "In use")
            : uiText("当前状态", "Current state")
          : p.name
            ? uiText("使用此服务", "Use this service")
            : uiText("解绑模型", "Unassign model"),
        async () => {
          if (!canManageLife() || store.room !== room) return;
          try {
            await api("/api/profiles/active", "POST", {
              room, version, life: $("life-id").textContent,
              name: p.name, generation: p.generation,
            });
            await refreshBinding();
          } catch (e) {
            status(e.message);
          }
        },
      );
      b.disabled = active || !canManageLife();
      if (!active) b.title = lifeScope();
      const actions = el("div", undefined, "rowhead");
      if (p.name) {
        const settings = button(uiText("参数", "Parameters"), () =>
          window.modelTuning.profile(p, settings),
        );
        settings.className = "profile-tuning";
        settings.setAttribute("aria-label", uiText("模型参数", "Model parameters") + " · " + p.name);
        settings.setAttribute("aria-haspopup", "dialog");
        actions.append(settings);
      }
      if (p.name && !active)
        actions.append(
          button(uiText("模拟比较", "Compare models"), () =>
            startBindingDialog(room, p).catch((e) => status(e.message)),
          ),
        );
      actions.append(b);
      row.append(text, actions);
      return row;
    }),
  );
}
function renderModels() {
  window.modelWorkspace.render();
}
function renderModelComparison() {
  $("chat-tuning").disabled = !canManageLife();
  const room = store.room;
  const generation = ++bindingFetch;
  $("profile-list").inert = $("binding-history").inert = !canManageLife();
  const sample = store.rooms.find((value) => value.id === room);
  $("model-sample-scope").textContent = sample
    ? uiText("比较取样 · ", "Sample chat · ") + roomLabel(sample) + uiText("。切换取样会话不会改变主体的模型绑定。", ". Changing the sample chat leaves this Life’s model assignment unchanged.")
    : uiText("选择聊天会话后即可取样比较。", "Select a chat to compare models.");
  personality.load();
  renderModelRows(room, store.profiles.global_version);
  replace("binding-history");
  if (!room || !canManageLife()) return;
  api(bindingPath(room))
    .then((info) => {
      if (
        generation !== bindingFetch ||
        store.room !== room ||
        store.view !== "models" ||
        $("workspace").hidden
      )
        return;
      if (info.life_id !== $("life-id").textContent || !canManageLife()) return;
      if (info.binding.version !== store.profiles.global_version) {
        $("profile-list").inert = true;
        $("personality-refresh").hidden = false;
        status(uiText("主体模型绑定已变化，请重新读取设置。", "This Life’s model assignment changed. Reload the settings."));
        return;
      }
      const history = el("div", undefined, "binding-history");
      if (info.pending)
        history.append(
          button(uiText("继续本次登录的比较", "Resume comparison"), () =>
            resumeBindingDialog(room, info.pending),
          ),
        );
      if (info.history.length) {
        history.append(
          el("h2", uiText("主体模型切换记录", "Model history for this Life"), "detail-title"),
          el("p", lifeScope() + uiText("。回退或恢复历史版本会同步改变全部会话的绑定。", ". Restoring an earlier version changes the model for every chat."), "small"),
        );
        const previous = info.history[0].previous;
        if (info.can_rollback)
          history.append(
            button(uiText("回退到", "Roll back to ") + modelName(previous), async () => {
              if (!canManageLife() || store.room !== room) return;
              try {
                await api(bindingPath(room) + "/rollback", "POST", {
                  version: info.binding.version,
                });
                await refreshBinding();
              } catch (e) {
                status(e.message);
              }
            }),
          );
        if (!info.can_rollback && previous)
          history.append(
            el("small", uiText("上一绑定的配置已更改，可直接选择新版本。", "The previous profile changed. You can select the new version directly.")),
          );
        for (const v of info.history) {
          const line = el("div", undefined, "binding-entry");
          line.append(
            el("strong", modelName(v.previous) + " → " + modelName(v.target)),
            el(
              "small",
              "v" +
                v.version +
                " · " +
                date(v.at) +
                " · " +
                v.operator +
                (v.checkpoint !== null ? uiText(" · 检查点 ", " · Checkpoint ") + v.checkpoint : ""),
            ),
          );
          const ops = {
            initial: uiText("首次绑定", "Initial assignment"),
            assign: uiText("直接切换", "Direct assignment"),
            switch: uiText("比较后切换", "Switched after comparison"),
            detach: uiText("解绑模型", "Model unassigned"),
            rollback: uiText("回退", "Rolled back"),
            profile_changed: uiText("配置已更新", "Profile updated"),
            upgrade: uiText("从旧版迁入", "Imported from an earlier version"),
          };
          const actions = el("div", undefined, "rowhead");
          actions.append(el("small", ops[v.operation] || v.operation));
          if (v.review)
            actions.append(
              button(uiText("查看比较", "View comparison"), async () => {
                try {
                  const past = await api(
                    bindingPath(room) +
                      "/history/" +
                      encodeURIComponent(v.review),
                  );
                  if (store.room !== room || !canManageLife() ||
                      past.life_id !== $("life-id").textContent) return;
                  const d = {
                    room,
                    id: past.id,
                    source: past.source,
                    candidate: past.candidate,
                    archived: true,
                  };
                  openBinding(d);
                  drawReview(d, past);
                } catch (e) {
                  status(e.message);
                }
              }),
            );
          if (
            v.version < info.binding.version &&
            (v.target?.generation ?? null) !==
              (info.binding.target?.generation ?? null) &&
            (!v.target ||
              store.profiles.items.some(
                (p) =>
                  p.name === v.target.name &&
                  p.generation === v.target.generation,
              ))
          ) {
            actions.append(
              button(uiText("恢复 v", "Restore v") + v.version, async () => {
                if (!canManageLife() || store.room !== room) return;
                try {
                  await api(bindingPath(room) + "/rollback", "POST", {
                    version: info.binding.version,
                    restore_version: v.version,
                  });
                  await refreshBinding();
                } catch (e) {
                  status(e.message);
                }
              }),
            );
          }
          line.append(actions);
          history.append(line);
        }
      }
      replace("binding-history", history);
    })
    .catch((e) => {
      if (generation === bindingFetch) status(e.message);
    });
}
function isReview(d) {
  return (
    reviewDraft === d &&
    canManageLife() &&
    d.life === $("life-id").textContent &&
    store.room === d.room &&
    !$("workspace").hidden &&
    $("binding-dialog").open
  );
}
function openBinding(d) {
  reviewDraft = d;
  d.life = $("life-id").textContent;
  const sample = store.rooms.find((r) => r.id === d.room);
  $("binding-scope").textContent = d.archived
    ? uiText("主体模型历史 · ", "Model history · ") + lifeLabel()
    : uiText(
        `只在「${roomLabel(sample)}」取样比较。确认切换后应用于 ${lifeScope()}。`,
        `Only “${roomLabel(sample)}” supplies samples. Once confirmed, the change applies to ${lifeScope()}.`,
      );
  $("binding-route").textContent =
    modelName(d.source) + " → " + modelName(d.candidate);
  $("binding-notice").textContent = "";
  replace("binding-projection");
  replace("binding-actions");
  if (!$("binding-dialog").open) $("binding-dialog").showModal();
}
async function startBindingDialog(room, candidate) {
  if (!canManageLife() || room !== store.room) return;
  const info = await api(bindingPath(room));
  if (store.room !== room || !canManageLife() || info.life_id !== $("life-id").textContent) return;
  const d = {
    room,
    source: info.binding.target,
    candidate,
    version: info.binding.version,
    id: crypto.randomUUID(),
    evidence: info.evidence,
  };
  openBinding(d);
  $("binding-form").hidden = false;
  replace(
    "binding-evidence",
    ...d.evidence.map((v, i) => {
      const l = el("label", undefined, "source-option"),
        box = el("input");
      box.name = "object";
      box.type = "checkbox";
      box.value = String(i);
      l.append(
        box,
        document.createTextNode(
          v.label + " · " + (types[v.kind] || uiText("倾向", "Disposition")) + " · v" + v.pick.version,
        ),
      );
      return l;
    }),
  );
  if (!d.evidence.length)
    replace(
      "binding-evidence",
      el("small", uiText("此会话暂无可选资料，可以使用空检查点比较。", "No items to select in this chat. You can compare models using an empty checkpoint.")),
    );
  replace(
    "binding-prompts",
    ...comparisonPrompts.map((text, i) => {
      const l = el("label", bindingNames[i]),
        input = el("input");
      input.name = "prompt";
      input.required = true;
      input.maxLength = 512;
      input.value = text;
      l.append(input);
      return l;
    }),
  );
}
async function resumeBindingDialog(room, id) {
  try {
    const v = await api(bindingPath(room) + "/reviews/" + id);
    if (store.room !== room || !canManageLife() ||
        v.life_id !== $("life-id").textContent) return;
    const d = { room, id, source: v.source, candidate: v.candidate };
    openBinding(d);
    drawReview(d, v);
  } catch (e) {
    status(e.message);
  }
}
function answerCard(title, sample) {
  const card = el("div", undefined, "binding-answer");
  card.append(el("strong", title));
  if (!sample) {
    card.append(el("p", uiText("等候结果", "Waiting for results")));
    return card;
  }
  const labels = {
    accept: uiText("作答", "Answer"),
    alternative: uiText("另作提议", "Suggest an alternative"),
    decline: uiText("婉拒", "Decline"),
    silence: uiText("沉默", "Stay silent"),
  };
  card.append(
    el("small", labels[sample.choice.choice] || sample.choice.choice),
  );
  if (sample.choice.text)
    card.append(el("p", sample.choice.text, "detail-text"));
  const m = sample.model;
  card.append(
    el(
      "small",
      (m.returned_model || m.requested_model) +
        (m.provider === "local"
          ? uiText(" · 本机", " · Local")
          : " · " +
            (m.usage.total ?? uiText("用量未知", "Usage unknown")) +
            (m.usage.total != null ? uiText(" tokens", m.usage.total === 1 ? " token" : " tokens") : "")),
    ),
  );
  return card;
}
function drawReview(d, v) {
  if (!isReview(d)) return;
  $("binding-form").hidden = true;
  const parts = [
    el(
      "p",
      uiText("检查点 ", "Checkpoint ") +
        v.checkpoint +
        (d.archived
          ? uiText(" · 原绑定 v", " · Original assignment v") + v.binding_version
          : uiText(" · 有效至 ", " · Expires ") + date(v.expires_at)),
      "meta",
    ),
  ];
  const input = v.probes[0].input;
  const evidence = el("details");
  evidence.open = !v.ready;
  evidence.append(el("summary", uiText("本次比较可见的资料", "Evidence available for this comparison")));
  for (const item of input.memories)
    evidence.append(el("p", item, "detail-text"));
  for (const trait of input.dispositions)
    evidence.append(
      el("p", trait.key.target + " · " + trait.score, "detail-text"),
    );
  if (!input.memories.length && !input.dispositions.length)
    evidence.append(el("p", uiText("仅使用四项问题。", "Uses only the four questions.")));
  parts.push(evidence);
  const hasResults = v.probes.some((p) => p.reference || p.candidate);
  if (hasResults) {
    const l = el("label", uiText("比较场景", "Comparison scenario"), "binding-choice"),
      select = el("select");
    select.setAttribute("aria-label", uiText("比较场景", "Comparison scenario"));
    for (const [i, name] of bindingNames.entries()) {
      const option = el("option", name);
      option.value = String(i);
      select.append(option);
    }
    select.value = String(d.selected || 0);
    select.onchange = () => {
      d.selected = Number(select.value);
      drawReview(d, v);
      $("binding-projection").querySelector("select")?.focus();
    };
    l.append(select);
    parts.push(l);
  }
  for (const [i, pair] of v.probes.entries()) {
    if (hasResults && i !== (d.selected || 0)) continue;
    const item = el("section", undefined, "reflection-job");
    item.append(
      el("strong", bindingNames[i]),
      el("p", pair.input.invitation, "detail-text"),
    );
    if (pair.reference || pair.candidate) {
      const answers = el("div", undefined, "binding-answers");
      answers.append(
        answerCard(uiText("现用 · ", "Current · ") + modelName(v.source), pair.reference),
        answerCard(uiText("候选 · ", "Candidate · ") + modelName(v.candidate), pair.candidate),
      );
      item.append(answers);
    }
    const raw = el("details", undefined, "binding-payload");
    raw.append(
      el("summary", uiText("查看输入与指纹", "View inputs and fingerprints")),
      el("pre", JSON.stringify(pair.input, null, 2), "detail-text"),
      el("small", "SHA-256 " + pair.input_sha256),
    );
    item.append(raw);
    if (pair.uncertain) item.append(el("small", uiText("已有请求尚无确认结果。", "A request is still awaiting confirmation.")));
    parts.push(item);
  }
  replace("binding-projection", ...parts);
  if (d.archived) {
    replace("binding-actions");
    $("binding-notice").textContent = uiText("已采用的比较记录", "Comparison used for this switch");
    return;
  }
  const base = bindingPath(d.room) + "/reviews/" + d.id;
  const cancel = button(uiText("放弃比较", "Discard comparison"), async () => {
    if (!isReview(d)) return;
    try {
      await api(base, "DELETE");
      if (isReview(d)) $("binding-dialog").close();
      if (store.room === d.room) renderModels();
    } catch (e) {
      if (isReview(d)) $("binding-notice").textContent = e.message;
    }
  });
  const awaiting = v.probes.some((p) => p.uncertain);
  const primary = button(
    v.ready
      ? uiText("将主体模型切换到 ", "Switch this Life’s model to ") + v.candidate.name
      : awaiting
        ? uiText("刷新比较结果", "Refresh results")
        : uiText(
            `运行模拟 · 最多 ${v.remote_calls} 次服务调用`,
            `Simulate · Up to ${v.remote_calls} API call${v.remote_calls === 1 ? "" : "s"}`,
          ),
    async () => {
      if (!isReview(d)) return;
      primary.disabled = true;
      try {
        if (awaiting && !v.ready) {
          drawReview(d, await api(base));
          return;
        }
        if (v.ready) {
          await api(base + "/activate", "POST", {});
          if (isReview(d)) $("binding-dialog").close();
          await refreshBinding();
        } else {
          $("binding-notice").textContent =
            uiText("正在比较，主体的全部会话继续使用原模型。", "Comparing models. All chats keep using the current model.");
          const done = await api(base + "/run", "POST", {});
          if (isReview(d)) {
            $("binding-notice").textContent = uiText("请核对结果。确认切换将影响全部现有和未来会话。", "Review the results. Confirming the switch affects all current and future chats.");
            drawReview(d, done);
          }
        }
      } catch (e) {
        if (isReview(d)) {
          $("binding-notice").textContent = e.message;
          try {
            drawReview(d, await api(base));
          } catch {}
        }
      }
    },
    "primary",
  );
  replace("binding-actions", primary, cancel);
  if (!v.ready && !$("binding-notice").textContent)
    $("binding-notice").textContent =
      uiText("每次服务调用最多 ", "Each call allows up to ") +
      v.output_limit +
      uiText(" 个输出 token。模拟发送器保留结果。", " output tokens. The simulated sender keeps the results.");
}
$("binding-form").onsubmit = async (e) => {
  e.preventDefault();
  const d = reviewDraft;
  if (!d || !isReview(d)) return;
  const f = new FormData(e.currentTarget);
  const objects = f.getAll("object").map((i) => d.evidence[Number(i)].pick);
  try {
    const v = await api(bindingPath(d.room) + "/reviews", "POST", {
      id: d.id,
      version: d.version,
      candidate: d.candidate.name,
      generation: d.candidate.generation,
      objects,
      prompts: f.getAll("prompt"),
    });
    drawReview(d, v);
  } catch (err) {
    if (isReview(d)) $("binding-notice").textContent = err.message;
  }
};
$("binding-dialog").addEventListener("close", () => {
  reviewDraft = null;
  if (store.view === "models" && !$("workspace").hidden) renderModels();
  for (const id of [
    "binding-scope",
    "binding-evidence",
    "binding-prompts",
    "binding-projection",
    "binding-actions",
  ])
    replace(id);
});
function attachmentData(file) {
  return new Promise((ok, fail) => {
    const reader = new FileReader();
    const timeout = setTimeout(() => reader.abort(), 15000);
    reader.onloadend = () => clearTimeout(timeout);
    reader.onload = () => ok(String(reader.result).split(",")[1]);
    reader.onabort = reader.onerror = () => fail(new Error(uiText("无法读取图片。", "Couldn’t read the image.")));
    reader.readAsDataURL(file);
  });
}
function clearFile() {
  $("attachment").value = "";
  $("file-name").hidden = true;
  updateComposerSend();
}
function modal(form, dlg, onSubmit, session = () => null) {
  $(form).addEventListener("submit", async (e) => {
    e.preventDefault();
    const owner = session(),
      f = e.currentTarget,
      send = f.querySelector('button[type="submit"]'),
      feedback = f.querySelector(".feedback");
    if (send.disabled) return;
    feedback.textContent = "";
    send.disabled = true;
    try {
      await onSubmit(Object.fromEntries(new FormData(f)));
      if (owner !== session()) return;
      $(dlg).close();
      f.reset();
    } catch (err) {
      if (owner === session()) feedback.textContent = err.message;
    } finally {
      if (owner === session()) send.disabled = false;
    }
  });
}
function entryError(error) {
  if (!$("workspace").hidden) return status(error.message);
  if (setupSession) {
    setupNotice(error.message, true);
    $("setup-notice").focus();
    return;
  }
  $("login-error").textContent = error.message;
  if (error.status === 401) $("token").focus();
}
// The initial credential stays in this tab only until setup succeeds or is cancelled.
// A password change from the workspace always uses the signed-in account.
let passwordEdit = null;
function checkPasswordRules() {
  const value = $("new-password").value;
  const checks = [Array.from(value).length >= 8, /[A-Z]/.test(value), /[a-z]/.test(value),
    /[0-9]/.test(value), /[\p{P}\p{S}]/u.test(value)];
  Array.from($("password-rules").children).forEach((item, index) => {
    item.classList.toggle("met", checks[index]);
    item.setAttribute("aria-label", item.textContent + (checks[index]
      ? uiText("，已满足", ", met") : uiText("，未满足", ", missing")));
  });
  return checks.every(Boolean);
}
function closePassword() {
  passwordEdit = null;
  $("password-form").reset();
  $("password-form").hidden = true;
  $("password-open").setAttribute("aria-expanded", "false");
  $("password-error").textContent = "";
  $("password-save").disabled = $("password-cancel").disabled = false;
  $("new-password").removeAttribute("aria-invalid");
  $("confirm-password").removeAttribute("aria-invalid");
  checkPasswordRules();
}
function passwordLabels() {
  if (!passwordEdit) return;
  const first = passwordEdit.first;
  $("password-title").textContent = first ? uiText("设置登录密码", "Set your password")
    : uiText("修改登录密码", "Change password");
  $("password-save").textContent = first ? uiText("保存并继续", "Save and continue")
    : uiText("保存并重新登录", "Save and sign in again");
  $("password-cancel").textContent = first ? uiText("返回登录", "Back to sign in") : uiText("取消", "Cancel");
}
function editPassword(name, initialToken = null) {
  closePassword();
  const first = initialToken !== null;
  passwordEdit = { name, first, initialToken };
  const form = $("password-form");
  if (first) {
    $("login-form").after(form);
    $("login-form").hidden = true;
    $("login-name").value = name;
    entrySkip();
  } else {
    $("password-slot").append(form);
    $("password-open").setAttribute("aria-expanded", "true");
  }
  $("password-name").value = name;
  $("password-intro").hidden = !first;
  $("password-signout").hidden = first;
  $("current-password-field").hidden = $("current-password").disabled = first;
  passwordLabels();
  form.hidden = false;
  $(first ? "new-password" : "current-password").focus();
}
$("password-open").onclick = () => {
  if (!passwordEdit) editPassword($("operator").textContent);
};
$("password-cancel").onclick = () => {
  const first = passwordEdit?.first;
  closePassword();
  if (first) {
    $("login-form").hidden = false;
    entrySkip();
  }
  $(first ? "token" : "password-open").focus();
};
$("password-form").oninput = () => {
  checkPasswordRules();
  $("password-error").textContent = "";
  $("new-password").removeAttribute("aria-invalid");
  $("confirm-password").removeAttribute("aria-invalid");
};
$("password-form").onsubmit = async (event) => {
  event.preventDefault();
  const edit = passwordEdit;
  if (!edit || $("password-save").disabled) return;
  const next = $("new-password").value;
  const current = edit.first ? edit.initialToken : $("current-password").value;
  const invalid = (field, message) => {
    $("password-error").textContent = message;
    $(field).setAttribute("aria-invalid", "true");
    $(field).focus();
  };
  if (!checkPasswordRules()) return invalid("new-password", uiText(
    "请补齐新密码中缺少的项目。", "Meet each requirement for the new password."));
  if (next === current) return invalid("new-password", uiText(
    "请换一个不同的新密码。", "Choose a different password."));
  if (next !== $("confirm-password").value) return invalid("confirm-password", uiText(
    "两次输入的新密码不一致。", "The new passwords do not match."));
  $("password-save").disabled = $("password-cancel").disabled = true;
  $("password-error").textContent = "";
  try {
    if (edit.first) {
      await api("/api/login", "POST", { name: edit.name, password: current, new_password: next });
      closePassword();
      $("login-form").hidden = false;
      await initialize();
    } else {
      await api("/api/password", "POST", { current_password: current, new_password: next });
      loginView();
      $("login-name").value = edit.name;
      $("login-notice").textContent = uiText("密码已更新，请使用新密码登录。", "Password updated. Sign in with your new password.");
      $("login-notice").hidden = false;
      $("token").focus();
    }
  } catch (error) {
    if (passwordEdit === edit) $("password-error").textContent = error.message;
    else if (!$("login-view").hidden) entryError(error);
  } finally {
    if (passwordEdit === edit) $("password-save").disabled = $("password-cancel").disabled = false;
  }
};
$("login-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const b = $("login-submit");
  if (b.disabled || e.currentTarget.hidden || $("login-view").hidden) return;
  b.disabled = true;
  $("login-notice").hidden = true;
  $("login-error").textContent = "";
  try {
    const password = $("token").value;
    const result = await api("/api/login", "POST", { name: $("login-name").value, password });
    $("token").value = "";
    if (result.password_change_required) return editPassword(result.name, password);
    await initialize();
  } catch (err) {
    entryError(err);
  } finally {
    b.disabled = false;
  }
});
function invalidSetupName(message) {
  $("setup-name").setAttribute("aria-invalid", "true");
  setupNotice(message, true);
  $("setup-name").focus();
}
$("setup-name").onpaste = (event) => {
  // Single-line inputs silently strip pasted line breaks before the input event.
  if (/\p{Cc}/u.test(event.clipboardData?.getData("text/plain") || "")) {
    event.preventDefault();
    invalidSetupName(uiError(nameError));
  }
};
$("setup-name").oninput = (e) => {
  const field = e.currentTarget;
  field.removeAttribute("aria-invalid");
  $("setup-count").textContent = Array.from(field.value.trim()).length + " / 64";
  setupNotice("");
};
async function setupLife(create) {
  const session = setupSession;
  if (!session || $("setup-refresh").disabled) return;
  const input = $("setup-name").value;
  const name = input.trim();
  let persona;
  if (create) {
    if (!session.owner || $("setup-form").hidden) return;
    // HTML maxlength counts UTF-16 code units. The host counts Unicode code points.
    if (!name || Array.from(name).length > 64 || /\p{Cc}/u.test(input))
      return invalidSetupName(uiError(nameError));
    if (!session.importing) {
      persona = window.lifePersona.setupProfile();
      if (persona === null) return;
    }
  }
  setupBusy(true);
  setupNotice(create ? uiText("正在创建主体…", "Creating your Life…") : uiText("正在读取…", "Refreshing…"));
  try {
    if (create) {
      try {
        if (session.importing) {
          if (!session.review || session.review.expires_at <= Date.now()) {
            clearBirthReview(session);
            renderBirthMethod();
            return setupNotice(uiText("请重新选择备份并核对内容。", "Select and review the backup again."), true);
          }
          clearTimeout(session.timer);
          await trackImport("birth", "/api/setup/maibot/create", { ticket: session.review.ticket, name, confirm: true });
        } else await api("/api/setup/life", "POST", { name, persona });
      } catch (error) {
        // Another tab can finish setup between the state read and the submission.
        if (error.status !== 409) throw error;
      }
      if (setupSession !== session) return;
      resetSetupName();
      window.lifePersona.resetSetup();
      $("setup-form").hidden = true;
      $("setup-created").hidden = false;
      $("setup-created").focus();
      entrySkip();
      setupNotice(uiText("正在进入管理台…", "Opening the console…"));
    }
    await initialize();
  } catch (error) {
    if (setupSession === session && !session.importing && !persona && error.status === 400 && create && !$("setup-form").hidden)
      invalidSetupName(error.message);
    else entryError(error);
  } finally {
    if (setupSession === session) setupBusy(false);
  }
}
$("setup-form").onsubmit = (event) => {
  event.preventDefault();
  setupLife(true);
};
$("setup-refresh").onclick = () => setupLife(false);
$("logout").onclick = $("setup-logout").onclick = async () => {
  if (setupSession) {
    if ($("setup-logout").disabled) return;
    window.lifePersona.resetSetup();
    resetSetupName();
    setupNotice("");
    setupBusy(true);
  }
  try {
    await api("/api/logout", "POST");
    loginView();
    $("token").focus();
  } catch (e) {
    entryError(e);
  } finally {
    if (setupSession) setupBusy(false);
  }
};
$("rail").addEventListener("click", (e) => {
  const b = e.target.closest("[data-view]");
  if (b) {
    if (b.dataset.view === "plugins" && store.view === "plugins" && !$("plugin-page").hidden) {
      $("plugin-back").click();
      return;
    }
    navigate(b.dataset.view);
    if (!["preferences","life-archive"].includes(store.view)) $("main").focus();
    window.scrollTo({top:0});
  }
});
const roomDrafts = new Map();
document.addEventListener("click", event => {
  const menu=$("chat-extras");
  if (menu.open && (!menu.contains(event.target) || event.target.closest("button"))) menu.open=false;
});
$("chat-extras").addEventListener("keydown", event => {
  if (event.key === "Escape" && event.currentTarget.open) {
    event.currentTarget.open = false;
    event.currentTarget.querySelector("summary").focus();
  }
});
function stashDraft() {
  const room = store.rooms.find(r=>r.id===store.room);
  if (!room || !window.chatThreads.canCompose() || store.busy) return;
  const draft = $("message").value;
  const file = $("attachment").files[0];
  const quote = window.chatThreads.draft();
  roomDrafts.delete(store.room);
  if (!draft && !file && !quote) return;
  roomDrafts.set(store.room, {
    life: $("life-id").textContent, room:store.room, operator:$("operator").textContent,
    version:room.version, draft, file, quote,
  });
  if (roomDrafts.size>16) roomDrafts.delete(roomDrafts.keys().next().value);
}
async function switchRoom(id) {
  if (!store.rooms.some((r) => r.id === id)) return;
  status("");
  if (store.room === id) {
    const loading = reload(roomDrafts.get(id));
    const generation = store.request;
    await loading;
    if (generation === store.request && store.dailyReady) roomDrafts.delete(id);
    return;
  }
  stashDraft();
  const draft = roomDrafts.get(id);
  store.room = id;
  window.chatRail.active();
  sessionStorage.setItem("aionema.room", id);
  store.request++;
  clearEditorSession();
  store.items = [];
  store.messages = [];
  resetComposer();
  for (const d of document.querySelectorAll("dialog[open]")) d.close();
  $("search").value = "";
  $("kind").value = "";
  $("research-bar").hidden = true;
  $("composer").hidden = true;
  renderCounts();
  renderCatalog();
  replace("timeline");
  replace("detail-body");
  const loading = reload(draft);
  const generation = store.request;
  try { await loading; }
  catch (error) {
    if (generation === store.request) throw error;
  }
  if (generation === store.request && store.room === id && store.dailyReady) roomDrafts.delete(id);
}
$("search").oninput = renderCatalog;
$("kind").onchange = renderCatalog;
$("catalog-refresh").onclick = async () => {
  if (!store.room || !store.dailyReady || store.continuity) return;
  const refresh = $("catalog-refresh");
  refresh.disabled = true;
  try {
    await refreshChatCatalog("/api/rooms/" + encodeURIComponent(store.room), editorSession());
  } finally {
    refresh.disabled = false;
  }
};
$("open-library").onclick = $("mobile-library").onclick = () => {
  $("kind").value = "";
  $("search").value = "";
  renderCatalog();
  navigate("library");
};
$("model-shortcut").onclick = () => navigate("models");
$("room-settings").onclick = () => window.chatOptions.open(store.room);
$("attachment").onchange = () => {
  const f = $("attachment").files[0];
  updateComposerSend();
  if (!f) return;
  if (f.size > 2 * 1024 * 1024) {
    clearFile();
    status(uiText("图片上限为 2 MiB。", "Images must be 2 MiB or smaller."));
    return;
  }
  $("file-name").textContent = f.name + " ×";
  $("file-name").hidden = false;
};
$("file-name").onclick = clearFile;
$("message").addEventListener("input", updateComposerSend);
$("message").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    $("composer").requestSubmit();
  }
});

function updateComposerSend() {
  $("send").disabled = !window.chatThreads.canCompose() || !window.chatThreads.quoteAvailable();
}

function updateBurstWait(value) {
  store.burstWaitMs = Number.isInteger(value) && value >= 1 && value <= 3000 ? value : 0;
}

function acceptDialogue(dialogue) {
  if (dialogue.room !== store.room || dialogue.life !== $("life-id").textContent ||
      dialogue.operator !== $("operator").textContent) {
    loginView();
    return false;
  }
  const room = store.rooms.find((value) => value.id === store.room);
  if (!room || dialogue.version < room.version || dialogue.revision < dialogueRevision) return false;
  updateRoomAccess(room, dialogue);
  if (dialogue.catalog_revision != null && dialogue.catalog_revision !== catalogRevision) {
    catalogRevision = dialogue.catalog_revision;
    catalogRead++;
    catalogPending = true;
  }
  dialogueRead++;
  dialogueCursor = dialogue.cursor;
  dialogueRevision = dialogue.revision;
  store.dialogueVersion = dialogue.version;
  store.messages = dialogue.messages;
  $("chat-history").hidden = !!store.research || !dialogue.has_archive;
  chatOutbox.merge(dialogue);
  updateBurstWait(dialogue.burst_wait_ms);
  return true;
}

// Only the matching source can invalidate a pending send or its quoted draft.
function updateRoomAccess(room, { mode, version, can_send }) {
  if (version < room.version ||
      (version === room.version && room.mode === mode && room.can_send === can_send)) return false;
  Object.assign(room, { mode, version, can_send });
  roomDrafts.delete(room.id);
  renderRoomOptions();
  forgetSubmitted(room.id);
  if (room.id === store.room) {
    window.memoryWorkspace?.sync();
    window.turnTrace.reset();
    dialogueRead++;
    store.dialogueVersion = null;
    invalidateChatCatalog();
    resetComposer(true);
    if (store.dailyReady && !store.continuity) {
      renderChatAccess(room);
      status("");
    }
    window.visualMemory?.closeDescription();
    window.chatOptions?.sourceChanged(room);
  }
  return true;
}

// Timed replies can arrive without a local send. An unchanged chat costs
// one indexed revision check. Keep the current draft and reading position.
function watchingChat() {
  return store.view === "chat" && store.dailyReady && !store.continuity &&
    !store.research && !document.hidden &&
    !$("workspace").hidden && !document.querySelector("dialog[open]:not(#thread-topic-dialog)");
}

async function checkChatUpdates() {
  if (refreshingChat || !dialogueCursor || !watchingChat()) return;
  const generation = store.request;
  const revision = dialogueRead;
  const scope = sendScope();
  refreshingChat = true;
  try {
    const base = "/api/rooms/" + encodeURIComponent(store.room);
    const path = base + "/messages?after=" + encodeURIComponent(dialogueCursor);
    const response = await request(path, "GET", undefined, AbortSignal.timeout(15000));
    const fresh = response.status === 204 ? null : await response.json();
    if (generation !== store.request || revision !== dialogueRead ||
        scope !== sendScope() || !watchingChat()) return;
    if (!fresh) {
      if (catalogPending && !sendsInProgress()) void refreshChatCatalog(base, editorSession());
      return;
    }
    const timeline = $("timeline");
    const top = timeline.scrollTop;
    const reading = timeline.scrollHeight - timeline.clientHeight - top > 40;
    const room = store.rooms.find((value) => value.id === store.room);
    const changedAccess = room?.version !== fresh.version || room?.mode !== fresh.mode ||
      room?.can_send !== fresh.can_send || store.dialogueVersion !== fresh.version;
    const changed = changedAccess || JSON.stringify(store.messages) !== JSON.stringify(fresh.messages);
    const advanced = dialogueCursor !== fresh.cursor;
    if (!acceptDialogue(fresh)) return;
    // Older hosts only signal changes to the transcript. A catalog revision
    // also catches learning completed after a message was displayed.
    if (changed && fresh.catalog_revision == null) catalogPending = true;
    if (catalogPending && !sendsInProgress()) void refreshChatCatalog(base, editorSession());
    if (changed) {
      renderTimeline();
      if (reading) timeline.scrollTop = top;
    } else {
      if (advanced) window.turnTrace.refresh(fresh.revision);
      updateComposerSend();
    }
  } catch (error) {
    if (store.dialogueVersion !== null && (error.status === 403 || error.status === 404) &&
        generation === store.request &&
        revision === dialogueRead && scope === sendScope()) {
      forgetSubmitted(store.room);
      store.messages = [];
      roomDrafts.delete(store.room);
      store.dailyReady = false;
      invalidateChatCatalog();
      resetComposer();
      $("composer").hidden = true;
      renderTimeline();
      if (error.status === 404) initialize().catch(() => {});
    }
  } finally {
    refreshingChat = false;
  }
}
setInterval(checkChatUpdates, 4000);
document.addEventListener("visibilitychange", checkChatUpdates);

function applyBurstSetting(value) {
  dialogueRead++;
  updateBurstWait(value);
  updateComposerSend();
  renderSendResults();
}

function showSendDecision(decision) {
  if (typeof decision !== "string") return;
  const name = lifeName();
  status(
    {
      silence: name + uiText(" 选择了沉默。", " chose to stay silent."),
      decline: name + uiText(" 谢绝了这次邀请。", " declined the invitation."),
      rest: name + uiText(" 选择休息。", " chose to rest."),
      wait: name + uiText(" 决定再等等。", " decided to wait."),
    }[decision] || "",
  );
  $("status").dataset.decision = decision;
}

async function refreshSubmittedChat(scope) {
  const generation = store.request;
  const base = "/api/rooms/" + encodeURIComponent(store.room);
  const current = () => generation === store.request && scope === sendScope() &&
    store.dailyReady && !store.continuity && !store.research;
  if (!current()) return;
  try {
    const response = await request(base + "/messages?after=", "GET", undefined, AbortSignal.timeout(15000));
    const dialogue = await response.json();
    if (!current() || !acceptDialogue(dialogue)) return;
    const timeline = $("timeline");
    const top = timeline.scrollTop;
    const reading = timeline.scrollHeight - timeline.clientHeight - top > 40;
    renderTimeline();
    if (reading) timeline.scrollTop = top;
    if (!sendsInProgress() && (catalogPending || dialogue.catalog_revision == null))
      void refreshChatCatalog(base, editorSession());
  } catch {
    // The cursor poll can recover independently. Never resubmit a message
    // because a transcript or catalog read was interrupted.
  }
}

$("composer").addEventListener("submit", (event) => {
  event.preventDefault();
  if (!window.chatThreads.canCompose() || !window.chatThreads.quoteAvailable()) return;
  const text = $("message").value.trim();
  const file = $("attachment").files[0];
  if (!text && !file) return $("message").focus();
  chatOutbox.submit(text, file, window.chatThreads.draft()?.target);
});
let registering = null;
function openRegistration(platform = "console") {
  if (!canManageLife()) return;
  const form = $("room-form");
  registering = { life: $("life-id").textContent, expected_operator: $("operator").textContent };
  form.reset();
  form.querySelector('button[type="submit"]').disabled = false;
  form.querySelector(".feedback").textContent = "";
  form.elements.platform.value = platform;
  form.elements.platform.dispatchEvent(new Event("change"));
  $("room-dialog").showModal();
}
$("room-dialog").addEventListener("close", () => {
  if (!$("room-dialog").open) registering = null;
});
$("add-room").onclick = () => { window.chatRail.dismiss(); openRegistration(); };
$("add-model").onclick = () => {
  if (canManageLife()) $("model-dialog").showModal();
};
$("chat-tuning").onclick = () =>
  window.modelTuning.task("chat", $("chat-tuning"), selectedModel());
modal("room-form", "room-dialog", async (f) => {
  const identity = registering;
  const current = () => identity && identity === registering && $("room-dialog").open &&
    canManageLife() && identity.life === $("life-id").textContent &&
    identity.expected_operator === $("operator").textContent;
  if (!current()) return;
  let room;
  try {
    room = await api("/api/rooms", "POST", {
      ...identity, mode: f.mode, platform: f.platform, account: f.account,
      conversation: f.conversation, direct: f.audience === "direct", topic: f.topic?.trim() || null,
    });
  } catch (error) {
    if (error.status === 409) throw new Error(uiText(
      "登记信息有变化。已有会话请在「来源与用量」修改权限，重新登记不会覆盖权限。",
      "Registration has changed. For an existing chat, edit access in Sources & usage. Registering again keeps its current permissions.",
    ));
    throw error;
  }
  if (!current()) return;
  const existing = store.rooms.find((value) => value.id === room.id);
  if (existing) updateRoomAccess(existing, room);
  else store.rooms.push(room);
  renderRoomOptions();
  navigate("chat");
  await switchRoom(room.id);
}, () => registering);
modal("model-form", "model-dialog", async (f) => {
  if (!canManageLife()) throw new Error(uiText("请在主体运行时退出研究模式，再管理模型。", "To manage models, resume this Life and exit Research mode."));
  const life = $("life-id").textContent;
  const config = { provider: f.provider, model: f.model.trim() };
  if (f.base_url.trim()) config.base_url = f.base_url.trim();
  if (f.effort.trim()) config.reasoning = { effort: f.effort.trim() };
  if (f.reasoning_summary) config.reasoning_summary = f.reasoning_summary === "true";
  for (const key of ["temperature","top_p","max_output_tokens","timeout_seconds"])
    if (f[key]?.trim()) config[key] = Number(f[key]);
  const profiles = await api("/api/profiles", "POST", {
    name: f.name.trim(),
    config,
    key: f.key || null,
  });
  if (!canManageLife() || life !== $("life-id").textContent) return;
  acceptProfiles(profiles);
  renderModels();
});
// Finish the browser's session check before accepting a new sign-in.
document.addEventListener("DOMContentLoaded", () => {
  initialize().catch((e) => {
    if (e.status !== 401) entryError(e);
  }).finally(() => { $("login-submit").disabled = false; });
}, {once:true});

function researchPath(suffix) {
  return "/api/rooms/" + encodeURIComponent(store.room) + "/research" + suffix;
}
function interventionPanel({ active, matches, axes, formatSignal }) {
  const field = (name) => $("intervention-" + name);
  const open = field("open"),
    dialog = field("dialog"),
    setup = field("setup"),
    form = field("form"),
    inputs = field("inputs"),
    kind = field("kind"),
    after = field("after"),
    sample = field("sample"),
    reason = field("reason"),
    consent = field("confirm"),
    run = field("run"),
    history = field("history"),
    notice = field("status");
  const effects = {
    zero_plastic: uiText(
      "模拟前将快权重矩阵 P 清零，本步仍允许更新。",
      "Set the fast-weight matrix P to zero before simulation. Updates remain enabled for this step.",
    ),
    freeze_slow: uiText("保留慢层原值，只将本步的慢层写入上限设为零。", "Keep the slow layer unchanged by setting its write limit to zero for this step."),
    mask_affect: uiText("模拟前将情感层 a 清零，其他状态保持不变。", "Set the affect layer a to zero before simulation. Keep all other state unchanged."),
    swap_earlier: uiText(
      "换入本会话指定观察后的完整状态，检索仍使用全部获准观察。",
      "Restore the full state after a selected observation in this chat. Retrieval still uses all authorized observations.",
    ),
  };
  let owner, session, expiry;

  function clear() {
    session?.controller.abort();
    session = null;
    form.reset();
    setup.open = field("audit").open = false;
    setup.hidden = field("results").hidden = field("reload").hidden = true;
    run.disabled = inputs.disabled = true;
    after.disabled = field("position").hidden = true;
    after.removeAttribute("max");
    for (const id of [
      "context",
      "status",
      "effect",
      "range",
      "bytes",
      "history",
      "rows",
      "meta",
      "hashes",
    ])
      field(id).replaceChildren();
    notice.classList.remove("feedback");
  }
  function bind(s) {
    clearTimeout(expiry);
    clear();
    if (dialog.open) dialog.close();
    owner = null;
    open.hidden = true;
    if (
      !active(s) ||
      !s.data.enabled ||
      !s.data.available ||
      !selectedModel() ||
      !s.room?.can_send ||
      !store.research ||
      store.lifecycle !== "active"
    )
      return;
    const remaining = store.research.expires_at - Date.now();
    if (remaining <= 0) return;
    if (Number.isFinite(remaining))
      expiry = setTimeout(() => bind(null), remaining);
    owner = s;
    open.hidden = false;
  }
  function valid(s) {
    return (
      s &&
      s === session &&
      dialog.open &&
      active(owner) &&
      s.branch === store.research &&
      !open.hidden
    );
  }
  function fail(s, error) {
    if (!valid(s)) return;
    if ([401, 403, 404, 409].includes(error.status)) {
      bind(null);
      status(uiText("研究授权或检查点已变化，请重新打开研究分支。", "Research permissions or the checkpoint changed. Reopen the research branch."));
      reload().catch((e) => status(e.message));
      return;
    }
    if (s.basis && error.status === 400) {
      inputs.disabled = false;
      edited();
      notice.textContent = uiText("参数未通过检查，请核对消息、原因和干预范围。", "Check the message, reason and scope of the intervention.");
    } else {
      clear();
      notice.textContent = uiText("无法确认试验状态。请先重新读取分支记录。", "Couldn’t verify the trial status. Reload the branch history first.");
      field("reload").hidden = false;
    }
    notice.classList.add("feedback");
  }
  function edited() {
    const swap = kind.value === "swap_earlier";
    after.disabled = field("position").hidden = !swap;
    field("effect").textContent = effects[kind.value];
    const bytes = new TextEncoder().encode(sample.value).length;
    field("bytes").textContent = bytes + uiText(" / 1024 字节", " / 1024 bytes");
    sample.setCustomValidity(bytes > 1024 ? uiText("模拟消息最多 1024 字节。", "The simulated message can contain up to 1024 bytes.") : "");
    const tooLong = Array.from(reason.value.trim()).length > 160;
    reason.setCustomValidity(tooLong ? uiText("操作原因最多 160 个字符。", "The reason can contain up to 160 characters.") : "");
    consent.checked = false;
    consent.disabled =
      !sample.value.trim() ||
      !reason.value.trim() ||
      !sample.validity.valid ||
      !reason.validity.valid ||
      (swap && !after.validity.valid);
    run.disabled = true;
    notice.classList.toggle("feedback", bytes > 1024 || tooLong);
    notice.textContent = bytes > 1024
      ? sample.validationMessage
      : tooLong
        ? reason.validationMessage
        : "";
  }
  function showTrial(trial) {
    const { comparison: c, treatment } = trial;
    const rows = axes.map((axis, i) => {
      const tr = el("tr"),
        name = el("th", axis);
      name.scope = "row";
      const delta = c.delta[i];
      tr.append(
        name,
        el("td", formatSignal(c.baseline[i])),
        el("td", formatSignal(c.treated[i])),
        el("td", (delta > 0 ? "+" : "") + formatSignal(delta)),
      );
      return tr;
    });
    field("rows").replaceChildren(...rows);
    field("meta").textContent = trial.operator + " · " +
      new Date(trial.at).toLocaleString(uiLocale()) + " · " + trial.reason;
    field("audit").open = false;
    field("hashes").replaceChildren(...[
      [uiText("试验编号", "Trial ID"), trial.id],
      [uiText("干预范围", "Intervention scope"), effects[treatment.kind]],
      [uiText("人格模型绑定 SHA-256", "Personality model binding SHA-256"), session.basis.binding_sha256],
      [uiText("模拟消息 SHA-256", "Simulated message SHA-256"), trial.sample_sha256],
      [uiText("两组共用输入 SHA-256", "Shared input SHA-256"), c.frame_sha256],
      [uiText("回滚点 · 干预前状态 SHA-256", "Rollback point · Pre-intervention state SHA-256"), c.before_sha256],
      [uiText("干预后、模拟前状态 SHA-256", "State after intervention and before simulation SHA-256"), c.intervened_sha256],
      [uiText("模拟后 · 对照组 SHA-256", "After simulation · Control SHA-256"), c.baseline_sha256],
      [uiText("模拟后 · 干预组 SHA-256", "After simulation · Intervention SHA-256"), c.after_sha256],
    ].flatMap(([label, value]) => [el("dt", label), el("dd", value)]));
  }
  function showHistory(s) {
    const trials = s.trials;
    field("heading").textContent = uiText("本分支记录 · ", "Trials on this branch · ") + trials.length + " / 32";
    if (trials.length >= 32) setup.hidden = inputs.disabled = true;
    field("results").hidden = false;
    field("empty").hidden = trials.length > 0;
    field("report").hidden = !trials.length;
    history.replaceChildren(...trials.map((trial, i) => {
      const { kind: value, after } = trial.treatment;
      const action = Array.from(kind.options).find((o) => o.value === value);
      const position = after ? uiText(` · 第 ${after} 条后`, ` · After observation ${after}`) : "";
      return new Option(
        "#" + (trials.length - i) + " · " + action.text + position + " · " + date(trial.at),
        trial.id,
      );
    }));
    if (trials.length) showTrial(trials[0]);
  }
  async function load() {
    if (!active(owner) || !store.research || open.hidden) return;
    clear();
    const s = { branch: store.research, controller: new AbortController() };
    session = s;
    if (!dialog.open) dialog.showModal();
    field("title").focus();
    notice.textContent = uiText("正在读取研究检查点…", "Loading research checkpoint…");
    try {
      const response = await request(
        researchPath("/personality"), "GET", undefined, s.controller.signal,
      );
      const data = await response.json();
      if (!valid(s)) return;
      if (
        !matches(owner, data) ||
        data.branch !== s.branch.branch ||
        data.checkpoint !== s.branch.checkpoint ||
        data.experiment !== s.branch.experiment ||
        data.version !== owner.data.version ||
        data.model_version !== owner.data.model_version ||
        data.binding_sha256 !== owner.data.binding_sha256 ||
        !Number.isSafeInteger(data.observations) ||
        data.observations < 0
      )
        return fail(s, { status: 409 });
      const { observations } = data;
      s.basis = {
        life: data.life,
        scope: data.scope,
        checkpoint: data.checkpoint,
        experiment: data.experiment,
        version: data.version,
        model_version: data.model_version,
        observations,
        binding_sha256: data.binding_sha256,
      };
      s.trials = data.trials;
      field("context").textContent =
        data.experiment + " · " + roomLabel(owner.room) +
        uiText(
          ` · 检查点 ${data.checkpoint} · ${observations} 条获准观察`,
          ` · Checkpoint ${data.checkpoint} · ${observations} authorized observation${observations === 1 ? "" : "s"}`,
        );
      showHistory(s);
      if (s.trials.length >= 32) {
        notice.textContent = uiText("本分支已记录 32 次试验，可在下方查看。", "This branch has 32 trials. Review them below.");
        return;
      }
      if (!observations) {
        notice.textContent = uiText(
          "此检查点尚无获准观察。收到新消息后，请从新的研究检查点开始。",
          "This checkpoint has no authorized observations yet. After new messages arrive, start from a new research checkpoint.",
        );
        return;
      }
      kind.querySelector('[value="swap_earlier"]').disabled = observations < 2;
      after.max = String(observations - 1);
      after.value = observations > 1 ? "1" : "";
      field("range").textContent = uiText(
        `换入第几条观察后的状态（1–${after.max}）`,
        `Use the state after observation (1–${after.max})`,
      );
      inputs.disabled = setup.hidden = false;
      setup.open = !s.trials.length;
      edited();
    } catch (error) {
      fail(s, error);
    }
  }
  open.onclick = field("reload").onclick = load;
  dialog.addEventListener("close", () => {
    if (!dialog.open) clear();
  });
  window.addEventListener("pagehide", () => {
    dialog.close();
    clear();
  });
  history.onchange = () => {
    if (valid(session)) showTrial(session.trials[history.selectedIndex]);
  };
  field("example").onclick = () => {
    sample.value = "大家准备周六去北坡看流星，你想一起来吗？";
    edited();
    sample.focus();
  };
  kind.onchange = after.oninput = sample.oninput = reason.oninput = edited;
  consent.onchange = () => {
    run.disabled = !consent.checked || consent.disabled;
  };
  form.onsubmit = async (e) => {
    e.preventDefault();
    const s = session;
    if (
      !valid(s) ||
      !s.basis ||
      s.trials.length >= 32 ||
      inputs.disabled ||
      run.disabled ||
      !consent.checked
    )
      return;
    const treatment = { kind: kind.value };
    if (kind.value === "swap_earlier") treatment.after = after.valueAsNumber;
    const body = {
      ...s.basis,
      id: crypto.randomUUID(),
      treatment,
      sample: sample.value,
      reason: reason.value.trim(),
      confirm: true,
    };
    inputs.disabled = true;
    notice.textContent = uiText("正在本机计算。关闭窗口不会撤销已提交的试验。", "Running locally. Closing this window won’t cancel a submitted trial.");
    try {
      const response = await request(
        researchPath("/personality"), "POST", body, s.controller.signal,
      );
      const trial = await response.json();
      if (!valid(s)) return;
      if (trial.id !== body.id) return fail(s, { status: 409 });
      s.trials.unshift(trial);
      inputs.disabled = setup.open = false;
      edited();
      showHistory(s);
      notice.textContent = s.trials.length >= 32
        ? uiText("对照已完成，本分支已达到 32 次记录上限。", "Comparison complete. This branch has reached its limit of 32 trials.")
        : uiText("对照已完成，记录仅保存在本研究分支。", "Comparison complete. Results are saved only in this research branch.");
      field("heading").focus();
    } catch (error) {
      fail(s, error);
    }
  };
  return { bind };
}
$("experiment-start").onclick = () => $("research-dialog").showModal();
$("research-start").onclick = $("chat-maintenance").onclick = async () => {
  const room = store.room;
  if (!room || editorSession() || !canManageLife()) return;
  $("research-start").disabled = $("chat-maintenance").disabled = true;
  try {
    await api(researchPath("/start"),"POST",{mode:"maintenance"});
    if (room !== store.room) return;
    await reload();
    if (room === store.room) navigate("library");
  } catch (error) {
    status(error.message);
  } finally {
    $("research-start").disabled = $("chat-maintenance").disabled = false;
  }
};
modal("research-form", "research-dialog", async (f) => {
  await api(researchPath("/start"), "POST", { mode:"experiment", experiment: f.experiment });
  await reload();
  navigate("library");
});
$("research-close").onclick = async () => {
  try {
    await api(researchPath("/close"), "POST");
    await reload();
    status("");
  } catch (e) {
    status(e.message);
  }
};
$("probe-open").onclick = () => {
  $("probe-output").textContent = "";
  $("probe-run").disabled = !selectedModel();
  $("probe-dialog").showModal();
};
async function probe(live) {
  const form = $("probe-form"),
    text = form.elements.text.value.trim();
  if (!text) {
    form.reportValidity();
    return;
  }
  const feedback = form.querySelector(".feedback");
  feedback.textContent = "";
  for (const b of form.querySelectorAll("button")) b.disabled = true;
  try {
    const result = await api(
      researchPath(live ? "/trial" : "/context"),
      "POST",
      live ? { text, id: crypto.randomUUID() } : { text },
    );
    $("probe-output").textContent = JSON.stringify(
      live
        ? {
            choice: result.choice,
            usage: result.model.usage,
            receipt: result.simulated_receipt,
          }
        : result.input,
      null,
      2,
    );
  } catch (e) {
    feedback.textContent = e.message;
  } finally {
    for (const b of form.querySelectorAll("button")) b.disabled = false;
    $("probe-run").disabled = !selectedModel();
  }
}
$("probe-form").onsubmit = (e) => {
  e.preventDefault();
  probe(false);
};
$("probe-run").onclick = () => probe(true);
function inputField(form, name, label, value, textarea = false) {
  const wrap = el("label", label),
    node = el(textarea ? "textarea" : "input");
  node.name = name;
  node.value = value ?? "";
  node.required = true;
  if (textarea) node.rows = 3;
  wrap.append(node);
  form.append(wrap);
  return node;
}
function addEditForm(body, item, edits) {
  const session = editorSession();
  const live = session?.mode === "maintenance";
  const room = store.room;
  body.append(el("h3", live ? uiText("检修记忆", "Edit memory") : uiText("编辑实验分支", "Edit research branch"), "detail-title"));
  const form = el("form", undefined, "fields");
  const sticker = item.kind === "sticker";
  const label = inputField(form, "label", sticker ? window.stickers.mood : uiText("名称", "Name"), item.label);
  label.maxLength = 128;
  if (item.id.startsWith("fact:")) label.readOnly = true;
  const detail = inputField(form, "detail", sticker ? window.stickers.meaning : uiText("内容", "Content"), item.detail, true);
  detail.maxLength = sticker ? 1536 : 512;
  const why = inputField(form, "reason", uiText("修订原因", "Reason for edit"), "");
  why.maxLength = 512;
  let image = null;
  if (item.kind === "sticker") {
    const l = el("label", uiText("替换图片（可选）", "Replace image (optional)"));
    image = el("input");
    image.type = "file";
    image.accept = "image/png,image/jpeg,image/gif,image/webp";
    l.append(image);
    form.append(l);
  }
  const save = el("button", live ? uiText("保存到长期记忆", "Save to long-term memory") : uiText("保存到分支", "Save to branch"), "primary");
  save.type = "submit";
  form.append(save);
  const feedback = el("p", "", "feedback");
  feedback.setAttribute("role", "status");
  form.append(feedback);
  form.onsubmit = async (e) => {
    e.preventDefault();
    save.disabled = true;
    feedback.textContent = "";
    try {
      const file = image?.files[0];
      if (file && file.size > 2 * 1024 * 1024)
        throw Error(uiText("图片上限为 2 MiB。", "Images must be 2 MiB or smaller."));
      const replacement = file ? await attachmentData(file) : null;
      if (session !== editorSession() || room !== store.room || !$("detail-dialog").open) return;
      const updated = await api(
        researchPath("/catalog/" + encodeURIComponent(item.id)),
        "PATCH",
        {
          expected_version: item.version,
          label: label.value,
          detail: detail.value,
          reason: why.value,
          image: replacement,
        },
      );
      if (session !== editorSession() || room !== store.room) return;
      const open = $("detail-dialog").open;
      await reload();
      if (room !== store.room || !open || !$("detail-dialog").open) return;
      await inspect(item.id);
      if (live && store.maintenance && room === store.room && $("detail-dialog").open) {
        const saved=el("p",uiText("长期记忆已更新","Long-term memory updated")+" · v"+updated.item.version,"saved-memory");
        saved.setAttribute("role","status");
        $("detail-body").prepend(saved);
        $("detail-dialog").scrollTop=0;
      }
    } catch (err) {
      feedback.textContent = err.message;
    } finally {
      save.disabled = false;
    }
  };
  body.append(form);
  if (edits.length) {
    body.append(el("h3", live ? uiText("检修记录","Edit history") : uiText("分支修订", "Branch edits"), "detail-title"));
    for (const edit of [...edits].reverse())
      body.append(
        el(
          "div",
          "v" + edit.item.version + " · " + edit.operator + " · " + edit.reason,
          "evidence",
        ),
      );
    if (!live) body.append(button(uiText("预览主线修订", "Preview mainline changes"), () => prepareRepair(item.id)));
  }
}
let repair = null;
async function prepareRepair(id) {
  try {
    const p = await api(
      researchPath("/repair/" + encodeURIComponent(id) + "/preview"),
      "POST",
    );
    repair = { id, ...p };
    const nodes = [
      el("p", uiText("主线版本 ", "Mainline version ") + p.main_revision + " · " + p.life_id, "small"),
    ];
    for (const [tag, item] of [
      [uiText("当前主线", "Current mainline"), p.before],
      [uiText("实验分支", "Research branch"), p.after],
    ]) {
      nodes.push(
        el("h3", tag, "detail-title"),
        el("strong", item.label),
        el("p", item.detail, "detail-text"),
      );
      if (item.media)
        nodes.push(media(item.media, item.label, item === p.after));
    }
    replace("repair-diff", ...nodes);
    $("repair-error").textContent = "";
    $("repair-dialog").showModal();
  } catch (e) {
    status(e.message);
  }
}
$("repair-cancel").onclick = () => $("repair-dialog").close();
$("repair-dialog").addEventListener("close", async () => {
  if (repair) {
    const ticket = repair;
    repair = null;
    try {
      await api(researchPath("/repair/cancel"), "POST", {
        token: ticket.token,
      });
    } catch (e) {
      status(e.message);
    }
  }
});
$("repair-commit").onclick = async () => {
  if (!repair) return;
  const b = $("repair-commit");
  b.disabled = true;
  try {
    await api(
      researchPath("/repair/" + encodeURIComponent(repair.id) + "/apply"),
      "POST",
      { token: repair.token, life_id: repair.life_id },
    );
    repair = null;
    $("repair-dialog").close();
    $("detail-dialog").close();
    await reload();
    status(uiText("已写入主线，原版本可在修订历史中查看。", "Saved to the mainline. The previous version is in the revision history."));
  } catch (e) {
    $("repair-error").textContent = e.message;
  } finally {
    b.disabled = false;
  }
};

function updateRoomNote() {
  const controls = $("room-form").elements;
  $("room-mode-note").textContent = sourceModeNote(controls.mode.value, controls.platform.value);
}
$("room-form").elements.mode.onchange = updateRoomNote;
$("room-form").elements.platform.addEventListener("change", (e) => {
  const form = $("room-form"),
    platform = e.target.value;
  form.elements.account.value =
    store.platforms?.[platform] ||
    (["console", "bridge"].includes(platform) ? "local" : "");
  form.elements.topic.disabled = platform !== "telegram";
  if (platform !== "telegram") form.elements.topic.value = "";
  updateRoomNote();
});

function renderPlatforms() {
  window.platformConnections.open();
}

window.openPlatformRoom = ({ platform, account, conversation, direct, topic }) => {
  if (!canManageLife() || store.view !== "platforms") return;
  window.chatRail.dismiss();
  openRegistration(platform);
  const fields = $("room-form").elements;
  if (account) fields.account.value = account;
  if (conversation) fields.conversation.value = conversation;
  fields.audience.value = direct ? "direct" : "group";
  if (platform === "telegram" && topic) fields.topic.value = topic;
  updateRoomNote();
};

const reflectKinds = {
  consolidation: uiText("巩固", "Consolidation"),
  counterfactual: uiText("反事实", "Counterfactual"),
  imagination: uiText("想象", "Imagination"),
  autobiography: uiText("自传反思", "Autobiographical reflection"),
};
const layers = {
  extract: uiText("可核验证据", "Verifiable evidence"),
  interpretation: uiText("解释", "Interpretation"),
  hypothesis: uiText("反事实假设", "Counterfactual hypothesis"),
  fiction: uiText("虚构", "Fiction"),
  self_narrative: uiText("自传叙述", "Autobiographical narrative"),
};
const phases = {
  queued: uiText("待运行", "Queued"),
  running: uiText("运行中", "Running"),
  completed: uiText("已完成", "Completed"),
  cancelled: uiText("已取消", "Cancelled"),
  invalidated: uiText("来源失效", "Source invalidated"),
  expired: uiText("已过期", "Expired"),
  failed: uiText("运行失败", "Failed"),
};
const reflectPath = () =>
  "/api/rooms/" + encodeURIComponent(store.room) + "/reflections";
async function reflectionJobs() {
  const data = await api(reflectPath());
  const nodes = data.jobs.map((job) => {
    const box = el("article", undefined, "reflection-job");
    box.append(
      el("strong", reflectKinds[job.kind] + " · " + phases[job.phase]),
    );
    if (job.report) {
      for (const p of job.report.passages) {
        const section = el("div", undefined, "evidence");
        section.append(
          el("span", layers[p.layer], "kind"),
          el("p", p.text, "detail-text"),
          el("small", p.citations.map((c) => c.quote).join(" / ")),
        );
        box.append(section);
      }
    }
    const controls = el("div", undefined, "rowhead");
    const perform = async (action, provider) => {
      try {
        if (action === "run")
          controls.replaceChildren(
            el("span", uiText("运行中…", "Running…")),
            button(uiText("取消作业", "Cancel job"), () => perform("cancel")),
          );
        await api(
          reflectPath() + "/" + encodeURIComponent(job.id) + "/" + action,
          "POST",
          action === "run" ? { provider } : {},
        );
        await reflectionJobs();
      } catch (e) {
        $("reflect-notice").textContent = e.message;
        await reflectionJobs();
      }
    };
    if (job.phase === "queued") {
      controls.append(button(uiText("本地规则运行", "Run with local rules"), () => perform("run", "local")));
      if (selectedModel())
        controls.append(
          button(uiText("调用模型一次", "Call the model once"), () => perform("run", "profile")),
        );
    }
    if (job.phase === "queued" || job.phase === "running")
      controls.append(button(uiText("取消作业", "Cancel job"), () => perform("cancel")));
    box.append(controls);
    return box;
  });
  replace("reflect-list", ...nodes);
}
$("reflect-open").onclick = async () => {
  try {
    const nodes = store.items.map((item) => {
      const l = el("label", undefined, "source-option");
      const input = el("input");
      input.type = "checkbox";
      input.name = "source";
      input.value = item.id;
      l.append(input, document.createTextNode(item.label));
      return l;
    });
    replace("reflect-sources", ...nodes);
    $("reflect-notice").textContent = "";
    await reflectionJobs();
    $("reflect-dialog").showModal();
  } catch (e) {
    status(e.message);
  }
};
$("reflect-form").onsubmit = async (e) => {
  e.preventDefault();
  const f = e.currentTarget,
    d = new FormData(f),
    objects = d.getAll("source");
  if (!objects.length) {
    $("reflect-notice").textContent = uiText("请至少选择一项来源。", "Select at least one source.");
    return;
  }
  try {
    await api(reflectPath(), "POST", {
      kind: d.get("kind"),
      topic: d.get("topic"),
      objects,
      max_passages: 2,
    });
    $("reflect-notice").textContent = "";
    await reflectionJobs();
  } catch (err) {
    $("reflect-notice").textContent = err.message;
  }
};

const socialLabels = {
  observation: uiText("观察", "Observation"),
  self_report: uiText("自述", "Self-report"),
  claim: uiText("说法", "Claim"),
  hypothesis: uiText("假设", "Hypothesis"),
  fiction: uiText("虚构", "Fiction"),
  inference: uiText("推断", "Inference"),
  use: uiText("使用", "Use"),
  retell: uiText("带不确定性转述", "Retell with uncertainty"),
  defer: uiText("暂缓", "Defer"),
  keep_local: uiText("留在原会话", "Keep in the original chat"),
  image: uiText("图片", "Image"),
  text: uiText("文本", "Text"),
  delivery: uiText("动作送达", "Action delivered"),
  answer: uiText("回答问题", "Answer a question"),
  explain: uiText("解释词义", "Explain a term"),
  attributed_claim: uiText("有出处的说法", "Attributed claim"),
  observed: uiText("直接观察", "Direct observation"),
  source_boundary: uiText("来源边界", "Source restrictions"),
  relationship_or_attitude: uiText("关系或态度", "Relationship or attitude"),
  consent: uiText("授权条件", "Consent conditions"),
  conflicting_accounts: uiText("说法有分歧", "Conflicting accounts"),
  unsettled_interpretation: uiText("尚待判断", "Pending assessment"),
  turn_capacity: uiText("本次上下文已满", "Context limit reached"),
};
const labelSocial = (s) => socialLabels[s] || s;
const actorName = (a) =>
  a.kind === "life" ? uiText("恒宇", "Aionema") : a.platform + " / " + a.account + " / " + a.id;
let socialData = null;
let socialLimit = 25;
const socialPath = (room) =>
  "/api/rooms/" + encodeURIComponent(room) + "/social";
function renderSocial(room) {
  const tab = $("social-kind").value,
    rows = socialData[tab];
  const nodes = rows.slice(0, socialLimit).map((v) => {
    const box = el("section", undefined, "reflection-job");
    const line = (s) => box.append(el("small", s, "detail-text"));
    if (tab === "knowledge") {
      box.append(
        el("strong", labelSocial(v.basis)),
        el("p", v.text || uiText("收到图片", "Image received"), "detail-text"),
      );
      line(
        [
          actorName(v.speaker),
          uiText("版本 ", "Version ") + v.version,
          v.confidential && uiText("保密", "Confidential"),
          v.withdrawn && uiText("已撤回", "Withdrawn"),
          v.superseded && uiText("已有更正", "Corrected"),
        ]
          .filter(Boolean)
          .join(" · "),
      );
      if (v.media && !v.withdrawn) box.append(media(v.media, uiText("原会话图片", "Image from the original chat")));
      if (
        !v.withdrawn &&
        !v.superseded &&
        !v.text.startsWith("/") &&
        v.can_predict
      )
        box.append(
          button(uiText("预测下一条消息的类型", "Predict the next message type"), () =>
            socialAction(room, "predict", { source: v.event }),
          ),
        );
    } else if (tab === "relationships") {
      box.append(el("strong", actorName(v.from) + " → " + actorName(v.to)));
      line(
        uiText("信任 ", "Trust ") +
          v.scores.trust +
          uiText(" · 亲近 ", " · Closeness ") +
          v.scores.affinity +
          uiText(" · 熟悉 ", " · Familiarity ") +
          v.scores.familiarity,
      );
      line(v.evidence.join(" · "));
    } else if (tab === "predictions") {
      box.append(
        el(
          "strong",
          labelSocial(v.expected) +
            " · " +
            (v.outcome
              ? v.outcome.supported
                ? uiText("观测相符", "Prediction matched")
                : uiText("观测不符", "Prediction missed")
              : v.expires_at <= Date.now()
                ? uiText("已到期", "Expired")
                : uiText("等待观测", "Awaiting observation")),
        ),
      );
      line(uiText("预测依据 ", "Prediction based on ") + v.basis);
      if (v.outcome) line(uiText("后续观测 ", "Follow-up observation ") + v.outcome.evidence);
    } else {
      const roomForTarget = store.rooms.find((r) =>
        ["platform", "account", "audience", "conversation", "topic"].every(
          (k) => r.scope[k] === v.target[k],
        ),
      );
      const localSource = socialData.knowledge.some(
        (k) => k.event === v.source,
      );
      box.append(
        el(
          "strong",
          tab === "uses"
            ? labelSocial(v.decision)
            : v.allowed
              ? uiText("发言人已同意", "Speaker consented")
              : uiText("管理员已撤销", "Revoked by an administrator"),
        ),
      );
      line(
        v.target.platform +
          " / " +
          v.target.conversation +
          " · " +
          labelSocial(v.purpose) +
          (v.reason ? " · " + labelSocial(v.reason) : ""),
      );
      line(uiText("来源 ", "Source ") + v.source + uiText(" · 版本 ", " · Version ") + v.version);
      if (
        localSource &&
        roomForTarget &&
        (v.allowed || ["use", "retell"].includes(v.decision))
      ) {
        box.append(
          button(uiText("撤销该目标与用途", "Revoke for this target and purpose"), () =>
            socialAction(room, "revoke", {
              source: v.source,
              target: roomForTarget.id,
              purpose: v.purpose,
            }),
          ),
        );
      }
    }
    return box;
  });
  if (!rows.length) nodes.push(el("p", uiText("本会话暂无此类记录。", "No records of this type in this chat.")));
  if (rows.length > socialLimit)
    nodes.push(
      button(uiText("显示更多", "Show more"), () => {
        socialLimit += 25;
        renderSocial(room);
      }),
    );
  replace("social-list", ...nodes);
}
async function loadSocial(room) {
  const data = await api(socialPath(room));
  if (store.room !== room || !$("social-dialog").open) return;
  socialData = data;
  $("social-mode").value = data.mode;
  renderSocial(room);
}
async function socialAction(room, action, body) {
  try {
    await api(socialPath(room) + "/" + action, "POST", body);
    if (store.room === room) {
      await loadSocial(room);
      $("social-notice").textContent = uiText("已保存。", "Saved.");
    }
  } catch (e) {
    $("social-notice").textContent = e.message;
    await loadSocial(room);
  }
}
$("social-open").onclick = async () => {
  $("social-dialog").showModal();
  $("social-kind").value = "knowledge";
  $("social-notice").textContent = "";
  socialLimit = 25;
  try {
    await loadSocial(store.room);
  } catch (e) {
    $("social-notice").textContent = e.message;
  }
};
$("social-dialog").addEventListener("close", () => {
  socialData = null;
  replace("social-list");
});
$("social-kind").onchange = () => {
  socialLimit = 25;
  if (socialData) renderSocial(store.room);
};
$("social-mode").onchange = (e) =>
  socialAction(store.room, "mode", { mode: e.target.value });

// Import drafts live only in the open dialog. Each mapping edit invalidates its receipt.
let intakeDraft = null;
const intakeLabels = {
  pending_review: uiText("存档待核实", "Archived pending verification"),
  add: uiText("写入目录", "Add to Learning"),
  archive: uiText("保留旧档", "Keep in archive"),
  duplicate: uiText("已存在", "Already exists"),
  retire: uiText("撤下旧版", "Retire previous version"),
  tombstone: uiText("登记删除", "Record deletion"),
  erased: uiText("已擦除", "Erased"),
  conflict: uiText("内容冲突", "Content conflict"),
  missing_evidence: uiText("缺少来源", "Missing source"),
  unmapped_source: uiText("待映射", "Awaiting mapping"),
  audience_mismatch: uiText("群聊／私聊不符", "Group and direct chat mismatch"),
  multiple_source_scopes: uiText("来源跨会话", "Sources span multiple chats"),
  missing_or_excluded_evidence: uiText("依赖条目未导入", "Required items weren’t imported"),
  unresolved_source_reference: uiText("来源缺失", "Source unavailable"),
  cyclic_or_dependent_record: uiText("依赖未能解析", "Unresolved dependencies"),
  not_selected: uiText("未选择", "Not selected"),
  unknown_source_scope: uiText("来源范围未知", "Unknown source scope"),
};
const fileFormats = {
  "maibot.personality": uiText("人设文件", "Persona file"),
  "maibot.bot_config": uiText("人设配置", "Persona settings"),
  "maibot.expression.export": uiText("表达方式", "Expressions"),
  "maibot.jargon.export": uiText("黑话词条", "Slang entries"),
  "a-memorix-memory-bundle": uiText("长期记忆包", "Long-term memory bundle"),
  "maibot-data-archive": uiText("整机备份", "Full instance backup"),
};
const archiveKinds = {
  "legacy-message": uiText("历史聊天原文", "Original chat messages"),
  "legacy-expression": uiText("旧库表达", "Archived expressions"),
  "legacy-jargon-candidate": uiText("待释义词条", "Terms awaiting interpretation"),
  "legacy-jargon": uiText("旧库黑话", "Archived slang"),
  "legacy-person": uiText("原平台人物", "People on the source platform"),
  "legacy-individual": uiText("旧库人物", "People in the archive"),
  "legacy-image": uiText("旧库图片", "Archived images"),
  "legacy-emoji": uiText("旧库表情包", "Archived stickers"),
  persona: uiText("人设", "Persona"),
  expression: uiText("表达", "Expressions"),
  jargon: uiText("黑话", "Slang"),
  paragraph: uiText("段落", "Paragraph"),
  entity: uiText("实体", "Entity"),
  relation: uiText("关系", "Relationship"),
  episode: uiText("情景摘要", "Episode summary"),
  claim: uiText("有来源的主张", "Sourced claim"),
  profile: uiText("历史人物画像", "Archived personal profile"),
  "extracted-entity": uiText("提取的实体", "Extracted entity"),
  "extracted-triple": uiText("提取的三元组", "Extracted triple"),
  "paragraph-state": uiText("段落状态", "Paragraph status"),
  "episode-paragraph": uiText("摘要与段落的关联", "Summary–paragraph link"),
  "paragraph-entity": uiText("段落与实体的关联", "Paragraph–entity link"),
  "paragraph-relation": uiText("段落与关系的关联", "Paragraph–relationship link"),
  external: uiText("外部记录引用", "External record reference"),
  "claim-evidence": uiText("主张依据", "Supporting evidence"),
  "claim-transition": uiText("主张变更", "Claim revision"),
  "image-occurrence": uiText("历史图片", "Historical image"),
  "image-link": uiText("图片关联", "Image link"),
  "image-observation": uiText("图片描述", "Image description"),
  "profile-override": uiText("历史画像修订", "Archived profile edit"),
  "alias-override": uiText("称呼修订", "Alias edit"),
};
const archiveNotes = {
  directory_coverage: uiText("已检查目录主库、人设及引用的图片", "Checked the main database, persona files and referenced images"),
  inventory_only_columns: uiText("只登记范围的字段", "Fields recorded for coverage only"),
  inventory_only_table: uiText("只登记名称的数据表", "Tables listed by name only"),
  missing_message_text: uiText("没有可辨认的文字", "No readable text"),
  unmapped_message_payload: uiText("原始消息载荷未完整解码", "The source message was only partially decoded"),
  missing_or_unsupported_table: uiText("数据表缺失或版本不受支持", "Missing table or unsupported version"),
  unsupported_generated_columns: uiText("生成列未读取", "Generated columns skipped"),
  unsupported_table_schema: uiText("此表结构不受支持", "Unsupported table structure"),
  verified_vectors_unused: uiText("向量文件已校验，恒宇使用本地索引", "Vector files verified. Aionema uses its local index"),
  original_chat_history_not_supplied: uiText("记忆包未提供逐条聊天原文", "The memory bundle contains no individual chat messages"),
  only_personality_fields_read: uiText("已提取人设字段", "Persona fields extracted"),
  incomplete_current_profile: uiText("当前人设字段不完整", "Current persona fields are incomplete"),
  inventory_only: uiText("仅列入清单", "Listed in inventory only"),
  unknown_semantic_table: uiText("保留待识别的数据表", "Unrecognized table retained"),
  uninterpreted_component: uiText("保留待识别的文件成员", "Unrecognized file retained"),
  image_unsupported_by_host: uiText("宿主无法显示该图片", "The host can’t display this image"),
  orphan_image_asset: uiText("图片缺少出现记录", "No record of where this image appeared"),
  image_above_native_limit: uiText("图片超过宿主限制", "Image exceeds the host’s size limit"),
};
function archiveKind(key) {
  return archiveKinds[key] || key;
}
function releaseIntake() {
  const d = intakeDraft;
  intakeDraft = null;
  d?.controller.abort();
  if (d?.file?.upload)
    api("/api/intake/backup/cancel", "POST", d.file).catch(() => {});
}
function clearIntake() {
  releaseIntake();
  $("intake-selection").hidden = false;
  $("intake-title").textContent = uiText("从旧档导入", "Import from an archive");
  $("intake-file").value = "";
  $("intake-status").textContent = "";
  replace("intake-config");
  replace("intake-result");
}
function invalidateImport(d) {
  d.sequence++;
  d.confirmation = null;
  replace("intake-result");
  $("intake-status").textContent = "";
}
function importMapping(d) {
  const routes = Object.create(null);
  for (const row of d.routes) {
    const room = store.rooms.find((r) => r.id === row.select.value);
    if (room && row.audience.value)
      routes[row.origin] = {
        source_audience: row.audience.value,
        to: room.scope,
      };
  }
  return {
    life: $("life-id").textContent,
    namespace: d.namespace.value.trim(),
    routes,
    only: null,
    exclude: [...d.keys].filter((k) => !d.selected.has(k)).sort(),
    birth_persona: null,
  };
}
// Render only the visible page, even for an entire deployment's archive.
function pagedRows(container, items, render, size = 80) {
  const pages = Math.ceil(items.length / size);
  const pager = el("div", undefined, "intake-actions");
  let page = 0;
  const previous = button(uiText("上一页", "Previous"), () => view(page - 1));
  const next = button(uiText("下一页", "Next"), () => view(page + 1));
  const position = el("span", "", "meta");
  pager.append(previous, position, next);
  if (pages > 1) container.before(pager);
  function view(i) {
    page = Math.max(0, Math.min(i, pages - 1));
    previous.disabled = page === 0;
    next.disabled = page + 1 >= pages;
    position.textContent = (page + 1) + " / " + pages;
    container.replaceChildren(...items.slice(page * size, (page + 1) * size).map(render));
    container.scrollTop = 0;
  }
  view(0);
  return () => view(page);
}
function drawIntake(d, info) {
  const config = $("intake-config");
  config.append(
    el(
      "h3",
      (fileFormats[info.source.format] || info.source.format) +
        (info.source.level
          ? " · " + (info.source.level === "knowledge" ? uiText("知识级", "Knowledge only") : uiText("完整级", "Full"))
          : ""),
    ),
  );
  const stats = info.summary;
  if (stats) config.append(el("p", [
    uiText("消息 ", "Messages ") + stats.messages_scanned,
    uiText("图片 ", "Images ") + stats.images,
    uiText("表情包 ", "Stickers ") + stats.stickers,
    uiText("缩略图 ", "Previews ") + stats.thumbnails,
    uiText("保存的人设 ", "Saved personas ") + stats.saved_personas,
  ].join(" · "), "meta"));
  const label = el("label", uiText("来源实例名称", "Source instance name"));
  d.namespace = el("input");
  d.namespace.placeholder = uiText("例如：原天文社机器人", "e.g. Original astronomy club bot");
  d.namespace.maxLength = 160;
  label.append(d.namespace);
  config.append(label);
  config.append(el("p", uiText("重复导入同一部署的旧档时沿用这个名称。", "Reuse this name when importing another archive from the same deployment."), "meta"));
  for (const [origin, knownAudience] of Object.entries(info.origins)) {
    const row = el("fieldset"),
      audience = el("select"),
      select = el("select");
    row.append(
      el(
        "legend",
        origin.startsWith("unscoped/")
          ? uiText("来源文件未指定会话", "No chat specified in the source file")
          : origin === "persona-library"
            ? uiText("人设与人格共用资料", "Personas and Life-wide knowledge")
            : origin === "maibot-media"
              ? uiText("图片和表情包", "Images and stickers")
              : info.source.manifest?.rooms?.[origin] || origin,
      ),
    );
    const aLabel = el("label", uiText("来源会话类型", "Source chat type")),
      tLabel = el("label", uiText("恒宇目标会话", "Destination chat in Aionema"));
    for (const [value, name] of [
      ["", uiText("选择类型", "Select a type")],
      ["group", uiText("群聊", "Group chat")],
      ["direct", uiText("私聊", "Direct chat")],
    ])
      audience.add(new Option(name, value));
    audience.value = knownAudience || "";
    audience.disabled = !!knownAudience;
    const options = () => {
      select.replaceChildren(new Option(uiText("留待映射", "Map later"), ""));
      for (const r of store.rooms.filter(
        (r) => r.scope.audience === audience.value,
      )) {
        select.add(
          new Option(
            [
              r.scope.platform,
              r.scope.account,
              r.scope.conversation,
              r.scope.topic,
            ]
              .filter(Boolean)
              .join(" / "),
            r.id,
          ),
        );
      }
    };
    options();
    if (origin === "persona-library") {
      const studio = store.rooms.find(r => r.scope.platform === "console" && r.scope.audience === "group" && r.scope.account === "local" && r.scope.conversation === "工作室" && !r.scope.topic);
      if (studio) select.value = studio.id;
    }
    audience.onchange = () => {
      options();
      invalidateImport(d);
    };
    select.onchange = () => invalidateImport(d);
    aLabel.append(audience);
    tLabel.append(select);
    row.append(aLabel, tLabel);
    config.append(row);
    d.routes.push({ origin, audience, select });
  }
  const selection = el("details"),
    summary = el("summary");
  const count = () => {
    summary.textContent =
      uiText("选择条目 · ", "Selected items · ") + d.selected.size + " / " + info.items.length;
  };
  count();
  selection.append(summary);
  const checks = el("div", undefined, "intake-checks");
  const toggle = (select) => {
    d.selected = new Set(select ? d.keys : []);
    count();
    refresh();
    invalidateImport(d);
  };
  selection.append(
    button(uiText("全部选择", "Select all"), () => toggle(true)),
    button(uiText("全部取消", "Clear selection"), () => toggle(false)),
    checks,
  );
  const refresh = pagedRows(checks, info.items, (item) => {
    const label = el("label"),
      box = el("input");
    box.type = "checkbox";
    box.checked = d.selected.has(item.key);
    box.onchange = () => {
      if (box.checked) d.selected.add(item.key);
      else d.selected.delete(item.key);
      count();
      invalidateImport(d);
    };
    label.append(
      box,
      el(
        "span",
        archiveKind(item.category) +
          (item.title !== item.category ? " · " + item.title : ""),
      ),
    );
    return label;
  });
  config.append(selection);
  if (info.source.notes.length) {
    const notes = el("details");
    notes.append(el("summary", uiText("文件核验说明", "File verification notes")));
    const list = el("div");
    notes.append(list);
    pagedRows(list, info.source.notes, n =>
      el("p", (archiveNotes[n.code] || n.code) + " · " + n.subject, "meta"));
    config.append(notes);
  }
  d.namespace.oninput = () => invalidateImport(d);
  config.append(button(uiText("预览导入结果", "Preview import"), () => reviewIntake(d), "primary"));
}
function intakeResults(impact, omitted, d) {
  const counts = new Map();
  const rows = [
    ...impact.results.map((r) => [
      r.key,
      r.decision === "archive" &&
      d.objects.get(r.key)?.status === "pending_review"
        ? "pending_review"
        : r.decision,
      r.scope,
    ]),
    ...omitted.map((r) => [r.key, r.reason, null]),
  ];
  for (const [, s] of rows) counts.set(s, (counts.get(s) || 0) + 1);
  const details = el("details");
  details.open = rows.length <= 8;
  details.append(el("summary", uiText("逐项结果", "Item results")));
  const records = el("div");
  details.append(records);
  pagedRows(records, rows, ([key, s, scope]) => {
    const item = d.objects.get(key);
    const label = item
      ? item.title === item.category ? archiveKind(item.category) : item.title
      : key;
    return el("p", (intakeLabels[s] || s) + " · " + label +
      (scope ? " → " + roomLabel({ scope }) : ""), "meta");
  });
  return [
    el(
      "p",
      [...counts]
        .map(([k, v]) => (intakeLabels[k] || k) + " " + v)
        .join(" · ") || uiText("没有可导入的条目。", "No items available to import."),
    ),
    details,
  ];
}
function intakeStage(title, selection) {
  $("intake-title").textContent = title;
  $("intake-selection").hidden = !selection;
  $("intake-dialog").scrollTop = 0;
  $("intake-title").focus();
}
function editIntake(d) {
  invalidateImport(d);
  intakeStage(uiText("调整导入范围", "Adjust import selection"), true);
  d.namespace.focus();
}
async function reviewIntake(d) {
  invalidateImport(d);
  const n = d.sequence,
    mapping = importMapping(d);
  if (!mapping.namespace) {
    $("intake-status").textContent = uiText("请填写来源实例名称。", "Enter a name for the source instance.");
    return;
  }
  $("intake-status").textContent = uiText("正在隔离副本中回放…", "Replaying in an isolated copy…");
  try {
    const x = await trackImport("intake", "/api/intake/preview", {
      file: d.file, mapping,
    }, d.controller.signal);
    if (intakeDraft !== d || n !== d.sequence) return;
    d.confirmation = {
      mapping,
      receipt: x.review.impact.receipt,
      ticket: x.ticket,
    };
    intakeStage(uiText("核对导入结果", "Review import"), false);
    const nodes = intakeResults(x.review.impact, x.review.omitted, d);
    const actions = el("div", undefined, "intake-actions");
    actions.append(button(uiText("返回调整", "Back to selection"), () => editIntake(d)));
    nodes.unshift(
      el("p", d.file.name + " · " + d.namespace.value.trim(), "meta"),
    );
    if (
      x.review.impact.results.some((r) =>
        ["retire", "tombstone"].includes(r.decision),
      )
    )
      nodes.push(
        el(
          "p",
          uiText(
            "已选旧档含撤销记录，确认后会同时撤下依赖这些来源的资料。",
            "Your selection contains withdrawals. Confirming the import also removes items that depend on those sources.",
          ),
          "feedback",
        ),
      );
    if (
      x.review.impact.results.some((r) =>
        ["add", "archive", "tombstone", "retire"].includes(r.decision),
      )
    )
      actions.append(
        button(uiText("确认写入已映射资料", "Import mapped items"), () => commitIntake(d), "primary"),
      );
    replace("intake-result", ...nodes, actions);
    $("intake-status").textContent = uiText("已在隔离副本中回放。确认后写入当前主体。", "Replay complete in an isolated copy. Confirm to import into the current Life.");
  } catch (e) {
    if (intakeDraft === d && n === d.sequence)
      $("intake-status").textContent = e.message;
  }
}
async function commitIntake(d) {
  const c = d.confirmation;
  if (!c) return;
  invalidateImport(d);
  const n = d.sequence;
  $("intake-status").textContent = uiText("正在写入已确认的资料…", "Importing confirmed items…");
  try {
    const result = await trackImport("intake", "/api/intake/apply", {
      file: d.file, ...c,
    });
    d.file = null;
    if (intakeDraft !== d || n !== d.sequence) {
      if (!$("workspace").hidden) await reload();
      return;
    }
    intakeStage(uiText("已导入旧档", "Archive imported"), false);
    const links = el("div", undefined, "intake-actions");
    const mentioned = result.impact.results
      .filter((r) => r.event)
      .map((r) => r.scope);
    for (const target of store.rooms.filter((room) =>
      mentioned.some((s) =>
        ["platform", "account", "audience", "conversation", "topic"].every(
          (k) => s[k] === room.scope[k],
        ),
      ),
    )) {
      links.append(
        button(uiText(`查看${target.scope.conversation}的资料`, `View items from ${target.scope.conversation}`), async () => {
          $("intake-dialog").close();
          await switchRoom(target.id);
          $("kind").value = "";
          $("search").value = "";
          renderCatalog();
          navigate("library");
        }),
      );
    }
    replace(
      "intake-result",
      ...intakeResults(result.impact, result.omitted, d),
      links,
    );
    $("intake-status").textContent = uiText("导入完成。", "Import complete.");
    await reload();
  } catch (e) {
    if (intakeDraft === d && n === d.sequence) {
      $("intake-status").textContent = e.message;
      replace(
        "intake-result",
        button(uiText("返回调整", "Back to selection"), () => editIntake(d)),
      );
    }
  }
}
$("intake-open").onclick = () => {
  clearIntake();
  $("intake-dialog").showModal();
};
$("intake-dialog").addEventListener("close", clearIntake);
$("intake-file").onchange = async () => {
  const f = $("intake-file").files[0];
  releaseIntake();
  const d = {
    controller: new AbortController(),
    routes: [],
    selected: new Set(),
    sequence: 0,
    confirmation: null,
  };
  intakeDraft = d;
  replace("intake-config");
  replace("intake-result");
  $("intake-status").textContent = "";
  if (!f) return;
  const backup = /\.zip$/i.test(f.name);
  if (!backup && f.size > 2 * 1024 * 1024) {
    $("intake-status").textContent = uiText("超过 2 MiB，请改用本地 aionema-import。", "This file exceeds 2 MiB. Use aionema-import locally.");
    return;
  }
  try {
    let info;
    if (backup) {
      info = await trackImport("intake", "/api/intake/backup", f, d.controller.signal);
      d.file = { upload: info.upload };
    } else {
      d.file = { name: f.name, data: await attachmentData(f) };
      if (intakeDraft !== d) return;
      info = await api("/api/intake/inspect", "POST", d.file);
    }
    if (intakeDraft !== d) return;
    d.objects = new Map(info.items.map((i) => [i.key, i]));
    d.keys = [...d.objects.keys()];
    d.selected = new Set(d.keys);
    drawIntake(d, info);
  } catch (e) {
    if (intakeDraft === d) $("intake-status").textContent = e.message;
  }
};

function roomLabel(room) {
  const s = room.scope;
  if (s.platform === "console") return window.chatRail.label(room);
  return [
    s.audience === "group" ? uiText("群聊", "Group chat") : uiText("私聊", "Direct chat"),
    s.platform + " / " + s.account,
    room.alias,
    room.platform_name,
    s.conversation,
    s.topic,
  ]
    .filter(Boolean)
    .join(" · ");
}
function clearFinder() {
  $("finder-query").value = "";
  $("finder-count").textContent = "";
  replace("finder-results");
}
function drawFinder() {
  const q = $("finder-query").value.trim().toLocaleLowerCase();
  const hit = (parts) =>
    parts.some((v) =>
      String(v || "")
        .toLocaleLowerCase()
        .includes(q),
    );
  const rooms = store.rooms.filter((r) => hit([roomLabel(r), r.id]));
  const items = store.items.filter((i) =>
    hit([i.label, i.detail, i.speaker, types[i.kind]]),
  );
  const results = $("finder-results");
  results.replaceChildren();
  const group = (title, list, show, action) => {
    if (!list.length) return;
    const section = el("section");
    section.append(el("h3", title));
    for (const item of list.slice(0, 12)) {
      const [name, context] = show(item);
      const b = button(
        "",
        async () => {
          $("finder-dialog").close();
          try {
            await action(item);
          } catch (e) {
            status(e.message);
          }
        },
        "find-result",
      );
      b.append(el("strong", name), el("small", context));
      section.append(b);
    }
    results.append(section);
  };
  group(
    uiText("已授权会话", "Authorized chats"),
    rooms,
    (r) => [
      window.chatRail.label(r),
      roomLabel(r),
    ],
    async (r) => {
      await switchRoom(r.id);
      navigate(store.continuity ? "library" : "chat");
      $(store.continuity ? "library-title" : "room-title").focus();
    },
  );
  group(
    uiText("本会话资料", "Items in this chat"),
    items,
    (i) => [i.label, types[i.kind] + " · " + i.detail],
    async (i) => {
      navigate("library");
      await inspect(i.id);
    },
  );
  $("finder-count").textContent =
    rooms.length + items.length === 0
      ? uiText("没有匹配项。可以换一个词，或用平台账号查找会话。", "No matches. Try another term or search for a chat by platform account.")
      : uiText(
          `${rooms.length} 个会话 · ${items.length} 条本会话资料`,
          `${rooms.length} chat${rooms.length === 1 ? "" : "s"} · ${items.length} item${items.length === 1 ? "" : "s"} in this chat`,
        ) +
        (rooms.length > 12 || items.length > 12
          ? uiText("。每类先显示 12 项，可继续输入缩小范围。", ". Showing the first 12 in each category. Keep typing to narrow the results.")
          : "");
}
function openFinder() {
  if (
    $("workspace").hidden ||
    $("finder-open").hidden ||
    document.querySelector("dialog[open]")
  )
    return;
  clearFinder();
  drawFinder();
  $("finder-dialog").showModal();
  $("finder-query").focus();
}
$("room-title").tabIndex = -1;
$("finder-open").onclick = openFinder;
$("finder-query").oninput = drawFinder;
$("finder-dialog").addEventListener("close", clearFinder);
$("finder-dialog").addEventListener("keydown", (e) => {
  if (e.isComposing) return;
  if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    $("finder-dialog").close();
    return;
  }
  const buttons = [...$("finder-results").querySelectorAll("button")];
  const i = buttons.indexOf(document.activeElement);
  if (e.target === $("finder-query") && e.key === "Enter" && buttons.length) {
    e.preventDefault();
    buttons[0].click();
    return;
  }
  if (!["ArrowUp", "ArrowDown"].includes(e.key) || !buttons.length) return;
  e.preventDefault();
  if (e.key === "ArrowUp" && i === 0) {
    $("finder-query").focus();
    return;
  }
  buttons[
    e.key === "ArrowDown"
      ? Math.min(i + 1, buttons.length - 1)
      : Math.max(0, i - 1)
  ].focus();
});
document.addEventListener("keydown", (e) => {
  if (
    (e.metaKey || e.ctrlKey) &&
    e.key.toLowerCase() === "k" &&
    !e.isComposing &&
    !$("finder-open").hidden &&
    !$("workspace").hidden
  ) {
    if (!document.querySelector("dialog[open]") || $("finder-dialog").open) {
      e.preventDefault();
      if ($("finder-dialog").open) $("finder-dialog").close();
      else openFinder();
    }
  }
});
let sourceSequence = 0;
function clearSources() {
  sourceSequence++;
  $("sources-scope").textContent = "";
  replace("sources-list");
}
$("sources-dialog").addEventListener("close", clearSources);
async function showSources(line) {
  const room = store.rooms.find((r) => r.id === store.room);
  if (!room) return;
  clearSources();
  const n = sourceSequence;
  $("sources-scope").textContent = roomLabel(room);
  replace("sources-list", el("p", uiText("正在读取这次回复的决策记录…", "Loading the decision record for this reply…"), "meta"));
  $("sources-dialog").showModal();
  try {
    const data = await api(
      "/api/rooms/" +
        encodeURIComponent(room.id) +
        "/reply-sources?event=" +
        encodeURIComponent(line.event),
    );
    if (n !== sourceSequence || room.id !== store.room) return;
    const rows = data.sources.map((s) => {
      const row = el("div", undefined, "evidence");
      row.append(
        el("strong", s.message ? s.speaker : uiText("旧档 · ", "Archive · ") + archiveKind(s.kind)),
        el("p", s.text, "detail-text"),
      );
      if (s.message) {
        if (s.picture_version) {
          row.append(el("p", uiText(
            "回答时使用的图片说明版本 · ",
            "Picture description used for this answer · ",
          ) + "v" + s.picture_version, "small"));
        }
        const image = store.messages.find((m) =>
          !m.from_subject && m.event === s.event && m.media,
        );
        if (image && !store.continuity) row.append(pictureButton(s.event));
        row.append(
          button(
            uiText("定位原消息", "Go to original message"),
            () => {
              $("sources-dialog").close();
              if (!focusChatMessage(s.event)) navigate("chat");
            },
            "source-link",
          ),
        );
      }
      return row;
    });
    replace(
      "sources-list",
      ...(rows.length
        ? rows
        : [el("p", uiText("这次回复没有可展示的本会话依据。", "No sources from this chat are available for this reply."), "meta")]),
    );
  } catch (e) {
    if (n === sourceSequence)
      replace("sources-list", el("p", e.message, "feedback"));
  }
}

(() => {
  const dialog = $("ethos-dialog"),
    file = $("ethos-file"),
    mode = $("ethos-mode"),
    textMode = $("ethos-text"),
    lines = $("ethos-lines"),
    recall = $("ethos-recall"),
    reply = $("ethos-reply"),
    example = $("ethos-example"),
    feedback = $("ethos-status"),
    run = $("ethos-run");
  const actions = [
    uiText("忽略", "Ignore"),
    uiText("等待", "Wait"),
    uiText("回复", "Reply"),
    uiText("主动发起", "Initiate"),
    uiText("询问", "Ask"),
    uiText("回忆", "Recall"),
    uiText("反思", "Reflect"),
    uiText("计划", "Plan"),
    uiText("接受", "Accept"),
    uiText("拒绝", "Decline"),
    uiText("推迟", "Defer"),
    uiText("探索", "Explore"),
    uiText("继续目标", "Continue goal"),
    uiText("放弃目标", "Abandon goal"),
    uiText("休息", "Rest"),
    uiText("请求工具", "Request a tool"),
  ];
  const maxBytes = 256 * 1024;
  const encoder = new TextEncoder();
  let context = null,
    pending = null;
  function active(c) {
    return (
      c === context &&
      dialog.open &&
      store.room === c.room &&
      store.research?.branch === c.branch &&
      store.research?.checkpoint === c.checkpoint &&
      !$("workspace").hidden
    );
  }
  function controls() {
    const busy = !!pending;
    mode.disabled = example.disabled = busy;
    file.disabled = busy || textMode.checked;
    lines.disabled =
      recall.disabled =
      reply.disabled =
        busy || !textMode.checked;
    const chosen = file.files[0];
    run.disabled =
      busy ||
      (textMode.checked
        ? !lines.value.trim()
        : !chosen || chosen.size > maxBytes);
  }
  function observations() {
    return lines.value
      .trim()
      .split("\n")
      .map((s) => s.trim());
  }
  function accessLabel() {
    if (!recall.checked) return uiText("不检索任何帧", "No frames retrieved");
    const rows = observations();
    if (rows.length === 1) return uiText("暂无前文", "No prior context");
    if (rows.length > 8 || rows.some((s) => !s)) return uiText("请检查行数或空行", "Check the line count and remove blank lines");
    const range = rows.length === 2 ? "1" : "1–" + (rows.length - 1);
    return uiText(`本次样本第 ${range} 帧`, `Sample frame${rows.length === 2 ? "" : "s"} ${range}`);
  }
  function edited() {
    replace("ethos-result");
    $("ethos-access").value = textMode.checked ? accessLabel() : "";
    const large = file.files[0]?.size > maxBytes;
    feedback.classList.toggle("probe-error", large);
    feedback.textContent = large ? uiText("样本超过 256 KiB。", "Sample exceeds 256 KiB.") : "";
    controls();
  }
  function switchMode() {
    file.value = lines.value = reply.value = "";
    recall.checked = true;
    $("ethos-encoded-fields").hidden = textMode.checked;
    $("ethos-text-fields").hidden = !textMode.checked;
    example.textContent = textMode.checked ? uiText("填入示例", "Load example") : uiText("下载合成样本", "Download synthetic sample");
    edited();
  }
  function reset() {
    pending?.abort();
    pending = context = null;
    $("ethos-context").textContent = "";
    $("ethos-encoded").checked = true;
    switchMode();
  }
  $("ethos-open").onclick = () => {
    const room = store.rooms.find((r) => r.id === store.room);
    if (
      !room ||
      !store.research ||
      store.continuity ||
      store.ethosProbe !== "ready"
    )
      return;
    reset();
    context = {
      room: room.id,
      scope: room.scope,
      life: $("life-id").textContent,
      branch: store.research.branch,
      checkpoint: store.research.checkpoint,
      experiment: store.research.experiment,
    };
    mode.hidden = store.ethosTextProbe !== "ready";
    $("ethos-text-fault").hidden = store.ethosTextProbe !== "invalid";
    $("ethos-context").textContent =
      context.experiment + " · " + roomLabel(room);
    dialog.showModal();
    dialog.scrollTop = 0;
    (mode.hidden ? file : $("ethos-encoded")).focus();
  };
  document.addEventListener("aionema-session-ended", reset);
  dialog.addEventListener("close", reset);
  dialog.addEventListener("cancel", reset);
  mode.onchange = switchMode;
  file.onchange = recall.onchange = lines.oninput = reply.oninput = edited;
  reply.onkeydown = (e) => {
    if (e.key === "Enter" && !e.isComposing) e.preventDefault();
  };
  example.onclick = () => {
    if (textMode.checked) {
      lines.value =
        "周六晚上去看流星。\n大家在北坡集合，记得带星图。\n我们在哪儿见？";
      reply.value = "北坡见，我会带上星图。";
      edited();
      lines.focus();
      return;
    }
    const x = Array(512).fill(0);
    x[384] = x[416] = 1;
    const candidates = [0, 1, 2].map((type_id) => {
      const features = Array(416).fill(0);
      features[384 + type_id] = 1;
      return { type_id, valid: true, features };
    });
    const data = {
      events: [
        {
          sequence: 1,
          id: "synthetic-observation-1",
          mode: "active",
          dt_seconds: 0,
          caps: [0.03, 0, 1],
          x,
        },
      ],
      candidates,
    };
    const url = URL.createObjectURL(
      new Blob([JSON.stringify(data)], { type: "application/json" }),
    );
    const a = el("a");
    a.href = url;
    a.download = "ethos-synthetic-sample.json";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  function textSample() {
    const rows = observations();
    if (rows.length > 8 || rows.some((s) => !s))
      throw new Error(uiText("请填写 1–8 行对话，行间不要留空。", "Enter 1–8 lines of dialogue with no blank lines."));
    let bytes = 0;
    for (const text of [...rows, reply.value]) {
      const length = encoder.encode(text).length;
      bytes += length;
      if (length > 1024 || bytes > 8192)
        throw new Error(uiText(
          "每条文本最多 1 KiB，含回复合计最多 8 KiB。",
          "Each message can contain up to 1 KiB. The total, including the reply, is limited to 8 KiB.",
        ));
    }
    return {
      events: rows.map((text, i) => ({
        sequence: i + 1,
        id: "synthetic-observation-" + (i + 1),
        kind: "observation",
        dt_seconds: i ? 60 : 0,
        text,
        remember: recall.checked && i < rows.length - 1,
      })),
      candidates: [
        { type_id: 0 },
        { type_id: 1 },
        { type_id: 2, text: reply.value.trim() },
      ],
    };
  }
  async function fileSample() {
    try {
      return JSON.parse(await file.files[0].text());
    } catch {
      throw new Error(uiText("无法读取 JSON 样本。", "Couldn’t read the JSON sample."));
    }
  }
  function ranking(rows) {
    if (!rows.length) return el("p", uiText("本帧没有可排序的候选。", "No candidates to rank in this frame."));
    const list = el("ol", undefined, "ethos-ranking");
    for (const row of rows) {
      const li = el("li");
      const score = el("div");
      score.append(
        el("strong", actions[row.type_id]),
        el(
          "span",
          uiText("动作 ID ", "Action ID ") + row.type_id + uiText(" · 候选 #", " · Candidate #") + (row.candidate_index + 1),
        ),
        el("code", uiText("得分 ", "Score ") + row.score.toFixed(5)),
      );
      li.append(score);
      list.append(li);
    }
    return list;
  }
  function render(result) {
    const hashes = el("details");
    hashes.append(el("summary", uiText("查看模型与末帧校验摘要", "View model and final frame checksums")));
    for (const [label, value] of [
      [uiText("模型", "Model"), result.model_id],
      [uiText("权重 SHA-256", "Weights SHA-256"), result.model_sha256],
      [uiText("E5 修订", "E5 revision"), result.encoder_revision],
      [uiText("文本资产绑定 SHA-256", "Text asset binding SHA-256"), result.binding_sha256],
      [uiText("状态 SHA-256", "State SHA-256"), result.state_sha256],
      [uiText("检查点 SHA-256", "Checkpoint SHA-256"), result.checkpoint_sha256],
    ]) {
      if (value) hashes.append(el("strong", label), el("code", value));
    }
    const header = el("div", undefined, "rowhead");
    const heading = el("h3", result.traces ? uiText("候选行动排名", "Ranked action candidates") : uiText("末帧候选排名", "Final frame rankings"));
    heading.tabIndex = -1;
    header.append(heading);
    const frame = el("div");
    frame.setAttribute("aria-live", "polite");
    if (result.traces) {
      const select = el("select");
      select.id = "ethos-frame";
      select.setAttribute("aria-label", uiText("查看帧", "View frame"));
      for (const t of result.traces)
        select.append(new Option(uiText(`第 ${t.sequence} 帧`, `Frame ${t.sequence}`), t.sequence));
      select.selectedIndex = result.traces.length - 1;
      header.append(select);
      select.onchange = () => {
        const t = result.traces[select.selectedIndex];
        const rows = result.ranks.find((r) => r.sequence === t.sequence);
        const sources = t.selected.map((n) => "#" + n).join(uiText("、", ", "));
        const strategy = {
          mean: uiText("均值", "Mean"),
          centered_top4: uiText("中心化相似度前四项", "Top four by centered similarity"),
          cosine_top4: uiText("余弦相似度前四项", "Top four by cosine similarity"),
        };
        frame.replaceChildren(
          el(
            "p",
            sources
              ? uiText("检索来源 ", "Retrieved from ") + sources + " · " + strategy[t.strategy]
              : recall.checked
                ? uiText("本帧没有可检索的前文。", "No prior context to retrieve for this frame.")
                : uiText("已关闭前文检索。", "Context retrieval is off."),
            "hint",
          ),
          ranking(rows?.ranking || []),
        );
      };
      select.onchange();
    } else {
      frame.append(ranking(result.final_ranking));
    }
    replace("ethos-result", header, frame, hashes);
    heading.focus();
  }
  $("ethos-form").onsubmit = async (e) => {
    e.preventDefault();
    if (!context || !active(context) || run.disabled || pending) return;
    const text = textMode.checked,
      c = context;
    pending = new AbortController();
    controls();
    replace("ethos-result");
    feedback.classList.remove("probe-error");
    feedback.textContent = uiText("正在本机计算…", "Running locally…");
    try {
      const sample = text ? textSample() : await fileSample();
      if (!active(c)) return;
      const body = {
        life: c.life,
        scope: c.scope,
        experiment: c.experiment,
        sample,
      };
      if (encoder.encode(JSON.stringify(body)).length > maxBytes)
        throw new Error(uiText("包含分支信息的请求超过 256 KiB。", "The request exceeds 256 KiB including branch details."));
      const response = await request(
        "/api/rooms/" +
          encodeURIComponent(c.room) +
          "/research/ethos" +
          (text ? "/text" : ""),
        "POST",
        body,
        pending.signal,
      );
      const result = await response.json();
      if (!active(c)) return;
      if (
        result.branch !== c.branch ||
        result.life !== c.life ||
        result.experiment !== c.experiment
      ) {
        dialog.close();
        status(uiText("研究分支已变化，请重新打开探针。", "The research branch changed. Reopen the probe."));
        return;
      }
      feedback.textContent = uiText(
        `已在本机回放 ${result.events} 个事件。`,
        `Replayed ${result.events} event${result.events === 1 ? "" : "s"} locally.`,
      );
      render(result);
    } catch (error) {
      if (active(c)) {
        if (error.status === 403 || error.status === 409) {
          dialog.close();
          status(error.message);
          await reload().catch((e) => status(e.message));
        } else {
          feedback.classList.add("probe-error");
          feedback.textContent = error.message;
        }
      }
    } finally {
      if (active(c)) {
        pending = null;
        file.value = "";
        controls();
      }
    }
  };
})();
