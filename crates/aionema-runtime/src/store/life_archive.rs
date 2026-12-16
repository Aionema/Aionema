//! Data-only, same-LifeId continuation archives. Database schema and SQL come from this binary.
mod projections;
mod reflections;
mod snapshot;
mod tables;
#[cfg(test)]
mod tests;
mod validation;

use super::*;
use aionema_life::{Grant, Scope};
use std::collections::{BTreeMap, BTreeSet};

const VERSION: u16 = 1;
const WITH_PERSONALITY: u16 = 2;
const WITH_IDENTITY: u16 = 3;

fn archive_version(state: &Snapshot) -> u16 {
    if !state.identity.empty() {
        WITH_IDENTITY
    } else if state.subject.continuation.is_some() {
        WITH_PERSONALITY
    } else {
        VERSION
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveInfo {
    pub life: LifeId,
    pub name: String,
    pub revision: i64,
    pub committed_at: i64,
    pub lifecycle: Lifecycle,
    pub shadow: bool,
    pub scopes: Vec<Scope>,
    pub lineage: Option<archive::Lineage>,
    pub counts: BTreeMap<String, usize>,
    pub omissions: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeArchive {
    version: u16,
    wall_floor: i64,
    snapshot: Snapshot,
    records: tables::Records,
    exclusions: BTreeMap<String, usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreStatus {
    Restored,
    Advanced,
    AlreadyPresent,
    KeptLocal,
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS native_history(revision INTEGER PRIMARY KEY,state_hash TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS archive_restore_point(singleton INTEGER PRIMARY KEY CHECK(singleton=1),source_revision INTEGER NOT NULL,
            source_hash TEXT NOT NULL,baseline TEXT NOT NULL);")?;
    Ok(())
}
pub(super) fn anchor(tx: &Transaction<'_>, revision: i64, hash: &str) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO native_history VALUES(?1,?2)",
        params![revision, hash],
    )?;
    Ok(())
}
pub(super) fn retain_previous_anchor(tx: &Transaction<'_>, revision: i64) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM native_history WHERE revision=?1)",
        [revision],
        |r| r.get(0),
    )?;
    if !exists {
        anchor(tx, revision, &archive::digest(&Ledger::read(tx)?)?)?;
    }
    Ok(())
}

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(StoreError::Format) }
}

fn in_memory() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.pragma_update(None, "foreign_keys", true)?;
    Ok(db)
}

fn portable(s: &mut Snapshot, allowed: &[Grant]) {
    let filter = |grants: &mut Vec<Grant>| {
        grants.retain(|g| allowed.iter().any(|a| a.scope == g.scope));
        for g in grants {
            g.can_send &= g.scope.platform == "console"
                && allowed.iter().any(|a| a.scope == g.scope && a.can_send);
        }
    };
    let mut grants = s.grants().to_vec();
    filter(&mut grants);
    filter(&mut s.subject.birth.profile.grants);
    s.subject.grants = Some(grants);
    // Effective model selections and time-limited permissions are local capabilities.
    // Keep the model audit trail and explicit denials. Removing a prior allow must
    // not silently enable autonomous sharing for the same item on another host.
    if let Some(binding) = &mut s.subject.model_binding {
        binding.target = None;
    }
    s.replyer = None;
    s.subject.learner = None;
    s.subject.personality = None;
    s.subject.room_options.clear();
    s.initiative.portable();
    for permission in &mut s.subject.social.permissions {
        permission.allowed = false;
    }
    // A queued reply has never been handed to an adapter. Keep the cancellation
    // and its evidence without moving an unsent draft in the decision trace.
    let reviewed: BTreeSet<_> = s
        .trace()
        .iter()
        .filter(|row| {
            row.stage == crate::Stage::Observed
                && row.reviewed
                && s.subject.outbox.contains_key(&row.event)
        })
        .map(|row| row.event.clone())
        .collect();
    for row in &mut s.subject.trace {
        row.personality_version = None;
        row.learner = None;
        row.observed_learner = None;
        row.commitments = None;
        if s.subject.outbox.contains_key(&row.event)
            && matches!(&row.stage,crate::Stage::Decision{choice,..} if choice.message().is_some())
        {
            if reviewed.contains(&row.event) {
                if let crate::Stage::Decision { model_call, .. } = &mut row.stage {
                    row.cancelled_review = model_call.take();
                }
            }
            row.stage = crate::Stage::Cancelled;
            row.target = Default::default();
            row.offered_topics = None;
            row.plugin_image = None;
            row.topic = None;
        }
    }
    s.subject.pending.clear();
    s.subject.outbox.clear();
    if let Some(attention) = &mut s.attention {
        attention.clear_archive_work();
    }
    s.activity.lease_elapsed_ms = 0;
}

fn install(tx: &Transaction<'_>, archive: &NativeArchive) -> Result<()> {
    ledger_rows::install(tx, &archive.snapshot, archive.wall_floor)?;
    tables::install(tx, &archive.records)?;
    recall::synchronize(tx, &archive.snapshot, "restore", None)?;
    Ok(())
}

const OMITTED: &[(&str, &str)] = &[
    (
        "pending_actions",
        "Unsent actions, scheduled topics and process lease state",
    ),
    (
        "external_send_grants",
        "External sending grants, initiative permissions, active model bindings, temporary cross-room permits, platform media handles and account credentials",
    ),
    (
        "research_sessions",
        "Research sessions, branches, trials, editor grants, login tokens and model review sessions",
    ),
    (
        "unfinished_reflections",
        "Unfinished reflection jobs and worker tickets",
    ),
    (
        "excluded_sources",
        "Withdrawn observations and source records outside current read scopes, with their derivatives",
    ),
];
const OTHER_OMISSIONS: &[&str] = &[
    "Host settings, provider credentials, unreleased model assets and uncommitted process state",
    "Separate offline Ethos checkpoints, which are outside the native SQLite life ledger",
];

fn count_if_present(db: &Connection, name: &str, predicate: &str) -> Result<usize> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=?1 AND type='table')",
        [name],
        |r| r.get(0),
    )?;
    if exists {
        usize::try_from(db.query_row(
            &format!("SELECT count(*) FROM {name} {predicate}"),
            [],
            attention::unsigned_count,
        )?)
        .map_err(|_| StoreError::Format)
    } else {
        Ok(0)
    }
}

/// Immutable proof that this in-memory payload passed the native schema and linkage checks.
/// This is an integrity check, not an assertion about the file's author.
pub struct ValidatedArchive(NativeArchive);

impl ValidatedArchive {
    /// Install this verified payload without decoding or inspecting it again.
    pub fn restore(&self, path: impl AsRef<Path>) -> Result<RestoreStatus> {
        Ledger::restore_validated(path, &self.0)
    }
}

impl NativeArchive {
    /// v2 adds a dormant replay index. v3 preserves the identity journal and its debits.
    pub fn version(&self) -> u16 {
        self.version
    }

    /// Validate once, retaining ownership of the exact records covered by the summary.
    pub fn validated(self) -> Result<(ArchiveInfo, ValidatedArchive)> {
        let info = self.info()?;
        Ok((info, ValidatedArchive(self)))
    }

    // All other tables preserve insertion order. INTEGER PRIMARY KEY tables
    // are always read in key order and must round-trip to the same baseline.
    fn canonical_order(records: &tables::Records) -> bool {
        [
            "journal",
            "checkpoints",
            "native_history",
            "continuity_advances",
        ]
        .iter()
        .all(|name| {
            records[*name].windows(2).all(|pair| {
                matches!((&pair[0][0],&pair[1][0]),
                (tables::Cell::Integer(a),tables::Cell::Integer(b)) if a<b)
            })
        })
    }

    /// Verify the payload against a clean native schema before exposing manifest metadata.
    pub fn info(&self) -> Result<ArchiveInfo> {
        let expected = archive_version(&self.snapshot);
        require(
            self.version == expected
                && self.wall_floor >= self.snapshot.committed_at
                && self.exclusions.len() == OMITTED.len()
                && OMITTED
                    .iter()
                    .all(|(k, _)| self.exclusions.contains_key(*k)),
        )?;
        let mut db = in_memory()?;
        let tx = db.transaction()?;
        Ledger::initialize_schema(&tx)?;
        install(&tx, self)?;
        validation::verify(&tx, &self.snapshot)?;
        require(Self::canonical_order(&self.records))?;
        let lineage = tx
            .query_row("SELECT lineage FROM archive_origin", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let mut counts: BTreeMap<_, _> = self
            .records
            .iter()
            .map(|(k, v)| (k.clone(), v.len()))
            .collect();
        counts.insert("events".into(), self.snapshot.subject.events.len());
        if self.version == WITH_IDENTITY {
            counts.insert("identity_updates".into(), self.snapshot.identity.active());
        }
        if self.snapshot.subject.continuation.is_some() {
            counts.insert(
                "personality_rooms".into(),
                self.snapshot.pending_personality_rooms(),
            );
        }
        counts.insert("trace".into(), self.snapshot.trace().len());
        for (k, v) in &self.exclusions {
            counts.insert(format!("omitted_{k}"), *v);
        }
        Ok(ArchiveInfo {
            life: self.snapshot.birth().life_id,
            name: self.snapshot.birth().profile.name.clone(),
            revision: self.snapshot.revision(),
            committed_at: self.snapshot.committed_at,
            lifecycle: self.snapshot.lifecycle(),
            shadow: self.snapshot.is_shadow(),
            scopes: self
                .snapshot
                .grants()
                .iter()
                .map(|g| g.scope.clone())
                .collect(),
            lineage,
            counts,
            omissions: OMITTED
                .iter()
                .map(|(_, description)| description.to_string())
                .chain(OTHER_OMISSIONS.iter().map(|s| s.to_string()))
                .collect(),
        })
    }
}

impl Ledger {
    /// Capture one SQLite read snapshot. Privacy cleanup and capability removal use an isolated copy.
    pub fn export_life_archive(&self) -> Result<NativeArchive> {
        self.export_native(false)
    }

    /// Preserve eligible observation references for same-life reconstruction.
    /// Never export weights, active consent, model credentials or cached tensors.
    pub fn export_life_archive_with_personality(&self) -> Result<NativeArchive> {
        self.export_native(true)
    }

    fn export_native(&self, with_personality: bool) -> Result<NativeArchive> {
        let source = self.connection.unchecked_transaction()?;
        let mut state = Self::read(&source)?;
        let grants = state.grants().to_vec();
        let mut exclusions = BTreeMap::from([
            (
                "pending_actions".into(),
                state.subject.pending.len()
                    + state.subject.outbox.len()
                    + state.outstanding_topics(),
            ),
            (
                "external_send_grants".into(),
                grants
                    .iter()
                    .filter(|g| g.can_send && g.scope.platform != "console")
                    .count(),
            ),
            (
                "research_sessions".into(),
                count_if_present(&source, "research_sessions", "")?,
            ),
            (
                "unfinished_reflections".into(),
                count_if_present(&source, "reflections", "WHERE phase <> 'completed'")?,
            ),
            ("excluded_sources".into(), 0),
        ]);
        let source_anchor = archive::digest(&state)?;
        let wall_floor =
            source.query_row("SELECT wall_floor FROM life WHERE singleton=1", [], |r| {
                r.get(0)
            })?;
        require(wall_floor >= state.committed_at)?;
        let records = tables::capture(&source)?;
        source.commit()?;
        let mut db = in_memory()?;
        let tx = db.transaction()?;
        Ledger::initialize_schema(&tx)?;
        tables::install(&tx, &records)?;
        drop(records);
        anchor(&tx, state.revision, &source_anchor)?;
        // Preserve same-room confidential memories and their restrictions when continuing the same life.
        // An explicit withdrawal removes its source, derivatives, media and affected older checkpoints.
        let withdrawn: BTreeSet<_> = state
            .subject
            .events
            .values()
            .filter_map(|e| match &e.kind {
                crate::EventKind::Withdraw { question } => Some(question.as_str()),
                _ => None,
            })
            .collect();
        let mut blocked: Vec<(Scope, String)> = state
            .subject
            .events
            .values()
            .filter(|e| {
                state.subject.grant(&e.scope).is_none() || withdrawn.contains(e.id.as_str())
            })
            .map(|e| (e.scope.clone(), e.id.clone()))
            .collect();
        let mut stmt =
            tx.prepare("SELECT scope,event FROM archive_objects WHERE event IS NOT NULL")?;
        for entry in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (encoded, event) = entry?;
            let scope: Scope = serde_json::from_str(&encoded)?;
            if state.subject.grant(&scope).is_none() {
                blocked.push((scope, event));
            }
        }
        drop(stmt);
        let at = state.committed_at;
        let life = state.birth().life_id;
        for (scope, id) in blocked {
            if state.event(&id).is_some() || archive::review_source(&tx, &scope, &id)?.is_some() {
                let (_, changed) = governance::erase_in(&tx, &mut state, life, &scope, &id, at)?;
                if changed {
                    *exclusions
                        .get_mut("excluded_sources")
                        .expect("fixed counter") += 1;
                }
            }
        }
        if with_personality && !state.is_shadow() && state.lifecycle() != Lifecycle::Terminated {
            personality::continuation::capture(&mut state.subject, &grants);
        } else {
            state.subject.continuation = None;
        }
        portable(&mut state, &grants);
        state.portable_identity()?;
        visual::retire(&tx, &state, "erase_evidence", None)?;
        reflections::prune(&tx, &mut state)?;
        let references = validation::media_references(&state)?;
        let mut media = tx.prepare("SELECT scope,digest FROM chat_media")?;
        let orphans = media
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(media);
        for key in orphans {
            if !references.contains(&key) {
                tx.execute(
                    "DELETE FROM chat_media WHERE scope=?1 AND digest=?2",
                    params![key.0, key.1],
                )?;
            }
        }
        let mut stmt = tx.prepare("SELECT revision,snapshot FROM checkpoints ORDER BY revision")?;
        let checks = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (revision, json) in checks {
            let mut older = Self::decode(&json)?;
            anchor(&tx, revision, &archive::digest(&older)?)?;
            // A withdrawn or no-longer-readable historical source can occur only in this checkpoint.
            // Retire that entire historical revision rather than constructing a different past.
            if older
                .subject
                .events
                .values()
                .any(|e| state.subject.grant(&e.scope).is_none() || state.event(&e.id).is_none())
            {
                tx.execute("DELETE FROM checkpoints WHERE revision=?1", [revision])?;
                continue;
            }
            older.subject.continuation = None;
            portable(&mut older, &grants);
            older.portable_identity()?;
            reflections::prune(&tx, &mut older)?;
            tx.execute(
                "UPDATE checkpoints SET snapshot=?1 WHERE revision=?2",
                params![serde_json::to_string(&older)?, revision],
            )?;
        }
        validation::verify(&tx, &state)?;
        Ok(NativeArchive {
            version: archive_version(&state),
            wall_floor,
            snapshot: state,
            records: tables::capture(&tx)?,
            exclusions,
        })
    }

    /// Restore on an empty destination or fast-forward an unchanged previous file restoration.
    pub fn restore_life_archive(
        path: impl AsRef<Path>,
        archive: &NativeArchive,
    ) -> Result<RestoreStatus> {
        archive.info()?;
        Self::restore_validated(path, archive)
    }

    fn restore_validated(path: impl AsRef<Path>, archive: &NativeArchive) -> Result<RestoreStatus> {
        let mut db = Connection::open(&path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.pragma_update(None, "secure_delete", true)?;
        db.pragma_update(None, "trusted_schema", false)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let objects: i64 = tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
        let app: i32 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let schema: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let status = if objects == 0 && app == 0 && schema == 0 {
            Self::initialize_schema(&tx)?;
            RestoreStatus::Restored
        } else {
            if app != APPLICATION {
                return Err(StoreError::Occupied);
            }
            if (ledger_rows::LEGACY..SCHEMA_VERSION).contains(&schema) {
                Self::open_read_only(path)?;
                study::migrate_tx(&tx)?;
            } else if schema != SCHEMA_VERSION {
                return Err(StoreError::Format);
            }
            if !tables::native_schema(&tx)? {
                return Err(StoreError::Format);
            }
            let existing = Self::read(&tx)?;
            if existing.birth().life_id != archive.snapshot.birth().life_id {
                return Err(StoreError::Occupied);
            }
            if existing.revision > archive.snapshot.revision {
                return Ok(RestoreStatus::KeptLocal);
            }
            let marker:Option<(i64,String,String)>=tx.query_row("SELECT source_revision,source_hash,baseline FROM archive_restore_point WHERE singleton=1",[],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            let Some((revision, source_hash, baseline)) = marker else {
                return Ok(RestoreStatus::KeptLocal);
            };
            if existing.revision != revision || !quiescent(&tx)? {
                return Ok(RestoreStatus::KeptLocal);
            }
            let rows = tables::capture(&tx)?;
            let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
            if baseline != archive::digest(&(&existing, &rows, floor))? {
                return Ok(RestoreStatus::KeptLocal);
            }
            if existing.revision == archive.snapshot.revision {
                return Ok(
                    if existing == archive.snapshot
                        && rows == archive.records
                        && floor == archive.wall_floor
                    {
                        RestoreStatus::AlreadyPresent
                    } else {
                        RestoreStatus::KeptLocal
                    },
                );
            }
            if existing.lifecycle == Lifecycle::Terminated
                || !descends(archive, &rows, &existing, &source_hash)?
                || archive.wall_floor < floor
            {
                return Ok(RestoreStatus::KeptLocal);
            }
            diagnostics::clear(&tx)?;
            tables::clear(&tx)?;
            tx.execute("DELETE FROM archive_restore_point", [])?;
            RestoreStatus::Advanced
        };
        install(&tx, archive)?;
        let source_hash: String = tx.query_row(
            "SELECT state_hash FROM native_history WHERE revision=?1",
            [archive.snapshot.revision],
            |r| r.get(0),
        )?;
        let baseline = archive::digest(&(&archive.snapshot, &archive.records, archive.wall_floor))?;
        tx.execute(
            "INSERT INTO archive_restore_point VALUES(1,?1,?2,?3)",
            params![archive.snapshot.revision, source_hash, baseline],
        )?;
        tx.commit()?;
        Ok(status)
    }
}

fn quiescent(db: &Connection) -> Result<bool> {
    let busy:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM life WHERE generation<>0 OR holder IS NOT NULL OR expires IS NOT NULL)
        OR EXISTS(SELECT 1 FROM independent_lives) OR EXISTS(SELECT 1 FROM independent_history)
        OR EXISTS(SELECT 1 FROM personality_cache)
        OR EXISTS(SELECT 1 FROM personality_trials)
        OR EXISTS(SELECT 1 FROM plugin_command_state)
        OR EXISTS(SELECT 1 FROM plugin_command_calls)
        OR EXISTS(SELECT 1 FROM plugin_source_revocations)
        OR EXISTS(SELECT 1 FROM operator_turns)
        OR EXISTS(SELECT 1 FROM visual_access)
        OR EXISTS(SELECT 1 FROM visual_sources)
        OR EXISTS(SELECT 1 FROM visual_calls)
        OR EXISTS(SELECT 1 FROM visual_usage)
        OR EXISTS(SELECT 1 FROM visual_rebuild)
        OR EXISTS(SELECT 1 FROM visual_queue)
        OR EXISTS(SELECT 1 FROM image_access)
        OR EXISTS(SELECT 1 FROM image_embeddings)
        OR EXISTS(SELECT 1 FROM console_source_owners)
        OR EXISTS(SELECT 1 FROM maintenance_sessions)
        OR EXISTS(SELECT 1 FROM research_sessions) OR EXISTS(SELECT 1 FROM revoked_editor_logins)
        OR EXISTS(SELECT 1 FROM model_reviews)
        OR EXISTS(SELECT 1 FROM platform_media) OR EXISTS(SELECT 1 FROM reflections WHERE phase<>'completed' OR ticket IS NOT NULL)
        OR EXISTS(SELECT 1 FROM deliveries WHERE status=?1)",[serde_json::to_string(&DeliveryStatus::Uncertain)?],|r|r.get(0))?;
    Ok(!busy)
}

fn descends(
    archive: &NativeArchive,
    prior: &tables::Records,
    previous: &Snapshot,
    hash: &str,
) -> Result<bool> {
    use tables::Cell::{Integer, Text};
    let next = &archive.snapshot;
    let records = &archive.records;
    let erased: BTreeSet<_> = records["erased_sources"]
        .iter()
        .filter_map(|row| match &row[0] {
            Text(value) => Some(value.as_str()),
            _ => None,
        })
        .collect();
    if next.birth() != previous.birth()
        || next.shadow != previous.shadow
        || next.subject.gate != previous.subject.gate
        || !records["journal"].starts_with(&prior["journal"])
        || !records["native_history"].starts_with(&prior["native_history"])
        || !records["native_history"]
            .iter()
            .any(|r| r.as_slice() == [Integer(previous.revision), Text(hash.into())])
        || prior["erased_sources"]
            .iter()
            .any(|row| !matches!(&row[0],Text(value) if erased.contains(value.as_str())))
        || (!prior["archive_origin"].is_empty()
            && prior["archive_origin"] != records["archive_origin"])
        || prior["continuity_registration"] != records["continuity_registration"]
        || !records["continuity_advances"].starts_with(&prior["continuity_advances"])
        || !records["archive_batches"].starts_with(&prior["archive_batches"])
        || !records["archive_message_sources"].starts_with(&prior["archive_message_sources"])
    {
        return Ok(false);
    }
    // A surviving observation is immutable. A removed one needs an explicit
    // tombstone, including when a source recall purged several descendants.
    for (id, event) in &previous.subject.events {
        match next.event(id) {
            Some(current) if current == event => {
                if previous.subject.social.holds.contains_key(id)
                    && !next.subject.social.holds.contains_key(id)
                {
                    return Ok(false);
                }
            }
            None if erased.contains(archive::digest(&(&event.scope, id))?.as_str()) => {}
            _ => return Ok(false),
        }
    }
    let retired: BTreeSet<_> = records["archive_objects"]
        .iter()
        .filter_map(|row| match (&row[0], &row[3]) {
            (Text(key), Text(status)) if status == "erased" || status == "deleted" => {
                Some(key.as_str())
            }
            _ => None,
        })
        .collect();
    Ok(prior["archive_objects"].iter().all(|row| {
        !matches!((&row[0],&row[3]),(Text(key),Text(status))
        if (status=="erased" || status=="deleted") && !retired.contains(key.as_str()))
    }))
}
