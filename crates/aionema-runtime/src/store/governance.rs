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

fn dependencies(subject: &mut Subject, id: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let scopes: Vec<_> = subject.grants().iter().map(|g| g.scope.clone()).collect();
    let mut roots = BTreeSet::from([id.to_owned()]);
    let mut tainted = roots.clone();
    loop {
        let before = (roots.len(), tainted.len());
        for key in roots.clone() {
            if let Some(scope) = subject.event(&key).map(|e| e.scope.clone()) {
                roots.extend(subject.memory.erase_lineage(&scope, &key));
            }
        }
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
            if refers || subject.social.dependent_control(&event.id, &roots) {
                roots.insert(event.id.clone());
            }
        }
        for scope in &scopes {
            for source in subject.library.erase_derived(scope, &tainted) {
                if subject
                    .event(&source)
                    .is_some_and(|e| matches!(e.kind, EventKind::ResearchRevision { .. }))
                {
                    roots.insert(source);
                }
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
    let mut query = tx.prepare("SELECT revision,snapshot FROM checkpoints")?;
    let records = query.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut affected = Vec::new();
    for row in records {
        let (revision, json) = row?;
        let snapshot = Ledger::decode(&json)?;
        if roots.iter().any(|id| snapshot.event(id).is_some()) {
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
    let mut r = Erasure {
        already_erased: false,
        removed_observations: 0,
        removed_checkpoints: 0,
        removed_reflections: 0,
        removed_research_sessions: 0,
        removed_media: 0,
        wal_truncated: false,
        external_backups: "unverified",
    };
    if erased(tx, scope, id)? {
        r.already_erased = true;
        return Ok((r, false));
    }
    if !archive_root && !s.event(id).is_some_and(|e| e.scope == *scope) {
        return Err(StoreError::Research("unknown evidence in this scope"));
    }
    let sessions_before = tx.query_row(
        "SELECT count(*) FROM research_sessions",
        [],
        attention::unsigned_count,
    )?;
    let (roots, tainted) = dependencies(&mut s.subject, id);
    s.forget_commitments(&tainted);
    let mut affected_scopes = vec![scope.clone()];
    for event in tainted.iter().filter_map(|id| s.event(id)) {
        if !affected_scopes.contains(&event.scope) {
            affected_scopes.push(event.scope.clone());
        }
    }
    s.subject
        .extracts
        .retain(|v| !tainted.iter().any(|id| v.depends_on(id)));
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
    for key in &roots {
        let event_scope = if archive_root && key == id {
            scope
        } else {
            &s.event(key).ok_or(Error::InvalidEvent)?.scope
        };
        tx.execute(
            "INSERT OR IGNORE INTO erased_sources VALUES(?1,?2)",
            params![fingerprint(event_scope, key)?, at],
        )?;
        tx.execute(
            "DELETE FROM console_source_owners WHERE fingerprint=?1",
            [fingerprint(event_scope, key)?],
        )?;
        tx.execute("DELETE FROM platform_ingress WHERE event=?1", [key])?;
        super::archive::forget(tx, key)?;
        r.removed_observations += usize::from(s.subject.events.remove(key).is_some());
    }
    for sc in &affected_scopes {
        r.removed_media += purge_unreferenced_media(tx, s, sc, &serde_json::to_string(sc)?)?;
    }
    for key in &tainted {
        tx.execute("DELETE FROM deliveries WHERE question=?1", [key])?;
        tx.execute("DELETE FROM plugin_command_calls WHERE event=?1", [key])?;
        tx.execute("DELETE FROM operator_turns WHERE event=?1", [key])?;
        study::invalidate(tx, key)?;
        r.removed_reflections += tx.execute(
            "DELETE FROM reflections WHERE EXISTS(SELECT 1 FROM json_each(reflections.basis) WHERE value=?1)",
            [key],
        )?;
    }
    r.removed_checkpoints = purge_checkpoints(tx, &roots)?;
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
    Ok((r, true))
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
