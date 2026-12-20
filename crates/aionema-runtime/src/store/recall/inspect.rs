//! Single, local, read-only inspection of an authorized experiment checkpoint.
//! No changes, provider calls, jobs, lifecycle updates or delivery operations.
use super::*;
use crate::store::{editor::EditorIdentity, study::Object};
use aionema_life::character::TraitView;
use std::collections::BTreeSet;

mod search;
#[cfg(test)]
mod tests;

/// Positions count eligible observations in this scope only. Never expose a
/// global ledger sequence or let the caller request another checkpoint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InspectionScope {
    pub checkpoint: i64,
    pub basis: String,
    pub positions: usize,
    pub expires_at: i64,
    pub personality_available: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectionRequest {
    pub checkpoint: i64,
    pub basis: String,
    pub query: String,
    pub watermark: usize,
    pub mask_episodes: bool,
    pub mask_relations: bool,
    pub mask_personality: bool,
    pub graph: bool,
    pub ranker: bool,
    pub fixed: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct InspectionHit {
    /// Opaque, branch-bound selection. It confers no authority.
    pub token: String,
    pub title: String,
    pub item: Recollection,
    pub version: u64,
    pub sources: usize,
    pub graph_paths: usize,
    pub rerank: Option<u16>,
    pub base: u16,
    pub personality_delta: i16,
    pub score: u16,
}

#[derive(Debug, Serialize)]
pub struct Inspection {
    pub checkpoint: i64,
    pub watermark: usize,
    pub eligible: usize,
    pub graph: bool,
    pub ranker: bool,
    pub personality: bool,
    pub empty: Option<EmptyReason>,
    pub results: Vec<InspectionHit>,
}

fn invalid() -> StoreError {
    StoreError::Research("invalid checkpoint inspection request")
}

impl InspectionRequest {
    fn validate(&self) -> Result<()> {
        let digest = |v: &str| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if self.checkpoint < 1
            || self.watermark == 0
            || !digest(&self.basis)
            || self.query.trim().is_empty()
            || self.query.len() > 4096
            || self.query.chars().any(char::is_control)
            || self.fixed.len() > 16
            || self.fixed.iter().any(|id| !digest(id))
            || self.fixed.iter().collect::<BTreeSet<_>>().len() != self.fixed.len()
        {
            return Err(invalid());
        }
        Ok(())
    }
}

struct View {
    bounds: InspectionScope,
    head: i64,
    at: i64,
    checkpoint: Snapshot,
    partition: Partition,
    docs: BTreeMap<RecordRef, Document>,
    positions: Vec<u64>,
    traits: Vec<TraitView>,
}

fn approved(item: &Document, objects: &BTreeSet<&str>) -> bool {
    match item.origin {
        Origin::Catalog(_) => item
            .catalog
            .as_deref()
            .is_some_and(|id| objects.contains(id)),
        Origin::Fact => objects.contains(format!("fact:{}", item.record.title).as_str()),
        _ => false,
    }
}

fn now(tx: &Transaction<'_>, clock: &impl Clock) -> Result<i64> {
    let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |row| row.get(0))?;
    Ok(clock.now().max(floor))
}

fn view(
    tx: &Transaction<'_>,
    who: &EditorIdentity,
    scope: &Scope,
    clock: &impl Clock,
) -> Result<View> {
    let expected = who
        .expected_branch
        .as_deref()
        .filter(|id| !id.is_empty() && !id.starts_with("maintenance/"))
        .ok_or_else(invalid)?;
    let state = Ledger::read(tx)?;
    state.active()?;
    let at = now(tx, clock)?.max(state.committed_at());
    let (branch, spec) = editor::editor(tx, &state, who, scope, at)?;
    if branch.id() != expected {
        return Err(StoreError::Stale);
    }
    let (_, mask) = study::branch_spec(tx, &branch, &state, at)?;
    let checkpoint = study::load_checkpoint(tx, spec.checkpoint)?;
    let access = state.source_access(scope)?;
    if state.birth().life_id != checkpoint.birth().life_id
        || checkpoint.revision() != spec.checkpoint
        || access.mode != access::Mode::Active
        || checkpoint.source_access(scope)? != access
    {
        return Err(StoreError::Stale);
    }
    let mut partition = partition(&checkpoint, scope);
    partition.branch = branch.id().into();
    let allowed: BTreeSet<_> = spec
        .objects
        .iter()
        .filter(|o| !mask.contains(o))
        .filter_map(|obj| match obj {
            Object::Catalog(id) => Some(id.as_str()),
            _ => None,
        })
        .collect();
    // Never use the live text index or the research drafts as a substitute
    // for a revoked or corrected source. Validate both complete projections.
    let mut docs = projection::Sources::new(
        &checkpoint,
        scope,
        None,
        &VisualDependencies::new(&checkpoint),
    )
    .project(tx)?;
    let current = projection::Sources::new(&state, scope, None, &VisualDependencies::new(&state))
        .project(tx)?;
    docs.retain(|key, doc| {
        approved(doc, &allowed)
            && doc.recommendable(&checkpoint)
            && doc.recommendable(&state)
            && current.get(key) == Some(doc)
            && doc.record.evidence.iter().all(|source| {
                checkpoint.event(&source.event).is_some_and(|original| {
                    original.scope == *scope && state.event(&source.event) == Some(original)
                })
            })
            && doc
                .record
                .evidence
                .iter()
                .all(|e| e.media_sha256.is_none() && e.direction != Direction::Media)
    });
    let mut positions = BTreeSet::new();
    for doc in docs.values_mut() {
        doc.record.partition = partition.clone();
        positions.insert(doc.record.sequence);
    }
    // A catalog-only session never acquires access to the Life's personality.
    let sources: BTreeSet<_> = docs
        .values()
        .flat_map(|d| d.record.evidence.iter().map(|e| &e.event))
        .collect();
    let traits: Vec<_> = spec
        .objects
        .iter()
        .filter(|o| !mask.contains(o))
        .filter_map(|obj| {
            let Object::Disposition(key) = obj else {
                return None;
            };
            let original = checkpoint.character().get(scope, key)?;
            (!original.evidence.is_empty()
                && original.evidence.iter().all(|id| sources.contains(id))
                && state.character().get(scope, key).as_ref() == Some(&original))
            .then_some(original)
        })
        .collect();
    let basis = archive::digest(&(
        "inspection/v1",
        &partition,
        spec.checkpoint,
        &who.operator,
        &who.login,
        access.version,
        docs.values().collect::<Vec<_>>(),
        &traits,
    ))?;
    Ok(View {
        bounds: InspectionScope {
            checkpoint: spec.checkpoint,
            basis,
            positions: positions.len(),
            expires_at: spec.expires_at,
            personality_available: !traits.is_empty(),
        },
        head: state.revision(),
        at,
        checkpoint,
        partition,
        docs,
        positions: positions.into_iter().collect(),
        traits,
    })
}

fn token(bounds: &InspectionScope, doc: &Document) -> Result<String> {
    archive::digest(&("candidate/v1", &bounds.basis, doc))
}

impl View {
    fn restrict(&mut self, input: &InspectionRequest) -> Result<u64> {
        input.validate()?;
        if self.bounds.checkpoint != input.checkpoint || self.bounds.basis != input.basis {
            return Err(StoreError::Stale);
        }
        let watermark = *self
            .positions
            .get(input.watermark - 1)
            .ok_or_else(invalid)?;
        self.docs.retain(|_, d| {
            d.record.sequence <= watermark
                && (!input.mask_episodes
                    || !matches!(
                        d.record.kind,
                        MemoryKind::Episodic | MemoryKind::Autobiographical
                    ))
                && (!input.mask_relations
                    || d.claim
                        .as_ref()
                        .is_none_or(|claim| claim.claimant == claim.subject))
        });
        if !input.mask_episodes {
            // Derive only from retained catalog items. Never seed the graph
            // from unrelated transcript lines or an unapproved parent.
            self.checkpoint.subject.trace.truncate(watermark as usize);
            chronicle::extend(
                &self.checkpoint,
                &self.partition,
                &mut self.docs,
                &BTreeMap::new(),
            )?;
        }
        Ok(watermark)
    }

    fn candidates(&self, input: &InspectionRequest) -> Result<BTreeSet<RecordRef>> {
        if input.fixed.is_empty() {
            return Ok(self.docs.keys().cloned().collect());
        }
        let mut keys = BTreeSet::new();
        for (key, doc) in &self.docs {
            if input.fixed.contains(&token(&self.bounds, doc)?) {
                keys.insert(key.clone());
            }
        }
        if keys.len() != input.fixed.len() {
            return Err(StoreError::Stale);
        }
        Ok(keys)
    }
}

impl Ledger {
    pub fn inspection_scope(
        &self,
        who: &EditorIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<InspectionScope> {
        let tx = self.connection.unchecked_transaction()?;
        let visible = view(&tx, who, scope, clock)?;
        tx.commit()?;
        Ok(visible.bounds)
    }

    /// The caller must pin the authenticated login. Repeat all branch and
    /// source checks in a fresh read before releasing any result.
    pub fn inspect_memory(
        &self,
        who: &EditorIdentity,
        scope: &Scope,
        input: &InspectionRequest,
        clock: &impl Clock,
    ) -> Result<Inspection> {
        input.validate()?;
        let tx = self.connection.unchecked_transaction()?;
        let mut visible = view(&tx, who, scope, clock)?;
        tx.commit()?;
        let watermark = visible.restrict(input)?;
        let candidates = visible.candidates(input)?;
        let report = search::inspect(&visible, input, watermark, &candidates, clock)?;
        let tx = self.connection.unchecked_transaction()?;
        let fresh = view(&tx, who, scope, clock)?;
        if fresh.bounds != visible.bounds
            || fresh.head != visible.head
            || now(&tx, clock)? >= fresh.bounds.expires_at
        {
            return Err(StoreError::Stale);
        }
        tx.commit()?;
        Ok(report)
    }
}
