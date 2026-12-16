//! Evidence-scoped erasure. Tombstones fence retries while external copies
//! remain the responsibility of their respective storage owners.
use super::*;
use crate::{EventKind, Stage};
use aionema_life::Scope;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn fingerprint(scope: &Scope, id: &str) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(scope, id))?)
    ))
}
pub(super) fn erased(db: &Connection, scope: &Scope, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM erased_sources WHERE fingerprint=?1)",
        [fingerprint(scope, id)?],
        |row| row.get(0),
    )?)
}

#[derive(Clone, Debug, Serialize)]
pub struct Erasure {
    pub already_erased: bool,
    pub removed_observations: usize,
    pub removed_checkpoints: usize,
    pub removed_reflections: usize,
    pub removed_research_sessions: usize,
    pub removed_media: usize,
    pub wal_truncated: bool,
    pub external_backups: &'static str,
}

fn dependencies(
    subject: &mut Subject,
    mut roots: BTreeSet<String>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut tainted = roots.clone();
    loop {
        let before = (roots.len(), tainted.len());
        roots.extend(subject.memory.erase_sources(&roots));
        subject.social.extend_control_roots(&mut roots);
        tainted.extend(roots.iter().cloned());
        for row in subject.trace() {
            if row.stage == Stage::Observed
                && row
                    .evidence
                    .iter()
                    .skip(1)
                    .any(|source| tainted.contains(source))
                && subject
                    .event(&row.event)
                    .is_some_and(|e| matches!(e.kind, EventKind::ResearchRevision { .. }))
            {
                roots.insert(row.event.clone());
            }
            if (matches!(row.stage, Stage::Decision { .. }) || row.cancelled_review.is_some())
                && row
                    .evidence
                    .iter()
                    .chain(&row.preference_sources)
                    .any(|id| tainted.contains(id))
            {
                tainted.insert(row.event.clone());
            }
        }
        for event in subject.events.values() {
            let refers = match &event.kind {
                EventKind::Initiative { anchor, .. } => {
                    roots.contains(anchor) || tainted.contains(&event.id)
                }
                EventKind::Inherited { parents, .. } | EventKind::Continued { parents, .. } => {
                    parents.iter().any(|id| tainted.contains(id))
                }
                EventKind::Message {
                    reply_to: Some(link),
                    ..
                } => link.event.as_ref().is_some_and(|id| {
                    roots.contains(id) || (link.to_subject && tainted.contains(id))
                }),
                EventKind::FollowUp { question }
                | EventKind::Answer { question }
                | EventKind::Withdraw { question } => roots.contains(question),
                _ => false,
            };
            if refers {
                roots.insert(event.id.clone());
            }
        }
        // A surviving earlier version must not regain its old raw text
        // when a correction disappears. Independently retained messages
        // that only lost a derived decision keep the ordinary local view.
        let covered: BTreeSet<_> = subject
            .library
            .versions()
            .filter(|item| {
                matches!(
                    item.kind,
                    crate::LearnedKind::Person | crate::LearnedKind::Memory
                )
            })
            .flat_map(|item| item.evidence.iter().cloned())
            .filter(|id| !tainted.contains(id))
            .collect();
        let removed = subject.library.erase_sources(&tainted);
        subject.mark_retired_sources(&removed.intersection(&covered).cloned().collect());
        for source in removed {
            if subject
                .event(&source)
                .is_some_and(|e| matches!(e.kind, EventKind::ResearchRevision { .. }))
            {
                roots.insert(source);
            }
        }
        if before == (roots.len(), tainted.len()) {
            return (roots, tainted);
        }
    }
}

pub(super) fn purge_unreferenced_media(
    tx: &Transaction<'_>,
    state: &Snapshot,
    scope: &Scope,
    encoded: &str,
) -> Result<usize> {
    let mut keep = state.subject.library.media_digests(scope);
    keep.extend(
        state
            .subject
            .output_images()
            .filter(|(room, _)| *room == scope)
            .map(|(_, m)| m.digest.clone()),
    );
    for e in state
        .subject
        .events
        .values()
        .filter(|e| e.scope == *scope && !state.subject.withdrawn(&e.id))
    {
        if let EventKind::Message { media: Some(m), .. } = &e.kind {
            keep.insert(m.digest.clone());
        }
    }
    let mut stmt = tx.prepare("SELECT digest FROM chat_media WHERE scope=?1")?;
    let digests = stmt
        .query_map([encoded], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut removed = 0;
    for digest in digests.into_iter().filter(|d| !keep.contains(d)) {
        removed += tx.execute(
            "DELETE FROM chat_media WHERE scope=?1 AND digest=?2",
            params![encoded, digest],
        )?;
    }
    Ok(removed)
}

pub(super) fn purge_checkpoints(tx: &Transaction<'_>, roots: &BTreeSet<String>) -> Result<usize> {
    purge_snapshots(tx, roots, None)
}

fn purge_snapshots(
    tx: &Transaction<'_>,
    roots: &BTreeSet<String>,
    deleted: Option<&Scope>,
) -> Result<usize> {
    let mut query = tx.prepare("SELECT revision,snapshot FROM checkpoints")?;
    let records = query.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut affected = Vec::new();
    for row in records {
        let (revision, json) = row?;
        let snapshot = Ledger::decode(&json)?;
        if roots.iter().any(|id| snapshot.event(id).is_some())
            || deleted.is_some_and(|scope| snapshot.room_settings(scope).is_some())
        {
            affected.push(revision);
        }
    }
    drop(query);
    for revision in &affected {
        tx.execute(
            "DELETE FROM research_sessions WHERE json_extract(spec,'$.checkpoint')=?1",
            [revision],
        )?;
        tx.execute("DELETE FROM checkpoints WHERE revision=?1", [revision])?;
    }
    Ok(affected.len())
}

pub(super) fn erase_in(
    tx: &Transaction<'_>,
    s: &mut Snapshot,
    expected: LifeId,
    scope: &Scope,
    id: &str,
    at: i64,
) -> Result<(Erasure, bool)> {
    let raw = super::archive::review_source(tx, scope, id)?;
    erase_native(
        tx,
        s,
        expected,
        scope,
        raw.as_deref().unwrap_or(id),
        at,
        raw.is_some(),
    )
}

/// Review revocation removes a projection's entire dependency tree while retaining
/// its raw source. Explicit erasure can additionally start at the archive-only root.
pub(super) fn erase_native(
    tx: &Transaction<'_>,
    s: &mut Snapshot,
    expected: LifeId,
    scope: &Scope,
    id: &str,
    at: i64,
    archive_root: bool,
) -> Result<(Erasure, bool)> {
    if s.birth().life_id != expected {
        return Err(Error::Scope.into());
    }
    if erased(tx, scope, id)? {
        return Ok((empty_report(true), false));
    }
    if !archive_root && !s.event(id).is_some_and(|e| e.scope == *scope) {
        return Err(StoreError::Research("unknown evidence in this scope"));
    }
    let raw = archive_root.then(|| id.to_owned()).into_iter().collect();
    let report = erase_set(
        tx,
        s,
        scope,
        BTreeSet::from([id.to_owned()]),
        &raw,
        at,
        Erase::Evidence,
    )?;
    Ok((report, true))
}

fn empty_report(already_erased: bool) -> Erasure {
    Erasure {
        already_erased,
        removed_observations: 0,
        removed_checkpoints: 0,
        removed_reflections: 0,
        removed_research_sessions: 0,
        removed_media: 0,
        wal_truncated: false,
        external_backups: "unverified",
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Erase {
    Evidence,
    Clear,
    Delete,
}

/// Expand a set of verified roots once. Only archive-only rows may lack
/// native events. The caller collects those ids from the exact scope.
pub(super) fn erase_set(
    tx: &Transaction<'_>,
    s: &mut Snapshot,
    scope: &Scope,
    seeds: BTreeSet<String>,
    archive_only: &BTreeSet<String>,
    at: i64,
    cleanup: Erase,
) -> Result<Erasure> {
    let mut r = empty_report(false);
    let sessions_before = tx.query_row(
        "SELECT count(*) FROM research_sessions",
        [],
        attention::unsigned_count,
    )?;
    let (roots, tainted) = dependencies(&mut s.subject, seeds);
    s.forget_commitments(&tainted);
    let mut affected_scopes = vec![scope.clone()];
    for event in tainted.iter().filter_map(|id| s.event(id)) {
        if !affected_scopes.contains(&event.scope) {
            affected_scopes.push(event.scope.clone());
        }
    }
    s.subject.extracts.retain(|v| {
        !v.sources
            .iter()
            .flat_map(|source| &source.evidence)
            .any(|id| tainted.contains(id))
    });
    // A surviving inbound message can lose its derived decision and all
    // semantic labels without regaining permission to be read. In particular,
    // a confidentiality request is a restriction on retained text.
    for row in &mut s.subject.trace {
        if row.stage == Stage::Observed && tainted.contains(&row.event) {
            row.personality_version = None;
            row.meaning = None;
            row.reviewed = false;
            row.preference = None;
        }
    }
    s.subject.social.erase_dependencies(&roots, &tainted);
    if s.subject
        .persona
        .as_ref()
        .is_some_and(|(source, _)| tainted.contains(source))
    {
        s.subject.persona = None;
        // An edited import can retain the original wording or its initial state.
        s.subject.profile = None;
        for row in &mut s.subject.trace {
            row.preference = None;
        }
    }
    for sc in &affected_scopes {
        s.subject.character.erase(sc, &tainted);
        s.subject.motivation.erase(sc, &tainted);
    }
    s.subject.pending.retain(|key| !tainted.contains(key));
    s.subject.outbox.retain(|key, q| {
        !tainted.contains(key)
            && !q
                .evidence
                .iter()
                .chain(q.expected_evidence.iter().flatten())
                .any(|id| tainted.contains(id))
    });
    s.subject.trace.retain(|row| {
        !roots.contains(&row.event)
            && (row.stage == Stage::Observed
                || (!tainted.contains(&row.event)
                    && !row.evidence.iter().any(|id| tainted.contains(id))))
    });
    let mut fence = tx.prepare("INSERT OR IGNORE INTO erased_sources VALUES(?1,?2)")?;
    let mut forget_owner = tx.prepare("DELETE FROM console_source_owners WHERE fingerprint=?1")?;
    for key in &roots {
        let event_scope = if archive_only.contains(key) {
            scope
        } else {
            &s.event(key).ok_or(Error::InvalidEvent)?.scope
        };
        let hash = fingerprint(event_scope, key)?;
        fence.execute(params![hash, at])?;
        forget_owner.execute([hash])?;
        r.removed_observations += usize::from(s.subject.events.remove(key).is_some());
    }
    let encoded = serde_json::to_string(&roots)?;
    tx.execute(
        "DELETE FROM platform_ingress WHERE event IN (SELECT value FROM json_each(?1))",
        [&encoded],
    )?;
    super::archive::forget(tx, &encoded)?;
    for sc in &affected_scopes {
        r.removed_media += purge_unreferenced_media(tx, s, sc, &serde_json::to_string(sc)?)?;
    }
    let affected = serde_json::to_string(&tainted)?;
    tx.execute(
        "DELETE FROM deliveries WHERE question IN (SELECT value FROM json_each(?1))",
        [&affected],
    )?;
    tx.execute(
        "DELETE FROM plugin_command_calls WHERE event IN (SELECT value FROM json_each(?1))",
        [&affected],
    )?;
    tx.execute(
        "DELETE FROM operator_turns WHERE event IN (SELECT value FROM json_each(?1))",
        [&affected],
    )?;
    // Scan each materialized dependency list once even when the scope has
    // thousands of inputs. Room-scoped jobs can also have an empty basis.
    let room = (cleanup != Erase::Evidence)
        .then(|| serde_json::to_string(scope))
        .transpose()?;
    tx.execute(
        "DELETE FROM research_sessions WHERE json_extract(spec,'$.scope')=?2 OR EXISTS
         (SELECT 1 FROM json_each(research_sessions.basis) WHERE value IN (SELECT value FROM json_each(?1)))",
        params![affected, room],
    )?;
    r.removed_reflections = tx.execute(
        "DELETE FROM reflections WHERE scope=?2 OR EXISTS
         (SELECT 1 FROM json_each(reflections.basis) WHERE value IN (SELECT value FROM json_each(?1)))",
        params![affected, room],
    )?;
    r.removed_checkpoints =
        purge_snapshots(tx, &roots, (cleanup == Erase::Delete).then_some(scope))?;
    let sessions_after = tx.query_row(
        "SELECT count(*) FROM research_sessions",
        [],
        attention::unsigned_count,
    )?;
    r.removed_research_sessions = (sessions_before - sessions_after) as usize;
    if let Some(a) = &mut s.attention {
        a.forget_hot(&tainted);
        a.remeasure(&s.subject, tx)?;
    }
    Ok(r)
}

impl Ledger {
    pub fn erase_evidence(
        &mut self,
        expected: LifeId,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<Erasure> {
        let mut report = self.transact(clock, "erase_evidence", true, |tx, s, at| {
            erase_in(tx, s, expected, scope, id, at)
        })?;
        let busy: i64 = self
            .connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        report.wal_truncated = busy == 0;
        Ok(report)
    }
}
