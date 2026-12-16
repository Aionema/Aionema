//! Single-host SQLite ledger. Each database is authoritative for one native life.

pub mod access;
pub mod activity;
pub mod archive;
pub mod attention;
pub mod binding;
pub mod branches;
pub mod chat;
pub mod chat_roles;
pub mod continuity;
mod delivery;
pub mod diagnostics;
pub mod editor;
#[cfg(test)]
pub(crate) mod fixture;
pub mod governance;
pub mod group_planning;
pub mod identity;
pub mod initiative;
pub mod learner;
pub mod learning;
mod ledger_rows;
pub mod life_archive;
pub mod options;
pub mod participation;
pub mod persona;
pub mod personality;
pub mod personality_cache;
pub mod personality_study;
pub mod plugins;
pub mod prompts;
pub mod recall;
pub mod reflection;
pub mod reflection_rules;
pub mod room_cleanup;
pub mod social;
pub mod study;
pub(crate) mod tools;
pub use tools::memory::{MemoryQuery, PersonSelector};
mod turn_trace;
pub mod visual;

use super::{Birth, BirthProfile, Clock, Error, Event, Gate, Memory, Model, Subject, Trace};
use aionema_life::LifeId;
use aionema_life::character::{Appraisal, Character};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;
use uuid::Uuid;

pub use delivery::{DeliveryStatus, Lease, ReceiptLookup};

const APPLICATION: i32 = 0x41494f4e;
const FORMAT: u16 = 1;
const SCHEMA_VERSION: i64 = 37;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Core(#[from] Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("birth requires an empty database")]
    Occupied,
    #[error("unsupported native storage format")]
    Format,
    #[error("WAL mode is unavailable")]
    Wal,
    #[error("the life is inactive or the requested lifecycle transition is invalid")]
    Inactive,
    #[error("continuity shadows allow only offline import and archive governance")]
    Shadow,
    #[error("the current lease does not authorize this instance at the handoff time")]
    Lease,
    #[error("research access denied: {0}")]
    Research(&'static str),
    #[error("budget constraint: {0}")]
    Budget(&'static str),
    #[error("the revision changed during inference")]
    Stale,
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    Staged,
    Active,
    Resting,
    Sleeping,
    Suspended,
    Archived,
    Terminated,
}

/// A versioned operator view of the committed subject, separate from the sending lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    format: u16,
    revision: i64,
    committed_at: i64,
    lifecycle: Lifecycle,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    shadow: bool,
    subject: Subject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replyer: Option<chat_roles::Replyer>,
    #[serde(default)]
    activity: activity::ActivityState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    access: Vec<access::Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attention: Option<attention::Attention>,
    #[serde(default, skip_serializing_if = "participation::Control::empty")]
    participation: participation::Control,
    #[serde(default, skip_serializing_if = "initiative::Control::empty")]
    initiative: initiative::Control,
    #[serde(default, skip_serializing_if = "identity::Journal::empty")]
    identity: identity::Journal,
}

impl Snapshot {
    fn visual_current(
        &self,
        db: &Connection,
        scope: &aionema_life::Scope,
        basis: Option<&crate::VisualBasis>,
    ) -> Result<bool> {
        let Some(basis) = basis else { return Ok(true) };
        visual::basis_valid(db, self, scope, basis)
    }

    fn attach_images(&mut self, id: &str, basis: Option<&crate::VisualBasis>) {
        let Some(basis) = basis else { return };
        let add = |list: &mut Vec<String>| {
            for source in &basis.sources {
                if !list.contains(&source.event) {
                    list.push(source.event.clone());
                }
            }
        };
        if let Some(queued) = self.subject.outbox.get_mut(id) {
            add(&mut queued.evidence);
            queued.visual_basis = Some(basis.clone());
        }
        if let Some(row) = self
            .subject
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.event == id && matches!(r.stage, crate::Stage::Decision { .. }))
        {
            add(&mut row.evidence);
            row.picture_evidence.clone_from(&basis.sources);
        }
    }
    /// A registered continuation awaits a separate live handover. This ledger cannot send.
    pub fn is_shadow(&self) -> bool {
        self.shadow
    }

    pub fn revision(&self) -> i64 {
        self.revision
    }
    pub fn committed_at(&self) -> i64 {
        self.committed_at
    }
    pub fn lifecycle(&self) -> Lifecycle {
        self.lifecycle
    }
    pub fn birth(&self) -> &Birth {
        self.subject.birth()
    }
    pub fn memory(&self) -> &Memory {
        self.subject.memory()
    }
    pub fn character(&self) -> &Character {
        self.subject.character()
    }
    pub fn trace(&self) -> &[Trace] {
        self.subject.trace()
    }
    pub fn event(&self, id: &str) -> Option<&Event> {
        self.subject.event(id)
    }

    fn cancel_room_outbox(&mut self, scope: &aionema_life::Scope, at: i64) {
        let pending: Vec<_> = self
            .subject
            .outbox
            .iter()
            .filter(|(_, queued)| {
                queued.action.scope == *scope
                    || queued
                        .knowledge
                        .iter()
                        .flat_map(|u| &u.evidence)
                        .any(|id| self.event(id).is_some_and(|e| e.scope == *scope))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in pending {
            if let Some(q) = self.subject.outbox.remove(&id) {
                self.subject
                    .log(at, &id, crate::Stage::Cancelled, q.evidence);
            }
            if let Some(a) = &mut self.attention {
                a.claimed_for_delivery(&id);
            }
        }
    }

    fn active(&self) -> Result<()> {
        if self.shadow {
            return Err(StoreError::Shadow);
        }
        if self.lifecycle != Lifecycle::Active {
            return Err(StoreError::Inactive);
        }
        Ok(())
    }

    fn check_time(&self, at: i64) -> Result<()> {
        if at < self.committed_at {
            return Err(Error::Clock.into());
        }
        Ok(())
    }
}

struct Timestamp(i64);
impl Clock for Timestamp {
    fn now(&self) -> i64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEntry {
    pub revision: i64,
    pub at: i64,
    pub operation: String,
}

pub struct Ledger {
    connection: Connection,
    dense_query: Option<recall::dense::Query>,
    #[cfg(feature = "ethos5m")]
    memory_ranking: Option<crate::ethos::memory_ranking::MemoryRanking>,
    #[cfg(feature = "ethos5m")]
    pending_personality: Option<personality_cache::Pending>,
}

impl Ledger {
    pub fn create(
        path: impl AsRef<Path>,
        profile: BirthProfile,
        clock: &impl Clock,
        gate: Gate,
    ) -> Result<Self> {
        Self::create_native(path.as_ref(), profile, clock, gate, None)
    }

    fn create_native(
        path: &Path,
        profile: BirthProfile,
        clock: &impl Clock,
        gate: Gate,
        registration: Option<&continuity::Registration>,
    ) -> Result<Self> {
        let subject = Subject::born(profile, clock, gate)?;
        let at = subject.birth().at;
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let objects: i64 = tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
        let application: i32 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if objects != 0 || application != 0 || version != 0 {
            if let Some(registration) =
                registration.filter(|_| application == APPLICATION && version == SCHEMA_VERSION)
            {
                let state = Self::read(&tx)?;
                if state.is_shadow()
                    && state.birth().profile == subject.birth().profile
                    && state.subject.gate == gate
                    && continuity::registration(&tx)? == *registration
                {
                    tx.commit()?;
                    return Self::configure(connection);
                }
            }
            return Err(StoreError::Occupied);
        }
        Self::initialize_schema(&tx)?;
        let snapshot = Snapshot {
            format: FORMAT,
            revision: 1,
            committed_at: at,
            lifecycle: Lifecycle::Staged,
            shadow: registration.is_some(),
            subject,
            replyer: None,
            activity: activity::ActivityState::default(),
            access: Vec::new(),
            attention: None,
            participation: participation::Control::default(),
            initiative: initiative::Control::default(),
            identity: identity::Journal::default(),
        };
        ledger_rows::install(&tx, &snapshot, at)?;
        let operation = if let Some(registration) = registration {
            continuity::register(&tx, registration)?;
            "register_continuation"
        } else {
            "birth"
        };
        tx.execute(
            "INSERT INTO journal VALUES (1, ?1, ?2)",
            params![at, operation],
        )?;
        life_archive::anchor(&tx, 1, &archive::digest(&snapshot)?)?;
        tx.commit()?;
        Self::configure(connection)
    }

    fn initialize_schema(tx: &Transaction<'_>) -> Result<()> {
        Self::initialize_legacy_schema(tx)?;
        study::migrate_tx(tx)
    }

    fn initialize_legacy_schema(tx: &Transaction<'_>) -> Result<()> {
        tx.execute_batch("
            CREATE TABLE life (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1), snapshot TEXT NOT NULL,
                wall_floor INTEGER NOT NULL, generation INTEGER NOT NULL DEFAULT 0, holder TEXT, expires INTEGER
            );
            CREATE TABLE journal (revision INTEGER PRIMARY KEY, at INTEGER NOT NULL, operation TEXT NOT NULL);
            CREATE TABLE checkpoints (revision INTEGER PRIMARY KEY, snapshot TEXT NOT NULL);
            CREATE TABLE deliveries (question TEXT PRIMARY KEY, status TEXT NOT NULL);
        ")?;
        tx.pragma_update(None, "application_id", APPLICATION)?;
        tx.pragma_update(None, "user_version", FORMAT)?;
        study::migrate_legacy(tx)
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let application: i32 =
            connection.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if application != APPLICATION || !(ledger_rows::LEGACY..=SCHEMA_VERSION).contains(&version)
        {
            return Err(StoreError::Format);
        }
        if version < SCHEMA_VERSION {
            Self::open_read_only(path)?;
        }
        Self::configure(connection)
    }

    /// Inspect a native ledger without creating files, migrating its schema or advancing its clock.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        let application: i32 =
            connection.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if application != APPLICATION || !(ledger_rows::LEGACY..=SCHEMA_VERSION).contains(&version)
        {
            return Err(StoreError::Format);
        }
        connection.pragma_update(None, "query_only", true)?;
        if version == ledger_rows::LEGACY {
            let tx = connection.unchecked_transaction()?;
            ledger_rows::preflight(&tx)?;
            tx.commit()?;
        }
        Ok(Self {
            connection,
            dense_query: None,
            #[cfg(feature = "ethos5m")]
            memory_ranking: None,
            #[cfg(feature = "ethos5m")]
            pending_personality: None,
        })
    }
    fn configure(mut connection: Connection) -> Result<Self> {
        connection.busy_timeout(Duration::from_secs(5))?;
        let mode: String = connection.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if mode != "wal" {
            return Err(StoreError::Wal);
        }
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "secure_delete", true)?;
        study::migrate(&mut connection)?;
        Ok(Self {
            connection,
            dense_query: None,
            #[cfg(feature = "ethos5m")]
            memory_ranking: None,
            #[cfg(feature = "ethos5m")]
            pending_personality: None,
        })
    }

    fn decode(encoded: &str) -> Result<Snapshot> {
        let mut snapshot: Snapshot = serde_json::from_str(encoded)?;
        snapshot.subject.restore_social_boundaries();
        if snapshot.format != FORMAT {
            return Err(StoreError::Format);
        }
        snapshot.validate_access()?;
        snapshot.validate_participation()?;
        snapshot.validate_room_options()?;
        snapshot.validate_initiative()?;
        snapshot.validate_persona()?;
        snapshot.validate_prompts()?;
        Ok(snapshot)
    }

    fn read(connection: &Connection) -> Result<Snapshot> {
        // The header, history and journal must come from the same SQLite view.
        if connection.is_autocommit() {
            let tx = connection.unchecked_transaction()?;
            let snapshot = Self::read(&tx)?;
            tx.commit()?;
            return Ok(snapshot);
        }
        match connection.pragma_query_value(None, "user_version", |r| r.get(0))? {
            ledger_rows::LEGACY => ledger_rows::legacy_snapshot(connection),
            ledger_rows::SPLIT..=SCHEMA_VERSION => Ok(ledger_rows::load(connection)?.0),
            _ => Err(StoreError::Format),
        }
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        Self::read(&self.connection)
    }

    /// Read the indexed journal head without decoding the conversation history.
    pub fn head_revision(&self) -> Result<i64> {
        Ok(self
            .connection
            .query_row("SELECT max(revision) FROM journal", [], |row| row.get(0))?)
    }

    pub fn journal(&self) -> Result<Vec<JournalEntry>> {
        let mut query = self
            .connection
            .prepare("SELECT revision, at, operation FROM journal ORDER BY revision")?;
        let rows = query.query_map([], |r| {
            Ok(JournalEntry {
                revision: r.get(0)?,
                at: r.get(1)?,
                operation: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keep a durable, immutable copy of this revision. Credentials live outside the snapshot.
    pub fn checkpoint(&mut self) -> Result<Snapshot> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let snapshot = Self::checkpoint_tx(&tx)?;
        tx.commit()?;
        Ok(snapshot)
    }

    fn checkpoint_tx(tx: &Transaction<'_>) -> Result<Snapshot> {
        let snapshot = Self::read(tx)?;
        if let Some(policy) = &snapshot.attention {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM checkpoints WHERE revision=?1)",
                [snapshot.revision],
                |row| row.get(0),
            )?;
            if !exists {
                // Keep charging the full state, including history outside the hot header.
                let bytes = serde_json::to_vec(&snapshot)?.len() as u64;
                if attention::checkpoint_bytes(tx)?.saturating_add(bytes)
                    > policy.checkpoint_limit()
                {
                    return Err(StoreError::Budget("checkpoint storage quota"));
                }
            }
        }
        // Keep private room labels and instructions out of study snapshots.
        let mut snapshot = snapshot;
        snapshot.subject.room_options.clear();
        snapshot.identity.isolate();
        tx.execute(
            "INSERT OR IGNORE INTO checkpoints VALUES(?1,?2)",
            params![snapshot.revision, serde_json::to_string(&snapshot)?],
        )?;
        Ok(snapshot)
    }

    pub fn load_checkpoint(&self, revision: i64) -> Result<Option<Snapshot>> {
        let encoded: Option<String> = self
            .connection
            .query_row(
                "SELECT snapshot FROM checkpoints WHERE revision=?1",
                [revision],
                |r| r.get(0),
            )
            .optional()?;
        encoded.as_deref().map(Self::decode).transpose()
    }

    fn change<T>(
        &mut self,
        clock: &impl Clock,
        operation: &str,
        change: impl FnOnce(&Transaction<'_>, &mut Snapshot, i64) -> Result<(T, bool)>,
    ) -> Result<T> {
        self.transact(clock, operation, false, change)
    }

    fn transact<T>(
        &mut self,
        clock: &impl Clock,
        operation: &str,
        governance_clock: bool,
        change: impl FnOnce(&Transaction<'_>, &mut Snapshot, i64) -> Result<(T, bool)>,
    ) -> Result<T> {
        self.transact_impl(clock, operation, governance_clock, None, change)
    }

    /// The caller attests that all potentially changed fork inputs belong to
    /// this exact room. Multi-scope governance always uses the global path.
    fn change_in_room<T>(
        &mut self,
        clock: &impl Clock,
        operation: &str,
        room: &aionema_life::Scope,
        change: impl FnOnce(&Transaction<'_>, &mut Snapshot, i64) -> Result<(T, bool)>,
    ) -> Result<T> {
        self.transact_impl(clock, operation, false, Some(room), change)
    }

    fn transact_impl<T>(
        &mut self,
        clock: &impl Clock,
        operation: &str,
        governance_clock: bool,
        room: Option<&aionema_life::Scope>,
        change: impl FnOnce(&Transaction<'_>, &mut Snapshot, i64) -> Result<(T, bool)>,
    ) -> Result<T> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut snapshot, rows) = ledger_rows::load(&tx)?;
        if snapshot.is_shadow()
            && !matches!(
                operation,
                "continue_archive" | "review_archive_entry" | "erase_evidence"
            )
        {
            return Err(StoreError::Shadow);
        }
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
        let at = if governance_clock {
            clock.now().max(floor).max(snapshot.committed_at)
        } else {
            clock.now()
        };
        snapshot.check_time(at)?;
        if at < floor {
            return Err(Error::Clock.into());
        }
        if at > floor && !snapshot.is_shadow() {
            tx.execute("UPDATE life SET wall_floor=?1", [at])?;
        }

        // Retain the time of a rejected request so an observed expiry cannot
        // revive after a clock rollback, even across a process restart.
        let previous = ledger_rows::History::capture(&snapshot.subject);
        let trace_start = snapshot.trace().len();
        let identity_count = snapshot.identity.active();
        // These maps can change when a planner interprets an earlier item.
        // Capture their keys and values, including same-size replacements.
        let prior_boundaries = (
            &snapshot.subject.social.holds,
            &snapshot.subject.social.superseded,
        );
        let prior_boundaries = (prior_boundaries.0.clone(), prior_boundaries.1.clone());
        tx.execute_batch("SAVEPOINT state_change")?;
        let (result, changed) = match change(&tx, &mut snapshot, at) {
            Ok(outcome) => outcome,
            Err(error) => {
                tx.execute_batch("ROLLBACK TO state_change; RELEASE state_change")?;
                tx.commit()?;
                return Err(error);
            }
        };
        tx.execute_batch("RELEASE state_change")?;
        if changed {
            // One transaction can revoke both delivery and the timer grant.
            // Keep the normal retirement hooks and count both versions on restore.
            let journal_operation = match room {
                Some(scope) if operation == room_cleanup::CLEAR => {
                    snapshot.revoke_room_identity(scope);
                    room_cleanup::CLEAR
                }
                Some(scope) if operation == room_cleanup::DELETE => {
                    snapshot.revoke_room_identity(scope);
                    if snapshot.revoke_source_initiative(scope)? {
                        room_cleanup::REVOKE
                    } else {
                        room_cleanup::DELETE
                    }
                }
                Some(scope) if operation == access::OPERATION => {
                    if snapshot.revoke_source_initiative(scope)? {
                        access::REVOKE
                    } else {
                        access::JOURNAL
                    }
                }
                _ => operation,
            };
            if snapshot.subject.continuation.is_some() {
                personality::continuation::prune(&mut snapshot.subject);
            }
            let changed_boundary = prior_boundaries.0 != snapshot.subject.social.holds
                || prior_boundaries.1 != snapshot.subject.social.superseded;
            // Keep the journal's real operation. Run every affected derivative
            // through the same retirement path as an explicit revocation.
            let (operation, room) =
                if matches!(operation, room_cleanup::DELETE | room_cleanup::CLEAR) {
                    // A shared decision can depend on the source in another room.
                    // Keep the access audit above and revalidate all derivatives.
                    ("erase_evidence", None)
                } else if changed_boundary {
                    for id in snapshot
                        .subject
                        .social
                        .holds
                        .keys()
                        .filter(|id| !prior_boundaries.0.contains_key(*id))
                        .chain(
                            snapshot
                                .subject
                                .social
                                .superseded
                                .keys()
                                .filter(|id| !prior_boundaries.1.contains_key(*id)),
                        )
                    {
                        reflection::invalidate(&tx, id)?;
                        study::invalidate(&tx, id)?;
                    }
                    ("knowledge_revocation", None)
                } else {
                    (operation, room)
                };
            snapshot.reconcile_identity(&tx, operation, room, identity_count, at)?;
            personality_cache::retire(&tx, &snapshot, operation, room)?;
            #[cfg(feature = "ethos5m")]
            personality_cache::settle(&mut self.pending_personality, &tx, &snapshot, operation)?;
            personality_study::retire(&tx, &snapshot, operation, room)?;
            plugins::retire(&tx, &mut snapshot, operation, room)?;
            visual::finish_turns(&tx, &snapshot, trace_start)?;
            visual::retire(&tx, &snapshot, operation, room)?;
            turn_trace::retire(&tx, &snapshot, operation, room)?;
            diagnostics::retire(&tx, &snapshot, operation, room, at)?;
            branches::reconcile(&tx, &snapshot, operation, room, at)?;
            life_archive::retain_previous_anchor(&tx, snapshot.revision)?;
            if snapshot.is_shadow() && at > floor {
                tx.execute("UPDATE life SET wall_floor=?1", [at])?;
            }
            snapshot.revision += 1;
            snapshot.committed_at = at;
            let revision = snapshot.revision;
            recall::synchronize(&tx, &snapshot, operation, room)?;
            let digest = rows.commit(&tx, snapshot, previous)?;
            life_archive::anchor(&tx, revision, &digest)?;
            tx.execute(
                "INSERT INTO journal VALUES (?1, ?2, ?3)",
                params![revision, at, journal_operation],
            )?;
        }
        tx.commit()?;
        Ok(result)
    }

    pub fn transition(&mut self, next: Lifecycle, clock: &impl Clock) -> Result<()> {
        if next == Lifecycle::Terminated {
            return Err(StoreError::Inactive);
        }
        self.transact(
            clock,
            next.operation(),
            next == Lifecycle::Suspended,
            |tx, state, at| {
                let changed = Self::move_life(tx, state, next, at)?;
                Ok(((), changed))
            },
        )
    }

    /// Terminal retirement requires the identity being retired as confirmation.
    pub fn terminate(&mut self, expected: LifeId, clock: &impl Clock) -> Result<()> {
        self.change(clock, "terminate", |tx, state, at| {
            if state.birth().life_id != expected {
                return Err(StoreError::Inactive);
            }
            let changed = Self::move_life(tx, state, Lifecycle::Terminated, at)?;
            Ok(((), changed))
        })
    }

    fn move_life(
        tx: &Transaction<'_>,
        state: &mut Snapshot,
        next: Lifecycle,
        at: i64,
    ) -> Result<bool> {
        use Lifecycle::*;
        if state.lifecycle == next {
            return Ok(false);
        }
        match (state.lifecycle, next) {
            (Staged | Resting | Sleeping | Suspended, Active)
            | (Active, Resting | Sleeping | Suspended | Archived)
            | (Resting | Sleeping | Archived, Suspended)
            | (Suspended, Archived | Terminated)
            | (Archived, Terminated) => {}
            _ => return Err(StoreError::Inactive),
        }
        if !matches!(next, Active | Sleeping) {
            tx.execute("UPDATE reflections SET phase='cancelled',ticket=NULL,report=NULL WHERE phase IN ('queued','running')",[])?;
        }
        if next != Active {
            state.invalidate_initiatives(None);
            if let Some(attention) = &mut state.attention {
                attention.stop(&mut state.subject, at);
            }
            state.subject.cancel_work(at);
            tx.execute("UPDATE research_sessions SET active=0 WHERE active=1", [])?;
            tx.execute("DELETE FROM maintenance_sessions", [])?;
            tx.execute("UPDATE life SET holder=NULL, expires=NULL", [])?;
        }
        if next == Lifecycle::Terminated {
            state.subject.room_options.clear();
        }
        state.lifecycle = next;
        Ok(true)
    }

    pub fn observe(&mut self, event: Event, clock: &impl Clock) -> Result<bool> {
        self.change_in_room(clock, "observe", &event.scope.clone(), |tx, state, at| {
            let changed = Self::observe_tx(tx, state, event, at)?;
            Ok((changed, changed))
        })
    }

    fn observe_tx(
        tx: &Transaction<'_>,
        state: &mut Snapshot,
        event: Event,
        at: i64,
    ) -> Result<bool> {
        state.active()?;
        if !matches!(event.kind, crate::EventKind::Withdraw { .. })
            && state.source_access(&event.scope)?.mode == access::Mode::Disabled
        {
            return Err(Error::Scope.into());
        }
        if event.id.starts_with("archive-reviewed/")
            || (event.id.starts_with("archive/")
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM archive_reviews WHERE event=?1)",
                    [&event.id],
                    |r| r.get::<_, bool>(0),
                )?)
        {
            return Err(Error::InvalidEvent.into());
        }
        if governance::erased(tx, &event.scope, &event.id)? {
            return Err(StoreError::Research("evidence was erased"));
        }
        editor::writable(tx, &event.scope, at)?;
        if let super::EventKind::Message {
            media: Some(media), ..
        } = &event.kind
        {
            chat::verify_media(tx, &event.scope, media)?;
        }
        let superseded = match &event.kind {
            super::EventKind::Statement { replaces, .. } => replaces.clone(),
            super::EventKind::Withdraw { question } => Some(question.clone()),
            _ => None,
        };
        let revision = state.participation.observation_revision(&event);
        let mode = (personality::ordinary_message(&event)
            && event.scope.audience == aionema_life::Audience::Group)
            .then(|| state.room_policy(&event.scope).mode);
        let zone = personality::ordinary_message(&event).then(|| state.initiative.offset_minutes());
        let wait = personality::ordinary_message(&event)
            .then(|| state.initiative.follow_up_seconds(&event.scope))
            .flatten();
        let cursor = state.subject.trace.len();
        let changed = if let Some(a) = &mut state.attention {
            a.observe(&mut state.subject, event, at)?
        } else {
            state.subject.observe(event, &Timestamp(at))?
        };
        if changed {
            // Both the scheduler and the immediate path append Observed first.
            state.subject.trace[cursor].participation_revision = revision;
            state.subject.trace[cursor].follow_up_seconds = wait;
            state.subject.trace[cursor].observation_offset_minutes = zone;
            state.subject.trace[cursor].observed_group_mode = mode;
            state.observe_initiative_input(cursor);
            if let Some(old) = superseded {
                reflection::invalidate(tx, &old)?;
                study::invalidate(tx, &old)?;
                chat::retire_media(tx, state, &old)?;
            }
        }
        Ok(changed)
    }

    pub fn appraise(&mut self, proposal: Appraisal, clock: &impl Clock) -> Result<()> {
        self.change(clock, "appraisal", |tx, state, at| {
            editor::writable(tx, &proposal.scope, at)?;
            state.active()?;
            state.subject.appraise(proposal, at)?;
            Ok(((), true))
        })
    }

    /// Run inference outside the writer transaction. The state owner validates its result at commit.
    pub fn decide(&mut self, id: &str, clock: &impl Clock, model: &mut impl Model) -> Result<()> {
        self.decide_with_binding(id, None, clock, model)
    }

    // Both planning paths recheck the versions of the destination and all
    // material actually shared into the turn. An unrelated source may change.
    fn independent_settings_only(tx: &Transaction<'_>, revision: i64) -> Result<bool> {
        Ok(tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM journal WHERE revision>?1 AND operation NOT IN (?2,?3,?4,?5,?6,?7,?8,?9,?10,?11))",
            params![revision,learning::OPERATION,personality::OPERATION, participation::OPERATION, participation::PAUSE, initiative::SETTINGS, initiative::AUTHORIZE, access::JOURNAL, access::REVOKE, initiative::DISMISS, options::OPERATION],
            |r| r.get(0),
        )?)
    }

    pub fn decide_with_binding(
        &mut self,
        id: &str,
        expected: Option<i64>,
        clock: &impl Clock,
        model: &mut impl Model,
    ) -> Result<()> {
        #[cfg(feature = "ethos5m")]
        self.claim_personality(id, model);
        let result = self.decide_bound_turn(id, expected, clock, model);
        #[cfg(feature = "ethos5m")]
        {
            self.pending_personality = None;
        }
        result
    }

    fn decide_bound_turn(
        &mut self,
        id: &str,
        expected: Option<i64>,
        clock: &impl Clock,
        model: &mut impl Model,
    ) -> Result<()> {
        let base = self.snapshot()?;
        if base.event(id).is_some_and(personality::model_turn) && !base.permits_replyer(model) {
            return Err(StoreError::Stale);
        }
        if base.attention.is_some() {
            return self.decide_scheduled(id, expected, clock, model);
        }
        base.active()?;
        let started = clock.now();
        base.check_time(started)?;
        if !base.subject.pending.contains(id) {
            return Ok(());
        }
        let event = base.event(id).ok_or(Error::InvalidEvent)?;
        let scope = event.scope.clone();
        let initiative = matches!(event.kind, crate::EventKind::Initiative { .. });
        if expected.is_some_and(|n| n != base.subject.model_version(&scope)) {
            return Err(StoreError::Stale);
        }
        let basis = model.personality_basis().cloned();
        base.check_planning_basis(&self.connection, id, expected, basis.as_ref())?;
        editor::writable(&self.connection, &scope, started)?;
        let external = initiative
            || (personality::ordinary_message(event)
                && base.subject.external_profile(&scope).is_some());
        let reserved = external || model.hook_generation().is_some();
        let (mut revision, started) = if reserved {
            // Consume the opportunity before calling a model or a hook. Only this
            // stack frame holds the right to settle. A crash cannot retry the call.
            let claim = self.change_in_room(clock, "claim_planning", &scope, |tx, state, at| {
                if !state.subject.pending.contains(id) {
                    return Ok((None, false));
                }
                state.active()?;
                editor::writable(tx, &scope, at)?;
                if (initiative || state.revision != base.revision)
                    && !state.same_initiative_input(&base, id, at)
                {
                    return Err(StoreError::Stale);
                }
                if (state.revision != base.revision
                    && !Self::participation_only(tx, base.revision)?)
                    || model.personality_basis() != basis.as_ref()
                {
                    return Err(StoreError::Stale);
                }
                state.check_planning_basis(tx, id, expected, basis.as_ref())?;
                state.subject.pending.remove(id);
                if let Some((stage, evidence)) = state.subject.closed(id, at) {
                    state.subject.log(at, id, stage, evidence);
                    return Ok((None, true));
                }
                let stage = if external {
                    crate::Stage::ModelRequested
                } else {
                    crate::Stage::PluginRequested
                };
                state.subject.log(at, id, stage, vec![id.to_owned()]);
                Ok((Some((state.revision + 1, at)), true))
            })?;
            let Some(claim) = claim else { return Ok(()) };
            claim
        } else {
            (base.revision, started)
        };
        model.planning_revision(revision);
        if self.head_revision()? != revision
            && (!Self::participation_only(&self.connection, revision)?
                || !self
                    .snapshot()?
                    .same_initiative_input(&base, id, clock.now()))
        {
            return Err(StoreError::Stale);
        }
        let visual = model.visual_basis().cloned();
        let mut turn = match base.subject.prepare_turn(id, started, model, |ctx| {
            if external {
                self.prepare_recall(&base, ctx, started, visual.as_ref());
                if !self.recall_current(ctx, clock.now())
                    || (basis.is_some()
                        && self.head_revision().map_err(|_| Error::Scope)? != revision
                        && self.snapshot().map_err(|_| Error::Scope)?.identity.serial()
                            != base.identity.serial())
                {
                    return Err(Error::Scope);
                }
            }
            Ok(())
        }) {
            Ok(turn) => turn,
            Err(error) => {
                if reserved {
                    self.change_in_room(clock, "planning_failed", &scope, |_, state, at| {
                        if !state.event(id).is_some_and(|e| e.scope == scope) {
                            return Ok(((), false));
                        }
                        state.subject.log(
                            at,
                            id,
                            crate::Stage::DecisionUnavailable,
                            vec![id.to_owned()],
                        );
                        Ok(((), true))
                    })?;
                }
                return Err(error.into());
            }
        };
        let admitted_recall = model.memory_tools_enabled();
        let mut tool_sources = None;
        if let Some(t) = turn.as_mut() {
            if tools::needs_continuation(&t.decision, model, &t.context) {
                let Some(step) = self.continue_generation(
                    &t.context,
                    &mut t.decision,
                    model,
                    clock,
                    revision,
                    None,
                    i64::MAX,
                )?
                else {
                    return Ok(());
                };
                revision = step.revision;
                t.decision = step.plan;
                tool_sources = step.evidence;
            }
        }
        let automatic = turn
            .as_ref()
            .and_then(|turn| turn.context.chat.as_ref()?.recall.clone())
            .filter(|_| admitted_recall);
        let notes = turn_trace::take(model);
        let chat_current = model.chat_current();
        let accepted = self.change_in_room(clock, "decision", &scope, |tx, state, at| {
            if at < started {
                return Err(Error::Clock.into());
            }
            let stale = state.revision != revision
                && (!Self::independent_settings_only(tx, revision)?
                    || !base
                        .outbound(
                            &scope,
                            turn.iter()
                                .flat_map(|t| t.context.knowledge.iter().map(|k| &k.permit)),
                        )?
                        .current(state));
            if stale
                || automatic.as_ref().zip(turn.as_ref()).is_some_and(|(r, t)| {
                    !recall::tool_current(tx, state, &t.context, r, at).unwrap_or(false)
                })
                || tool_sources
                    .as_ref()
                    .zip(turn.as_ref())
                    .is_some_and(|(read, t)| !read.current(tx, state, &t.context, at))
                || !chat_current
                || (initiative && !state.initiative_valid(id, at))
                || state.subject.learning_version() != base.subject.learning_version()
                || state.subject.room_generation(&scope) != base.subject.room_generation(&scope)
                || !state.turn_visual_current(tx, &scope, id, model.visual_basis())?
                || state.subject.personality_version(&scope)
                    != base.subject.personality_version(&scope)
                || model.personality_basis() != basis.as_ref()
            {
                // Inference already happened. Retain its meter without accepting any output.
                let metered = turn
                    .and_then(|p| p.decision.model)
                    .filter(|_| state.event(id).is_some_and(|e| e.scope == scope));
                let changed = metered.is_some();
                if let Some(call) = metered {
                    state.subject.log(
                        at,
                        id,
                        crate::Stage::DiscardedModelCall(Box::new(call)),
                        vec![id.into()],
                    );
                }
                return Ok((false, changed));
            }
            editor::writable(tx, &scope, at)?;
            state.active()?;
            state.subject.check_time(at)?;
            let changes = state.subject.finish_turn(id, at, turn)?;
            state.attach_filters(id, model);
            state.apply_commitments(id, changes, at);
            state.start_reply_wait(id, at);
            state.attach_images(id, model.visual_basis());
            if let Some(read) = automatic.as_ref() {
                recall::record_auto(tx, state, id, read)?;
            }
            state.attach_tool(tx, id, tool_sources)?;
            turn_trace::record(tx, state, id, notes)?;
            if let Some(queued) = state.subject.outbox.get_mut(id) {
                queued.hook_generation = model.hook_generation().map(str::to_owned);
            }
            if let Some(queued) = state.subject.outbox.get(id) {
                if let Some((stage, evidence)) = state.subject.block_delivery(queued, at) {
                    state.subject.outbox.remove(id);
                    state.subject.log(at, id, stage, evidence);
                }
            }
            if state.trace().last().is_some_and(|t| {
                matches!(
                    t.stage,
                    crate::Stage::Decision {
                        choice: crate::Choice::Rest,
                        ..
                    }
                )
            }) {
                Self::move_life(tx, state, Lifecycle::Resting, at)?;
            }
            Ok((true, true))
        })?;
        if !accepted {
            return Err(StoreError::Stale);
        }
        Ok(())
    }
}
