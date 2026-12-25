//! Loopback-first HTTP console and a separate, authenticated message adapter contract.

use super::*;
mod archive_review;
mod binding;
mod branches;
mod chat_roles;
mod console_outbox;
mod dense_memory;
#[cfg(feature = "ethos5m")]
mod ethos;
mod group_planning;
#[cfg(feature = "ethos5m")]
mod hub;
mod identity;
mod initiative;
mod intake;
mod learner;
mod learning_settings;
mod life_archive;
mod local_compute;
mod local_e5;
mod local_reranker;
mod logging;
mod memory_ranker;
mod memory_workspace;
mod model_library;
mod model_tasks;
mod model_tuning;
mod participation;
mod persona;
mod personality;
mod platforms;
mod plugins;
mod room_cleanup;

pub fn verify_plugin_catalog(
    path: &std::path::Path,
    previous: Option<&std::path::Path>,
) -> Result<usize, crate::HostError> {
    plugins::registry::verify_tree(path, previous)
}
mod reflection;
mod research;
mod search;
mod social;
mod sources;
mod threads;
mod turns;
mod visual_memory;
use aionema_runtime::store::chat::{ChatInput, MAX_MEDIA};
use aionema_runtime::store::editor::EditorIdentity;
use aionema_runtime::store::{DeliveryStatus, ReceiptLookup};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path as Route, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub struct App {
    pub data: PathBuf,
    shadow: bool,
    instance_marker: Arc<std::sync::OnceLock<String>>,
    pending_marker: String,
    imported_titles: Arc<std::collections::HashMap<Scope, String>>,
    archive_slots: Arc<tokio::sync::Semaphore>,
    serial: Arc<tokio::sync::Mutex<()>>,
    waiters: turns::Waiters,
    inbox: turns::Inbox,
    learner: Arc<learner::Queue>,
    submissions: console_outbox::Submissions,
    bridge: Option<[u8; 32]>,
    local_simulation: bool,
    compute: Arc<local_compute::Monitor>,
    platforms: Arc<platforms::Platforms>,
    plugins: Arc<plugins::Host>,
    vision_slots: Arc<tokio::sync::Semaphore>,
    dense_slots: Arc<tokio::sync::Semaphore>,
    rebuild_ready: Arc<tokio::sync::Notify>,
    initiative_ready: Arc<tokio::sync::Notify>,
    #[cfg(feature = "ethos5m")]
    ethos: Arc<ethos::Backend>,
    #[cfg(feature = "ethos5m")]
    ranker: Arc<memory_ranker::Assets>,
}
impl App {
    pub fn new(data: PathBuf, gateway_token: Option<String>) -> Result<Self, HostError> {
        let instance_marker = Arc::new(std::sync::OnceLock::new());
        let pending_marker = crate::launch::pending_marker(&data)?;
        let path = life_path(&data);
        let mut imported_titles = std::collections::HashMap::new();
        let shadow = if path.try_exists()? {
            let ledger = Ledger::open_read_only(&path)?;
            let snapshot = ledger.snapshot()?;
            if snapshot.birth().profile.source == "maibot/webui-v1"
                && snapshot.lifecycle() != Lifecycle::Terminated
            {
                for grant in snapshot.grants() {
                    let scope = &grant.scope;
                    if !snapshot.room_deleted(scope)
                        && snapshot.source_access(scope)?.mode != Mode::Disabled
                    {
                        if let Some(title) =
                            aionema_migration::birth::previous_room_title(scope, &ledger)?
                        {
                            imported_titles.insert(scope.clone(), title);
                        }
                    }
                }
            }
            let marker = crate::launch::instance_marker(&data, snapshot.birth().life_id)?;
            let _ = instance_marker.set(marker);
            snapshot.is_shadow()
        } else {
            false
        };
        let gateway_token = if shadow { None } else { gateway_token };
        if gateway_token.as_ref().is_some_and(|s| s.len() < 24) {
            return Err(HostError::Bad("adapter token needs at least 24 characters"));
        }
        let plugins = Arc::new(plugins::Host::new(&data));
        #[cfg(feature = "ethos5m")]
        let ethos = Arc::new(ethos::Backend::configured(shadow, &data));
        let app = Self {
            #[cfg(feature = "ethos5m")]
            ranker: Arc::new(memory_ranker::Assets::configured(
                shadow,
                &data,
                ethos.bundle(),
            )),
            #[cfg(feature = "ethos5m")]
            ethos,
            data,
            shadow,
            instance_marker,
            pending_marker,
            imported_titles: Arc::new(imported_titles),
            plugins,
            compute: Default::default(),
            // Reserve the third vision slot for the serialized incoming turn.
            vision_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            dense_slots: Arc::new(tokio::sync::Semaphore::new(3)),
            rebuild_ready: Default::default(),
            initiative_ready: Default::default(),
            archive_slots: Arc::new(tokio::sync::Semaphore::new(1)),
            serial: Default::default(),
            waiters: Default::default(),
            inbox: Default::default(),
            learner: Default::default(),
            submissions: Default::default(),
            platforms: Arc::new(if shadow {
                platforms::Platforms::default()
            } else {
                platforms::Platforms::environment()?
            }),
            bridge: gateway_token.map(|s| Sha256::digest(s).into()),
            local_simulation: !shadow
                && std::env::var_os("AIONEMA_LOCAL_SIMULATION").is_some_and(|s| s == "1"),
        };
        app.clean_plugin_storage()?;
        Ok(app)
    }
    pub fn setup_required(&self) -> bool {
        self.instance_marker.get().is_none()
    }
    pub fn is_shadow(&self) -> bool {
        self.shadow
    }
    fn settings(&self) -> Result<config::Settings, HostError> {
        config::Settings::open(&config::Settings::path(&self.data))
    }
    pub(crate) fn ledger(&self) -> Result<Ledger, HostError> {
        if self.setup_required() {
            return Err(HostError::SetupRequired);
        }
        if self.shadow {
            Ok(Ledger::open_read_only(life_path(&self.data))?)
        } else {
            Ok(Ledger::open(life_path(&self.data))?)
        }
    }
}

impl IntoResponse for HostError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::ReviewExpired => (StatusCode::CONFLICT, "版本预览已失效，请重新检查。".into()),
            Self::AlreadyCreated => (StatusCode::CONFLICT, "主体已经创建，请重新读取。".into()),
            Self::SetupRequired => (StatusCode::CONFLICT, "请先由部署者为新主体命名。".into()),
            Self::Intake(aionema_migration::Error::Store(StoreError::Stale)) => {
                (StatusCode::CONFLICT, "导入结果已改变，请重新预览。".into())
            }
            Self::Intake(aionema_migration::Error::Invalid(reason)) => {
                (StatusCode::BAD_REQUEST, reason.into())
            }
            Self::Intake(_) => (
                StatusCode::BAD_REQUEST,
                "无法读取文件或完成隔离回放。".into(),
            ),
            Self::Platform => (StatusCode::BAD_GATEWAY, "平台服务暂时不可用。".into()),
            Self::ModelDownload(message) | Self::PluginDirectory(message) => {
                (StatusCode::BAD_GATEWAY, message)
            }
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "请登录管理台。".into()),
            Self::Forbidden => (StatusCode::FORBIDDEN, "此操作未获授权。".into()),
            Self::NotFound => (StatusCode::NOT_FOUND, "没有找到这项资料。".into()),
            Self::Bad(m) => (StatusCode::BAD_REQUEST, m.to_owned()),
            Self::Store(StoreError::Core(aionema_runtime::Error::Scope)) => {
                (StatusCode::FORBIDDEN, "此会话未获授权。".into())
            }
            Self::Store(StoreError::Core(aionema_runtime::Error::Model(m))) => {
                (StatusCode::BAD_GATEWAY, m)
            }
            Self::Store(StoreError::Core(aionema_runtime::Error::InvalidEvent)) => {
                (StatusCode::BAD_REQUEST, "消息或图片格式无效。".into())
            }
            Self::Store(StoreError::Inactive | StoreError::Stale | StoreError::Lease) => (
                StatusCode::CONFLICT,
                "主体状态已变化，请刷新后重试。".into(),
            ),
            Self::Store(StoreError::Core(aionema_runtime::Error::Conflict)) => {
                (StatusCode::CONFLICT, "消息编号已经用于其他内容。".into())
            }
            Self::Store(StoreError::Research(m) | StoreError::Budget(m)) => {
                (StatusCode::CONFLICT, m.to_owned())
            }
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "本地服务未能完成此操作。".into(),
            ),
        };
        (status, Json(json!({"error":message}))).into_response()
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, HostError> + Send + 'static,
) -> Result<T, HostError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| HostError::Bad("local worker stopped"))?
}

fn cookie(h: &HeaderMap) -> Option<&str> {
    h.get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .map(str::trim)
        .find_map(|s| s.strip_prefix("aionema_session="))
}
fn local_write(headers: &HeaderMap) -> Result<(), HostError> {
    if headers
        .get("x-aionema-request")
        .and_then(|v| v.to_str().ok())
        != Some("console")
    {
        return Err(HostError::Forbidden);
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let uri = origin
            .to_str()
            .ok()
            .and_then(|s| s.parse::<axum::http::Uri>().ok())
            .ok_or(HostError::Forbidden)?;
        let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || host.is_none()
            || uri.authority().map(|a| a.as_str()) != host
        {
            return Err(HostError::Forbidden);
        }
    }
    Ok(())
}
async fn admin(
    State(app): State<App>,
    mut req: Request,
    next: Next,
) -> Result<Response, HostError> {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        local_write(req.headers())?;
    }
    let token = cookie(req.headers())
        .ok_or(HostError::Unauthorized)?
        .to_owned();
    let path = req.uri().path();
    let bound = (path.contains("/research/") && !path.ends_with("/research/start"))
        || path.ends_with("/long-term/erase");
    let requested = req
        .headers()
        .get("x-aionema-branch")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    if bound && req.method() != Method::GET && requested.is_none() {
        return Err(StoreError::Research("an active research branch is required").into());
    }
    let expected_branch = if bound { requested } else { None };
    let login_id = format!("{:x}", Sha256::digest(token.as_bytes()));
    let setup_route = matches!(
        path,
        "/api/state"
            | "/api/logout"
            | "/api/password"
            | "/api/setup/life"
            | "/api/setup/maibot/inspect"
            | "/api/setup/maibot/create"
            | "/api/setup/maibot/cancel"
            | "/api/intake/progress"
    );
    let op = blocking({
        let app = app.clone();
        move || app.settings()?.session(&token)
    })
    .await?;
    if app.setup_required() && !setup_route {
        return Err(HostError::SetupRequired);
    }
    req.extensions_mut().insert(EditorIdentity {
        operator: op.name.clone(),
        login: login_id,
        expected_branch,
    });
    req.extensions_mut().insert(op);
    Ok(next.run(req).await)
}
async fn secure(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"));
    r
}
// Limit simultaneous password derivations independently of other blocking tasks.
static PASSWORD_WORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    #[serde(default)]
    name: String,
    #[serde(alias = "token")]
    password: String,
    new_password: Option<String>,
}

async fn login(
    State(app): State<App>,
    h: HeaderMap,
    Json(x): Json<Login>,
) -> Result<Response, HostError> {
    local_write(&h)?;
    let permit = PASSWORD_WORK
        .acquire()
        .await
        .map_err(|_| HostError::Unauthorized)?;
    blocking(move || {
        let _permit = permit;
        let mut settings = app.settings()?;
        let (session, op) = if let Some(new_password) = x.new_password {
            settings.set_initial_password(&x.name, &x.password, &new_password)?
        } else if let Some(op) = settings.initial_operator(&x.name, &x.password)? {
            // No session, even on a host with an existing Life. The second request
            // must prove possession of the initial token and atomically consume it.
            return Ok(
                Json(json!({"name":op.name,"password_change_required":true})).into_response(),
            );
        } else {
            let name = if x.name.is_empty() {
                "deployer"
            } else {
                &x.name
            };
            settings.login(name, &x.password)?
        };
        Ok(signed_in(&h, session, op))
    })
    .await
}

fn signed_in(h: &HeaderMap, session: String, op: config::Operator) -> Response {
    let secure = if h
        .get(header::ORIGIN)
        .and_then(|x| x.to_str().ok())
        .is_some_and(|s| s.starts_with("https://"))
    {
        "; Secure"
    } else {
        ""
    };
    ([(header::SET_COOKIE,format!("aionema_session={session}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200{secure}"))],Json(op)).into_response()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChange {
    current_password: String,
    new_password: String,
}

async fn change_password(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<PasswordChange>,
) -> Result<Response, HostError> {
    let permit = PASSWORD_WORK
        .acquire()
        .await
        .map_err(|_| HostError::Unauthorized)?;
    blocking(move || {
        let _permit = permit;
        let mut ledger = if app.shadow || app.setup_required() {
            None
        } else {
            Some(app.ledger()?)
        };
        app.settings()?
            .change_password(&who, &x.current_password, &x.new_password, ledger.as_mut())
    })
    .await?;
    Ok(signed_out())
}

async fn logout(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    h: HeaderMap,
) -> Result<Response, HostError> {
    let session = cookie(&h).ok_or(HostError::Unauthorized)?.to_owned();
    blocking(move || {
        if !app.shadow && !app.setup_required() {
            app.ledger()?.disable_editor(&who, None)?;
        }
        app.settings()?.logout(&session)
    })
    .await?;
    Ok(signed_out())
}
fn signed_out() -> Response {
    (
        [(
            header::SET_COOKIE,
            "aionema_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
        )],
        StatusCode::NO_CONTENT,
    )
        .into_response()
}
async fn state(
    State(app): State<App>,
    Extension(op): Extension<config::Operator>,
) -> Result<Json<Value>, HostError> {
    if app.setup_required() {
        return Ok(Json(
            json!({"setup_required":true,"operator":op,"version":env!("CARGO_PKG_VERSION")}),
        ));
    }
    blocking(move || {
        let ledger = app.ledger()?;
        let snapshot = ledger.snapshot()?;
        let mut continuity = json!(ledger.continuity_status()?);
        if let Some(number) = continuity.pointer("/latest/watermark").and_then(Value::as_u64) {
            continuity["latest"]["watermark"] = json!(number.to_string());
        }
        let profiles = if app.shadow {
            json!({"items":[],"global_model":null,"global_version":0})
        } else {
            app.settings()?.profiles()?
        };
        #[cfg(feature = "ethos5m")]
        let (probe, text_probe) = app.ethos.status();
        #[cfg(not(feature = "ethos5m"))]
        let (probe, text_probe) = ("unconfigured", "unconfigured");
        Ok(Json(json!({"version":env!("CARGO_PKG_VERSION"),"operator":op,"life":snapshot.birth().life_id,"name":snapshot.birth().profile.name,
            "system_prompts_custom":snapshot.custom_system_prompts(),
            "lifecycle":snapshot.lifecycle(),"rooms":platforms::console_rooms(&app, &snapshot)?,"profiles":profiles,
            "platforms":app.platforms.accounts(),"continuity":continuity,"ethos_probe":probe,
            "ethos_text_probe":text_probe, "local_simulation":app.local_simulation})))
    }).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FirstLife {
    name: String,
    persona: Option<aionema_runtime::store::persona::Profile>,
}

async fn create_life(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<FirstLife>,
) -> Result<StatusCode, HostError> {
    let slot = app.serial.clone().lock_owned().await;
    blocking(move || {
        let _slot = slot;
        app.settings()?.with_login(&who, |conn| {
            let owner: bool = conn.query_row(
                "SELECT owner FROM operators WHERE name=?1",
                [&who.operator],
                |r| r.get(0),
            )?;
            if !owner {
                return Err(HostError::Forbidden);
            }
            if !app.setup_required() {
                return Err(HostError::AlreadyCreated);
            }
            let profile = data.persona.map(persona::profile).transpose()?;
            let marker = crate::create_life_with_profile(
                &app.data,
                &data.name,
                conn,
                None,
                profile,
                &who.operator,
                &mut |_, _, _| {},
            )?;
            app.instance_marker
                .set(marker)
                .map_err(|_| HostError::AlreadyCreated)?;
            Ok(())
        })?;
        app.initiative_ready.notify_one();
        app.rebuild_ready.notify_one();
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn require_life(
    State(app): State<App>,
    req: Request,
    next: Next,
) -> Result<Response, HostError> {
    if app.setup_required() {
        return Err(HostError::SetupRequired);
    }
    Ok(next.run(req).await)
}

#[derive(Deserialize)]
struct ChangeLife {
    active: bool,
}
async fn change_life(
    State(app): State<App>,
    Json(x): Json<ChangeLife>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        ledger.transition(
            if x.active {
                Lifecycle::Active
            } else {
                Lifecycle::Suspended
            },
            &WallClock,
        )?;
        Ok(Json(json!({"lifecycle":ledger.snapshot()?.lifecycle()})))
    })
    .await
}
#[derive(Deserialize)]
struct NewRoom {
    life: Option<aionema_life::LifeId>,
    expected_operator: Option<String>,
    mode: Option<Mode>,
    topic: Option<String>,
    conversation: String,
    platform: Option<String>,
    account: Option<String>,
    direct: Option<bool>,
}
async fn add_room(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<NewRoom>,
) -> Result<Json<Room>, HostError> {
    blocking(move || {
        if x.expected_operator
            .as_ref()
            .is_some_and(|op| op != &who.operator)
        {
            return Err(StoreError::Stale.into());
        }
        let platform = x.platform.unwrap_or_else(|| "console".into());
        if !["console", "bridge", "onebot", "telegram"].contains(&platform.as_str()) {
            return Err(HostError::Bad("unsupported platform"));
        }
        if x.conversation.trim().is_empty() || x.conversation.len() > 200 {
            return Err(HostError::Bad("invalid conversation"));
        }
        let account = x.account.unwrap_or_else(|| "local".into());
        if matches!(platform.as_str(), "onebot" | "telegram") {
            if account.parse::<u64>().is_err() || x.conversation.trim().parse::<i64>().is_err() {
                return Err(HostError::Bad("请填写平台的数字账号与会话 ID"));
            }
            if x.topic.as_ref().is_some_and(|s| {
                !s.trim().is_empty() && (platform != "telegram" || s.parse::<u64>().is_err())
            }) {
                return Err(HostError::Bad("话题 ID 仅用于 Telegram 的数字话题"));
            }
        }
        let scope = Scope {
            platform,
            account,
            audience: if x.direct.unwrap_or(false) {
                Audience::Direct
            } else {
                Audience::Group
            },
            conversation: x.conversation.trim().into(),
            topic: x.topic.filter(|t| !t.trim().is_empty()),
        };
        let mut ledger = app.ledger()?;
        let life = match x.life {
            Some(id) => id,
            None => ledger.snapshot()?.birth().life_id,
        };
        let access = app.settings()?.with_login(&who, |_| {
            Ok(ledger.register_source(
                &who,
                life,
                &scope,
                x.mode.unwrap_or(Mode::Active),
                &WallClock,
            )?)
        })?;
        Ok(Json(Room::new(scope, access)))
    })
    .await
}
#[derive(Deserialize)]
struct SendMessage {
    id: String,
    text: String,
    attachment: Option<String>,
    reply_to: Option<aionema_runtime::LineRef>,
    expected_life: Option<aionema_life::LifeId>,
    expected_operator: Option<String>,
    expected_source_version: Option<i64>,
}
#[derive(Deserialize)]
struct DialogueQuery {
    after: Option<String>,
}

async fn conversation(
    State(app): State<App>,
    Extension(operator): Extension<config::Operator>,
    Route(id): Route<String>,
    Query(query): Query<DialogueQuery>,
) -> Result<Response, HostError> {
    blocking(move || {
        let ledger = Ledger::open_read_only(life_path(&app.data))?;
        let cursor = |revision: i64| {
            let key = (app.instance_marker.get(), &operator.name, &id, revision);
            serde_json::to_vec(&key).map(|data| format!("{:x}", Sha256::digest(data)))
        };
        if let Some(after) = query.after.as_deref() {
            if !after.is_empty() && after == cursor(ledger.head_revision()?)? {
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
        }
        let state = ledger.snapshot()?;
        let scope = resolve_state(&state, &id)?;
        if state.room_deleted(&scope) {
            return Err(HostError::NotFound);
        }
        let mut dialogue = json!({
            "messages":state.dialogue(&scope),
            "burst_wait_ms":state.room_policy(&scope).burst_wait_ms
        });
        // Keep the ordinary room representation independent of unrelated
        // ledger writes. Only live observers need an invalidation cursor.
        if query.after.is_some() {
            let access = state.source_access(&scope)?;
            dialogue["mode"] = json!(access.mode);
            dialogue["has_archive"] =
                json!(access.mode != Mode::Disabled && ledger.has_archive_history(&scope)?);
            dialogue["version"] = json!(access.version);
            dialogue["can_send"] = json!(access.mode == Mode::Active);
            dialogue["cursor"] = json!(cursor(state.revision())?);
            dialogue["revision"] = json!(state.revision());
            dialogue["catalog_revision"] = json!(state.catalog_revision(&scope)?);
            dialogue["life"] = json!(state.birth().life_id);
            dialogue["operator"] = json!(operator.name);
            dialogue["room"] = json!(id);
        }
        Ok(Json(dialogue).into_response())
    })
    .await
}
#[derive(Deserialize)]
struct SourceQuery {
    event: String,
}
async fn turn_trace(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Query(query): Query<SourceQuery>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        if app.shadow || query.event.is_empty() || query.event.len() > 512 {
            return Err(HostError::NotFound);
        }
        let mut db = app.ledger()?;
        app.settings()?
            .with_registry(&mut db, Some(&who), |c, _, db| {
                let state = db.snapshot()?;
                let scope = resolve_state(&state, &room)?;
                let grant = plugins::turn_grant(c, &state.birth().life_id.to_string());
                let result = db
                    .turn_trace(&who, &scope, &query.event, grant.as_deref(), &WallClock)?
                    .ok_or(HostError::NotFound)?;
                config::Settings::login_expiry(c, &who)?;
                Ok(Json(result))
            })
    })
    .await
}

async fn reply_sources(
    State(app): State<App>,
    Route(room): Route<String>,
    Query(q): Query<SourceQuery>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        let rows = ledger
            .snapshot()?
            .reply_sources(&scope, &q.event)
            .ok_or(HostError::NotFound)?;
        Ok(Json(json!({"sources":rows})))
    })
    .await
}
#[derive(Deserialize, Default)]
struct Filter {
    q: Option<String>,
    kind: Option<LearnedKind>,
}
fn catalog_item(item: &aionema_runtime::Learned) -> Value {
    let mut row = json!(item);
    if let Some(usage) = item.language_usage() {
        row["usage_count"] = json!(usage.count);
        row["interpretation"] = json!(usage.interpreted_at.map(|_| &item.detail));
    }
    row
}

async fn catalog(
    State(app): State<App>,
    Route(id): Route<String>,
    Query(filter): Query<Filter>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let snap = Ledger::open_read_only(life_path(&app.data))?.snapshot()?;
        let scope = resolve_state(&snap, &id)?;
        if snap.room_deleted(&scope) {
            return Err(HostError::NotFound);
        }
        let mut rows = snap.catalog(&scope);
        let q = filter.q.unwrap_or_default().to_lowercase();
        rows.retain(|v| {
            filter.kind.is_none_or(|k| k == v.kind)
                && [&v.label, &v.detail, &v.speaker]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&q))
        });
        Ok(Json(
            json!({"items":rows.iter().map(catalog_item).collect::<Vec<_>>(), "catalog_revision":snap.catalog_revision(&scope)?}),
        ))
    })
    .await
}
async fn detail(
    State(app): State<App>,
    Route((room, id)): Route<(String, String)>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        let snap = ledger.snapshot()?;
        let versions = snap.item_history(&scope, &id);
        let last = versions.last().ok_or(HostError::NotFound)?;
        let evidence: Vec<_> = last
            .evidence
            .iter()
            .filter_map(|id| snap.event(id).filter(|e| e.scope == scope))
            .collect();
        let mut archives = vec![];
        for e in &evidence {
            if matches!(
                e.kind,
                aionema_runtime::EventKind::Inherited { .. }
                    | aionema_runtime::EventKind::Continued { .. }
            ) {
                if let Some(record) = ledger.archive_record(&scope, &e.id)? {
                    archives.push(record);
                }
            }
        }
        Ok(Json(
            json!({"current":catalog_item(last),"versions":versions.iter().map(catalog_item).collect::<Vec<_>>(),"evidence":evidence,"archives":archives}),
        ))
    })
    .await
}
async fn media(
    State(app): State<App>,
    Route((room, digest)): Route<(String, String)>,
) -> Result<Response, HostError> {
    blocking(move || {
        let ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        let (mime, bytes) = ledger
            .chat_media(&scope, &digest)?
            .ok_or(HostError::NotFound)?;
        Ok(([(header::CONTENT_TYPE, mime)], Body::from(bytes)).into_response())
    })
    .await
}
fn decode(value: Option<String>) -> Result<Option<Vec<u8>>, HostError> {
    value
        .map(|s| {
            if s.len() > 4 * MAX_MEDIA.div_ceil(3) {
                return Err(HostError::Bad("image exceeds 2 MiB"));
            }
            STANDARD
                .decode(s)
                .map_err(|_| HostError::Bad("invalid image encoding"))
        })
        .transpose()
}
pub(crate) fn event_id(scope: &Scope, id: &str) -> Result<String, HostError> {
    if id.trim().is_empty() || id.len() > 200 {
        return Err(HostError::Bad("invalid message id"));
    }
    Ok(format!("chat/{}/{id}", room_id(scope)))
}
fn plan_chat(
    app: &App,
    ledger: &mut Ledger,
    scope: &Scope,
    id: &str,
) -> Result<aionema_runtime::store::Snapshot, HostError> {
    logging::around(ledger, scope, &[id.to_owned()], |ledger| {
        plan_bound_chat(app, ledger, scope, id)
    })
}

fn plan_bound_chat(
    app: &App,
    ledger: &mut Ledger,
    scope: &Scope,
    id: &str,
) -> Result<Snapshot, HostError> {
    let state = ledger.snapshot()?;
    if !state.needs_plan(id) {
        return Ok(state);
    }
    if !state
        .grants()
        .iter()
        .any(|g| g.scope == *scope && g.can_send)
    {
        ledger.skip_chat_decision(scope, id, &WallClock)?;
        return Ok(ledger.snapshot()?);
    }
    let request_source = state
        .event(id)
        .is_some_and(|e| matches!(e.text.trim(), "/source" | "/源码"));
    if request_source || state.knowledge_feedback(id).is_some() {
        let version = app
            .settings()?
            .with_registry(ledger, None, |_, _, ledger| {
                Ok(ledger.snapshot()?.model_binding(scope)?.version)
            })?;
        if request_source {
            struct Source;
            impl Model for Source {
                fn decide(&mut self, _: &Context) -> Result<Choice, String> {
                    Ok(Choice::Reply(crate::launch::chat_source_offer()))
                }
            }
            ledger.decide_with_binding(id, Some(version), &WallClock, &mut Source)?;
        } else {
            ledger.decide_with_binding(id, Some(version), &WallClock, &mut OfflineObserver)?;
        }
    } else if let Some((plugin, name, _)) = state
        .event(id)
        .and_then(|event| aionema_runtime::store::plugins::command(&event.text))
    {
        if let Err(error) = plugins::plan(app, ledger, scope, id, plugin, name) {
            ledger.skip_chat_decision(scope, id, &WallClock)?;
            return Err(error);
        }
    } else if let Err(error) = personality::plan(app, ledger, scope, id) {
        // A failed call must never be replaced with a canned answer or
        // silently submitted to another model on platform redelivery.
        ledger.skip_chat_decision(scope, id, &WallClock)?;
        // The adapter's input was accepted even if its authorization changed
        // during planning. Acknowledge it without causing a delivery retry.
        if matches!(error, HostError::Store(StoreError::Stale)) {
            let latest = ledger.snapshot()?;
            if latest.source_access(scope)?.version != state.source_access(scope)?.version
                && !latest.queued_reply(id)
            {
                return Ok(latest);
            }
        }
        return Err(error);
    }
    Ok(ledger.snapshot()?)
}
fn handoff(
    app: &App,
    ledger: &mut Ledger,
    id: &str,
    sender: &mut impl Sender,
) -> Result<Option<DeliveryStatus>, HostError> {
    let (listeners, prior, status) =
        app.settings()?
            .with_registry(ledger, None, |conn, _, ledger| {
                let listeners = plugins::Batch::receipt(conn, ledger);
                let prior = ledger.delivery_status(id)?;
                let status = if plugins::suppressed(conn, ledger, id)?
                    || ledger.suppress_unavailable_chat(
                        id,
                        app.local_simulation,
                        personality::binding(app),
                        &WallClock,
                    )? {
                    Some(DeliveryStatus::Suppressed)
                } else {
                    let lease = ledger.acquire(config::now() + 60_000, &WallClock)?;
                    let sent = ledger.dispatch(id, &lease, &WallClock, sender);
                    ledger.release(&lease, &WallClock)?;
                    sent?
                };
                Ok((listeners, prior, status))
            })?;
    plugins::delivery(app, ledger, id, listeners, prior.as_ref(), status.as_ref());
    Ok(status)
}
async fn send(
    State(app): State<App>,
    Extension(op): Extension<config::Operator>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<SendMessage>,
) -> Result<Json<Value>, HostError> {
    enqueue(app, op, who, room, x, false).await
}

fn enqueue(
    app: App,
    op: config::Operator,
    who: EditorIdentity,
    room: String,
    x: SendMessage,
    receipt_only: bool,
) -> impl Future<Output = Result<Json<Value>, HostError>> + Send + 'static {
    let origin = turns::Origin::Console(who.operator.clone(), who.login.clone());
    turns::run(app, Some(room.clone()), origin, move |app, prior| {
        let mut ledger = app.ledger()?;
        // A tab can retain a pending text while another tab signs in.
        // A stale composer must not submit it under the new identity.
        let state = ledger.snapshot()?;
        if x.expected_operator
            .as_ref()
            .is_some_and(|name| *name != op.name)
            || x.expected_life
                .is_some_and(|life| life != state.birth().life_id)
        {
            return Err(StoreError::Stale.into());
        }
        let scope = resolve_state(&state, &room)?;
        let access = state.source_access(&scope)?;
        if sources::skip(access, prior).is_some() && access.mode == Mode::Active {
            return Err(StoreError::Stale.into());
        }
        if x.expected_source_version
            .is_some_and(|version| version != access.version)
        {
            return Err(StoreError::Stale.into());
        }
        if access.mode != Mode::Active {
            return Err(HostError::Forbidden);
        }
        drop(state);
        if ledger
            .editor_status(&who, &scope, &WallClock)?
            .is_some_and(|session| session.mode == "experiment")
        {
            return Err(HostError::Bad("关闭研究会话后才能向日常主线发送消息"));
        }
        if scope.platform != "console" {
            return Err(HostError::Forbidden);
        }
        let id = event_id(&scope, &x.id)?;
        let input = ChatInput {
            interaction: None,
            platform_fingerprint: None,
            reply_to: threads::quote(&ledger, &scope, &id, x.reply_to)?,
            platform_media: None,
            id: id.clone(),
            scope: scope.clone(),
            speaker: format!("operator/{}", op.name),
            display: op.name,
            text: x.text,
            addressed: true,
            platform_time: None,
            attachment: decode(x.attachment)?,
        };
        Ok(turns::Step::receive(
            ledger,
            input,
            access,
            turns::Target::Console { who, receipt_only },
        ))
    })
}
#[derive(Deserialize)]
struct SaveProfile {
    name: String,
    config: Value,
    key: Option<String>,
}
async fn save_profile(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<SaveProfile>,
) -> Result<Json<Value>, HostError> {
    let _turn = app.serial.clone().lock_owned().await;
    blocking(move || {
        let settings = app.settings()?;
        settings.save_profile_as(&x.name, x.config, x.key, Some(&who))?;
        app.settings()?
            .with_plugin_host(|c| visual_memory::synchronize(&app, c))?;
        Ok(Json(settings.profiles()?))
    })
    .await
}
#[derive(Deserialize)]
struct SelectProfile {
    life: Option<aionema_life::LifeId>,
    generation: Option<String>,
    version: Option<i64>,
    room: Option<String>,
    name: Option<String>,
}
async fn select_profile(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<SelectProfile>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let settings = app.settings()?;
        let mut ledger = app.ledger()?;
        let scope = if let Some(room) = x.room.as_deref() {
            resolve(&ledger, room)?
        } else {
            ledger
                .snapshot()?
                .grants()
                .first()
                .ok_or(HostError::Forbidden)?
                .scope
                .clone()
        };
        settings.with_registry(&mut ledger, Some(&who), |c, registry, ledger| {
            let state = ledger.snapshot()?;
            let old = state.model_binding(&scope)?;
            let life = state.birth().life_id;
            if x.life.is_some_and(|id| id != life) || (old.version > 0 && x.version.is_none()) {
                return Err(StoreError::Stale.into());
            }
            let target = x
                .name
                .as_ref()
                .map(|n| {
                    let pin = registry.get(n).ok_or(HostError::Bad("unknown profile"))?;
                    if pin.provider == "local"
                        || x.generation
                            .as_ref()
                            .is_some_and(|generation| generation != &pin.generation)
                        || (old.version > 0 && (x.life.is_none() || x.generation.is_none()))
                    {
                        return Err(HostError::Store(StoreError::Stale));
                    }
                    config::Settings::connect_scopes(c, life, pin, vec![], None, None)?;
                    Ok(pin.clone())
                })
                .transpose()?;
            ledger.select_room_model_as(
                &scope,
                x.version.unwrap_or(old.version),
                target,
                &who,
                &WallClock,
            )?;
            visual_memory::synchronize(&app, c)
        })?;
        Ok(Json(settings.profiles_for(&mut ledger)?))
    })
    .await
}

fn bridge_auth(app: &App, headers: &HeaderMap) -> Result<(), HostError> {
    let expected = app.bridge.ok_or(HostError::Forbidden)?;
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(HostError::Unauthorized)?;
    let supplied: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    if !bool::from(expected.ct_eq(&supplied)) {
        return Err(HostError::Unauthorized);
    }
    Ok(())
}
#[derive(Deserialize)]
struct BridgeMessage {
    room: String,
    id: String,
    speaker: String,
    display: String,
    text: String,
    addressed: bool,
    platform_time: Option<i64>,
    attachment: Option<String>,
    reply_to: Option<aionema_runtime::LineRef>,
}
#[derive(Default)]
struct Handoff(Option<Action>);
impl Sender for Handoff {
    fn send(&mut self, a: &Action) -> Receipt {
        self.0 = Some(a.clone());
        Receipt::Unknown
    }
}
async fn ingress(
    State(app): State<App>,
    h: HeaderMap,
    Json(x): Json<BridgeMessage>,
) -> Result<Json<Value>, HostError> {
    bridge_auth(&app, &h)?;
    turns::run(
        app,
        Some(x.room.clone()),
        turns::Origin::Bridge,
        move |app, prior| {
            let ledger = app.ledger()?;
            let state = ledger.snapshot()?;
            let scope = resolve_state(&state, &x.room)?;
            if scope.platform != "bridge" {
                return Err(HostError::Forbidden);
            }
            let access = state.source_access(&scope)?;
            if let Some(result) = sources::skip(access, prior) {
                return Ok(result);
            }
            drop(state);
            let id = event_id(&scope, &x.id)?;
            let source_request = matches!(x.text.trim(), "/source" | "/源码");
            let reply_to = threads::quote(&ledger, &scope, &id, x.reply_to)?;
            let addressed = x.addressed
                || scope.audience == Audience::Direct
                || source_request
                || reply_to.as_ref().is_some_and(|link| link.to_subject);
            Ok(turns::Step::receive(
                ledger,
                ChatInput {
                    interaction: None,
                    platform_fingerprint: None,
                    reply_to,
                    platform_media: None,
                    id,
                    scope,
                    speaker: x.speaker,
                    display: x.display,
                    text: x.text,
                    addressed,
                    platform_time: x.platform_time,
                    attachment: decode(x.attachment)?,
                },
                access,
                turns::Target::Bridge,
            ))
        },
    )
    .await
}
#[derive(Deserialize)]
struct Confirmation {
    room: String,
    id: Option<String>,
    initiative: Option<String>,
    receipt: String,
}
async fn confirm(
    State(app): State<App>,
    h: HeaderMap,
    Json(x): Json<Confirmation>,
) -> Result<Json<Value>, HostError> {
    bridge_auth(&app, &h)?;
    let turn = app.serial.clone().lock_owned().await;
    blocking(move || {
        let _turn = turn;
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &x.room)?;
        if scope.platform != "bridge" {
            return Err(HostError::Forbidden);
        }
        let id = match (x.id, x.initiative) {
            (Some(id), None) => event_id(&scope, &id)?,
            (None, Some(id))
                if ledger.snapshot()?.event(&id).is_some_and(|e| {
                    e.scope == scope && matches!(e.kind, EventKind::Initiative { .. })
                }) =>
            {
                id
            }
            _ => return Err(HostError::Bad("invalid bridge receipt target")),
        };
        if x.receipt.trim().is_empty() || x.receipt.len() > 512 {
            return Err(HostError::Bad("invalid delivery receipt"));
        }
        struct Confirm(String);
        impl ReceiptLookup for Confirm {
            fn lookup(&mut self, _: &str) -> Receipt {
                Receipt::Delivered(self.0.clone())
            }
        }
        let (listeners, before, status) = app.settings()?.with_plugin_host(|conn| {
            let listeners = plugins::Batch::receipt(conn, &ledger);
            let before = ledger.delivery_status(&id)?;
            let status = ledger.reconcile(&id, &WallClock, &mut Confirm(x.receipt))?;
            Ok((listeners, before, status))
        })?;
        plugins::delivery(
            &app,
            &ledger,
            &id,
            listeners,
            before.as_ref(),
            status.as_ref(),
        );
        Ok(Json(json!({"status":status})))
    })
    .await
}
#[derive(Deserialize)]
struct HealthQuery {
    instance: Option<String>,
}

async fn health(State(app): State<App>, Query(query): Query<HealthQuery>) -> Json<Value> {
    let mut health = json!({"app":"aionema","status":"ok","version":env!("CARGO_PKG_VERSION")});
    if let Some(marker) = query.instance {
        health["same_instance"] =
            json!(&marker == app.instance_marker.get().unwrap_or(&app.pending_marker));
    }
    Json(health)
}

pub fn router(app: App) -> Router {
    let queries = Router::new()
        .route("/api/state", get(state))
        .route("/api/logout", post(logout))
        .route("/api/password", post(change_password))
        .route("/api/rooms/{room}/messages", get(conversation))
        .route("/api/rooms/{room}/reply-sources", get(reply_sources))
        .route("/api/rooms/{room}/catalog", get(catalog))
        .route("/api/rooms/{room}/catalog/{id}", get(detail))
        .route("/api/rooms/{room}/media/{digest}", get(media))
        .merge(archive_review::routes(app.shadow))
        .merge(life_archive::routes(app.shadow));
    let protected = if app.shadow {
        queries
    } else {
        let ordinary = queries
            .route("/api/setup/life", post(create_life))
            .route("/api/rooms/{room}/turn-trace", get(turn_trace))
            .route("/api/lifecycle", post(change_life))
            .route("/api/rooms", post(add_room))
            .route("/api/rooms/{room}/messages", post(send))
            .route("/api/profiles", post(save_profile))
            .route("/api/profiles/active", post(select_profile))
            .merge(platforms::controls())
            .merge(platforms::qq_controls())
            .merge(binding::routes())
            .merge(branches::routes())
            .merge(intake::routes())
            .merge(learning_settings::routes())
            .merge(memory_workspace::routes())
            .merge(memory_ranker::routes())
            .merge(model_library::routes())
            .merge(model_tasks::routes())
            .merge(search::routes())
            .merge(chat_roles::routes())
            .merge(console_outbox::routes())
            .merge(room_cleanup::routes())
            .merge(model_tuning::routes())
            .merge(local_reranker::routes())
            .merge(participation::routes())
            .merge(sources::routes())
            .merge(initiative::routes())
            .merge(threads::routes())
            .merge(visual_memory::routes())
            .merge(dense_memory::routes())
            .merge(personality::routes())
            .merge(identity::routes())
            .merge(persona::routes())
            .merge(local_compute::routes())
            .merge(logging::routes())
            .merge(plugins::routes())
            .merge(reflection::routes())
            .merge(social::routes())
            .merge(research::routes());
        #[cfg(feature = "ethos5m")]
        let ordinary = ordinary.merge(ethos::routes());
        ordinary
    }
    .route_layer(middleware::from_fn_with_state(app.clone(), admin));
    let ingress = if app.shadow {
        Router::new()
    } else {
        platforms::routes()
            .route("/gateway/messages", post(ingress))
            .route("/gateway/initiative", post(initiative::poll))
            .route("/gateway/receipts", post(confirm))
            .route_layer(middleware::from_fn_with_state(app.clone(), require_life))
    };
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/locale.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/locale.js"),
                )
            }),
        )
        .route(
            "/errors.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/errors.js"),
                )
            }),
        )
        .route(
            "/appearance.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/appearance.js"),
                )
            }),
        )
        .route(
            "/appearance.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/appearance.css"),
                )
            }),
        )
        .route(
            "/local-reranker.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/local-reranker.css"),
                )
            }),
        )
        .route(
            "/local-reranker.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/local-reranker.js"),
                )
            }),
        )
        .route(
            "/model-tuning.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/model-tuning.css"),
                )
            }),
        )
        .route(
            "/model-tuning.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/model-tuning.js"),
                )
            }),
        )
        .route(
            "/sources.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/sources.css"),
                )
            }),
        )
        .route(
            "/sources.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/sources.js"),
                )
            }),
        )
        .route(
            "/threads.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/threads.css"),
                )
            }),
        )
        .route(
            "/threads.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/threads.js"),
                )
            }),
        )
        .route(
            "/participation.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/participation.css"),
                )
            }),
        )
        .route(
            "/participation.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/participation.js"),
                )
            }),
        )
        .route(
            "/memory-ranker.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/memory-ranker.css"),
                )
            }),
        )
        .route(
            "/local-models.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/local-models.js"),
                )
            }),
        )
        .route(
            "/memory-ranker.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/memory-ranker.js"),
                )
            }),
        )
        .route(
            "/memory-workspace.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/memory-workspace.css"),
                )
            }),
        )
        .route(
            "/memory-workspace.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/memory-workspace.js"),
                )
            }),
        )
        .route(
            "/dense-memory.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/dense-memory.css"),
                )
            }),
        )
        .route(
            "/dense-memory.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/dense-memory.js"),
                )
            }),
        )
        .route(
            "/visual-memory.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/visual-memory.css"),
                )
            }),
        )
        .route(
            "/stickers.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/stickers.js"),
                )
            }),
        )
        .route(
            "/visual-memory.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/visual-memory.js"),
                )
            }),
        )
        .route(
            "/visual-edits.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/visual-edits.css"),
                )
            }),
        )
        .route(
            "/visual-edits.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/visual-edits.js"),
                )
            }),
        )
        .route(
            "/search-service.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/search-service.js"),
                )
            }),
        )
        .route(
            "/model-tasks.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/model-tasks.css"),
                )
            }),
        )
        .route(
            "/model-tasks.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/model-tasks.js"),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/app.css"),
                )
            }),
        )
        .route(
            "/turn-trace.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/turn-trace.css"),
                )
            }),
        )
        .route(
            "/model-workspace.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/model-workspace.css"),
                )
            }),
        )
        .route(
            "/chat-options.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/chat-options.css"),
                )
            }),
        )
        .route(
            "/workspace.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/workspace.css"),
                )
            }),
        )
        .route(
            "/connections.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/connections.css"),
                )
            }),
        )
        .route(
            "/chat-outbox.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/chat-outbox.js"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/turn-trace.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/turn-trace.js"),
                )
            }),
        )
        .route(
            "/model-workspace.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/model-workspace.js"),
                )
            }),
        )
        .route(
            "/chat-options.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/chat-options.js"),
                )
            }),
        )
        .route(
            "/qq.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/qq.js"),
                )
            }),
        )
        .route(
            "/workspace.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/workspace.js"),
                )
            }),
        )
        .route(
            "/connections.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/connections.js"),
                )
            }),
        )
        .route(
            "/plugins.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/plugins.js"),
                )
            }),
        )
        .route(
            "/memory-inspection.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/memory-inspection.js"),
                )
            }),
        )
        .route(
            "/logging.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/logging.js"),
                )
            }),
        )
        .route(
            "/logging.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/logging.css"),
                )
            }),
        )
        .route(
            "/research-prompts.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/research-prompts.js"),
                )
            }),
        )
        .route(
            "/persona.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/persona.js"),
                )
            }),
        )
        .route(
            "/learning-settings.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/learning-settings.js"),
                )
            }),
        )
        .route(
            "/life-archive.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/life-archive.js"),
                )
            }),
        )
        .route(
            "/life-branches.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/life-branches.js"),
                )
            }),
        )
        .route(
            "/archive-review.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/archive-review.js"),
                )
            }),
        )
        .route(
            "/brand.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../../../assets/brand/aionema.svg"),
                )
            }),
        )
        .route(
            "/license",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                    include_str!("../../../LICENSE"),
                )
            }),
        )
        .route("/source", get(crate::launch::source))
        .route("/health", get(health))
        .route("/api/login", post(login))
        .merge(ingress)
        .merge(protected)
        .layer(DefaultBodyLimit::max(3 * 1024 * 1024))
        .layer(middleware::map_response(secure))
        .with_state(app)
}
