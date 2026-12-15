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
    Action, ChatView, Choice, Clock, Context, EventKind, Gate, Learned, LearnedKind, LearningBasis,
    Model, RecallTarget, Receipt, Sender,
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
    create_reviewed_life(data, name, conn, None)
}

fn create_reviewed_life(
    data: &Path,
    name: &str,
    conn: &rusqlite::Connection,
    reviewed: Option<&aionema_migration::birth::Reviewed>,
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
            archive.install(&mut ledger, &WallClock)?;
        }
        ledger.transition(Lifecycle::Active, &WallClock)?;
        ledger.sync_model_registry(&config::Settings::registry(conn)?, &WallClock)?;
        launch::instance_marker(data, ledger.snapshot()?.birth().life_id)?
    };
    // Closing SQLite checkpoints the WAL. Validate the main file in isolation
    // before making it the data directory's active Life.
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

fn attributed(item: &Learned, text: String, question: &str) -> String {
    if item.basis == LearningBasis::Continued {
        return if question.is_ascii() {
            format!("The earlier instance's record says: {text}")
        } else {
            format!("旧主体的记录里写着：{text}")
        };
    }
    if item.basis == LearningBasis::Inherited {
        if question.is_ascii() {
            format!("According to the imported record, {text}")
        } else {
            format!("据导入的资料，{text}")
        }
    } else {
        text
    }
}

// Some platforms fall back to the raw speaker ID when there is no display name.
fn public_name<'a>(display: &'a str, speaker: &str) -> Option<&'a str> {
    let name = display.trim();
    (!name.is_empty() && name != speaker && !name.chars().any(char::is_control)).then_some(name)
}

fn speaker_record(c: &Context, item: &Learned, name: Option<&str>) -> String {
    let text = &c.question.text;
    let own = item.speaker == c.question.speaker;
    let detail = &item.detail;
    let quoted = matches!(
        item.basis,
        LearningBasis::Observation | LearningBasis::SelfReport
    );
    let reply = if text.is_ascii() {
        let who = if own {
            "You"
        } else {
            name.unwrap_or("A member of this conversation")
        };
        if quoted {
            format!("{who} said “{detail}”")
        } else {
            let subject = if own {
                "you"
            } else {
                name.unwrap_or("a member of this conversation")
            };
            format!("The entry for {subject} reads “{detail}”")
        }
    } else {
        let who = if own {
            "你"
        } else {
            name.unwrap_or("这段对话里的一位成员")
        };
        if quoted {
            format!("{who}说过「{detail}」。")
        } else {
            format!("{who}的记录里写着「{detail}」。")
        }
    };
    attributed(item, reply, text)
}

fn personal_reply(c: &Context, view: &ChatView, target: &RecallTarget) -> String {
    let say = |en: &str, zh: &str| if c.question.text.is_ascii() { en } else { zh }.to_owned();
    let (speaker, name) = match target {
        RecallTarget::SelfSpeaker => (c.question.speaker.as_str(), None),
        RecallTarget::Named { speaker, display } => {
            (speaker.as_str(), public_name(display, speaker))
        }
        RecallTarget::Ambiguous => {
            return say(
                "Several people here share that name. Who do you mean?",
                "这个会话里有几位同名成员。你指的是哪一位？",
            );
        }
        RecallTarget::Unknown => {
            return say(
                "I couldn't identify that person here. Can you check their display name?",
                "我在这个会话里没认出这位成员。可以确认一下显示名吗？",
            );
        }
    };
    // Both lists are scoped to the requested category. A miss must never fall
    // through to unrelated room history, another speaker or shared knowledge.
    let item = view
        .learned
        .iter()
        .chain(&c.consolidated)
        .find(|item| item.scope == c.question.scope && item.speaker == speaker);
    match item {
        Some(item) => speaker_record(c, item, name),
        None if speaker == c.question.speaker => say(
            "I don't have a matching record for you in this conversation.",
            "这个会话里还没有你的相关记录。",
        ),
        None => say(
            "I don't have a matching record for that person in this conversation.",
            "这个会话里还没有这位成员的相关记录。",
        ),
    }
}

fn room_reply(c: &Context, view: &ChatView, item: &Learned, summary: String) -> String {
    if item.kind == LearnedKind::Memory
        && c.question.scope.audience == Audience::Group
        && item.basis == LearningBasis::SelfReport
    {
        // Cite only the display attached to this statement. The short chat
        // window cannot prove a display is unique throughout the room's history.
        let name =
            view.history
                .iter()
                .find(|line| {
                    !line.from_subject
                        && line.speaker == item.speaker
                        && item.evidence.contains(&line.event)
                })
                .and_then(|line| public_name(&line.display, &item.speaker))
                .filter(|name| {
                    let key = name.to_lowercase();
                    let shared = |id: &str, display: &str| {
                        id != item.speaker && display.trim().to_lowercase() == key
                    };
                    !matches!(&c.question.kind, EventKind::Message { display, .. }
                    if shared(&c.question.speaker, display))
                        && !view.history.iter().any(|other| {
                            !other.from_subject && shared(&other.speaker, &other.display)
                        })
                })
                .map(|name| {
                    if c.question.text.is_ascii() {
                        format!("A member using the name “{name}”")
                    } else {
                        format!("一位当时昵称为「{name}」的群友")
                    }
                });
        return speaker_record(c, item, name.as_deref());
    }
    attributed(item, summary, &c.question.text)
}

pub struct LocalChat;
impl Model for LocalChat {
    fn decide(&mut self, c: &Context) -> Result<Choice, String> {
        let view = c.chat.as_ref().ok_or("expected conversation context")?;
        if let Some(target) = &view.recall_target {
            return Ok(Choice::Reply(personal_reply(c, view, target)));
        }
        let text = c.question.text.trim();
        let lower = text.to_lowercase();
        let asking = text.contains(['?', '？'])
            || [
                "什么意思",
                "是什么",
                "说过",
                "记得",
                "表情",
                "口头禅",
                "what",
                "remember",
                "sticker",
            ]
            .iter()
            .any(|key| lower.contains(key));
        if asking {
            if let Some(item) = c.consolidated.first() {
                return Ok(Choice::Reply(room_reply(
                    c,
                    view,
                    item,
                    item.detail.clone(),
                )));
            }
            if (lower.contains("表情") || lower.contains("sticker"))
                && view
                    .learned
                    .iter()
                    .any(|e| e.kind == LearnedKind::Sticker && e.media.is_some())
            {
                let m = view
                    .learned
                    .iter()
                    .filter(|e| e.kind == LearnedKind::Sticker)
                    .find_map(|e| e.media.as_ref())
                    .unwrap();
                return Ok(Choice::Sticker {
                    digest: m.digest.clone(),
                    text: String::new(),
                });
            }
            if let Some(k) = c.knowledge.first() {
                let v = &k.view.proposition;
                let prefix = match k.view.expression {
                    aionema_runtime::social::Decision::Retell if text.is_ascii() => {
                        "I heard this, but haven't verified it. "
                    }
                    aionema_runtime::social::Decision::Retell => "我听过这个说法，还没核实。",
                    _ => "",
                };
                if !view
                    .learned
                    .iter()
                    .any(|e| lower.contains(&e.label.to_lowercase()))
                {
                    return Ok(Choice::Reply(format!(
                        "{prefix}{} · {}",
                        v.topic, v.content
                    )));
                }
            }
            let preferred = if ["口头禅", "catchphrase"].iter().any(|q| lower.contains(q)) {
                Some(LearnedKind::Expression)
            } else if ["记得", "答应", "承诺", "说过", "remember", "promise"]
                .iter()
                .any(|q| lower.contains(q))
            {
                Some(LearnedKind::Memory)
            } else {
                None
            };
            if let Some(item) = view
                .learned
                .iter()
                .find(|e| preferred == Some(e.kind))
                .or_else(|| {
                    view.learned.iter().find(|e| {
                        e.kind != LearnedKind::Sticker && lower.contains(&e.label.to_lowercase())
                    })
                })
                .or_else(|| {
                    view.learned.iter().find(|e| {
                        e.kind == LearnedKind::Memory
                            || (e.kind == LearnedKind::Person && e.speaker == c.question.speaker)
                    })
                })
            {
                let summary = if item.label == item.detail || item.label == item.speaker {
                    item.detail.clone()
                } else {
                    format!("{} · {}", item.label, item.detail)
                };
                return Ok(Choice::Reply(room_reply(c, view, item, summary)));
            }
        }
        if view
            .learned
            .iter()
            .any(|e| e.evidence.iter().any(|i| i == &c.question.id))
        {
            return Ok(Choice::Reply("记住了，下次在这个会话里还可以问我。".into()));
        }
        if ["你好", "hello", "hi"].contains(&lower.as_str()) {
            return Ok(Choice::Reply(format!("你好，我是 {}。", view.subject_name)));
        }
        if asking {
            return Ok(Choice::Reply("这件事我还没有记下来。".into()));
        }
        Ok(Choice::Reply("我在听。".into()))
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
