//! Daily processing admits only new native messages while a host grant is
//! live. A separate, bounded rebuild can fill missing history. Neither grants
//! nor derivatives travel in portable archives. A research branch references
//! the exact local picture revisions admitted at its checkpoint.
use super::*;
use crate::{EventKind, Stage, dialogue::Transcript, provider::tasks::Picture};
use aionema_life::{Audience, Scope};
use std::collections::BTreeSet;

pub mod edits;
mod image_index;
mod lifecycle;
pub(super) use lifecycle::finish_turns;
pub mod rebuild;
mod search;
#[cfg(test)]
mod tests;
pub(super) use image_index::migrate as migrate_image_index;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct VisualItem {
    pub event: String,
    pub source_revision: i64,
    pub version: u64,
    pub scope: Scope,
    pub digest: String,
    pub at: i64,
    pub caption: String,
    pub picture: Picture,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity_milli: Option<u16>,
}

impl VisualItem {
    pub fn evidence(&self) -> crate::PictureEvidence {
        crate::PictureEvidence {
            event: self.event.clone(),
            source_revision: self.source_revision,
            version: self.version,
        }
    }

    /// Compare the underlying evidence regardless of how it was retrieved.
    pub fn same_observation(&self, other: &Self) -> bool {
        self.event == other.event
            && self.source_revision == other.source_revision
            && self.version == other.version
            && self.scope == other.scope
            && self.digest == other.digest
            && self.at == other.at
            && self.caption == other.caption
            && self.picture == other.picture
    }
}

#[derive(Serialize)]
pub struct VisualStats {
    pub pictures: usize,
    pub indexed: usize,
    pub image_indexed: usize,
    pub today: u32,
    pub failed: usize,
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS visual_access(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), life TEXT NOT NULL,
            generation TEXT UNIQUE NOT NULL, start_revision INTEGER NOT NULL,
            dimensions INTEGER CHECK(dimensions BETWEEN 1 AND 16384));
         CREATE TABLE IF NOT EXISTS visual_sources(
            event TEXT PRIMARY KEY, scope TEXT NOT NULL, revision INTEGER NOT NULL, at INTEGER NOT NULL,
            generation TEXT NOT NULL REFERENCES visual_access(generation) ON DELETE CASCADE,
            digest TEXT, picture TEXT, embedding BLOB,
            waiting_for TEXT REFERENCES visual_sources(event) ON DELETE SET NULL,
            CHECK(picture IS NULL OR digest IS NOT NULL),
            CHECK(embedding IS NULL OR picture IS NOT NULL),
            FOREIGN KEY(scope,digest) REFERENCES chat_media(scope,digest) ON DELETE CASCADE);
         CREATE INDEX IF NOT EXISTS visual_by_media ON visual_sources(scope,digest,revision);
         CREATE INDEX IF NOT EXISTS visual_waiters ON visual_sources(waiting_for) WHERE waiting_for IS NOT NULL;
         CREATE INDEX IF NOT EXISTS visual_by_room ON visual_sources(scope,revision) WHERE picture IS NOT NULL;
         CREATE TABLE IF NOT EXISTS visual_calls(
            event TEXT NOT NULL REFERENCES visual_sources(event) ON DELETE CASCADE,
            kind TEXT NOT NULL CHECK(kind IN ('describe','embed','query')),
            status TEXT NOT NULL CHECK(status IN ('pending','done','failed','cancelled')),
            PRIMARY KEY(event,kind));
         CREATE TABLE IF NOT EXISTS visual_usage(day INTEGER PRIMARY KEY, used INTEGER NOT NULL);",
    )?;
    Ok(())
}

// A room-wide scan should not walk all receipts and withdrawals per image.
// Build the reply lineage lazily only if an observation quotes the subject.
pub(in crate::store) struct Sources<'a> {
    subject: &'a Subject,
    withdrawn: BTreeSet<&'a str>,
    current: Option<&'a str>,
    accepted: std::cell::OnceCell<BTreeSet<&'a str>>,
    replies: std::cell::RefCell<std::collections::HashMap<Scope, BTreeSet<&'a str>>>,
}

impl<'a> Sources<'a> {
    pub(in crate::store) fn new(subject: &'a Subject) -> Self {
        Self {
            subject,
            withdrawn: subject
                .events
                .values()
                .filter_map(|e| match &e.kind {
                    EventKind::Withdraw { question } => Some(question.as_str()),
                    _ => None,
                })
                .collect(),
            replies: Default::default(),
            current: None,
            accepted: Default::default(),
        }
    }

    fn local_reply(&self, parent: &Event) -> bool {
        // Image observations and text replies must agree on which delivered
        // answers can be quoted, including after a recall or a correction.
        self.replies
            .borrow_mut()
            .entry(parent.scope.clone())
            .or_insert_with(|| {
                Transcript::new(self.subject, &parent.scope, None).quotable_answers()
            })
            .contains(parent.id.as_str())
    }

    // Also used during suspended platform recalls, when an active-life check
    // would incorrectly discard every other source.
    pub(in crate::store) fn valid(&self, e: &Event) -> bool {
        self.subject.grant(&e.scope).is_some_and(|g| g.can_send)
            && self.valid_lineage(e)
            && (!matches!(e.kind, EventKind::Message { media: Some(_), .. })
                || self.current == Some(e.id.as_str())
                || self.accepted(&e.id))
    }

    // Portable archives clear external sending grants. The receipt alone
    // authorizes neither a model request nor access to an observation.
    pub(in crate::store) fn valid_origin(&self, e: &Event) -> bool {
        matches!(e.kind, EventKind::Message { media: Some(_), .. })
            && self.subject.grant(&e.scope).is_some()
            && self.valid_lineage(e)
    }

    fn valid_lineage(&self, e: &Event) -> bool {
        let s = self.subject;
        if !personality::ordinary_message(e)
            || self.withdrawn.contains(e.id.as_str())
            || s.social.holds.contains_key(&e.id)
            || s.social.superseded.contains_key(&e.id)
            || !s.eligible_source(e, None)
        {
            return false;
        }
        // eligible_source has already checked ancestry, scope and cycles. A
        // correction can replace its own parent, unlike an unrelated stale quote.
        let mut cursor = e;
        while let EventKind::Message {
            reply_to: Some(link),
            ..
        } = &cursor.kind
        {
            let Some(parent) = link.event.as_deref().and_then(|id| s.event(id)) else {
                return false;
            };
            if !personality::ordinary_message(parent)
                || s.social
                    .superseded
                    .get(&parent.id)
                    .is_some_and(|id| id != &cursor.id)
                || (link.to_subject && !self.local_reply(parent))
            {
                return false;
            }
            cursor = parent;
        }
        true
    }
}

/// Propagate a repair through actual assistant inputs. A question and its
/// answer share an id, so an independent mention of the question is harmless.
fn invalidate_picture_outputs(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    scope: &Scope,
    event: &str,
) -> Result<()> {
    retire_stickers(tx, state, Some(event))?;
    let mut stale = BTreeSet::new();
    for row in &mut state.subject.trace {
        if matches!(row.stage, Stage::Decision { .. })
            && (row
                .picture_evidence
                .iter()
                .any(|source| source.event == event)
                || row
                    .reply_evidence
                    .iter()
                    .any(|id| stale.contains(id.as_str())))
        {
            row.outdated_picture = true;
            stale.insert(row.event.as_str());
        }
    }
    rebuild::picture_changed(tx, scope, event)?;
    // Retire any observations quoting a now-stale reply, including queued
    // candidates. The original source itself is still valid.
    retire(tx, state, "catalog_repair", Some(scope))
}

/// Run in the source transaction, before the next revision becomes visible.
pub(super) fn retire(
    tx: &Transaction<'_>,
    state: &Snapshot,
    operation: &str,
    room: Option<&Scope>,
) -> Result<()> {
    if state.lifecycle == Lifecycle::Terminated {
        tx.execute_batch("DELETE FROM visual_access; DELETE FROM visual_origins;")?;
        return Ok(());
    }
    let generation = tx
        .query_row("SELECT generation FROM visual_access", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    if state.lifecycle != Lifecycle::Active {
        tx.execute_batch(
            "UPDATE visual_calls SET status='cancelled' WHERE status='pending';
             UPDATE image_embeddings SET status='cancelled' WHERE status='pending';
             UPDATE visual_sources SET waiting_for=NULL WHERE waiting_for IS NOT NULL;",
        )?;
        rebuild::suspend(tx)?;
    }
    let subject = &state.subject;
    match operation {
        "chat_observe" | "observe" => {
            // Ingestion adds one observation, followed by zero or more scheduling
            // rows. Replay of a duplicate never reaches this commit hook.
            let row = state
                .trace()
                .iter()
                .rev()
                .find(|t| t.stage == Stage::Observed)
                .ok_or(StoreError::Format)?;
            let e = state.event(&row.event).ok_or(StoreError::Format)?;
            if let EventKind::Message { media, .. } = &e.kind {
                let daily = generation
                    .as_deref()
                    .is_some_and(|g| scope_permitted(g, &e.scope));
                if state.needs_plan(&e.id)
                    && subject.external_profile(&e.scope).is_some()
                    && (daily || media.is_some())
                    && state.allows_chat_hooks(&e.id)
                    && Sources::for_turn(state, &e.id, row.at).valid(e)
                {
                    if let Some(media) = media {
                        rebuild::admit(tx, e, media, state.revision + 1, row.at)?;
                    }
                    if daily {
                        tx.execute(
                            "INSERT INTO visual_sources(event,scope,revision,at,generation,digest)
                             SELECT ?1,?2,?3,?4,generation,?5 FROM visual_access
                             WHERE life=?6 AND start_revision<?3",
                            params![
                                e.id,
                                serde_json::to_string(&e.scope)?,
                                state.revision + 1,
                                row.at,
                                media.as_ref().map(|m| &m.digest),
                                state.birth().life_id.to_string()
                            ],
                        )?;
                    }
                }
                if !subject.social.holds.values().any(|id| id == &e.id)
                    && !subject.social.superseded.values().any(|id| id == &e.id)
                {
                    return Ok(());
                }
            } else if !matches!(
                e.kind,
                EventKind::Withdraw { .. }
                    | EventKind::Statement {
                        replaces: Some(_),
                        ..
                    }
            ) {
                return Ok(());
            }
        }
        "chat_recall"
        | "grant_chat_scope"
        | "erase_evidence"
        | "catalog_repair"
        | "knowledge_revocation"
        | "review_archive_entry"
        | "import_archive" => {}
        _ => return Ok(()),
    }
    let key = room.map(serde_json::to_string).transpose()?;
    let mut stmt = tx.prepare(
        "SELECT event FROM visual_sources WHERE ?1 IS NULL OR scope=?1
         UNION SELECT event FROM visual_origins WHERE ?1 IS NULL OR scope=?1",
    )?;
    let ids = stmt
        .query_map([key], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    let sources = Sources::new(subject);
    for id in ids {
        let retained = state.event(&id).is_some_and(|e| {
            sources.valid(e)
                || (lifecycle::preparing(state, e, state.committed_at)
                    && sources.valid_lineage(e)
                    && subject.grant(&e.scope).is_some_and(|g| g.can_send))
        });
        if !retained {
            if operation == "grant_chat_scope"
                || !sources.accepted(&id)
                || state.event(&id).is_none_or(|e| !sources.valid_origin(e))
            {
                tx.execute("DELETE FROM visual_origins WHERE event=?1", [&id])?;
            }
            tx.execute("DELETE FROM visual_sources WHERE event=?1", [id])?;
        }
    }
    rebuild::retire(tx, state)?;
    Ok(())
}

fn day(at: i64) -> i64 {
    at.div_euclid(86_400_000)
}

fn charge(tx: &Transaction<'_>, at: i64, limit: u32) -> Result<bool> {
    Ok(tx.execute(
        "INSERT INTO visual_usage VALUES(?1,1)
         ON CONFLICT(day) DO UPDATE SET used=used+1 WHERE used<?2",
        params![day(at), limit],
    )? == 1)
}

fn scope_permitted(generation: &str, scope: &Scope) -> bool {
    scope.is_complete() && (scope.audience == Audience::Group || !generation.starts_with("groups:"))
}

fn current(db: &Connection, s: &Snapshot, generation: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM visual_access
         WHERE generation=?1 AND life=?2 AND start_revision<=?3)",
        params![generation, s.birth().life_id.to_string(), s.revision],
        |r| r.get(0),
    )?)
}

pub(in crate::store) fn room_allowed(
    db: &Connection,
    s: &Snapshot,
    generation: &str,
    scope: &Scope,
    at: i64,
) -> Result<bool> {
    Ok(!s.is_shadow()
        && s.lifecycle == Lifecycle::Active
        && scope_permitted(generation, scope)
        && s.subject.grant(scope).is_some_and(|g| g.can_send)
        && current(db, s, generation)?
        && !editor::locked(db, scope, at)?)
}

/// Visit approved local pictures in a single read snapshot. Historical
/// rebuild consent never changes the boundary for external model access.
pub(in crate::store) fn visit_workspace(
    tx: &Transaction<'_>,
    state: &Snapshot,
    generation: &str,
    scope: &Scope,
    at: i64,
    mut visit: impl FnMut(VisualItem) -> Result<()>,
) -> Result<()> {
    if !room_allowed(tx, state, generation, scope, at)? {
        return Ok(());
    }
    let sources = Sources::new(&state.subject);
    let mut statement = tx.prepare(
        "SELECT event,digest,at,picture,revision,version FROM visual_sources
         WHERE generation=?1 AND scope=?2 AND picture IS NOT NULL AND revision<=?3",
    )?;
    let mut rows = statement.query(params![
        generation,
        serde_json::to_string(scope)?,
        state.revision
    ])?;
    while let Some(row) = rows.next()? {
        if let Some(item) = search::read_item(row, &sources, scope)? {
            if state.allows_chat_hooks(&item.event) {
                visit(item)?;
            }
        }
    }
    Ok(())
}

fn readable(
    db: &Connection,
    s: &Snapshot,
    generation: &str,
    scope: &Scope,
    id: &str,
    at: i64,
    local_history: bool,
) -> Result<bool> {
    let sources = if local_history {
        Sources::new(&s.subject)
    } else {
        Sources::for_turn(s, id, at)
    };
    if !room_allowed(db, s, generation, scope, at)?
        || !s.allows_chat_hooks(id)
        || !s.event(id).is_some_and(|e| {
            e.scope == *scope
                && sources.valid(e)
                && (sources.current.is_some() || sources.accepted(id))
        })
    {
        return Ok(false);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM visual_sources s JOIN visual_access a USING(generation)
         WHERE s.generation=?1 AND s.scope=?2 AND s.event=?3
         AND (?4 OR s.revision>a.start_revision))",
        params![generation, serde_json::to_string(scope)?, id, local_history],
        |r| r.get(0),
    )?)
}

// An explicit historical rebuild grants local lookup. It never advances
// the automatic disclosure boundary of either live service.
fn eligible(
    db: &Connection,
    s: &Snapshot,
    generation: &str,
    scope: &Scope,
    id: &str,
    at: i64,
) -> Result<bool> {
    readable(db, s, generation, scope, id, at, false)
}

/// Verify the original evidence again when accepting a decision or handing it off.
pub(super) fn basis_valid(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    basis: &crate::VisualBasis,
) -> Result<bool> {
    check_basis(db, s, scope, basis, Sources::new(&s.subject))
}

pub(in crate::store) fn turn_basis_valid(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    basis: &crate::VisualBasis,
    id: &str,
) -> Result<bool> {
    check_basis(
        db,
        s,
        scope,
        basis,
        Sources::for_turn(s, id, s.committed_at),
    )
}

fn check_basis(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    basis: &crate::VisualBasis,
    sources: Sources<'_>,
) -> Result<bool> {
    let generation = &basis.generation;
    let ids = &basis.sources;
    if ids.len() > 3 || !room_allowed(db, s, generation, scope, s.committed_at)? {
        return Ok(false);
    }
    if let Some(image_generation) = &basis.image_generation {
        if image_index::generation(db, generation)?.as_ref() != Some(image_generation) {
            return Ok(false);
        }
    }
    let room = serde_json::to_string(scope)?;
    for source in ids {
        let id = &source.event;
        let Some(event) = s
            .event(id)
            .filter(|e| e.scope == *scope && sources.valid(e))
        else {
            return Ok(false);
        };
        let EventKind::Message {
            media: Some(media), ..
        } = &event.kind
        else {
            return Ok(false);
        };
        let available: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM visual_sources WHERE event=?1 AND generation=?2
             AND scope=?3 AND digest=?4 AND picture IS NOT NULL AND revision=?5 AND version=?6)",
            params![
                id,
                generation,
                room,
                media.digest,
                source.source_revision,
                i64::try_from(source.version).map_err(|_| StoreError::Format)?
            ],
            |r| r.get(0),
        )?;
        if !available {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A visual proposal is traceable to a decision on its own picture. Never
/// retire a legacy caption-only proposal merely because the same bytes occur.
fn retire_stickers(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    event: Option<&str>,
) -> Result<bool> {
    let visual: BTreeSet<_> = state
        .trace()
        .iter()
        .filter(|row| {
            event.is_none_or(|id| id == row.event)
                && row
                    .picture_evidence
                    .iter()
                    .any(|picture| picture.event == row.event)
        })
        .map(|row| &row.event)
        .collect();
    let items: std::collections::BTreeMap<_, _> = state
        .subject
        .library
        .versions()
        .filter(|v| {
            v.kind == crate::LearnedKind::Sticker && v.evidence.iter().any(|id| visual.contains(id))
        })
        .map(|v| (v.id.clone(), v.scope.clone()))
        .collect();
    if items.is_empty() {
        return Ok(false);
    }
    let mut rooms = std::collections::HashSet::new();
    for (id, scope) in items {
        state.subject.library.retire_sticker(&scope, &id);
        editor::invalidate_catalog_item(tx, state, &scope, &id)?;
        rooms.insert(scope);
    }
    for scope in rooms {
        governance::purge_unreferenced_media(tx, state, &scope, &serde_json::to_string(&scope)?)?;
    }
    Ok(true)
}

impl Ledger {
    /// A generation is unique to one host grant and its verified task bindings.
    /// Rotation retires all prior claims and observations, including in-flight work.
    pub fn reset_visual(&mut self, generation: Option<&str>, clock: &impl Clock) -> Result<()> {
        self.transact(clock, "catalog_repair", generation.is_none(), |tx, s, _| {
            if let Some(key) = generation {
                if key.trim().is_empty() || key.len() > 128 {
                    return Err(Error::Scope.into());
                }
                s.active()?;
                if current(tx, s, key)? {
                    return Ok(((), false));
                }
            }
            let removed = tx.execute("DELETE FROM visual_access", [])? > 0;
            let changed = removed && retire_stickers(tx, s, None)?;
            if removed || generation.is_some() {
                diagnostics::invalidate(tx)?;
            }
            if let Some(key) = generation {
                tx.execute(
                    "INSERT INTO visual_access(singleton,life,generation,start_revision)
                     VALUES(1,?1,?2,?3)",
                    params![s.birth().life_id.to_string(), key, s.revision],
                )?;
            }
            Ok(((), changed))
        })
    }

    pub fn visual_stats(&self, generation: &str, clock: &impl Clock) -> Result<VisualStats> {
        Ok(self.connection.query_row(
            "SELECT count(picture),count(embedding),
             COALESCE((SELECT used FROM visual_usage WHERE day=?2),0),
             (SELECT count(*) FROM visual_calls c JOIN visual_sources s USING(event)
                 WHERE s.generation=?1 AND c.status='failed') +
             (SELECT count(*) FROM image_embeddings e JOIN image_access a USING(generation)
                 WHERE a.visual_generation=?1 AND e.status='failed'),
             (SELECT count(vector) FROM image_embeddings e JOIN image_access a USING(generation)
                 WHERE a.visual_generation=?1)
             FROM visual_sources WHERE generation=?1",
            params![generation, day(clock.now())],
            |r| {
                Ok(VisualStats {
                    pictures: r.get::<_, isize>(0)? as usize,
                    indexed: r.get::<_, isize>(1)? as usize,
                    today: r.get(2)?,
                    failed: r.get::<_, isize>(3)? as usize,
                    image_indexed: r.get::<_, isize>(4)? as usize,
                })
            },
        )?)
    }

    pub fn eligible_visual(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        eligible(&tx, &state, generation, scope, id, clock.now())
    }

    /// Atomically consume one request before any network access. The anonymous
    /// daily meter survives withdrawal, deletion and changes of service.
    pub fn claim_visual(
        &mut self,
        generation: &str,
        scope: &Scope,
        id: &str,
        kind: &str,
        limit: u32,
        clock: &impl Clock,
    ) -> Result<bool> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let s = Self::read(&tx)?;
        let at = clock.now();
        if limit == 0 || !eligible(&tx, &s, generation, scope, id, at)? {
            return Ok(false);
        }
        let event = s.event(id).ok_or(StoreError::Stale)?;
        let (media, picture, indexed): (bool, bool, bool) = tx.query_row(
            "SELECT digest IS NOT NULL,picture IS NOT NULL,embedding IS NOT NULL OR version>1
             FROM visual_sources WHERE event=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let permitted = match kind {
            "describe" => media && !picture,
            "embed" => picture && !indexed,
            "query" => {
                !event.text.trim().is_empty()
                    && search::can_recall(&s.subject, event)
                    && search::index_available(&tx, &s, generation, scope, Some(id))?
            }
            _ => false,
        };
        if !permitted
            || (kind != "query" && rebuild::reserved(&tx, id)?)
            || at < s.committed_at
            || tx.execute("UPDATE life SET wall_floor=?1 WHERE wall_floor<=?1", [at])? != 1
        {
            return Ok(false);
        }
        // A second worker may have claimed or completed the same image
        // between the caller's cache check and this transaction.
        if kind == "describe" && Self::reuse_in(&tx, &s, generation, scope, id, at)? {
            tx.commit()?;
            return Ok(false);
        }
        let claimed = tx.execute(
            "INSERT OR IGNORE INTO visual_calls VALUES(?1,?2,'pending')",
            params![id, kind],
        )?;
        if claimed != 1 {
            return Ok(false);
        }
        if !charge(&tx, at, limit)? {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn visual_failure(
        &mut self,
        generation: &str,
        id: &str,
        kind: &str,
        _clock: &impl Clock,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let failed = tx.execute(
            "UPDATE visual_calls SET status='failed' WHERE event=?1 AND kind=?2 AND status='pending'
             AND EXISTS(SELECT 1 FROM visual_sources WHERE generation=?3 AND event=?1)",
            params![id, kind, generation],
        )?;
        if kind == "describe" && failed == 1 {
            tx.execute(
                "UPDATE visual_sources SET waiting_for=NULL WHERE waiting_for=?1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Only completion of the query is retained. Its embedding is ephemeral.
    pub fn finish_visual_query(
        &mut self,
        generation: &str,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<()> {
        self.settle_visual(generation, scope, id, "query", clock)?
            .commit()?;
        Ok(())
    }

    pub fn record_picture(
        &mut self,
        generation: &str,
        scope: &Scope,
        id: &str,
        picture: Picture,
        clock: &impl Clock,
    ) -> Result<()> {
        picture.validate().map_err(|_| Error::InvalidEvent)?;
        let tx = self.settle_visual(generation, scope, id, "describe", clock)?;
        tx.execute(
            "UPDATE visual_sources SET picture=?1,waiting_for=NULL
             WHERE (event=?2 OR waiting_for=?2) AND scope=?3 AND generation=?4 AND picture IS NULL
             AND digest=(SELECT digest FROM visual_sources WHERE event=?2)",
            params![
                serde_json::to_string(&picture)?,
                id,
                serde_json::to_string(scope)?,
                generation
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The provider verifies the probe. Independently pin the vector length for
    /// this generation so even a same-scope query cannot mix dimensions.
    pub fn record_embedding(
        &mut self,
        generation: &str,
        scope: &Scope,
        id: &str,
        vector: &[f32],
        clock: &impl Clock,
    ) -> Result<()> {
        let bytes = search::encode(vector)?;
        let tx = self.settle_visual(generation, scope, id, "embed", clock)?;
        let pinned = tx.execute(
            "UPDATE visual_access SET dimensions=?1
             WHERE generation=?2 AND (dimensions IS NULL OR dimensions=?1)",
            params![vector.len() as i64, generation],
        )?;
        if pinned != 1 {
            return Err(StoreError::Stale);
        }
        tx.execute(
            "UPDATE visual_sources SET embedding=?1 WHERE event=?2",
            params![bytes, id],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn settle_visual(
        &mut self,
        generation: &str,
        scope: &Scope,
        id: &str,
        kind: &str,
        clock: &impl Clock,
    ) -> Result<Transaction<'_>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        state.check_time(at)?;
        if !eligible(&tx, &state, generation, scope, id, at)? {
            return Err(StoreError::Stale);
        }
        let settled = tx.execute(
            "UPDATE visual_calls SET status='done'
             WHERE event=?1 AND kind=?2 AND status='pending'",
            params![id, kind],
        )?;
        if settled != 1 {
            return Err(StoreError::Stale);
        }
        Ok(tx)
    }

    /// Reuse a completed observation or follow an already pending description.
    /// Only the image observation is independent of the sender and caption.
    /// A cached vector also covers the original caption, which must match exactly.
    pub fn reuse_picture(
        &mut self,
        generation: &str,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<bool> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let s = Self::read(&tx)?;
        let at = clock.now();
        if !eligible(&tx, &s, generation, scope, id, at)? || rebuild::reserved(&tx, id)? {
            return Ok(false);
        }
        let reused = Self::reuse_in(&tx, &s, generation, scope, id, at)?;
        tx.commit()?;
        Ok(reused)
    }

    fn reuse_in(
        tx: &Transaction<'_>,
        s: &Snapshot,
        generation: &str,
        scope: &Scope,
        id: &str,
        at: i64,
    ) -> Result<bool> {
        let Some(Event {
            kind: EventKind::Message {
                media: Some(media), ..
            },
            text,
            ..
        }) = s.event(id)
        else {
            return Ok(false);
        };
        let mut statement = tx.prepare(
            "SELECT event,picture,embedding FROM visual_sources s
             WHERE scope=?1 AND generation=?2 AND digest=?3 AND version=1
             AND ((picture IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM visual_sources c WHERE c.scope=?1 AND c.generation=?2
                 AND c.digest=?3 AND c.version>1)) OR EXISTS(
                 SELECT 1 FROM visual_calls c WHERE c.event=s.event
                 AND kind='describe' AND status='pending'))
             ORDER BY picture IS NOT NULL DESC,event=?4 DESC,revision DESC",
        )?;
        let mut rows = statement.query(params![
            serde_json::to_string(scope)?,
            generation,
            media.digest,
            id
        ])?;
        let history = Sources::new(&s.subject);
        while let Some(row) = rows.next()? {
            let source: String = row.get(0)?;
            if source == id {
                return Ok(true);
            }
            let other = s.event(&source).ok_or(StoreError::Stale)?;
            let picture: Option<String> = row.get(1)?;
            // Waiting for the *same* image-only service request preserves
            // concurrent deduplication. Never copy a different pending turn's
            // completed description or caption-derived vector.
            if other.scope != *scope
                || (picture.is_some() && !history.valid(other))
                || (picture.is_none()
                    && (!matches!(other.kind,EventKind::Message{deadline,..} if at<deadline)
                        || !Sources::for_turn(s, &source, at).valid(other)))
            {
                continue;
            }
            let embedding: Option<Vec<u8>> = row.get(2)?;
            let waiting = picture.is_none().then_some(&source);
            let copied = tx.execute(
                "UPDATE visual_sources SET picture=?1,embedding=?2,waiting_for=?4 WHERE event=?3 AND picture IS NULL
                 AND NOT EXISTS(SELECT 1 FROM visual_calls WHERE event=?3 AND kind='describe')",
                params![picture, embedding.filter(|_| other.text == *text), id, waiting],
            )?;
            return Ok(copied == 1);
        }
        Ok(false)
    }
}
