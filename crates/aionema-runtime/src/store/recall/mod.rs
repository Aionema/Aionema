//! The searchable view of one Life. Ledger evidence remains authoritative.
//! Index generations, text, diagnostics and jobs never enter portable archives.
use super::*;
use crate::{Event, LearnedKind};
use aionema_life::Scope;
use aionema_memory::{learning::claims::Claim, long_term::*};
use rusqlite::OptionalExtension;
use std::collections::BTreeMap;

mod capacity;
mod chronicle;
pub mod dense;
pub mod inspect;
pub mod media;
mod network;
#[cfg(feature = "ethos5m")]
mod neural;
mod projection;
pub mod rank_policy;
pub mod rerank;
pub use network::{Link, Map, Vertex};
mod records;
mod search;
pub(crate) mod sparse;
mod storage;
pub(super) use records::{cite, delivery_current, record_auto, record_tool, report};
pub use search::TurnRecall;
pub(super) use search::{search_tool, tool_current};
mod workspace;
pub use workspace::{Browse, Erase};

pub(super) use storage::{clear, migrate, renew_planner_projections, synchronize};
mod visual_guard;
pub use visual_guard::VisualDependencies;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "category")]
pub enum Origin {
    Message,
    Catalog(LearnedKind),
    Fact,
    Decision,
    Delivered,
    Unconfirmed,
    Commitment,
    Episode,
    Review,
    /// Transient operator-only projection. Never part of persisted text recall.
    Picture,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Imported {
    pub category: String,
    /// Namespaced references never participate in live account resolution.
    pub participants: Vec<String>,
    pub episode_parents: Vec<String>,
    pub source_time_ms: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub record: MemoryRecord,
    pub origin: Origin,
    pub catalog: Option<String>,
    pub claim: Option<Claim>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<Imported>,
    pub commitment: Option<initiative::CommitmentStatus>,
    #[serde(default)]
    pub shared: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<policy::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<chronicle::Group>,
}

impl Document {
    fn new(record: MemoryRecord, origin: Origin) -> Self {
        Self {
            record,
            origin,
            catalog: None,
            claim: None,
            imported: None,
            commitment: None,
            shared: false,
            lifecycle: None,
            group: None,
        }
    }

    fn enabled(&self, s: &Snapshot) -> bool {
        let category = match self.origin {
            Origin::Picture => return false,
            Origin::Catalog(k) => k,
            _ => LearnedKind::Memory,
        };
        s.subject.library.settings().category(category).use_catalog
    }

    fn recommendable(&self, s: &Snapshot) -> bool {
        self.enabled(s)
            && self.record.status == Status::Current
            && self.record.known.until.is_none()
            && self
                .claim
                .as_ref()
                .is_none_or(|claim| claim.is_current() && !claim.disputed())
    }
}

fn partition(state: &Snapshot, scope: &Scope) -> Partition {
    Partition {
        life_id: state.birth().life_id,
        branch: if state.is_shadow() {
            "shadow".into()
        } else {
            "native".into()
        },
        scope: scope.clone(),
    }
}

/// Retire the exact room's indexes before projecting its empty new version.
/// Revoking the dense grant fences in-flight work against the old generation.
pub(super) fn forget_partition(
    tx: &Transaction<'_>,
    state: &Snapshot,
    scope: &Scope,
) -> Result<()> {
    let partition = serde_json::to_string(&partition(state, scope))?;
    sparse::retire(tx, &partition)?;
    tx.execute("DELETE FROM lm_dense_grants WHERE part=?1", [&partition])?;
    tx.execute("DELETE FROM lm_views WHERE partition=?1", [&partition])?;
    capacity::release(tx, &partition)?;
    Ok(())
}

fn eligible(db: &Connection, state: &Snapshot, scope: &Scope) -> Result<Vec<MemoryRecord>> {
    state.active()?;
    if state.is_shadow() || state.source_access(scope)?.mode != access::Mode::Active {
        return Err(Error::Scope.into());
    }
    let mut records: Vec<_> = storage::read(db, state, scope)?
        .into_values()
        .filter(|doc| doc.recommendable(state))
        .map(|d| d.record)
        .collect();
    records.sort_by_key(|r| r.sequence);
    Ok(records)
}

impl Ledger {
    /// Hold a frozen, local readout only while executing the bound turn.
    #[cfg(feature = "ethos5m")]
    pub fn set_memory_ranking(
        &mut self,
        ranking: Option<crate::ethos::memory_ranking::MemoryRanking>,
    ) {
        self.memory_ranking = ranking;
    }

    /// A query belongs to one planning stack frame and cannot survive restart.
    pub fn with_memory_query<T>(
        &mut self,
        query: Option<dense::Query>,
        run: impl FnOnce(&mut Ledger) -> T,
    ) -> T {
        self.dense_query = query;
        let result = run(self);
        self.dense_query = None;
        result
    }

    /// Current, eligible records for a separately authorized local index job.
    /// The caller still needs a grant for the exact external recipient.
    pub fn memory_records(&self, scope: &Scope) -> Result<Vec<MemoryRecord>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let records = eligible(&tx, &state, scope)?;
        tx.commit()?;
        Ok(records)
    }

    /// The operator may review history in its original room even when sending
    /// is paused. Unverified imports remain confined to the archive reviewer.
    pub fn memory_catalog(
        &self,
        scope: &Scope,
        query: &str,
        history: bool,
        limit: usize,
    ) -> Result<Vec<Document>> {
        if !query.trim().is_empty() {
            let p = partition(&self.snapshot()?, scope);
            capacity::fill(&self.connection, &p);
        }
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if state.source_access(scope)?.mode == access::Mode::Disabled
            || state.lifecycle == Lifecycle::Terminated
        {
            return Err(Error::Scope.into());
        }
        let mut docs = capacity::documents(&tx, &state, scope)?;
        if !history {
            docs.retain(|_, d| d.record.status != Status::Superseded);
        }
        let limit = limit.clamp(1, 256);
        let mut rows: Vec<Document> = if query.trim().is_empty() {
            let mut rows: Vec<_> = docs.into_values().collect();
            rows.sort_by(|a, b| {
                b.record
                    .sequence
                    .cmp(&a.record.sequence)
                    .then(a.record.key.cmp(&b.record.key))
            });
            rows.truncate(limit);
            rows
        } else {
            let approved = docs.keys().cloned().collect();
            capacity::sparse(&tx, &partition(&state, scope), query, &approved, limit)
                .into_iter()
                .filter_map(|hit| docs.remove(&hit.key))
                .collect()
        };
        rows.truncate(limit);
        tx.commit()?;
        Ok(rows)
    }

    /// Recreate local derivatives without changing the Life or sending data.
    pub fn rebuild_memory_index(&mut self, expected: LifeId) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        if expected != state.birth().life_id || state.lifecycle == Lifecycle::Terminated {
            return Err(StoreError::Stale);
        }
        storage::rebuild_all(&tx, &state)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
