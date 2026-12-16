//! Operator projections and owner-only maintenance. All version reads for a
//! page share one SQLite snapshot, including the scope's active source grant.
use super::*;
use editor::EditorIdentity;
use serde_json::{Value, json};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Browse {
    pub q: String,
    pub kind: String,
    pub id: Option<String>,
    pub version: Option<u64>,
    pub history: bool,
    pub offset: usize,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Erase {
    pub life: LifeId,
    pub revision: i64,
    pub id: String,
    pub version: u64,
    pub event: String,
    pub confirm_name: String,
    pub reason: String,
}

impl Browse {
    fn matches(&self, doc: &Document) -> bool {
        let r = &doc.record;
        if self.id.as_ref().is_some_and(|id| id != &r.key.id)
            || self.version.is_some_and(|version| version != r.key.version)
            || !self.history && r.status == Status::Superseded
        {
            return false;
        }
        match self.kind.as_str() {
            "" | "timeline" | "graph" => true,
            "disputed" => r.status == Status::Disputed,
            "shared" => doc.shared,
            "media" => r
                .evidence
                .iter()
                .any(|e| e.media_sha256.is_some() || e.direction == Direction::Media),
            k => matches!(
                (k, r.kind),
                ("social", MemoryKind::Social)
                    | ("semantic", MemoryKind::Semantic)
                    | ("episodic", MemoryKind::Episodic)
                    | ("autobiographical", MemoryKind::Autobiographical)
                    | ("prospective", MemoryKind::Prospective)
                    | ("expressive", MemoryKind::Expressive)
            ),
        }
    }
}

fn by_recency(mut keys: Vec<RecordRef>, docs: &network::Records) -> Vec<RecordRef> {
    keys.sort_by(|a, b| {
        docs[b]
            .record
            .sequence
            .cmp(&docs[a].record.sequence)
            .then_with(|| {
                if a.id == b.id && docs[a].origin == Origin::Picture {
                    b.version.cmp(&a.version)
                } else {
                    a.cmp(b)
                }
            })
    });
    keys
}
impl Ledger {
    pub fn browse_memory(
        &self,
        scope: &Scope,
        query: &Browse,
        graph: bool,
        clock: &impl Clock,
    ) -> Result<Value> {
        let generation = self.visual_generations()?.0;
        self.browse_memory_with_visual(scope, query, graph, generation.as_deref(), clock)
    }

    /// The external host pins the current visual service assignments before
    /// opening this read. No matching generation means a text-only page.
    pub fn browse_memory_with_visual(
        &self,
        scope: &Scope,
        query: &Browse,
        graph: bool,
        generation: Option<&str>,
        clock: &impl Clock,
    ) -> Result<Value> {
        if query.q.len() > 4096
            || query.id.as_ref().is_some_and(|v| v.len() > 4096)
            || query.version.is_some() && query.id.is_none()
            || query.limit.is_some_and(|v| !(1..=30).contains(&v))
        {
            return Err(Error::InvalidEvent.into());
        }
        if !query.q.trim().is_empty() {
            let p = partition(&self.snapshot()?, scope);
            capacity::fill(&self.connection, &p);
        }
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if state.is_shadow()
            || state.lifecycle == Lifecycle::Terminated
            || state.source_access(scope)?.mode == access::Mode::Disabled
        {
            return Err(Error::Scope.into());
        }
        let p = partition(&state, scope);
        let mut docs = capacity::documents(&tx, &state, scope)?;
        let now = clock.now().max(state.committed_at);
        let token = media::token(&tx, &state, scope, generation, now)?;
        media::extend(&tx, &state, &p, generation, now, query.history, &mut docs)?;
        let mut index = metrics(&tx, &state, &p, scope, &docs)?;
        let life = network::active_lifecycles(&tx, &p, &state, &docs).unwrap_or_default();
        let mut stages = BTreeMap::new();
        for (key, d) in &docs {
            let l = life
                .get(key)
                .cloned()
                .unwrap_or_else(|| policy::Lifecycle::new(&d.record));
            let stage = l
                .adjusted(state.subject.library.settings().preferences)
                .at(&d.record, now, |x| docs.get(x).map(|d| &d.record))
                .ok()
                .map(|a| a.stage);
            stages.insert(key.clone(), stage);
        }
        let archived = stages
            .values()
            .filter(|v| **v == Some(policy::Stage::Archived))
            .count();
        index["archived"] = json!(archived);
        for (key, stage) in stages {
            if let Some(row) = docs.get_mut(&key) {
                row.lifecycle = stage;
            }
        }
        if graph && !query.history {
            docs.retain(|_, d| d.record.status != Status::Superseded);
        }
        let approved = docs
            .iter()
            .filter(|(_, d)| query.matches(d))
            .map(|(k, _)| k.clone())
            .collect::<std::collections::BTreeSet<_>>();
        let mut hits = if query.q.trim().is_empty() {
            by_recency(approved.into_iter().collect(), &docs)
        } else {
            media::search(&tx, &p, &docs, &approved, &query.q)?
        };
        let mut result = if graph {
            if query.id.is_some() && hits.is_empty() {
                return Err(StoreError::Stale);
            }
            hits.truncate(6);
            serde_json::to_value(network::neighborhood(&tx, &state, &p, &docs, &hits)?)?
        } else {
            let total = hits.len();
            let items: Vec<_> = hits
                .into_iter()
                .skip(query.offset)
                .take(query.limit.unwrap_or(30))
                .filter_map(|k| docs.remove(&k))
                .collect();
            json!({"total":total,"items":items,"index":index})
        };
        result["life"] = json!(state.birth().life_id);
        result["revision"] = json!(state.revision);
        result["media_token"] = json!(token);
        tx.commit()?;
        if token.is_some()
            && (self.head_revision()? != state.revision
                || self.workspace_media_token(scope, generation, clock)? != token)
        {
            return Err(StoreError::Stale);
        }
        Ok(result)
    }

    /// Erasure is authorized and committed against the same live revision.
    /// Source IDs, names and operator comments do not go into the journal.
    pub fn erase_memory_source(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        request: &Erase,
        clock: &impl Clock,
    ) -> Result<()> {
        if request.reason.trim().is_empty()
            || request.reason.chars().count() > 512
            || request.reason.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(Error::InvalidEvent.into());
        }
        self.transact(clock, "erase_evidence", true, |tx, state, at| {
            if request.life != state.birth().life_id
                || request.revision != state.revision
                || state.is_shadow()
            {
                return Err(StoreError::Stale);
            }
            editor::maintenance::authorize(tx, state, who, scope, at)?;
            if request.confirm_name != state.birth().profile.name {
                return Err(Error::InvalidEvent.into());
            }
            let key = RecordRef {
                id: request.id.clone(),
                version: request.version,
            };
            let mut rows = storage::read(tx, state, scope)?;
            if request.id.starts_with("picture-") {
                editor::maintenance::authorize_picture(tx, state, who, scope, at)?;
                let generation: Option<String> = tx
                    .query_row("SELECT generation FROM visual_access", [], |row| row.get(0))
                    .optional()?;
                media::extend(
                    tx,
                    state,
                    &partition(state, scope),
                    generation.as_deref(),
                    at,
                    false,
                    &mut rows,
                )?;
            }
            let doc = rows.remove(&key).ok_or(StoreError::Stale)?;
            let r = doc.record;
            if matches!(
                doc.origin,
                Origin::Decision
                    | Origin::Unconfirmed
                    | Origin::Delivered
                    | Origin::Review
                    | Origin::Episode
            ) || !matches!(r.status, Status::Current | Status::Disputed)
                || r.evidence.is_empty()
                || r.evidence.iter().any(|e| {
                    e.event != request.event
                        || matches!(
                            e.direction,
                            Direction::Decision | Direction::Delivery | Direction::Revision
                        )
                })
            {
                return Err(StoreError::Stale);
            }
            let (_, changed) =
                governance::erase_in(tx, state, request.life, scope, &request.event, at)?;
            if !changed {
                return Err(StoreError::Stale);
            }
            Ok(((), true))
        })?;
        let _: i64 = self
            .connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        Ok(())
    }

    pub fn rebuild_room_memory(
        &mut self,
        scope: &Scope,
        expected: LifeId,
        revision: i64,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        if expected != state.birth().life_id
            || state.revision != revision
            || state.source_access(scope)?.mode == access::Mode::Disabled
            || state.is_shadow()
        {
            return Err(StoreError::Stale);
        }
        state.active()?;
        let p = partition(&state, scope);
        storage::rebuild_room(&tx, &state, &p)?;
        tx.commit()?;
        storage::drain(&self.connection, &p)?;
        Ok(())
    }
}

fn metrics(
    db: &Connection,
    state: &Snapshot,
    p: &Partition,
    scope: &Scope,
    docs: &network::Records,
) -> Result<Value> {
    let id = serde_json::to_string(p)?;
    let generation = db
        .query_row(
            "SELECT COALESCE((SELECT generation FROM lm_views WHERE partition=?1),0)",
            [&id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or_default();
    let pending = db
        .query_row(
            "SELECT count(*) FROM lm_index_jobs WHERE partition=?1",
            [&id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or_default();
    let unverified: i64 = db.query_row(
        "SELECT COUNT(*) FROM archive_reviews WHERE scope=?1 AND event IN
            (SELECT event FROM archive_objects WHERE status='pending_review')",
        [serde_json::to_string(scope)?],
        |r| r.get(0),
    )?;
    let (active, failed, queued): (i64, i64, i64) = db
        .query_row(
            "SELECT count(*) FILTER(WHERE phase='live' AND failed=0 AND paused=0),
          count(*) FILTER(WHERE phase='failed' OR failed=1),
          count(*) FILTER(WHERE phase IN ('ready','sending','staged'))
         FROM lm_dense_grants g LEFT JOIN lm_dense_rows r USING(generation) WHERE g.part=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0, 0, 0));
    let capacity = capacity::report(db, state, p, docs)?;
    Ok(
        json!({"capacity":capacity,"records":docs.len(),"generation":generation,"pending":pending+queued,
        "unverified":unverified,"vector":active>0,"failed":failed}),
    )
}
