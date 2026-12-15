//! Bounded operator diagnostics. Persist only host-defined states, installed
//! component identifiers and meter totals. Never persist an invocation or error.
use super::*;
use rusqlite::{OpenFlags, params};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const LIMIT: i64 = 64;
const LIFE_LIMIT: i64 = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Ok,
    Blocked,
    Timeout,
    Invalid,
    Busy,
    Stale,
    Failed,
    Model,
    Budget,
    Environment,
    Python,
    Dropped,
    Revoked,
}
impl Status {
    fn failed(self) -> bool {
        !matches!(self, Self::Ok | Self::Blocked | Self::Stale | Self::Revoked)
    }
    pub(super) fn from_error(error: &HostError) -> Self {
        match error {
            HostError::Store(StoreError::Stale | StoreError::Inactive) => Self::Stale,
            HostError::Forbidden | HostError::Unauthorized => Self::Revoked,
            HostError::Store(StoreError::Budget(_)) => Self::Budget,
            HostError::Store(StoreError::Core(aionema_runtime::Error::Model(_))) => Self::Model,
            HostError::Bad(msg) if *msg == runner::TIMEOUT_MESSAGE => Self::Timeout,
            HostError::Bad(msg) if *msg == BUSY => Self::Busy,
            HostError::Bad(msg) if *msg == NO_PYTHON => Self::Python,
            HostError::Bad(msg)
                if [
                    dependencies::MISSING,
                    dependencies::INVALID,
                    dependencies::LIMIT,
                    dependencies::FAILURE,
                ]
                .iter()
                .any(|e| matches!(e,HostError::Bad(reason) if reason==msg)) =>
            {
                Self::Environment
            }
            HostError::Bad(msg)
                if [
                    runner::INVALID,
                    runner::INVALID_ARGUMENTS,
                    runner::INVALID_CANDIDATES,
                ]
                .iter()
                .any(|e| matches!(e,HostError::Bad(reason) if reason==msg)) =>
            {
                Self::Invalid
            }
            _ => Self::Failed,
        }
    }

    pub(super) fn outcome(result: &Result<runner::Outcome, HostError>) -> Self {
        match result {
            Ok(out) if out.blocked => Self::Blocked,
            Ok(_) => Self::Ok,
            Err(error) => Self::from_error(error),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Live,
    Preview,
    Lifecycle,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    at: i64,
    version: String,
    mode: Mode,
    kind: String,
    component: Option<String>,
    status: Status,
    elapsed_ms: u64,
    room: Option<String>,
    model_calls: u32,
    tokens: Option<u64>,
}

pub(super) struct Record {
    life: String,
    key: String,
    grant: String,
    entry: Entry,
    start: Instant,
}

impl Record {
    fn base(life: &str, key: String, grant: &str, version: &str, mode: Mode, kind: &str) -> Self {
        Self {
            life: life.into(),
            key,
            grant: grant.into(),
            start: Instant::now(),
            entry: Entry {
                at: 0,
                version: version.into(),
                mode,
                kind: kind.into(),
                component: None,
                status: Status::Ok,
                elapsed_ms: 0,
                room: None,
                model_calls: 0,
                tokens: None,
            },
        }
    }
    pub(super) fn action(life: &str, item: &market::Install, kind: &str) -> Self {
        Self::base(
            life,
            item.key(),
            &item.generation,
            &item.package().manifest.version,
            Mode::Lifecycle,
            kind,
        )
    }
    pub(super) fn component(
        life: &str,
        item: &market::Install,
        scope: Option<&Scope>,
        kind: &str,
        name: &str,
    ) -> Option<Self> {
        // Lookup in the installed declaration, never echo a caller-supplied label.
        let declared = item.package().manifest.find_component(kind, name)?;
        let mode = if scope.is_some() {
            Mode::Live
        } else {
            Mode::Preview
        };
        let mut r = Self::base(
            life,
            item.key(),
            &item.generation,
            &item.package().manifest.version,
            mode,
            &declared.kind,
        );
        r.entry.component = Some(declared.name.clone());
        r.entry.room = scope.map(|s| room(life, s));
        Some(r)
    }
    pub(super) fn subscriber(
        life: &str,
        listener: &events::Listener,
        kind: &str,
        room: &str,
    ) -> Self {
        let mut r = Self::base(
            life,
            listener.key.clone(),
            &listener.generation,
            &listener.version,
            Mode::Live,
            kind,
        );
        r.entry.component = Some(listener.name.clone());
        r.entry.room = Some(room.into());
        r
    }
    pub(super) fn meter(&mut self, db: &Ledger, question: &str, plugin: &str) {
        let Ok(state) = db.snapshot() else { return };
        for trace in state.trace().iter().rev().filter(|v| v.event == question) {
            if let aionema_runtime::Stage::PluginGeneration {
                plugin: source,
                attempted,
                model_call,
                ..
            } = &trace.stage
            {
                if source == plugin {
                    self.entry.model_calls = u32::from(*attempted);
                    self.entry.tokens = model_call.as_ref().and_then(|call| {
                        let u = &call.usage;
                        u.total.or_else(|| u.input?.checked_add(u.output?))
                    });
                    return;
                }
            }
        }
    }
    pub(super) fn save(mut self, c: &Connection, status: Status) -> Result<(), HostError> {
        self.entry.at = config::now();
        self.entry.status = status;
        self.entry.elapsed_ms = self.start.elapsed().as_millis() as u64;
        c.execute(
            "INSERT INTO plugin_diagnostics(life,listing,grant_id,record) VALUES(?1,?2,?3,?4)",
            params![
                self.life,
                self.key,
                self.grant,
                serde_json::to_string(&self.entry)?
            ],
        )?;
        c.execute("DELETE FROM plugin_diagnostics WHERE life=?1 AND listing=?2 AND seq <=
            (SELECT seq FROM plugin_diagnostics WHERE life=?1 AND listing=?2 ORDER BY seq DESC LIMIT 1 OFFSET ?3)",
            params![self.life,self.key,LIMIT])?;
        c.execute(
            "DELETE FROM plugin_diagnostics WHERE life=?1 AND seq <=
            (SELECT seq FROM plugin_diagnostics WHERE life=?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2)",
            params![self.life, LIFE_LIMIT],
        )?;
        Ok(())
    }
}

pub(super) fn room(life: &str, scope: &Scope) -> String {
    package::sha(format!("{life}/{}", crate::room_id(scope)))[..12].into()
}

/// A failed diagnostic write must never retry, cancel or duplicate a chat.
pub(super) struct Log {
    path: PathBuf,
    missed: AtomicU64,
}

impl Log {
    pub(super) fn new(data: &Path) -> Self {
        Self {
            path: config::Settings::path(data),
            missed: AtomicU64::new(0),
        }
    }
    pub(super) fn record(&self, record: Option<Record>, status: Status) {
        let Some(record) = record else { return };
        if self.write(record, status).is_err() {
            self.missed.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn write(&self, record: Record, status: Status) -> Result<(), HostError> {
        let mut c = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        c.busy_timeout(Duration::from_millis(60))?;
        let tx = c.transaction()?;
        record.save(&tx, status)?;
        tx.commit()?;
        Ok(())
    }
}

fn summary(
    entries: &[(String, Entry)],
    installed: &market::Install,
    available: bool,
    python: bool,
) -> Value {
    let current = entries
        .iter()
        .filter(|(grant, _)| grant == &installed.generation)
        .map(|(_, e)| e);
    let last_preview = current.clone().find(|e| e.mode == Mode::Preview);
    let live = current.filter(|e| e.mode == Mode::Live).collect::<Vec<_>>();
    let failures = live.iter().filter(|e| e.status.failed()).count();
    let last_failure = live.iter().find(|e| e.status.failed());
    let latest = live
        .iter()
        .find(|e| !matches!(e.status, Status::Stale | Status::Revoked));
    let state = if !available {
        "unavailable"
    } else if !python {
        "python"
    } else if !installed.package().manifest.dependencies.is_empty()
        && installed.environment().is_none()
    {
        "dependencies"
    } else if !installed.enabled {
        "disabled"
    } else if latest.is_none() {
        "idle"
    } else if latest.is_some_and(|e| e.status.failed()) {
        "degraded"
    } else {
        "healthy"
    };
    json!({
        "state":state, "calls":live.len(), "failures":failures, "last":live.first(),
        "last_failure":last_failure, "last_preview":last_preview,
        "model_calls":live.iter().map(|e|e.model_calls).sum::<u32>(),
        "known_tokens":live.iter().filter_map(|e|e.tokens).fold(0u64,u64::saturating_add)
    })
}

pub(super) fn report(
    c: &Connection,
    life: &str,
    key: &str,
    item: Option<&market::Install>,
    available: bool,
    python: bool,
) -> Result<Value, HostError> {
    let mut q=c.prepare("SELECT grant_id,record FROM plugin_diagnostics WHERE life=?1 AND listing=?2 ORDER BY seq DESC LIMIT ?3")?;
    let rows = q.query_map(params![life, key, LIMIT], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut entries = Vec::new();
    for row in rows {
        let (grant, encoded) = row?;
        entries.push((grant, serde_json::from_str::<Entry>(&encoded)?));
    }
    let health = item.map(|installed| summary(&entries, installed, available, python));
    let rows = entries.into_iter().map(|(_, e)| e).collect::<Vec<_>>();
    Ok(json!({"health":health,"entries":rows,"limit":LIMIT}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    key: String,
    version_token: String,
}

pub(super) async fn history(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<Target>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        owner(&app, &who, |c, _, life| {
            let mut result = market::history(
                c,
                life,
                &data.key,
                &data.version_token,
                app.plugins.python().is_some(),
            )?;
            result["lost"] = json!(app.plugins.log.missed.load(Ordering::Relaxed));
            Ok(Json(result))
        })
    })
    .await
}

#[test]
fn diagnostics_are_bounded_by_listing_and_life_without_returning_grants() {
    let dir = tempfile::tempdir().unwrap();
    let path = config::Settings::path(dir.path());
    config::Settings::open(&path).unwrap();
    let mut c = Connection::open(path).unwrap();
    let tx = c.transaction().unwrap();
    let push = |life: &str, key: &str| {
        let item = Record::base(
            life,
            key.to_owned(),
            "grant-test-only",
            "0.1.0",
            Mode::Live,
            "command",
        );
        item.save(&tx, Status::Ok).unwrap();
    };
    push("other", "first");
    for _ in 0..LIMIT + 8 {
        push("a", "first");
    }
    let history = report(&tx, "a", "first", None, true, true).unwrap();
    assert_eq!(history["entries"].as_array().unwrap().len(), LIMIT as usize);
    assert!(!history.to_string().contains("grant-test-only"));
    for n in 0..LIFE_LIMIT {
        push("a", &format!("plugin-{}", n / LIMIT));
    }
    let records = |life: &str| {
        tx.query_row(
            "SELECT count(*) FROM plugin_diagnostics WHERE life=?1",
            [life],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(records("a"), LIFE_LIMIT);
    assert_eq!(records("other"), 1);
    assert_eq!(
        report(&tx, "a", "first", None, true, true).unwrap()["entries"],
        json!([])
    );
}
