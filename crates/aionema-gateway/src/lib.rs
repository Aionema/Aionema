//! Hermes · Native chat host, operator console and authenticated adapter ingress.

pub mod config;
pub mod launch;
pub mod web;

use aionema_life::{Audience, BirthProfile, Grant, Scope};
use aionema_runtime::store::{
    Ledger, Lifecycle, Snapshot, StoreError,
    access::{Access, Mode},
};
use aionema_runtime::{
    Action, ChatView, Choice, Clock, Context, EventKind, Gate, Learned, LearnedKind, Model,
    Receipt, Sender,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("the Life has already been created")]
    AlreadyCreated,
    #[error("waiting for the deployer to create the Life")]
    SetupRequired,
    #[error("plugin version review expired")]
    ReviewExpired,
    #[error("administrator authentication required")]
    Unauthorized,
    #[error("access denied")]
    Forbidden,
    #[error("{0}")]
    Bad(&'static str),
    #[error("resource not found")]
    NotFound,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("invalid import: {0}")]
    Intake(#[from] aionema_migration::Error),
    #[error("platform service unavailable")]
    Platform,
    #[error("{0}")]
    ModelDownload(String),
    #[error("{0}")]
    PluginDirectory(String),
    #[error("local database error")]
    Database(#[from] rusqlite::Error),
    #[error("invalid configuration data")]
    Json(#[from] serde_json::Error),
    #[error("local file error")]
    Io(#[from] std::io::Error),
}

pub struct WallClock;
impl Clock for WallClock {
    fn now(&self) -> i64 {
        config::now()
    }
}
pub fn default_scope() -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        audience: Audience::Group,
        conversation: "工作室".into(),
        topic: None,
    }
}
pub fn room_id(scope: &Scope) -> String {
    aionema_runtime::social::room_key(scope)
}
pub fn life_path(data: &Path) -> PathBuf {
    data.join("life.db")
}

fn existing_console_ledger(path: &Path) -> Result<Ledger, HostError> {
    let read = Ledger::open_read_only(path)?;
    if read.snapshot()?.is_shadow() {
        return Ok(read);
    }
    drop(read);
    Ok(Ledger::open(path)?)
}

pub(crate) fn life_name(input: &str) -> Result<&str, HostError> {
    let name = input.trim();
    if input.chars().any(char::is_control) || !(1..=64).contains(&name.chars().count()) {
        return Err(HostError::Bad(
            "请输入 1 至 64 个字符的名字，不能包含控制字符。",
        ));
    }
    Ok(name)
}

/// Publish a fully initialized local ledger in a single no-replace step.
/// A competing console or an imported Life must never be overwritten.
pub(crate) fn create_initial_life(
    data: &Path,
    name: &str,
    conn: &rusqlite::Connection,
) -> Result<String, HostError> {
    create_life_with_profile(data, name, conn, None, None, "deployer", &mut |_, _, _| {})
}

fn create_reviewed_life(
    data: &Path,
    name: &str,
    conn: &rusqlite::Connection,
    reviewed: Option<&aionema_migration::birth::Reviewed>,
    progress: &mut aionema_migration::birth::Progress<'_>,
) -> Result<String, HostError> {
    create_life_with_profile(data, name, conn, reviewed, None, "deployer", progress)
}

fn create_life_with_profile(
    data: &Path,
    name: &str,
    conn: &rusqlite::Connection,
    reviewed: Option<&aionema_migration::birth::Reviewed>,
    preset: Option<aionema_runtime::store::persona::Profile>,
    operator: &str,
    progress: &mut aionema_migration::birth::Progress<'_>,
) -> Result<String, HostError> {
    let name = life_name(name)?;
    let path = life_path(data);
    if path.try_exists()? {
        return Err(HostError::AlreadyCreated);
    }
    let profile = match reviewed {
        Some(archive) => archive.profile(name),
        None => BirthProfile {
            name: name.into(),
            source: "native/chat".into(),
            grants: vec![Grant {
                scope: default_scope(),
                can_send: true,
            }],
        },
    };
    let folder = tempfile::Builder::new()
        .prefix("first-life-")
        .tempdir_in(data)?;
    let draft = tempfile::NamedTempFile::new_in(folder.path())?.into_temp_path();
    let marker = {
        let mut ledger = Ledger::create(&draft, profile, &WallClock, Gate::Relevant)?;
        if let Some(archive) = reviewed {
            archive.install_with_progress(&mut ledger, &WallClock, progress)?;
        } else {
            let profile = preset.unwrap_or_else(|| aionema_runtime::store::persona::Profile {
                evolve_preferences: true,
                ..Default::default()
            });
            ledger.initialize_persona(profile, operator, &WallClock)?;
        }
        progress("activate", 0, 0);
        ledger.transition(Lifecycle::Active, &WallClock)?;
        ledger.sync_model_registry(&config::Settings::registry(conn)?, &WallClock)?;
        launch::instance_marker(data, ledger.snapshot()?.birth().life_id)?
    };
    // Closing SQLite checkpoints the WAL. Validate the main file in isolation
    // before making it the data directory's active Life.
    progress("verify", 0, 0);
    let check = Ledger::open_read_only(&draft)?;
    let snapshot = check.snapshot()?;
    if snapshot.birth().profile.name != name || snapshot.lifecycle() != Lifecycle::Active {
        return Err(StoreError::Format.into());
    }
    drop(check);
    draft.persist_noclobber(&path).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            HostError::AlreadyCreated
        } else {
            HostError::Io(e.error)
        }
    })?;
    Ok(marker)
}

pub fn initialize(data: &Path, admin_token: Option<&str>) -> Result<Option<String>, HostError> {
    config::private_dir(data)?;
    let path = life_path(data);
    let mut settings = config::Settings::open(&config::Settings::path(data))?;
    if path.try_exists()? {
        let mut ledger = existing_console_ledger(&path)?;
        let snapshot = ledger.snapshot()?;
        if !snapshot.is_shadow() {
            if snapshot.lifecycle() == Lifecycle::Staged {
                ledger.transition(Lifecycle::Active, &WallClock)?;
            }
            ledger.import_pending_chat_history(&WallClock)?;
            settings.with_registry(&mut ledger, None, |_, _, _| Ok(()))?;
        }
    } else if let Some(raw) = std::env::var_os("AIONEMA_LIFE_NAME") {
        let name = raw
            .into_string()
            .map_err(|_| HostError::Bad("AIONEMA_LIFE_NAME must be valid Unicode"))?;
        if !name.is_empty() {
            settings.with_plugin_host(|conn| create_initial_life(data, &name, conn).map(|_| ()))?;
        }
    }
    settings.bootstrap(admin_token)
}

/// An isolated research branch has no external planning grant. Host-owned
/// protocol commands are answered before the model interface is reached.
struct OfflineObserver;
impl Model for OfflineObserver {
    fn decide(&mut self, _: &Context) -> Result<Choice, String> {
        Ok(Choice::Silence)
    }
}

#[derive(Default)]
struct ConsoleSender;
impl Sender for ConsoleSender {
    fn send(&mut self, action: &Action) -> Receipt {
        Receipt::Delivered(format!("console/{}", action.idempotency_key()))
    }
}

#[derive(Serialize)]
pub struct Room {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_name: Option<String>,
    pub alias: String,
    pub pinned: bool,
    pub id: String,
    pub scope: Scope,
    pub can_send: bool,
    pub mode: Mode,
    pub version: i64,
}
impl Room {
    fn new(scope: Scope, access: Access) -> Self {
        Self {
            platform_name: None,
            alias: String::new(),
            pinned: false,
            id: room_id(&scope),
            scope,
            can_send: access.mode == Mode::Active,
            mode: access.mode,
            version: access.version,
        }
    }
}
pub fn rooms(ledger: &Ledger) -> Result<Vec<Room>, HostError> {
    rooms_in(&ledger.snapshot()?)
}
fn rooms_in(state: &Snapshot) -> Result<Vec<Room>, HostError> {
    state
        .grants()
        .iter()
        .filter(|g| !state.room_deleted(&g.scope))
        .map(|g| {
            let mut room = Room::new(g.scope.clone(), state.source_access(&g.scope)?);
            let (alias, pinned) = state.room_label(&g.scope);
            room.alias = alias.into();
            room.pinned = pinned;
            Ok(room)
        })
        .collect()
}
pub fn resolve(ledger: &Ledger, id: &str) -> Result<Scope, HostError> {
    resolve_state(&ledger.snapshot()?, id)
}
fn resolve_state(state: &aionema_runtime::store::Snapshot, id: &str) -> Result<Scope, HostError> {
    state
        .grants()
        .iter()
        .find(|g| room_id(&g.scope) == id)
        .map(|g| g.scope.clone())
        .ok_or(HostError::NotFound)
}

/// Local-only background maintenance. At most one conversation produces a job per wake.
pub fn maintenance(data: &Path, start: usize) -> Result<(), HostError> {
    let mut db = Ledger::open(life_path(data))?;
    let snapshot = db.snapshot()?;
    if !matches!(
        snapshot.lifecycle(),
        Lifecycle::Active | Lifecycle::Sleeping
    ) {
        return Ok(());
    }
    let grants = snapshot.grants();
    for offset in 0..grants.len() {
        let scope = &grants[(offset + start) % grants.len()].scope;
        if db.consolidate_if_changed(scope, &WallClock)?.is_some() {
            break;
        }
    }
    Ok(())
}
