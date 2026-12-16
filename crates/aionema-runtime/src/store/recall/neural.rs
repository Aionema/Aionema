//! The learned selector operates only on the already admitted, single-room
//! window. All model inputs and contextual scores die at the end of the turn.
use super::*;
use crate::{
    Context, EventKind,
    ethos::memory_ranking::{MemoryRanking, Selector, input},
};
use aionema_life::recall_features::Measurements;
use aionema_memory::long_term::{
    graph::{Node, Relation},
    policy::{Decision, Policy, SetWindow},
};
use rank_policy::{Audit, Setting};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

type Outcome<T> = std::result::Result<T, &'static str>;

fn id(key: &RecordRef) -> String {
    format!("{}:{}", key.version, key.id)
}

fn relations(
    db: &Connection,
    r: &RecallRequest,
    window: &SetWindow,
    audit: &mut Audit,
) -> input::Graph {
    let visible = window
        .candidates()
        .iter()
        .map(|row| row.key.clone())
        .collect::<BTreeSet<_>>();
    let mut graph = input::Graph::default();
    let part = &r.authority.partition;
    let edges = capacity::graph(db, part, &visible)
        .and_then(|edges| {
            let stamp = archive::digest(&edges).ok()?;
            graph.nodes = visible.iter().map(id).collect();
            audit.graph = Some((part.clone(), visible.clone(), stamp));
            Some(edges)
        })
        .unwrap_or_default();
    for edge in edges {
        if edge.sequence > r.authority.watermark
            || edge.known.from > r.known_at
            || edge.known.until.is_some_and(|until| until <= r.known_at)
        {
            continue;
        }
        let (Node::Record(a), Node::Record(b)) = (&edge.from, &edge.to) else {
            continue;
        };
        if a == b || !visible.contains(a) || !visible.contains(b) {
            continue;
        }
        let kind = match edge.relation {
            Relation::Supports => input::Edge::Supports,
            Relation::Refutes => input::Edge::Refutes,
            Relation::Corrects | Relation::Supersedes => input::Edge::Revises,
            Relation::Causes => input::Edge::Causes,
            Relation::ReplyTo => input::Edge::Quotes,
            _ => input::Edge::Link,
        };
        graph.edges.push((id(a), id(b), kind));
    }
    for (i, a) in window.candidates().iter().enumerate() {
        for b in &window.candidates()[..i] {
            if a.evidence == b.evidence && a.item.kind == b.item.kind {
                graph.exclusive.insert((id(&a.key), id(&b.key)));
            }
        }
    }
    graph
}

fn cap(r: &RecallRequest, doc: &Document) -> f32 {
    if doc.origin == Origin::Commitment
        || doc.origin == Origin::Fact
        || r.target.is_some()
        || r.valid.is_some()
        || doc.record.confidence < 5000
        || matches!(
            r.operation,
            Operation::Timeline | Operation::Commitments | Operation::Evidence | Operation::Person
        )
    {
        return 0.;
    }
    let kind = match doc.record.kind {
        MemoryKind::Prospective | MemoryKind::Social => 0.0_f32,
        MemoryKind::Semantic => 0.05,
        MemoryKind::Episodic => 0.2,
        MemoryKind::Autobiographical => 0.4,
        MemoryKind::Expressive => 0.3,
    };
    let intent = if r.operation == Operation::Episode {
        0.2
    } else if r.trigger == Trigger::Implicit {
        0.3
    } else {
        0.4
    };
    kind.min(intent)
}

/// A miss can only encode the approved summary. There is no cross-query
/// cache for newly encoded text. Limit work before the caller's deadline.
struct Vectors<'a> {
    ranking: &'a MemoryRanking,
    selector: &'a Selector,
    transient: BTreeMap<String, Vec<f32>>,
}

impl Vectors<'_> {
    fn get(&mut self, source: Option<&str>, text: &str) -> Outcome<Vec<f32>> {
        let text = text.trim();
        if let Some(v) = source.and_then(|id| self.ranking.cached_vector(id, text)) {
            return Ok(v.to_vec());
        }
        if let Some(row) = self.transient.get(text) {
            return Ok(row.clone());
        }
        if text.is_empty() || text.len() > 2048 {
            return Err("missing_vector");
        }
        if self.transient.len() >= 6 {
            return Err("capacity");
        }
        let value = self
            .selector
            .encoder
            .encoder
            .encode(text)
            .map_err(|_| "missing_vector")?
            .embedding;
        self.transient.insert(text.into(), value.clone());
        Ok(value)
    }
}

pub(super) struct Selection<'a> {
    pub db: &'a Connection,
    pub state: &'a Snapshot,
    pub request: &'a RecallRequest,
    pub context: &'a Context,
    pub records: &'a [MemoryRecord],
    pub docs: &'a network::Records,
    pub policy: &'a Policy,
    pub started: Instant,
    pub at: i64,
}

impl Selection<'_> {
    fn timely(&self) -> bool {
        self.started.elapsed().as_millis()
            < self
                .request
                .budget
                .deadline_ms
                .saturating_sub(self.at)
                .max(0) as u128
    }

    fn encode(
        &self,
        window: &SetWindow,
        decision: &Decision,
        ranking: &MemoryRanking,
        selector: &Selector,
        audit: &mut Audit,
    ) -> Outcome<aionema_life::memory_set::Input> {
        let r = self.request;
        let mut vectors = Vectors {
            ranking,
            selector,
            transient: BTreeMap::new(),
        };
        let query = vectors.get(r.current_event.as_deref(), &r.query)?;
        let mut rows = Vec::new();
        let meanings = self.state.subject.meanings();
        let reviewed: BTreeSet<_> = self
            .state
            .trace()
            .iter()
            .take(r.authority.watermark as usize)
            .filter(|t| {
                matches!(
                    t.stage,
                    crate::Stage::Decision {
                        model_call: Some(_),
                        ..
                    }
                ) && !t.outdated()
            })
            .map(|t| t.event.as_str())
            .collect();
        // Pre-planning queries normally have no assessment. Never infer tags
        // or a goal from the query text, another room or a generated summary.
        let query_meaning = r
            .current_event
            .as_deref()
            .and_then(|id| meanings.get(id).copied());
        for (off, selected) in window.candidates().iter().enumerate() {
            if !self.timely() {
                return Err("timeout");
            }
            let key = &selected.key;
            let source = self.docs.get(key).ok_or("incomplete")?;
            let record = &source.record;
            let scores = decision.scores.get(key).ok_or("incomplete")?;
            let candidate = decision
                .trace
                .candidates
                .iter()
                .find(|c| c.key == *key)
                .ok_or("incomplete")?;
            let single = match selected.evidence.as_slice() {
                [e] if e.direction == Direction::Incoming
                    && e.amendment.is_none()
                    && e.span.is_none()
                    && e.media_sha256.is_none()
                    && selected.parents.is_empty() =>
                {
                    Some(e.event.as_str())
                }
                _ => None,
            };
            let vector = vectors.get(single, &selected.item.summary)?;
            let evidence: BTreeSet<_> = selected.evidence.iter().map(|e| e.event.clone()).collect();
            let subject = record.subject.clone();
            let quoted = matches!(&self.context.question.kind,EventKind::Message{reply_to:Some(link),..}
                if link.event.as_ref().is_some_and(|event|evidence.contains(event)));
            let meaning = record
                .evidence
                .first()
                .filter(|e| {
                    source.origin == Origin::Message
                        && e.direction == Direction::Incoming
                        && e.amendment.is_none()
                        && reviewed.contains(e.event.as_str())
                })
                .and_then(|e| meanings.get(e.event.as_str()).copied());
            let goal = meaning.and_then(|m| m.goal.clone());
            let entities = meaning
                .zip(query_meaning)
                .into_iter()
                .flat_map(|(m, q)| {
                    m.tags
                        .iter()
                        .filter(|tag| q.tags.contains(tag))
                        .chain(m.goal.iter().filter(|goal| q.goal.as_ref() == Some(goal)))
                        .cloned()
                })
                .collect();
            let open_goal = meaning.and_then(|m| m.progress).map(|p| p.step < p.total);
            let valid_at = record.valid.map(|v| v.from);
            let mut features = Measurements {
                ranks: candidate.ranks,
                same_target: r.target.as_ref().zip(subject.as_ref()).map(|(a, b)| a == b),
                same_topic: r.authority.partition.scope.topic.as_ref().map(|_| true),
                quoted_ancestor: quoted,
                time_match: r.valid.zip(record.valid).map(|(a, b)| a.intersects(b)),
                participated: record
                    .evidence
                    .iter()
                    .any(|e| matches!(e.direction, Direction::Delivery | Direction::Decision)),
                shared: source.shared,
                open_goal: open_goal.unwrap_or_default(),
                commitment: source.origin == Origin::Commitment,
                latest_revision: record.known.until.is_none(),
                direct_evidence: single.is_some(),
                conflict: selected.item.disputed,
                independent_support: 0,
                age_ms: valid_at
                    .or(Some(record.known.from))
                    .filter(|&t| t <= r.known_at)
                    .map(|t| r.known_at.abs_diff(t)),
                importance: f32::from(record.importance) / 10000.,
                accessibility: f32::from(scores.accessibility) / 10000.,
                explicit: r.trigger == Trigger::Explicit,
                original: source.origin == Origin::Message,
            }
            .features();
            // The number of pointers never proves independent corroboration.
            features[18] = None;
            features[13] = open_goal.map(f32::from);
            let past = single
                .filter(|_| meaning.is_some())
                .and_then(|event| rank_policy::past(self.db, self.state, &selector.policy, event));
            let episode = source
                .group
                .as_ref()
                .and_then(|g| g.parent_id.clone())
                .or_else(|| (source.origin == Origin::Episode).then(|| record.key.id.clone()));
            let fact = (source.origin == Origin::Fact).then(|| record.title.clone());
            rows.push(input::Candidate {
                id: id(key),
                revision: key.version,
                vector,
                features,
                past,
                episode,
                subject,
                fact,
                goal,
                valid_at,
                recorded_at: Some(record.known.from),
                evidence,
                entities,
                cost: window.costs()[off],
                cap: cap(r, source),
            });
        }
        let graph = relations(self.db, r, window, audit);
        input::build(
            &query,
            &rows,
            Some(&graph),
            selector.signals.as_ref(),
            window.remaining(),
            rows.len(),
        )
        .map_err(|_| "incomplete")
    }

    fn propose(
        &self,
        ranking: &MemoryRanking,
        selector: &Selector,
        base: &Decision,
        audit: &mut Audit,
    ) -> Outcome<(Option<Decision>, BTreeSet<RecordRef>)> {
        let r = self.request;
        if r.historical
            || r.target.is_some()
            || r.valid.is_some()
            || matches!(
                r.operation,
                Operation::Timeline
                    | Operation::Person
                    | Operation::Evidence
                    | Operation::Commitments
            )
        {
            return Err("not_applicable");
        }
        if !self.timely() {
            return Err("timeout");
        }
        if !ranking.permits(r) {
            return Err("stale");
        }
        let window = policy::set_window(r, self.records, self.policy, base, self.at)
            .map_err(|_| "incomplete")?;
        audit.candidates = window.candidates().len();
        if audit.candidates == 0 {
            audit.stopped = if base.results.is_empty() {
                "empty"
            } else {
                "protected"
            }
            .into();
            return Ok((None, BTreeSet::new()));
        }
        let input = self.encode(&window, base, ranking, selector, audit)?;
        audit.pattern = input.pattern;
        if !self.timely() {
            return Err("timeout");
        }
        if !ranking.permits(r) {
            return Err("stale");
        }
        let model = &selector.model.ranker;
        let result = model.infer(&input).map_err(|_| "model")?;
        if !self.timely() {
            return Err("timeout");
        }
        if !ranking.permits(r) {
            return Err("stale");
        }
        let mut dependencies = BTreeSet::new();
        for candidate in window.candidates() {
            dependencies.insert(candidate.key.clone());
            if let Some(life) = self
                .policy
                .signals
                .get(&candidate.key)
                .and_then(|s| s.lifecycle.as_ref())
            {
                dependencies.extend(
                    life.supporting_records()
                        .filter(|k| self.docs.contains_key(*k))
                        .cloned(),
                );
            }
            dependencies.extend(candidate.parents.iter().cloned());
            if let Some(c) = base
                .trace
                .candidates
                .iter()
                .find(|c| c.key == candidate.key)
            {
                dependencies.extend(c.paths.iter().flatten().cloned());
            }
        }
        let order: Vec<_> = result
            .order
            .iter()
            .copied()
            .filter(|&i| result.probabilities[i][2] > model.mention_threshold())
            .collect();
        audit.order = order
            .iter()
            .map(|&i| window.candidates()[i].key.clone())
            .collect();
        audit.stopped = if result.steps.last().is_some_and(|v| v.choice.is_none()) {
            "stop"
        } else if result.order.len() == input.budget[0] {
            "limit"
        } else if result.order.iter().map(|&i| input.cost[i]).sum::<usize>() == input.budget[1] {
            "budget"
        } else {
            "complete"
        }
        .to_owned();
        audit.steps = result.steps.len();
        audit.personal = result
            .steps
            .iter()
            .any(|step| step.delta.iter().any(|d| *d != 0.));
        if selector.policy.mode == Setting::Observe {
            return Ok((None, dependencies));
        }
        let mut decision = base.clone();
        window
            .apply(&mut decision, &order)
            .map_err(|_| "incomplete")?;
        Ok((Some(decision), dependencies))
    }

    pub fn run(
        &self,
        rank: &MemoryRanking,
        decision: &mut Decision,
    ) -> Option<(Audit, BTreeSet<RecordRef>)> {
        let selector = rank.selector.as_ref()?;
        let mut report = Audit {
            mode: selector.policy.mode,
            version: selector.policy.version,
            ..Default::default()
        };
        let keys = match self.propose(rank, selector, decision, &mut report) {
            Ok((replacement, keys)) => {
                if let Some(next) = replacement {
                    *decision = next;
                }
                keys
            }
            Err(reason) => {
                report.stopped = "fallback".into();
                report.fallback = Some(reason.into());
                report.personal = false;
                report.order.clear();
                report.graph = None;
                BTreeSet::new()
            }
        };
        Some((report, keys))
    }
}
