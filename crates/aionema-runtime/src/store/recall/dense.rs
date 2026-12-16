//! Explicit text disclosure for one native partition and one recipient.
//! SQL holds source references and local vectors. Disclosure text is always
//! fetched from the current authorized ledger view, never from a stored job.
mod control;
mod index;
#[cfg(test)]
mod tests;
mod worker;

pub use control::{Action, Status};
pub use index::{Hit, current, search};
pub use worker::{Call, Query, Work};

use super::{eligible, partition};
use crate::store::{
    Ledger, Lifecycle, Result, Snapshot, StoreError, access::Mode, editor, visual::Sources,
};
use crate::{Clock, EventKind};
use aionema_life::Scope;
use aionema_memory::long_term::{
    Direction, MemoryRecord, Partition, Provenance, RecordRef, Status as RecordStatus,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS lm_dense_grants(
            generation INTEGER PRIMARY KEY AUTOINCREMENT, part TEXT UNIQUE NOT NULL,
            service TEXT NOT NULL, model TEXT NOT NULL, dimensions INTEGER NOT NULL,
            source_version INTEGER NOT NULL, boundary INTEGER NOT NULL,
            cap INTEGER NOT NULL, serial TEXT NOT NULL, epoch INTEGER NOT NULL DEFAULT 1,
            paused INTEGER NOT NULL DEFAULT 0, failed INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS lm_dense_rows(
            rid INTEGER PRIMARY KEY AUTOINCREMENT,
            generation INTEGER NOT NULL REFERENCES lm_dense_grants(generation) ON DELETE CASCADE,
            source TEXT NOT NULL, digest TEXT NOT NULL, historical INTEGER NOT NULL,
            phase TEXT NOT NULL CHECK(phase IN ('ready','sending','failed','staged','live')),
            ticket TEXT, vector BLOB, checksum TEXT, UNIQUE(generation,source));
         CREATE INDEX IF NOT EXISTS lm_dense_queue ON lm_dense_rows(generation,phase,historical,rid);
         CREATE TABLE IF NOT EXISTS lm_dense_chunks(
            generation INTEGER NOT NULL REFERENCES lm_dense_grants(generation) ON DELETE CASCADE,
            segment INTEGER NOT NULL, stamp TEXT NOT NULL, data BLOB NOT NULL,
            PRIMARY KEY(generation,segment));
         CREATE TABLE IF NOT EXISTS lm_dense_holds(
            generation INTEGER NOT NULL REFERENCES lm_dense_grants(generation) ON DELETE CASCADE,
            start INTEGER NOT NULL, stop INTEGER, PRIMARY KEY(generation,start));
         CREATE TABLE IF NOT EXISTS lm_dense_questions(
            generation INTEGER NOT NULL REFERENCES lm_dense_grants(generation) ON DELETE CASCADE,
            event TEXT NOT NULL, ticket TEXT NOT NULL, PRIMARY KEY(generation,event));
         CREATE TABLE IF NOT EXISTS lm_dense_meter(
            source TEXT NOT NULL, day INTEGER NOT NULL, spent INTEGER NOT NULL,
            PRIMARY KEY(source,day));"
    )?;
    Ok(())
}

/// Live grants and in-flight work never travel with an archive. Only the
/// anonymous daily counter survives grant changes and local restoration.
pub(super) fn clear(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM lm_dense_grants", [])?;
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Binding {
    pub service: String,
    pub model: String,
    pub dimensions: usize,
}

struct Grant {
    id: i64,
    part: String,
    binding: Binding,
    access: i64,
    boundary: i64,
    cap: u32,
    serial: String,
    epoch: i64,
    paused: bool,
    failed: bool,
}

impl Grant {
    fn read(db: &Connection, part: &str) -> Result<Option<Self>> {
        let grant = db
            .query_row(
                "SELECT generation,service,model,dimensions,source_version,boundary,cap,serial,
                    epoch,paused,failed FROM lm_dense_grants WHERE part=?1",
                [part],
                |r| {
                    Ok(Self {
                        id: r.get(0)?,
                        part: part.into(),
                        binding: Binding {
                            service: r.get(1)?,
                            model: r.get(2)?,
                            dimensions: r.get::<_, u32>(3)? as usize,
                        },
                        access: r.get(4)?,
                        boundary: r.get(5)?,
                        cap: r.get(6)?,
                        serial: r.get(7)?,
                        epoch: r.get(8)?,
                        paused: r.get(9)?,
                        failed: r.get(10)?,
                    })
                },
            )
            .optional()?;
        if grant.as_ref().is_some_and(|g| {
            g.id <= 0
                || g.epoch <= 0
                || g.boundary < 0
                || !(1..=16_384).contains(&g.binding.dimensions)
                || !(1..=10_000).contains(&g.cap)
                || g.binding.service.is_empty()
                || g.binding.model.trim().is_empty()
        }) {
            return Err(StoreError::Format);
        }
        Ok(grant)
    }

    fn check(
        &self,
        db: &Connection,
        state: &Snapshot,
        scope: &Scope,
        binding: &Binding,
        at: i64,
    ) -> Result<()> {
        if super::capacity::fault(db, &self.part, "dense")?.is_some()
            || super::capacity::fault(db, &self.part, "records")?.is_some()
            || self.paused
            || self.failed
            || self.binding != *binding
            || self.access != allowed(db, state, scope, at)?
        {
            return Err(StoreError::Stale);
        }
        Ok(())
    }
}

fn hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn allowed(db: &Connection, s: &Snapshot, scope: &Scope, at: i64) -> Result<i64> {
    let source = s.source_access(scope)?;
    if s.is_shadow()
        || s.lifecycle() != Lifecycle::Active
        || source.mode != Mode::Active
        || !scope.is_complete()
        || editor::locked(db, scope, at)?
    {
        return Err(StoreError::Stale);
    }
    s.check_time(at)?;
    Ok(source.version)
}

// A pause is a gap in consent. A later resume can continue previously
// approved jobs, but observations received during the gap require a preview.
fn hold(db: &Connection, generation: i64) -> Result<()> {
    db.execute(
        "INSERT INTO lm_dense_holds(generation,start)
         SELECT ?1,watermark FROM ledger_head WHERE singleton=1
         ON CONFLICT(generation,start) DO UPDATE SET stop=NULL",
        [generation],
    )?;
    Ok(())
}

fn recent_event(db: &Connection, g: &Grant, event: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM ledger_rows r WHERE r.kind='event'
         AND r.life=(SELECT life FROM ledger_head WHERE singleton=1)
         AND r.source=?1 AND r.position>?2
         AND NOT EXISTS(SELECT 1 FROM lm_dense_holds h WHERE h.generation=?3
                        AND r.position>h.start AND (h.stop IS NULL OR r.position<=h.stop)))",
        params![event, g.boundary, g.id],
        |r| r.get(0),
    )?)
}

struct Source {
    digest: String,
    text: String,
    recent: bool,
    sequence: u64,
}

// Every incoming citation must still resolve to a permitted text observation
// in precisely this room. Media, imports and confidential inputs stay local.
fn sources(
    db: &Connection,
    state: &Snapshot,
    part: &Partition,
    grant: &Grant,
    records: &[MemoryRecord],
) -> Result<BTreeMap<String, Source>> {
    let mut out = BTreeMap::new();
    let allowed = Sources::new(&state.subject);
    let reviewed = state
        .trace()
        .iter()
        .filter(|row| row.reviewed)
        .map(|row| row.event.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    'record: for r in records {
        if r.partition != *part
            || r.validate().is_err()
            || r.status != RecordStatus::Current
            || r.known.until.is_some()
            || matches!(
                r.provenance,
                Provenance::Inherited
                    | Provenance::Continued
                    | Provenance::VisualDescription
                    | Provenance::SubjectDecision
            )
        {
            continue;
        }
        let mut recent = r.parents.is_empty();
        for e in &r.evidence {
            let Some(event) = state.event(&e.event) else {
                continue 'record;
            };
            if !matches!(
                e.direction,
                Direction::Incoming
                    | Direction::Decision
                    | Direction::Delivery
                    | Direction::Revision
            ) || e.media_sha256.is_some()
                || event.scope != part.scope
                || !reviewed.contains(e.event.as_str())
                || !matches!(event.kind, EventKind::Message { media: None, .. })
                || !allowed.valid(event)
            {
                continue 'record;
            }
            recent &= recent_event(db, grant, &e.event)?
                && e.direction == Direction::Incoming
                && e.amendment.is_none();
        }
        let text = if r.title.trim().is_empty() {
            r.body.clone()
        } else {
            format!("{}\n{}", r.title, r.body)
        };
        if text.len() > 8192 {
            continue;
        }
        let digest = hash(serde_json::to_vec(&(
            &r.key,
            &text,
            &r.evidence,
            &r.parents,
        ))?);
        out.insert(
            serde_json::to_string(&r.key)?,
            Source {
                digest,
                text,
                recent,
                sequence: r.sequence,
            },
        );
    }
    Ok(out)
}

fn queued(db: &Connection, g: &Grant) -> Result<BTreeMap<String, (i64, String)>> {
    let mut stmt = db.prepare("SELECT source,rid,digest FROM lm_dense_rows WHERE generation=?1")?;
    Ok(stmt
        .query_map([g.id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<rusqlite::Result<_>>()?)
}

fn refresh(db: &Connection, g: &Grant, docs: &BTreeMap<String, Source>) -> Result<()> {
    let old = queued(db, g)?;
    for (key, (rid, digest)) in &old {
        if docs.get(key).is_none_or(|doc| &doc.digest != digest) {
            // Losing any unpublished historical member cancels the frozen
            // batch. A changed document must not inherit its earlier approval.
            db.execute(
                "DELETE FROM lm_dense_rows WHERE generation=?1 AND historical=1 AND phase<>'live'
                 AND EXISTS(SELECT 1 FROM lm_dense_rows WHERE rid=?2 AND historical=1 AND phase<>'live')",
                params![g.id,rid],
            )?;
            db.execute("DELETE FROM lm_dense_rows WHERE rid=?1", [rid])?;
            if super::capacity::exists(db, "lm_dense_chunks")? {
                db.execute(
                    "DELETE FROM lm_dense_chunks WHERE generation=?1 AND segment=?2",
                    params![g.id, rid / index::SIZE],
                )?;
            }
        }
    }
    if !g.paused && !g.failed {
        for (key, doc) in docs {
            if doc.recent && old.get(key).is_none_or(|(_, d)| d != &doc.digest) {
                db.execute(
                    "INSERT INTO lm_dense_rows(generation,source,digest,historical,phase)
                            VALUES(?1,?2,?3,0,'ready')",
                    params![g.id, key, doc.digest],
                )?;
            }
        }
    }
    Ok(())
}

/// Called inside the ledger write transaction, also on removal of the final
/// record. The current record list has already passed host-level eligibility.
pub(super) fn reconcile(
    db: &Connection,
    state: &Snapshot,
    part: &Partition,
    current: &[MemoryRecord],
    authorized: bool,
) -> Result<()> {
    let key = serde_json::to_string(part)?;
    let Some(grant) = Grant::read(db, &key)? else {
        return Ok(());
    };
    if !authorized
        || state.is_shadow()
        || partition(state, &part.scope) != *part
        || !state
            .source_access(&part.scope)
            .is_ok_and(|a| a.mode == Mode::Active && a.version == grant.access)
    {
        db.execute(
            "DELETE FROM lm_dense_grants WHERE generation=?1",
            [grant.id],
        )?;
        return Ok(());
    }
    let docs = sources(db, state, part, &grant, current)?;
    refresh(db, &grant, &docs)?;
    let mut stmt = db.prepare("SELECT event FROM lm_dense_questions WHERE generation=?1")?;
    let events = stmt
        .query_map([grant.id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let allowed = Sources::new(&state.subject);
    for id in events {
        if !state
            .event(&id)
            .is_some_and(|e| e.scope == part.scope && allowed.valid(e))
        {
            db.execute(
                "DELETE FROM lm_dense_questions WHERE generation=?1 AND event=?2",
                params![grant.id, id],
            )?;
        }
    }
    Ok(())
}

impl Ledger {
    /// Retire even a temporarily invalid binding so that reverting a settings
    /// edit cannot reactivate an earlier disclosure grant.
    pub fn retain_dense_binding(&mut self, current: Option<&Binding>) -> Result<()> {
        self.connection.execute(
            "DELETE FROM lm_dense_grants WHERE service IS NOT ?1",
            [current.map(|b| b.service.as_str())],
        )?;
        Ok(())
    }

    pub fn dense_enabled(&self, scope: &Scope) -> Result<bool> {
        let any: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM lm_dense_grants WHERE paused=0 AND failed=0)",
            [],
            |r| r.get(0),
        )?;
        if !any {
            return Ok(false);
        }
        let state = self.snapshot()?;
        let key = serde_json::to_string(&partition(&state, scope))?;
        Ok(Grant::read(&self.connection, &key)?.is_some_and(|g| !g.paused && !g.failed))
    }
}

pub(super) fn suspend_fault(db: &Connection, part: &str) -> Result<()> {
    if super::capacity::fault(db, part, "dense")?.is_some()
        && super::capacity::exists(db, "lm_dense_grants")?
    {
        // Preserve the approved recipient and all usage. A new approval or
        // explicit resume must be required before another external attempt.
        db.execute("UPDATE lm_dense_grants SET failed=1 WHERE part=?1", [part])?;
        if super::capacity::exists(db, "lm_dense_holds")? {
            db.execute("INSERT OR IGNORE INTO lm_dense_holds(generation,start)
                SELECT generation,watermark FROM lm_dense_grants,ledger_head WHERE part=?1
                AND NOT EXISTS(SELECT 1 FROM lm_dense_holds h WHERE h.generation=lm_dense_grants.generation AND h.stop IS NULL)",
                [part])?;
        }
    }
    Ok(())
}

pub(super) fn inspect_local(db: &Connection, part: &str) -> Result<()> {
    if let Some(g) = Grant::read(db, part)? {
        index::inspect(db, &g)?;
    }
    Ok(())
}

pub(super) fn recover_local(db: &Connection, part: &str, at: i64) -> Result<()> {
    if let Some(g) = Grant::read(db, part)? {
        index::repair(db, &g, at)?;
    }
    Ok(())
}
