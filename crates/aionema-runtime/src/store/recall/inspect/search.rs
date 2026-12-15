//! Scratch-only index. Even inverse document frequencies are computed
//! from the branch's selected, currently authorized candidates.
use super::*;
use graph::{Graph, Mode, Node, Seed};
use policy::{Channels, Hit, Policy, Signal};

fn budget() -> StoreError {
    StoreError::Budget("checkpoint inspection budget exhausted")
}

fn priority(weight: f64) -> u16 {
    (10_000. * weight / (weight + 1.))
        .round()
        .clamp(0., 10_000.) as u16
}

// Optional local lexical reranking. No learned weights or remote inference.
fn coverage(query: &str, body: &str) -> u16 {
    let words: BTreeSet<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(64)
        .collect();
    let found = words.iter().filter(|word| body.contains(**word)).count();
    (10_000 * found / words.len().max(1)) as u16
}

fn personality<'a>(
    traits: impl Iterator<Item = &'a TraitView>,
    document: &MemoryRecord,
) -> Option<i16> {
    let signal = traits
        .filter(|t| {
            t.evidence
                .iter()
                .all(|id| document.evidence.iter().any(|e| e.event == *id))
        })
        .max_by_key(|t| t.score.unsigned_abs())?;
    Some(signal.score.clamp(-100, 100) * 100)
}

fn expand(
    request: &RecallRequest,
    records: &[MemoryRecord],
    visible: &BTreeSet<RecordRef>,
    channels: &mut Channels,
    policy: &mut Policy,
    clock: &impl Clock,
) -> Result<()> {
    let mut edges = Vec::new();
    for record in records.iter().filter(|r| visible.contains(&r.key)) {
        edges.extend(graph::project(record).map_err(|_| StoreError::Format)?);
    }
    let seeds: Vec<_> = channels[Channel::Sparse as usize]
        .iter()
        .flatten()
        .take(16)
        .map(|hit| Seed {
            node: Node::Record(hit.key.clone()),
            weight: hit.strength.unwrap_or(1).max(1),
        })
        .collect();
    let graph = Graph {
        records,
        visible,
        edges: &edges,
    };
    let hits = graph
        .search(request, &request.authority, &seeds, Mode::Local, || {
            clock.now().max(request.known_at)
        })
        .map_err(|_| budget())?;
    let mut found = Vec::new();
    for hit in hits {
        if hit.path.is_empty() || hit.disputed || !visible.contains(&hit.key) {
            continue;
        }
        let Some(signal) = policy.signals.get_mut(&hit.key) else {
            continue;
        };
        signal.paths.push(hit.record_path());
        found.push(Hit {
            key: hit.key,
            // A link supplies rank, not relevance for an unrelated assertion.
            strength: None,
        });
    }
    channels[Channel::Graph as usize] = Some(found);
    Ok(())
}

pub(super) fn inspect(
    view: &View,
    input: &InspectionRequest,
    watermark: u64,
    allowed: &BTreeSet<RecordRef>,
    clock: &impl Clock,
) -> Result<Inspection> {
    let deadline = view.bounds.expires_at.min(view.at.saturating_add(5_000));
    let mut limits = Budget::deep(deadline);
    if !input.graph {
        limits.hops = 0;
    }
    let request = RecallRequest {
        authority: Authority {
            partition: view.partition.clone(),
            purpose: Purpose::Investigation,
            authorization: view.bounds.checkpoint as u64,
            recipient: "local-experiment".into(),
            index_generation: view.bounds.checkpoint as u64,
            watermark,
        },
        operation: Operation::Search,
        trigger: Trigger::Explicit,
        query: input.query.trim().to_owned(),
        requester: "operator".into(),
        target: None,
        current_event: None,
        known_at: view
            .docs
            .values()
            .map(|d| d.record.known.from)
            .max()
            .unwrap_or(view.at),
        valid: None,
        historical: true,
        allow_media: false,
        budget: limits,
    };
    let mut channels: Channels = Default::default();
    let mut policy = Policy::default();
    let mut records = Vec::new();
    let query = request.query.to_lowercase();
    let scratch = Connection::open_in_memory()?;
    scratch.pragma_update(None, "temp_store", "MEMORY")?;
    sparse::prepare(&scratch)?;
    let tx = scratch.unchecked_transaction()?;
    for doc in view.docs.values() {
        if clock.now() >= deadline {
            return Err(budget());
        }
        let mut r = doc.record.clone();
        if input.mask_relations {
            r.participants.clear();
            r.subject = None;
            r.claimant = None;
        }
        // Keep dependency references for validation. Only selected records
        // may be searched or contribute to the graph and term statistics.
        if allowed.contains(&r.key) {
            request
                .admits(
                    &r,
                    &request.authority,
                    clock.now().max(view.at),
                    |_| true,
                    |key| view.docs.contains_key(key),
                )
                .map_err(|_| StoreError::Stale)?;
            let mut indexed = r.clone();
            indexed.participants.clear();
            indexed.subject = None;
            indexed.claimant = None;
            sparse::upsert(&tx, &indexed)?;
            let mut signal = Signal::approved(r.body.chars().take(320).collect::<String>());
            if !input.mask_personality {
                signal.personality = personality(view.traits.iter(), &r);
                policy.personality_enabled |= signal.personality.is_some();
            }
            policy.signals.insert(r.key.clone(), signal);
        }
        records.push(r);
    }
    tx.commit()?;
    let hits = sparse::search(&scratch, &view.partition, &query, allowed, 64)?;
    let mut exact = Vec::new();
    let mut text = Vec::new();
    let mut episodes = Vec::new();
    for hit in hits {
        let r = &view.docs[&hit.key].record;
        let body = format!("{}\n{}", r.title, r.body).to_lowercase();
        let relevance = priority(hit.score);
        let item = Hit {
            key: hit.key.clone(),
            strength: Some(relevance),
        };
        if body.contains(&query) {
            exact.push(Hit {
                key: hit.key.clone(),
                strength: Some(10_000),
            });
        }
        if input.ranker {
            if let Some(signal) = policy.signals.get_mut(&hit.key) {
                signal.rerank = Some(coverage(&query, &body));
            }
        }
        if r.kind == MemoryKind::Episodic {
            episodes.push(item.clone());
        }
        text.push(item);
    }
    channels[Channel::Exact as usize] = Some(exact);
    channels[Channel::Sparse as usize] = Some(text);
    if !input.mask_episodes {
        channels[Channel::Episode as usize] = Some(episodes);
    }
    if input.graph {
        expand(
            &request,
            &records,
            allowed,
            &mut channels,
            &mut policy,
            clock,
        )?;
    }
    let result = policy::select(
        &request,
        &request.authority,
        &records,
        &channels,
        &policy,
        clock.now().max(view.at),
    )
    .map_err(|_| budget())?;
    let mut results = Vec::new();
    for hit in result.results {
        if !allowed.contains(&hit.key) {
            return Err(StoreError::Stale);
        }
        let candidate = result
            .trace
            .candidates
            .iter()
            .find(|r| r.key == hit.key)
            .ok_or(StoreError::Stale)?;
        let doc = &view.docs[&hit.key];
        results.push(InspectionHit {
            token: token(&view.bounds, doc)?,
            title: doc.record.title.chars().take(100).collect(),
            item: hit.item,
            version: hit.key.version,
            sources: hit.evidence.len(),
            graph_paths: candidate.paths.len(),
            rerank: result
                .scores
                .get(&hit.key)
                .filter(|s| !s.protected)
                .and_then(|_| policy.signals.get(&hit.key)?.rerank),
            base: candidate.base,
            personality_delta: candidate.personality_delta,
            score: candidate.score,
        });
    }
    Ok(Inspection {
        checkpoint: input.checkpoint,
        watermark: input.watermark,
        eligible: allowed.len(),
        graph: input.graph,
        ranker: input.ranker,
        personality: policy.personality_enabled,
        empty: result.trace.empty,
        results,
    })
}
