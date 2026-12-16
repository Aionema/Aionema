//! Life-scoped adapter settings. The owner sees credential presence only.
//! A working route stays live until the replacement has proved its account.
use super::*;
use aionema_life::LifeId;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::watch;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Onebot,
    Telegram,
}
impl Kind {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Onebot => "onebot",
            Self::Telegram => "telegram",
        }
    }
    fn named(s: &str) -> Option<Self> {
        match s {
            "onebot" => Some(Self::Onebot),
            "telegram" => Some(Self::Telegram),
            _ => None,
        }
    }
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    pub endpoint: String,
    #[serde(default = "auto")]
    pub client_type: String,
    #[serde(default)]
    pub expected_account: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default = "delay")]
    pub reconnect_seconds: u64,
    #[serde(default = "timeout")]
    pub poll_timeout: u64,
    #[serde(default)]
    pub media_origins: Vec<String>,
}

fn auto() -> String {
    "auto".into()
}
fn delay() -> u64 {
    5
}
fn timeout() -> u64 {
    25
}
fn default_config(kind: Kind) -> Settings {
    Settings {
        endpoint: match kind {
            Kind::Onebot => "ws://127.0.0.1:3001/",
            Kind::Telegram => "https://api.telegram.org/",
        }
        .into(),
        client_type: auto(),
        expected_account: String::new(),
        token: None,
        reconnect_seconds: delay(),
        poll_timeout: timeout(),
        media_origins: Vec::new(),
    }
}
const INVALID: HostError = HostError::Bad("adapter.fields");
const ENDPOINT: HostError = HostError::Bad("adapter.endpoint");
const TOKEN: HostError = HostError::Bad("adapter.token_required");

impl Settings {
    fn public(&self) -> Value {
        json!({"endpoint":self.endpoint,"client_type":self.client_type,"expected_account":self.expected_account,
            "token_set":self.token.as_deref().is_some_and(|s|!s.is_empty()),
            "reconnect_seconds":self.reconnect_seconds,"poll_timeout":self.poll_timeout,"media_origins":self.media_origins})
    }

    fn validate(mut self, kind: Kind, old: Option<&Self>) -> Result<Self, HostError> {
        let url = Url::parse(self.endpoint.trim()).map_err(|_| ENDPOINT)?;
        if self.endpoint.len() > 1024
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
        {
            return Err(ENDPOINT);
        }
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        let valid = match kind {
            Kind::Onebot => matches!(url.scheme(), "ws" | "wss") && url.path() == "/",
            Kind::Telegram => {
                (url.scheme() == "https" || (local && url.scheme() == "http"))
                    && !url.path().contains(':')
                    && !url.path().to_ascii_lowercase().contains("%3a")
            }
        };
        if !valid {
            return Err(ENDPOINT);
        }
        self.endpoint = url.to_string();
        self.expected_account = self.expected_account.trim().into();
        if !(1..=300).contains(&self.reconnect_seconds)
            || !(1..=50).contains(&self.poll_timeout)
            || !matches!(
                self.client_type.as_str(),
                "auto" | "snowluma" | "napcat" | "onebot_v11"
            )
            || !self.expected_account.is_empty() && !valid_account(&self.expected_account)
            || self.media_origins.len() > 16
        {
            return Err(INVALID);
        }
        for origin in &mut self.media_origins {
            let url = base(origin.trim()).map_err(|_| ENDPOINT)?;
            if origin.len() > 512 || url.path() != "/" {
                return Err(ENDPOINT);
            }
            *origin = url.origin().ascii_serialization();
        }
        self.media_origins.sort();
        self.media_origins.dedup();
        if self.token.is_none() {
            if let Some(prior) = old.filter(|p| p.token.is_some()) {
                if prior.endpoint != self.endpoint {
                    return Err(TOKEN);
                }
                self.token = prior.token.clone();
            }
        }
        if self.token.as_ref().is_some_and(|s| s.is_empty()) {
            self.token = None
        }
        if self.token.as_ref().is_some_and(|s| {
            s.len() > 1024
                || !s.is_ascii()
                || s.chars().any(|c| c.is_control() || c.is_whitespace())
        }) {
            return Err(INVALID);
        }
        if kind == Kind::Telegram {
            self.client_type = auto();
            self.media_origins.clear();
            let (id, secret) = self
                .token
                .as_deref()
                .and_then(|v| v.split_once(':'))
                .ok_or(TOKEN)?;
            if !valid_account(id)
                || secret.is_empty()
                || !secret
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            {
                return Err(TOKEN);
            }
            if !self.expected_account.is_empty() && self.expected_account != id {
                return Err(HostError::Bad("adapter.account"));
            }
        }
        Ok(self)
    }
}

pub(super) fn valid_account(id: &str) -> bool {
    id.parse::<i64>()
        .is_ok_and(|v| v > 0 && v.to_string() == id)
}

#[derive(Default, Serialize, Deserialize, Clone)]
struct Stored {
    version: i64,
    enabled: bool,
    config: Option<Settings>,
}

impl Stored {
    fn read(c: &Connection, life: LifeId, kind: Kind) -> Result<Self, HostError> {
        let row: Option<String> = c
            .query_row(
                "SELECT record FROM platform_connections WHERE life=?1 AND kind=?2",
                params![life.to_string(), kind.key()],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|s| serde_json::from_str(&s))
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(Into::into)
    }
    fn write(&self, c: &Connection, life: LifeId, kind: Kind) -> Result<(), HostError> {
        c.execute(
            "INSERT OR REPLACE INTO platform_connections(life,kind,record) VALUES(?1,?2,?3)",
            params![life.to_string(), kind.key(), serde_json::to_string(self)?],
        )?;
        Ok(())
    }
}

#[derive(Clone)]
pub(super) enum Link {
    Qq(Arc<onebot::Onebot>),
    Tg(Arc<telegram::Telegram>),
}
impl Link {
    fn account(&self) -> &str {
        match self {
            Self::Qq(d) => &d.account,
            Self::Tg(d) => &d.account,
        }
    }
    fn driver(&self) -> Arc<dyn Driver> {
        match self {
            Self::Qq(d) => d.clone(),
            Self::Tg(d) => d.clone(),
        }
    }
    fn ready(&self) -> bool {
        match self {
            Self::Qq(d) => d.ready(),
            Self::Tg(_) => true,
        }
    }
    fn close(&self) {
        if let Self::Qq(d) = self {
            d.close()
        }
    }
}

#[derive(Default)]
struct Slot {
    saved: Stored,
    environment: Option<Link>,
    route: Option<Link>,
    status: &'static str,
    error: Option<&'static str>,
    identity: Option<stream::Identity>,
    connected_at: Option<i64>,
    last_event_at: Option<i64>,
    pending: VecDeque<Scope>,
    stop: Option<watch::Sender<()>>,
}
impl Slot {
    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(link) = self.route.take() {
            link.close();
        }
    }
    fn apply(&mut self, saved: Stored) {
        self.stop();
        self.saved = saved;
        self.identity = None;
        self.connected_at = None;
        self.last_event_at = None;
        self.error = None;
        self.pending.clear();
        self.status = if self.saved.config.is_none() {
            self.route = self.environment.clone();
            if self.route.is_some() {
                "callback"
            } else {
                "idle"
            }
        } else if self.saved.enabled {
            "connecting"
        } else {
            "disabled"
        };
    }
    fn public(&self, kind: Kind, known: &[Grant]) -> Value {
        let env = self.saved.config.is_none() && self.environment.is_some();
        let fallback = default_config(kind);
        let config = self.saved.config.as_ref().unwrap_or(&fallback);
        let identity = self.identity.as_ref();
        let pending=self.pending.iter().filter(|s|!known.iter().any(|g|g.scope==**s))
            .map(|s|json!({"conversation":s.conversation,"direct":s.audience==Audience::Direct,"topic":s.topic})).collect::<Vec<_>>();
        let source = if self.saved.config.is_some() {
            "console"
        } else if env {
            "environment"
        } else {
            "empty"
        };
        let transport = match (kind, env) {
            (Kind::Onebot, true) => "http",
            (Kind::Onebot, false) => "websocket",
            (Kind::Telegram, true) => "webhook",
            (Kind::Telegram, false) => "polling",
        };
        json!({"platform":kind.key(),"version":self.saved.version,"origin":source,
            "enabled":env||self.saved.enabled,"transport":transport,
            "status":self.status,"error_code":self.error,
            "account":self.route.as_ref().map(Link::account).or_else(||identity.map(|v|v.account.as_str())),
            "display_name":identity.map(|i|&i.display_name),"implementation":identity.map(|i|&i.implementation),
            "connected_at":self.connected_at,"last_event_at":self.last_event_at,
            "config":config.public(),"pending":pending})
    }
}

#[derive(Default)]
pub(in crate::web) struct Platforms {
    slots: Mutex<[Slot; 2]>,
    pub(super) qq_events: Mutex<events::State>,
    edits: [tokio::sync::Mutex<()>; 2],
}
impl Platforms {
    pub(in crate::web) fn environment() -> Result<Self, HostError> {
        let out = Self::default();
        for (kind, env) in [
            (
                Kind::Onebot,
                onebot::Onebot::environment()?.map(|d| Link::Qq(Arc::new(d))),
            ),
            (
                Kind::Telegram,
                telegram::Telegram::environment()?.map(|d| Link::Tg(Arc::new(d))),
            ),
        ] {
            out.slot(kind, |s| {
                s.environment = env;
                s.apply(Stored::default());
            });
        }
        Ok(out)
    }
    fn slot<T>(&self, kind: Kind, f: impl FnOnce(&mut Slot) -> T) -> T {
        f(&mut self.slots.lock().unwrap_or_else(|v| v.into_inner())[kind.index()])
    }
    pub(super) fn callback(&self, kind: Kind) -> Option<Link> {
        self.slot(kind, |s| {
            if s.saved.config.is_none() {
                s.route.clone()
            } else {
                None
            }
        })
    }
    pub(super) fn qq(&self) -> Option<Arc<onebot::Onebot>> {
        self.slot(Kind::Onebot, |s| match &s.route {
            Some(Link::Qq(d)) if d.ready() => Some(d.clone()),
            _ => None,
        })
    }
    pub(super) fn driver(&self, scope: &Scope) -> Option<Arc<dyn Driver>> {
        let kind = Kind::named(&scope.platform)?;
        self.slot(kind, |s| {
            s.route
                .as_ref()
                .filter(|r| r.ready() && r.account() == scope.account)
                .map(Link::driver)
        })
    }
    pub(in crate::web) fn ready_for(&self, scope: &Scope) -> bool {
        self.driver(scope).is_some()
    }
    pub(super) fn current(&self, scope: &Scope, id: Uuid) -> bool {
        self.driver(scope).is_some_and(|d| d.id() == id)
    }
    pub(in crate::web) fn accounts(&self) -> Value {
        let acct = |k| {
            self.slot(k, |s| {
                s.route
                    .as_ref()
                    .filter(|r| r.ready())
                    .map(|r| r.account().to_owned())
            })
        };
        json!({"onebot":acct(Kind::Onebot),"telegram":acct(Kind::Telegram)})
    }
    pub(super) fn discover(&self, scope: &Scope, id: Uuid) {
        let Some(kind) = Kind::named(&scope.platform) else {
            return;
        };
        self.slot(kind, |s| {
            if !s.route.as_ref().is_some_and(|r| r.driver().id() == id) {
                return;
            }
            s.pending.retain(|v| v != scope);
            s.pending.push_front(scope.clone());
            s.pending.truncate(50);
        });
    }
    pub(super) fn event(&self, kind: Kind, id: Uuid) -> bool {
        self.slot(kind, |s| {
            if !s.route.as_ref().is_some_and(|r| r.driver().id() == id) {
                return false;
            }
            s.last_event_at = Some(config::now());
            true
        })
    }
    pub(super) fn online(
        &self,
        kind: Kind,
        version: i64,
        link: Link,
        identity: stream::Identity,
    ) -> bool {
        self.slot(kind, |s| {
            if s.saved.version != version || s.stop.is_none() {
                return false;
            }
            s.status = "online";
            s.error = None;
            s.route = Some(link);
            s.identity = Some(identity);
            s.connected_at = Some(config::now());
            true
        })
    }
    pub(super) fn retry(&self, kind: Kind, version: i64, error: &'static str) -> bool {
        self.slot(kind, |s| {
            if s.saved.version != version || s.stop.is_none() {
                return false;
            }
            if let Some(link) = s.route.take() {
                link.close()
            }
            s.status = "retrying";
            s.error = Some(error);
            s.connected_at = None;
            true
        })
    }
    fn install(
        &self,
        app: &App,
        life: LifeId,
        kind: Kind,
        saved: Stored,
        session: Option<stream::Session>,
    ) {
        let enabled = saved.enabled;
        let version = saved.version;
        let config = saved.config.clone();
        let (stop, rx) = watch::channel(());
        self.slot(kind, |s| {
            s.apply(saved);
            if enabled {
                s.stop = Some(stop);
            }
        });
        if let Some(config) = config.filter(|_| enabled) {
            if let Some(s) = session.as_ref() {
                self.online(kind, version, s.link.clone(), s.identity.clone());
            }
            tokio::spawn(stream::worker(
                app.clone(),
                life,
                kind,
                version,
                config,
                session,
                rx,
            ));
        }
    }
}

pub struct ConnectionGuard(Arc<Platforms>);
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        for k in [Kind::Onebot, Kind::Telegram] {
            self.0.slot(k, Slot::stop);
        }
    }
}

impl App {
    /// Start persisted connections only after the listener has been acquired.
    pub fn start_connections(&self) -> Result<ConnectionGuard, HostError> {
        if !self.shadow && !self.setup_required() {
            let life = self.ledger()?.snapshot()?.birth().life_id;
            let (stored, controls) = self.settings()?.with_plugin_host(|c| {
                Ok((
                    [
                        (Kind::Onebot, Stored::read(c, life, Kind::Onebot)?),
                        (Kind::Telegram, Stored::read(c, life, Kind::Telegram)?),
                    ],
                    events::State::load(c, life)?,
                ))
            })?;
            *self
                .platforms
                .qq_events
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = controls;
            for (kind, config) in stored {
                self.platforms.install(self, life, kind, config, None);
            }
        }
        Ok(ConnectionGuard(self.platforms.clone()))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    life: LifeId,
    version: i64,
    action: String,
    config: Option<Settings>,
}
fn owner<T>(
    app: &App,
    who: &EditorIdentity,
    f: impl FnOnce(&Connection, &Snapshot) -> Result<T, HostError>,
) -> Result<T, HostError> {
    if app.shadow {
        return Err(HostError::Forbidden);
    }
    let db = app.ledger()?;
    app.settings()?.with_login(who, |c| {
        let is_owner: bool = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get(0),
        )?;
        if !is_owner {
            return Err(HostError::Forbidden);
        }
        db.check_life_operator(who, &WallClock)?;
        f(c, &db.snapshot()?)
    })
}

fn view(app: &App, s: &Snapshot) -> Json<Value> {
    let items = [Kind::Onebot, Kind::Telegram].map(|kind| {
        let mut item = app
            .platforms
            .slot(kind, |slot| slot.public(kind, s.grants()));
        if kind == Kind::Onebot {
            if let Some(account) = item["account"].as_str() {
                item["event_policy"] = json!(app.platforms.policy(account));
            }
        }
        item
    });
    Json(json!({"life":s.birth().life_id,"items":items}))
}
async fn list(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || owner(&app, &who, |_, s| Ok(view(&app, s)))).await
}

async fn change(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(kind): Route<Kind>,
    Json(data): Json<Change>,
) -> Result<Json<Value>, HostError> {
    let platform = app.platforms.clone();
    let _turn = platform.edits[kind.index()].lock().await;
    let (a, w) = (app.clone(), who.clone());
    let old = blocking(move || {
        owner(&a, &w, |c, s| {
            let stored = Stored::read(c, data.life, kind)?;
            if s.birth().life_id != data.life || stored.version != data.version {
                return Err(StoreError::Stale.into());
            }
            Ok(stored)
        })
    })
    .await?;
    let connect = matches!(data.action.as_str(), "connect" | "reconnect" | "test");
    let mut config = match (data.action.as_str(), data.config) {
        ("save" | "connect" | "test", Some(input)) => {
            Some(input.validate(kind, old.config.as_ref())?)
        }
        ("reconnect" | "disconnect", None) => Some(old.config.ok_or(INVALID)?),
        ("forget", None) if old.config.is_some() => None,
        _ => return Err(INVALID),
    };
    let session = if connect {
        let config = config.as_mut().ok_or(INVALID)?;
        let result = stream::open(kind, config).await.map_err(stream::error)?;
        config.expected_account = result.identity.account.clone();
        Some(result)
    } else {
        None
    };
    if data.action == "test" {
        let test = session.ok_or(INVALID)?;
        test.link.close();
        return blocking(move || {
            owner(&app, &who, |c, s| {
                if s.birth().life_id != data.life
                    || Stored::read(c, data.life, kind)?.version != data.version
                {
                    return Err(StoreError::Stale.into());
                }
                Ok(Json(json!(test.identity)))
            })
        })
        .await;
    }
    let saved = Stored {
        version: data.version.checked_add(1).ok_or(INVALID)?,
        enabled: connect,
        config,
    };
    blocking(move || {
        owner(&app, &who, |c, s| {
            if s.birth().life_id != data.life
                || Stored::read(c, data.life, kind)?.version != data.version
            {
                return Err(StoreError::Stale.into());
            }
            saved.write(c, data.life, kind)
        })?;
        app.platforms.install(&app, data.life, kind, saved, session);
        owner(&app, &who, |_, s| Ok(view(&app, s)))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventChange {
    life: LifeId,
    account: String,
    version: i64,
    revision: i64,
    events: events::Switches,
}

async fn change_events(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<EventChange>,
) -> Result<Json<Value>, HostError> {
    let platform = app.platforms.clone();
    let kind = Kind::Onebot;
    let _turn = platform.edits[kind.index()].lock().await;
    blocking(move || {
        let saved = owner(&app, &who, |c, s| {
            if s.birth().life_id != data.life
                || Stored::read(c, data.life, kind)?.version != data.version
                || !app.platforms.slot(kind, |slot| {
                    slot.saved.version == data.version
                        && slot
                            .route
                            .as_ref()
                            .is_some_and(|route| route.ready() && route.account() == data.account)
                })
            {
                return Err(StoreError::Stale.into());
            }
            events::update(c, data.life, &data.account, data.revision, data.events)
        })?;
        app.platforms.publish(data.account, saved);
        owner(&app, &who, |_, s| Ok(view(&app, s)))
    })
    .await
}

pub(in crate::web) fn controls() -> Router<App> {
    Router::new()
        .route("/api/connections", get(list))
        .route("/api/connections/{kind}", post(change))
        .route("/api/connections/onebot/events", post(change_events))
}
