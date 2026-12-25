//! Offline evidence intake. A reviewed batch can add attributed records; only a staged birth may adopt a persona.
mod history;
pub use history::{ArchiveAttachment, ArchiveEntry};
mod originals;
pub use originals::validate_original;
pub(super) use originals::{ORIGINAL_ONLY, original_only};

mod review;
mod semantics;
pub use review::{
    ArchiveReview, ArchiveReviewDetail, ReviewAction, ReviewChange, ReviewEntry, ReviewStatus,
};
pub(super) use review::{migrate_reviews, review_source, source_fingerprints, validate_message};
pub use semantics::{
    ArchiveLink, ArchiveProjection, ArchiveValue, semantic_links, semantic_projection,
};

use super::*;
use crate::{EVENT_VERSION, EventKind, Stage};
use aionema_life::Scope;
use aionema_memory::{
    archive::{Material, Placed, Status},
    learning::{Basis, Kind, LanguageUse, Learned, MediaRef},
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityMode {
    Birth,
    Continue,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Lineage {
    pub mode: IdentityMode,
    pub source: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Batch {
    pub namespace: String,
    pub sources: Vec<String>,
    pub items: Vec<Placed>,
    pub genesis: Option<String>,
    pub lineage: Option<Lineage>,
    /// Includes the explicit mapping and the selection, including quarantined results.
    pub selection: String,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Add,
    Archive,
    Duplicate,
    Retire,
    Tombstone,
    Erased,
    Conflict,
    MissingEvidence,
}
impl Decision {
    fn adds(self) -> bool {
        matches!(self, Self::Add | Self::Archive | Self::Retire)
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ItemResult {
    pub key: String,
    pub category: String,
    pub scope: Scope,
    pub event: Option<String>,
    pub decision: Decision,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Impact {
    pub life: LifeId,
    pub receipt: String,
    pub batch_sha256: String,
    pub results: Vec<ItemResult>,
    pub replayed: bool,
}
#[derive(Debug, Serialize)]
pub struct Archived {
    pub event: String,
    pub namespace: String,
    pub archive_sha256: Vec<String>,
    pub material: Material,
    pub mapped_actor: Option<String>,
}
struct Seen {
    scope: String,
    hash: String,
    status: String,
    event: Option<String>,
}
fn bad(m: &'static str) -> StoreError {
    StoreError::Research(m)
}
pub fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn digest(value: &impl Serialize) -> Result<String> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, value)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn key(namespace: &str, id: &str) -> Result<String> {
    digest(&(namespace, id))
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|v| v.is_ascii_hexdigit())
}
pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS archive_objects(key_hash TEXT PRIMARY KEY,scope TEXT NOT NULL,digest TEXT NOT NULL,
        status TEXT NOT NULL,event TEXT UNIQUE,record TEXT,namespace TEXT,files TEXT);
        CREATE TABLE IF NOT EXISTS archive_batches(receipt TEXT PRIMARY KEY,batch_hash TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS archive_origin(singleton INTEGER PRIMARY KEY CHECK(singleton=1),lineage TEXT NOT NULL);")?;
    Ok(())
}
pub(super) fn forget(tx: &Transaction<'_>, events_json: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM archive_reviews WHERE event IN (SELECT value FROM json_each(?1))",
        [events_json],
    )?;
    tx.execute("UPDATE archive_objects SET scope='',digest='',status='erased',event=NULL,record=NULL,namespace=NULL,files=NULL
                WHERE event IN (SELECT value FROM json_each(?1))",[events_json])?;
    Ok(())
}
fn seen(db: &Connection, schema: bool, ns: &str, id: &str) -> Result<Option<Seen>> {
    if !schema {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT scope,digest,status,event FROM archive_objects WHERE key_hash=?1",
            [key(ns, id)?],
            |r| {
                Ok(Seen {
                    scope: r.get(0)?,
                    hash: r.get(1)?,
                    status: r.get(2)?,
                    event: r.get(3)?,
                })
            },
        )
        .optional()?)
}
fn semantic_status(s: Status) -> &'static str {
    match s {
        Status::Active => "active",
        Status::Protected => "protected",
        Status::Frozen => "frozen",
        Status::Inactive => "inactive",
        Status::Deleted => "deleted",
        Status::PendingReview => "pending_review",
    }
}
fn usable(s: &str) -> bool {
    matches!(s, "active" | "protected")
}
fn check_batch(s: &Snapshot, b: &Batch) -> Result<()> {
    if b.namespace.trim().is_empty()
        || b.namespace.len() > 160
        || b.sources.is_empty()
        || b.sources.iter().any(|s| !valid_hash(s))
        || !valid_hash(&b.selection)
    {
        return Err(bad("invalid archive identity or review fingerprint"));
    }
    if !matches!(
        s.lifecycle(),
        Lifecycle::Staged | Lifecycle::Active | Lifecycle::Suspended
    ) {
        return Err(StoreError::Inactive);
    }
    if b.genesis.is_some()
        != b.lineage
            .as_ref()
            .is_some_and(|l| l.mode == IdentityMode::Birth)
    {
        return Err(bad("a birth prior requires an explicit identity origin"));
    }
    let all: BTreeSet<_> = b.items.iter().map(|r| &r.item.key).collect();
    let mut keys = BTreeSet::new();
    let mut checked = std::collections::HashSet::new();
    for row in &b.items {
        let v = &row.item;
        review::validate_message(v)?;
        original_only(v)?;
        if checked.insert(&row.scope)
            && (s.subject.grant(&row.scope).is_none() || s.room_deleted(&row.scope))
        {
            return Err(Error::Scope.into());
        }
        if v.key.is_empty()
            || v.key.len() > 2048
            || !keys.insert(&v.key)
            || v.category.is_empty()
            || v.category.len() > 96
            || v.parents
                .iter()
                .any(|p| p == &v.key || (all.contains(p) && !keys.contains(p)))
            || v.parents.iter().collect::<BTreeSet<_>>().len() != v.parents.len()
            || row
                .mapped_actor
                .as_ref()
                .is_some_and(|s| s.trim().is_empty())
            || v.persona.is_some() && (v.projection.is_some() || v.image.is_some())
        {
            return Err(bad("invalid or duplicate source object"));
        }
        if v.image.as_ref().is_some_and(|h| !valid_hash(h))
            || v.persona.as_ref().is_some_and(|p| {
                p.name.trim().is_empty()
                    || p.probability
                        .as_f64()
                        .is_none_or(|n| !(0.0..=1.0).contains(&n))
            })
        {
            return Err(bad("invalid archive media or persona"));
        }
    }
    Ok(())
}
fn lineage(db: &Connection) -> Result<Option<Lineage>> {
    let v: Option<String> = db
        .query_row(
            "SELECT lineage FROM archive_origin WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(v.as_deref().map(serde_json::from_str).transpose()?)
}
fn validate_origin(db: &Connection, s: &Snapshot, b: &Batch, schema: bool) -> Result<()> {
    if let Some(origin) = &b.lineage {
        if origin.source != b.namespace {
            return Err(bad("invalid archive lineage"));
        }
        let old = if schema { lineage(db)? } else { None };
        if let Some(old) = old {
            if &old != origin {
                return Err(bad("this life already has a different origin"));
            }
        } else if s.lifecycle() != Lifecycle::Staged {
            return Err(bad("a new identity origin requires a staged life"));
        }
    }
    if let Some(id) = &b.genesis {
        let prior = b
            .items
            .iter()
            .find(|r| &r.item.key == id && r.item.status.available() && r.item.persona.is_some())
            .ok_or_else(|| bad("birth persona is absent from the selection"))?;
        let eid = format!("archive/{}/{}", key(&b.namespace, id)?, digest(&prior)?);
        if s.subject
            .persona
            .as_ref()
            .is_some_and(|(old, _)| old != &eid)
            || (s.lifecycle() != Lifecycle::Staged
                && s.subject
                    .persona
                    .as_ref()
                    .is_none_or(|(old, _)| old != &eid))
        {
            return Err(bad(
                "a birth prior can only be installed in its staged life",
            ));
        }
    }
    Ok(())
}
pub(super) fn evaluate(db: &Connection, s: &Snapshot, b: &Batch) -> Result<Impact> {
    if s.is_shadow()
        != b.lineage
            .as_ref()
            .is_some_and(|l| l.mode == IdentityMode::Continue)
    {
        return Err(StoreError::Shadow);
    }
    check_batch(s, b)?;
    let schema: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    validate_origin(db, s, b, schema >= 9)?;
    // A staged birth typically has no archive. Probe these tables once
    // inside the same read view instead of issuing an empty lookup per row.
    let has_sources = schema >= 10
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM archive_message_sources)",
            [],
            |r| r.get::<_, bool>(0),
        )?;
    let has_objects = schema >= 9
        && db.query_row("SELECT EXISTS(SELECT 1 FROM archive_objects)", [], |r| {
            r.get::<_, bool>(0)
        })?;
    let all: BTreeSet<_> = b.items.iter().map(|r| r.item.key.as_str()).collect();
    let mut review_only = BTreeSet::new();
    let mut file_rows = BTreeSet::new();
    let mut available: BTreeMap<&str, (Scope, Option<String>, bool)> = BTreeMap::new();
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in s.subject.events.values() {
        if let EventKind::Inherited { parents, .. } | EventKind::Continued { parents, .. } = &e.kind
        {
            for p in parents {
                dependents.entry(p).or_default().push(&e.id);
            }
        }
    }
    let mut retired = BTreeSet::<String>::new();
    let mut results = Vec::with_capacity(b.items.len());
    for row in &b.items {
        let v = &row.item;
        let k = key(&b.namespace, &v.key)?;
        let hash = digest(&row)?;
        let sc = serde_json::to_string(&row.scope)?;
        let old = seen(db, has_objects, &b.namespace, &v.key)?;
        if v.status == Status::PendingReview
            || old.as_ref().is_some_and(|o| o.status == "pending_review")
        {
            review_only.insert(&v.key);
        }
        let mut event = Some(format!("archive/{k}/{hash}"));
        let mut action = match old.as_ref() {
            Some(old)
                if old.status == "erased"
                    || old.event.as_ref().is_some_and(|e| retired.contains(e)) =>
            {
                Decision::Erased
            }
            Some(old) if old.scope != sc => Decision::Conflict,
            Some(old) if old.status == "deleted" => {
                if v.status == Status::Deleted {
                    Decision::Duplicate
                } else {
                    Decision::Erased
                }
            }
            Some(old) if old.hash == hash => Decision::Duplicate,
            Some(old) if old.status == "pending_review" || v.status == Status::PendingReview => {
                Decision::Conflict
            }
            _ if v.status == Status::Deleted => Decision::Tombstone,
            Some(old) if usable(&old.status) && !v.status.available() => Decision::Retire,
            Some(_) => Decision::Conflict,
            None if v.projection.is_some() && v.status.available() => Decision::Add,
            None => Decision::Archive,
        };
        let identities = review::source_fingerprints(&b.sources, v)?;
        for fingerprint in &identities {
            if has_sources {
                if let Some((owner, status)) = review::file_owner(db, fingerprint)? {
                    if status == "erased" {
                        action = Decision::Erased;
                        break;
                    }
                    if owner != k {
                        action = Decision::Conflict;
                    }
                }
            }
            if file_rows.contains(fingerprint) {
                action = Decision::Conflict;
            }
        }
        if action == Decision::Duplicate {
            event = old.as_ref().and_then(|v| v.event.clone());
        }
        if action.adds() || action == Decision::Duplicate && event.is_some() {
            for parent in &v.parents {
                let valid = if let Some((origin, e, live)) = available.get(parent.as_str()) {
                    !review_only.contains(parent)
                        && origin == &row.scope
                        && e.is_some()
                        && (*live || !v.status.available())
                } else if all.contains(parent.as_str()) {
                    false
                } else {
                    seen(db, has_objects, &b.namespace, parent)?.is_some_and(|p| {
                        p.scope == sc
                            && p.status != "pending_review"
                            && p.event.as_ref().is_some_and(|e| !retired.contains(e))
                            && (usable(&p.status) || !v.status.available())
                    })
                };
                if !valid {
                    action = Decision::MissingEvidence;
                    break;
                }
            }
        }
        if action.adds() || action == Decision::Duplicate {
            file_rows.extend(identities);
        }
        if matches!(action, Decision::Retire | Decision::Tombstone) {
            if let Some(old_event) = old.and_then(|r| r.event) {
                let mut queue = vec![old_event];
                while let Some(parent) = queue.pop() {
                    if retired.insert(parent.clone()) {
                        queue.extend(
                            dependents
                                .get(parent.as_str())
                                .into_iter()
                                .flatten()
                                .map(|s| s.to_string()),
                        );
                    }
                }
            }
        }
        if !action.adds() && action != Decision::Duplicate {
            event = None;
        }
        available.insert(
            &v.key,
            (row.scope.clone(), event.clone(), v.status.available()),
        );
        results.push(ItemResult {
            key: v.key.clone(),
            category: v.category.clone(),
            scope: row.scope.clone(),
            event,
            decision: action,
        });
    }
    if let Some(g) = &b.genesis {
        if !available
            .get(g.as_str())
            .is_some_and(|(_, id, live)| id.is_some() && *live)
        {
            return Err(bad("birth persona cannot be adopted from this selection"));
        }
    }
    let batch_sha256 = digest(b)?;
    let life = s.birth().life_id;
    Ok(Impact {
        receipt: digest(&(life, &batch_sha256, &results))?,
        life,
        batch_sha256,
        results,
        replayed: false,
    })
}
/// Per-file ceiling for imported originals. Live chat and provider inputs
/// retain their own byte and dimension limits. All use the same pixel and allocation budgets.
pub const MAX_ARCHIVE_MEDIA: usize = 32 * 1024 * 1024;

pub fn validate_image(bytes: &[u8]) -> Result<MediaRef> {
    chat::inspect_bounded(bytes, MAX_ARCHIVE_MEDIA, 65_535)
}
impl Ledger {
    pub fn import_lineage(&self) -> Result<Option<Lineage>> {
        let schema: i64 = self
            .connection
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if schema < 9 {
            Ok(None)
        } else {
            lineage(&self.connection)
        }
    }
    pub fn preview_import(&self, batch: &Batch) -> Result<Impact> {
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        if s.is_shadow() {
            return Err(StoreError::Shadow);
        }
        let plan = evaluate(&tx, &s, batch)?;
        tx.commit()?;
        Ok(plan)
    }
    pub fn archive_record(&self, scope: &Scope, event: &str) -> Result<Option<Archived>> {
        if self.snapshot()?.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        if self
            .connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?
            < 9
        {
            return Ok(None);
        }
        let stored:Option<(String,String,String)>=self.connection.query_row(
            "SELECT namespace,files,record FROM archive_objects WHERE scope=?1 AND event=?2 AND record IS NOT NULL AND status<>'pending_review'",
            params![serde_json::to_string(scope)?,event],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        stored
            .map(|(namespace, files, json)| {
                let row: Placed = serde_json::from_str(&json)?;
                Ok(Archived {
                    event: event.into(),
                    namespace,
                    archive_sha256: serde_json::from_str(&files)?,
                    material: row.item,
                    mapped_actor: row.mapped_actor,
                })
            })
            .transpose()
    }
    pub fn archived_events(&self, scope: &Scope) -> Result<Vec<String>> {
        if self.snapshot()?.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        if self
            .connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?
            < 9
        {
            return Ok(vec![]);
        }
        let mut q = self.connection.prepare(
            "SELECT event FROM archive_objects WHERE scope=?1 AND event IS NOT NULL ORDER BY rowid",
        )?;
        Ok(q.query_map([serde_json::to_string(scope)?], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn apply_import(
        &mut self,
        batch: &Batch,
        images: &BTreeMap<String, Vec<u8>>,
        confirmed: &str,
        clock: &impl Clock,
    ) -> Result<Impact> {
        self.apply_reviewed_import(batch, images, confirmed, None, clock)
    }

    pub fn apply_reviewed_import(
        &mut self,
        batch: &Batch,
        images: &BTreeMap<String, Vec<u8>>,
        confirmed: &str,
        operator: Option<&editor::EditorIdentity>,
        clock: &impl Clock,
    ) -> Result<Impact> {
        self.apply_import_streamed(
            batch,
            &mut from_images(images),
            confirmed,
            operator,
            clock,
            &mut |_, _| {},
        )
    }

    /// Apply a reviewed selection atomically, loading original image bytes
    /// by digest only when needed. Progress reports processed and total rows.
    /// The final count is reported only after the transaction commits.
    pub fn apply_import_streamed(
        &mut self,
        batch: &Batch,
        load: &mut dyn FnMut(&str) -> Result<Vec<u8>>,
        receipt: &str,
        operator: Option<&editor::EditorIdentity>,
        clock: &impl Clock,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Impact> {
        let impact = self.change(clock, "import_archive", |tx, state, at| {
            let mut plan = evaluate(tx, state, batch)?;
            if recorded(tx, receipt, &plan.batch_sha256)? {
                plan.replayed = true;
                return Ok((plan, false));
            }
            if plan.receipt != receipt {
                return Err(StoreError::Stale);
            }
            let mut input = ArchiveInput::new(load, progress);
            let changed = write_plan(tx, state, batch, &mut input, &plan, operator, at)?;
            progress(batch.items.len(), batch.items.len());
            Ok((plan, changed))
        })?;
        if impact.replayed {
            progress(batch.items.len(), batch.items.len());
        }
        Ok(impact)
    }

    /// Check the receipt before opening an older ledger for schema migration.
    pub fn verify_import_receipt(&self, batch: &Batch, confirmed: &str) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        if s.is_shadow() {
            return Err(StoreError::Shadow);
        }
        let plan = evaluate(&tx, &s, batch)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if plan.receipt != confirmed
            && !(version >= 9 && recorded(&tx, confirmed, &plan.batch_sha256)?)
        {
            return Err(StoreError::Stale);
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn from_images(
    images: &BTreeMap<String, Vec<u8>>,
) -> impl FnMut(&str) -> Result<Vec<u8>> + '_ {
    |h| {
        images
            .get(h)
            .cloned()
            .ok_or_else(|| bad("selected image is unavailable"))
    }
}

pub(super) struct ArchiveInput<'a> {
    load: &'a mut dyn FnMut(&str) -> Result<Vec<u8>>,
    progress: &'a mut dyn FnMut(usize, usize),
    stored: BTreeMap<(String, String), MediaRef>,
    projections: Vec<Learned>,
}

impl<'a> ArchiveInput<'a> {
    pub(super) fn new(
        load: &'a mut dyn FnMut(&str) -> Result<Vec<u8>>,
        progress: &'a mut dyn FnMut(usize, usize),
    ) -> Self {
        Self {
            load,
            progress,
            stored: BTreeMap::new(),
            projections: Vec::new(),
        }
    }

    fn media(
        &mut self,
        tx: &Transaction<'_>,
        scope: &str,
        digest: &str,
        archive_only: bool,
    ) -> Result<MediaRef> {
        // Only metadata survives between items. A different scope requires
        // its own authorized storage row even when the file is identical.
        let key = (scope.to_owned(), digest.to_owned());
        if let Some(media) = self.stored.get(&key) {
            if archive_only != (media.mime == ORIGINAL_ONLY) {
                return Err(StoreError::Stale);
            }
            return Ok(media.clone());
        }
        let bytes = (self.load)(digest)?;
        let media = if archive_only {
            MediaRef {
                mime: ORIGINAL_ONLY.into(),
                ..validate_original(&bytes)?
            }
        } else {
            validate_image(&bytes)?
        };
        if media.digest != digest {
            return Err(StoreError::Stale);
        }
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO chat_media VALUES(?1,?2,?3,?4)",
            params![scope, digest, media.mime, &bytes],
        )?;
        if inserted == 0
            && !tx.query_row(
                "SELECT mime=?3 AND data=?4 FROM chat_media WHERE scope=?1 AND digest=?2",
                params![scope, digest, media.mime, &bytes],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(StoreError::Stale);
        }
        self.stored.insert(key, media.clone());
        Ok(media)
    }

    fn flush(&mut self, state: &mut Snapshot) -> Result<()> {
        state
            .subject
            .library
            .import_attributed_batch(std::mem::take(&mut self.projections))
            .map_err(bad)
    }
}

pub(super) fn write_plan(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    batch: &Batch,
    input: &mut ArchiveInput<'_>,
    plan: &Impact,
    operator: Option<&editor::EditorIdentity>,
    at: i64,
) -> Result<bool> {
    let mut changed = false;
    if let Some(origin) = &batch.lineage {
        let added = tx.execute(
            "INSERT OR IGNORE INTO archive_origin VALUES(1,?1)",
            [serde_json::to_string(origin)?],
        )?;
        changed = added > 0;
    }
    let mut checked = std::collections::HashSet::new();
    let mut add_source = tx.prepare(
        "INSERT OR IGNORE INTO archive_message_sources(fingerprint,key_hash) VALUES(?1,?2)",
    )?;
    for (index, (row, result)) in batch.items.iter().zip(&plan.results).enumerate() {
        (input.progress)(index, batch.items.len());
        let writes_item = result.decision.adds() || result.decision == Decision::Tombstone;
        let duplicate_message = result.decision == Decision::Duplicate
            && row.item.category == "legacy-message"
            && row.item.status != Status::Deleted;
        if !writes_item && !duplicate_message {
            continue;
        }
        if checked.insert(&row.scope) {
            editor::writable(tx, &row.scope, at)?;
            if let Some(who) = operator {
                editor::importable(tx, state, who, &row.scope, at)?;
            }
        }
        if writes_item {
            apply_item(tx, state, batch, input, row, result, at)?;
            changed = true;
        }
        // A later backup can contain the very same row. Its file fingerprint must
        // inherit this source's review and erasure under a future namespace.
        let identities = review::source_fingerprints(&batch.sources, &row.item)?;
        if !identities.is_empty() {
            let owner = key(&batch.namespace, &row.item.key)?;
            for fingerprint in identities {
                changed |= add_source.execute(params![fingerprint, owner])? != 0;
            }
        }
    }
    input.flush(state)?;
    if let Some(k) = batch
        .genesis
        .as_ref()
        .filter(|_| state.subject.persona.is_none())
    {
        let (row, result) = batch
            .items
            .iter()
            .zip(&plan.results)
            .find(|(row, _)| &row.item.key == k)
            .ok_or(StoreError::Format)?;
        let persona = row.item.persona.clone().ok_or(StoreError::Format)?;
        state.subject.persona = Some((result.event.clone().ok_or(StoreError::Format)?, persona));
        changed = true;
    }
    if let Some(policy) = &mut state.attention {
        policy.remeasure(&state.subject, tx)?;
    }
    tx.execute(
        "INSERT INTO archive_batches VALUES(?1,?2)",
        params![plan.receipt, plan.batch_sha256],
    )?;
    Ok(changed)
}

fn recorded(db: &Connection, receipt: &str, batch_hash: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM archive_batches WHERE receipt=?1 AND batch_hash=?2)",
        params![receipt, batch_hash],
        |r| r.get(0),
    )?)
}

/// Only an individually admitted original message can become part of the old subject's history.
pub(super) fn attribution(
    state: &Snapshot,
    item: &Material,
    parents: Vec<String>,
) -> (EventKind, Basis) {
    let category = item.category.clone();
    if state.is_shadow() && category == "legacy-message" {
        (EventKind::Continued { category, parents }, Basis::Continued)
    } else {
        (EventKind::Inherited { category, parents }, Basis::Inherited)
    }
}

/// Import the source frequency once. A missing or zero counter still
/// represents one recorded use, independent of the number of source links.
pub(super) fn imported_language(item: &Material) -> Option<LanguageUse> {
    match item.projection {
        Some(Kind::Expression | Kind::Jargon) => {}
        Some(Kind::Memory) if item.category == "legacy-jargon-candidate" => {}
        _ => return None,
    }
    let count = &item.metadata["count"];
    Some(LanguageUse {
        count: count
            .as_u64()
            .or_else(|| count.as_str()?.trim().parse().ok())
            .unwrap_or(1)
            .max(1),
        interpreted_at: None,
    })
}

fn apply_item(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    batch: &Batch,
    input: &mut ArchiveInput<'_>,
    row: &Placed,
    result: &ItemResult,
    at: i64,
) -> Result<()> {
    let item = &row.item;
    let native_key = key(&batch.namespace, &item.key)?;
    let scope = serde_json::to_string(&row.scope)?;
    if matches!(result.decision, Decision::Retire | Decision::Tombstone) {
        if let Some(event) = seen(tx, true, &batch.namespace, &item.key)?.and_then(|r| r.event) {
            // Erasure must see earlier projections and may remove stored media.
            input.flush(state)?;
            input.stored.clear();
            governance::erase_in(tx, state, state.birth().life_id, &row.scope, &event, at)?;
        }
    }
    if result.decision == Decision::Tombstone {
        tx.execute(
            "INSERT OR REPLACE INTO archive_objects VALUES(?1,?2,'','deleted',NULL,NULL,NULL,NULL)",
            params![native_key, scope],
        )?;
        return Ok(());
    }

    let event = result.event.as_deref().ok_or(StoreError::Format)?;
    if state.event(event).is_some() || governance::erased(tx, &row.scope, event)? {
        return Err(StoreError::Stale);
    }
    persist_source(tx, batch, row, &native_key, &scope, event)?;
    if item.status == Status::PendingReview {
        tx.execute("INSERT INTO archive_reviews(event,scope,source_key,namespace,actor,source_time_ms) VALUES(?1,?2,?3,?4,?5,?6)",
            params![event, scope, item.key, batch.namespace, item.actor, item.source_time_ms])?;
        return Ok(());
    }
    let mut parents = vec![];
    for key in &item.parents {
        let parent = seen(tx, true, &batch.namespace, key)?
            .filter(|p| {
                p.scope == scope
                    && p.status != "pending_review"
                    && (usable(&p.status) || !item.status.available())
            })
            .and_then(|p| p.event)
            .ok_or(StoreError::Stale)?;
        parents.push(parent);
    }
    let speaker = archive_speaker(&batch.namespace, &row.item, &row.mapped_actor)?;
    let mut evidence = vec![event.to_owned()];
    evidence.extend(parents.iter().cloned());
    let projection = item.projection.filter(|_| item.status.available());
    let text = if projection.is_some() {
        &item.text
    } else {
        &item.title
    };
    let (kind, basis) = attribution(state, item, parents);
    let imported = Event {
        version: EVENT_VERSION,
        id: event.into(),
        scope: row.scope.clone(),
        speaker: speaker.clone(),
        platform_time: item.source_time_ms,
        text: text.clone(),
        kind,
    };
    state.subject.events.insert(event.into(), imported);
    state
        .subject
        .log(at, event, Stage::Imported, evidence.clone());
    if let Some(kind) = projection {
        let media = item
            .image
            .as_deref()
            .map(|h| input.media(tx, &scope, h, original_only(item)?))
            .transpose()?;
        let learned = Learned {
            basis,
            language: imported_language(item),
            claims: vec![],
            id: format!("archive-{native_key}"),
            scope: row.scope.clone(),
            speaker,
            kind,
            label: item.title.clone(),
            detail: item.text.clone(),
            version: 1,
            at: item.source_time_ms.unwrap_or(at),
            evidence,
            media,
        };
        input.projections.push(learned);
    }
    Ok(())
}

pub(super) fn archive_speaker(
    namespace: &str,
    item: &Material,
    mapped_actor: &Option<String>,
) -> Result<String> {
    Ok(match mapped_actor {
        Some(actor) => actor.clone(),
        None => format!(
            "archived/{}",
            key(namespace, item.actor.as_deref().unwrap_or(&item.key))?
        ),
    })
}

fn persist_source(
    tx: &Transaction<'_>,
    batch: &Batch,
    row: &Placed,
    native_key: &str,
    scope: &str,
    event: &str,
) -> Result<()> {
    let encoded = serde_json::to_string(row)?;
    tx.execute(
        "INSERT OR REPLACE INTO archive_objects VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            native_key,
            scope,
            sha(encoded.as_bytes()),
            semantic_status(row.item.status),
            event,
            encoded,
            batch.namespace,
            serde_json::to_string(&batch.sources)?
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
