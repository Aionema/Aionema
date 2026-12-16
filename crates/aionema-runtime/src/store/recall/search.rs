//! Synchronous, scoped recall. Only the already-authorized prefix competes
//! for ranking. Missing optional channels never cancel an ordinary turn.
mod formation;
#[cfg(test)]
mod tests;
mod topics;
use super::*;
use crate::{Context, EventKind, RecallTarget, dialogue::Transcript};
use aionema_memory::long_term::{
    graph::{Graph, Node, Seed},
    policy::{Channels, Hit, Policy, Signal},
    temporal::{self, Intent},
};
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReadMeta {
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) presentation: Option<String>,
    pub topics: Vec<String>,
    /// Positional binding for this planner call only. Never persist unselected lines.
    #[serde(skip)]
    offered: Vec<topics::Proof>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) selected_lines: Vec<topics::Proof>,
    pub recall: u16,
    pub filtered: u32,
    pub duplicates: u32,
    pub excluded: Vec<(RecordRef, policy::Exclusion)>,
    pub proofs: Vec<(RecordRef, String)>,
    pub dense: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<crate::VisualBasis>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<RecordRef>,
    pub historical: bool,
    pub known_at: i64,
    #[serde(default)]
    pub personality_adjusted: usize,
    #[serde(default)]
    pub personality_observed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) set_ranker: Option<rank_policy::Audit>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnRecall {
    pub results: Vec<RecallResult>,
    pub trace: RecallTrace,
    pub(crate) meta: ReadMeta,
}

pub(super) fn recipient(db: &Connection, s: &Snapshot, scope: &Scope) -> Result<String> {
    audience_digest(db, s, scope, s.subject.learning_version())
}

/// A preferences edit invalidates every pending draft but cannot undo a
/// confirmed mention. Keep all other recipient and category boundaries.
pub(super) fn presentation(db: &Connection, s: &Snapshot, scope: &Scope) -> Result<String> {
    let mut settings = s.subject.library.settings();
    settings.preferences = Default::default();
    settings.group_planning = Default::default();
    audience_digest(db, s, scope, settings)
}

fn audience_digest(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    learning: impl Serialize,
) -> Result<String> {
    archive::digest(&(
        s.global_model_binding(),
        s.replyer(),
        learning,
        s.subject.guidance_revision(),
        s.subject.room_generation(scope),
        s.subject.personality_version(scope),
        s.identity.serial(),
        rerank::fingerprint(db, s.birth().life_id),
    ))
}

fn request(
    db: &Connection,
    s: &Snapshot,
    ctx: &Context,
    tool: Option<&MemoryQuery>,
    now: i64,
) -> Result<Option<(RecallRequest, Intent)>> {
    let Some(chat) = ctx.chat.as_ref() else {
        return Ok(None);
    };
    let e = &ctx.question;
    let scope = &e.scope;
    let source = s.source_access(scope)?;
    let spontaneous = matches!(e.kind, EventKind::Initiative { .. });
    if s.is_shadow()
        || s.lifecycle != Lifecycle::Active
        || source.mode != access::Mode::Active
        || s.subject.external_profile(scope).is_none()
        || !s.subject.retrieve_for(e)
        || !ctx.knowledge.is_empty()
        || (!spontaneous && !personality::ordinary_message(e))
        || s.subject.withdrawn(&e.id)
        || s.subject.social.holds.contains_key(&e.id)
        || s.subject.social.superseded.contains_key(&e.id)
    {
        return Ok(None);
    }
    let watermark = s
        .trace()
        .iter()
        .position(|t| t.event == e.id && t.stage == crate::Stage::Observed)
        .ok_or(StoreError::Stale)?;
    let p = partition(s, scope);
    let generation: i64 = db.query_row(
        "SELECT COALESCE((SELECT generation FROM lm_views WHERE partition=?1),0)",
        [serde_json::to_string(&p)?],
        |r| r.get(0),
    )?;
    let authority = Authority {
        partition: p,
        purpose: Purpose::Planning,
        authorization: source.version as u64,
        recipient: recipient(db, s, scope)?,
        index_generation: generation as u64,
        watermark: watermark as u64,
    };
    let text = tool
        .and_then(|m| m.query.as_deref())
        .or_else(|| {
            if spontaneous {
                chat.referenced.as_ref().map(|line| line.text.as_str())
            } else {
                None
            }
        })
        .unwrap_or(&e.text);
    let mut intent = Intent::current(now);
    if let Some(q) = tool {
        if let Some(cutoff) = q.known_at_ms {
            if cutoff > now || cutoff > s.trace()[watermark].at {
                return Err(StoreError::Stale);
            }
            intent.as_of(cutoff);
        }
        if q.from_ms.is_some() || q.until_ms.is_some() {
            let period = Period {
                from: q.from_ms.unwrap_or(i64::MIN),
                until: q.until_ms,
            };
            if !period.valid() {
                return Err(StoreError::Stale);
            }
            intent.constrain(period);
        }
    }
    let operation = tool.map_or(Operation::Search, |m| m.operation);
    let trigger = if tool.is_some() {
        Trigger::Explicit
    } else if spontaneous {
        Trigger::Spontaneous
    } else {
        Trigger::Implicit
    };
    let deadline = now.saturating_add(if tool.is_some() { 400 } else { 180 });
    let mut budget = if tool.is_some() {
        Budget::deep(deadline)
    } else {
        Budget::daily(deadline)
    };
    if let Some(q) = tool {
        budget.limit = q.limit;
    } else {
        // A zero preference skips automatic retrieval while retaining the
        // authority and menu for an explicit read on the same planner call.
        budget.limit = usize::from(s.subject.library.settings().preferences.recall_limit.max(1));
    }
    Ok(Some((
        RecallRequest {
            authority,
            operation,
            trigger,
            query: text.into(),
            requester: e.speaker.clone(),
            target: None,
            current_event: Some(e.id.clone()),
            known_at: intent.known_at,
            valid: intent.valid,
            historical: intent.historical,
            allow_media: false,
            budget,
        },
        intent,
    )))
}

fn allowed(d: &Document, state: &Snapshot, r: &RecallRequest, view: &Transcript<'_>) -> bool {
    let record = &d.record;
    if !(d.recommendable(state)
        || (r.historical && record.status == Status::Superseded && d.enabled(state)))
    {
        return false;
    }
    if !record.evidence.iter().all(|v| {
        if v.direction == Direction::Delivery {
            d.origin == Origin::Unconfirmed && record.provenance == Provenance::SubjectDecision
                || view.contains(&crate::LineRef {
                    event: v.event.clone(),
                    from_subject: true,
                })
        } else {
            view.has_source(&v.event)
        }
    }) {
        return false;
    }
    if let Some(target) = r.target.as_deref() {
        let member = record.subject.as_deref() == Some(target)
            || record.subject.is_none() && record.participants.iter().any(|p| p == target);
        if !member {
            return false;
        }
    }
    if record.kind == MemoryKind::Social {
        // A selected account is not proof of attribution. Never expose a
        // third-party assertion as the selected person's own fact.
        let Some(target) = r.target.as_deref() else {
            return false;
        };
        let Some(claim) = &d.claim else {
            return false;
        };
        if claim.subject.as_deref() != Some(target)
            || !claim.is_current()
            || claim.disputed()
            || !matches!(
                claim.basis,
                crate::LearningBasis::SelfReport
                    | crate::LearningBasis::Observation
                    | crate::LearningBasis::ResearchEdit
                    | crate::LearningBasis::Continued
            )
        {
            return false;
        }
    }
    if matches!(
        d.origin,
        Origin::Decision | Origin::Unconfirmed | Origin::Review
    ) && r.operation != Operation::SelfHistory
    {
        return false;
    }
    // A prior generated answer describes the Life's own conduct only. It
    // must not serve as an independent source for a fact about a member.
    if d.origin == Origin::Delivered
        && !matches!(
            r.operation,
            Operation::SelfHistory | Operation::Episode | Operation::Evidence
        )
    {
        return false;
    }
    true
}

fn summary(doc: &Document) -> String {
    let r = &doc.record;
    let body = match doc.origin {
        Origin::Fact | Origin::Catalog(_) => format!("{} · {}", r.title, r.body),
        Origin::Decision => format!("Decision only: {}", r.body),
        Origin::Unconfirmed => format!("Delivery not confirmed: {}", r.body),
        Origin::Delivered => format!("Confirmed reply: {}", r.body),
        Origin::Commitment => format!(
            "{:?} · {}",
            doc.commitment
                .unwrap_or(initiative::CommitmentStatus::Unscheduled),
            r.body
        ),
        _ => r.body.clone(),
    };
    body.chars().take(500).collect()
}

fn hit(key: &RecordRef, strength: u16) -> Hit {
    Hit {
        key: key.clone(),
        strength: Some(strength),
    }
}

fn sort(rows: &mut Vec<Hit>) {
    rows.sort_by(|a, b| b.strength.cmp(&a.strength).then(a.key.cmp(&b.key)));
    rows.truncate(48);
}

fn relevant_for(op: Operation, d: &Document) -> bool {
    match op {
        Operation::Person => d.record.kind == MemoryKind::Social,
        Operation::Commitments => d.origin == Origin::Commitment,
        Operation::Episode => {
            matches!(d.origin, Origin::Episode | Origin::Message)
                || d.record.kind == MemoryKind::Episodic
        }
        Operation::SelfHistory => d.record.kind == MemoryKind::Autobiographical,
        _ => true,
    }
}

/// Independent of ordinal position. Very common fragments alone are weak
/// evidence in a long, otherwise unrelated message.
fn lexical(query: &sparse::text::Query, r: &MemoryRecord, bm25: f64) -> u16 {
    let (stream, _) = sparse::text::document([&r.title, &r.body].into_iter());
    let terms = stream.split_whitespace().collect::<BTreeSet<_>>();
    let matched = query
        .terms
        .iter()
        .filter(|t| terms.contains(t.as_str()))
        .count();
    if matched == 0 {
        return 0;
    }
    let coverage = matched as f64 / query.terms.len().max(1) as f64;
    let support = bm25.max(0.) / (1. + bm25.max(0.));
    (2400. + 4000. * coverage + 2600. * support + 400. * (matched.min(3) - 1) as f64).min(9700.)
        as u16
}

struct SearchView<'a> {
    records: &'a [MemoryRecord],
    intent: &'a Intent,
    request: &'a RecallRequest,
    context: &'a Context,
    tool: Option<&'a MemoryQuery>,
    visible: &'a BTreeSet<RecordRef>,
    docs: &'a network::Records,
    db: &'a Connection,
    dense_query: Option<&'a dense::Query>,
    cues: &'a [topics::Cue],
    started: Instant,
    at: i64,
}

fn ordered(view: SearchView<'_>, policy: &mut Policy) -> Result<(Channels, Option<String>)> {
    let SearchView {
        records,
        intent,
        request: r,
        context: ctx,
        tool,
        visible,
        docs,
        db,
        dense_query,
        cues,
        started,
        at,
    } = view;
    let partition = &r.authority.partition;
    let selected = |doc: &Document| {
        relevant_for(r.operation, doc)
            && tool
                .and_then(|t| t.kind)
                .is_none_or(|k| k == doc.record.kind)
    };
    let public: BTreeSet<_> = visible
        .iter()
        .filter(|k| selected(&docs[*k]))
        .cloned()
        .collect();
    let mut exact = vec![];
    let mut episode = vec![];
    let mut sparse_hits = vec![];
    let mut graph_hits = vec![];
    let mut dense_hits = None;
    let mut dense_generation = None;
    let pinned = tool.and_then(|query| query.ticket).and_then(|ticket| {
        ctx.chat
            .as_ref()?
            .recall
            .as_ref()?
            .results
            .iter()
            .find(|row| row.item.ticket == ticket)
    });
    // Keep the original question for automatic retrieval. A planner can
    // request a new query, individual history positions, or both. Never
    // infer topic membership or reinterpret a supplied position as a person.
    let mut relevance = HashMap::<RecordRef, u16>::new();
    let include_query = tool.is_none_or(|t| t.query.is_some() || t.history.is_empty());
    let queries = include_query
        .then_some(r.query.as_str())
        .into_iter()
        .chain(cues.iter().map(|cue| cue.text.as_str()));
    let lexical_available =
        !capacity::blocked(db, partition, "fts") && !capacity::blocked(db, partition, "records");
    for query in queries.filter(|_| lexical_available) {
        let text = sparse::text::Query::parse(query)?;
        for item in sparse::search_text(db, partition, query, &public, 48).unwrap_or_default() {
            let strength = lexical(&text, &docs[&item.key].record, item.score);
            if strength > 0 {
                let v = relevance.entry(item.key).or_default();
                *v = (*v).max(strength);
            }
        }
    }
    sparse_hits.extend(relevance.iter().map(|(key, &strength)| hit(key, strength)));
    sort(&mut sparse_hits);
    if let Some(q) = dense_query
        .filter(|q| include_query && q.event() == ctx.question.id && r.query == ctx.question.text)
    {
        if dense::current(db, partition, q).unwrap_or(false) {
            if let Some(rows) = capacity::dense(db, partition, q, &public, 48) {
                let mut dense = vec![];
                for item in rows {
                    if !item.score.is_finite() || item.score < 0.42 {
                        continue;
                    }
                    // Cosine is interpreted within a single service generation.
                    let v = (item.score.clamp(0., 1.) * 10000.).round() as u16;
                    relevance
                        .entry(item.key.clone())
                        .and_modify(|s| *s = (*s).max(v))
                        .or_insert(v);
                    dense.push(hit(&item.key, v));
                }
                dense_hits = Some(dense);
                dense_generation = records::dense_proof(db, partition, &ctx.question.id)?;
            }
        }
    }
    let quote = ctx
        .chat
        .as_ref()
        .and_then(|v| v.referenced.as_ref())
        .filter(|_| tool.is_none_or(|q| q.query.is_none() && q.history.is_empty()))
        .filter(|line| {
            !line.quote_unavailable
                && line.scope == ctx.question.scope
                && line.at <= r.known_at
                && matches!(&ctx.question.kind,EventKind::Message{reply_to:Some(link),..}
                if link.event.as_ref()==Some(&line.event) && link.to_subject==line.from_subject)
        });
    let mut times = temporal::hits(intent, records, 48);
    times.retain(|v| public.contains(&v.key));
    let is_period = intent.has_time();
    if !is_period && r.operation != Operation::Timeline {
        times.clear();
    }
    let mut selected_seeds = Vec::new();
    for key in &public {
        let doc = &docs[key];
        let row = &doc.record;
        let cited = pinned.is_some_and(|p| p.key == *key);
        let reference = quote.is_some_and(|q| {
            row.evidence.iter().any(|e| {
                e.event == q.event && (e.direction == Direction::Delivery) == q.from_subject
            })
        });
        let linked = cues.iter().any(|cue| cue.source(doc));
        let unfiltered = tool.is_some_and(|t| t.query.is_none() && t.history.is_empty());
        let person = r.operation == Operation::Person && r.target.is_some() && unfiltered;
        let goal = r.operation == Operation::Commitments
            && unfiltered
            && row.claimant.as_deref() == Some(r.target.as_deref().unwrap_or(&r.requester))
            && matches!(
                doc.commitment,
                Some(
                    initiative::CommitmentStatus::Pending
                        | initiative::CommitmentStatus::Unscheduled
                )
            );
        if cited || reference || person || goal {
            exact.push(hit(key, if goal { 9600 } else { 10000 }));
            if let Some(signal) = policy.signals.get_mut(key) {
                signal.protected = true;
                if reference {
                    signal.last_mentioned = None;
                }
            }
        }
        if linked {
            selected_seeds.push(key.clone());
        }
        if doc.origin == Origin::Episode
            || row.kind == MemoryKind::Episodic
            || doc.origin == Origin::Review
        {
            let strength = if cited {
                9500
            } else {
                relevance.get(key).copied().unwrap_or(0)
            };
            if strength > 0 {
                episode.push(hit(key, strength));
            }
        }
        if r.operation == Operation::SelfHistory
            && matches!(
                doc.origin,
                Origin::Delivered | Origin::Decision | Origin::Unconfirmed
            )
            && unfiltered
        {
            exact.push(hit(key, 8500));
        }
    }
    sort(&mut exact);
    sort(&mut episode);
    let mut seeds = BTreeMap::new();
    for key in selected_seeds.into_iter().take(24) {
        seeds.insert(Node::Record(key), 7500);
    }
    for h in exact
        .iter()
        .chain(&sparse_hits)
        .chain(&episode)
        .chain(dense_hits.iter().flatten())
        .take(24)
    {
        let w = h.strength.unwrap_or(0);
        if w >= 4000 {
            seeds.entry(Node::Record(h.key.clone())).or_insert(w);
        }
    }
    if let Some(person) = &r.target {
        seeds.insert(Node::Person(person.clone()), 9000);
    }
    if r.operation == Operation::Relations && seeds.is_empty() {
        seeds.insert(Node::Person(r.requester.clone()), 6500);
    }
    let seeds: Vec<_> = seeds
        .into_iter()
        .map(|(node, weight)| Seed { node, weight })
        .collect();
    let mut graph_available = false;
    if !seeds.is_empty() {
        if let Some(edges) = capacity::graph(db, partition, visible) {
            let view = Graph {
                records,
                visible,
                edges: &edges,
            };
            let mode = if tool.is_some() || r.operation == Operation::Relations {
                graph::Mode::Deep
            } else {
                graph::Mode::Local
            };
            let now = || at.saturating_add(started.elapsed().as_millis() as i64);
            if let Ok(walk) = view.search(r, &r.authority, &seeds, mode, now) {
                graph_available = true;
                for g in walk.into_iter().filter(|h| public.contains(&h.key)) {
                    let Some(signal) = policy.signals.get_mut(&g.key) else {
                        continue;
                    };
                    let endorse = relevance.get(&g.key).copied().unwrap_or(0);
                    let strength = if r.operation == Operation::Relations {
                        (6400. + g.score.clamp(0., 1.) * 2600.) as u16
                    } else {
                        endorse.max(3000)
                    };
                    signal.disputed |= g.disputed;
                    signal.conflicts.extend(g.conflicts.iter().cloned());
                    signal.paths.push(g.record_path());
                    graph_hits.push(hit(&g.key, strength));
                }
            }
        }
    }
    if r.operation == Operation::Evidence {
        let Some(pin) = pinned else {
            return Err(StoreError::Stale);
        };
        for key in std::iter::once(&pin.key).chain(&pin.parents) {
            if public.contains(key) {
                exact.push(hit(key, 10000));
            }
        }
        let retained = |h: &Hit| h.key == pin.key || pin.parents.contains(&h.key);
        exact.retain(retained);
        sparse_hits.clear();
        episode.clear();
        times.clear();
        graph_hits.clear();
        dense_hits = None;
    }
    let mut channels = [
        Some(exact),
        Some(sparse_hits),
        dense_hits,
        Some(episode),
        graph_available.then_some(graph_hits),
        (is_period || r.operation == Operation::Timeline).then_some(times),
        None,
    ];
    for hits in channels.iter_mut().flatten() {
        let mut seen = BTreeSet::new();
        hits.retain(|h| seen.insert(h.key.clone()));
    }
    Ok((channels, dense_generation))
}

fn dependencies(
    docs: &network::Records,
    decision: &policy::Decision,
    policy: &Policy,
    mut dependencies: BTreeSet<RecordRef>,
) -> Result<BTreeSet<RecordRef>> {
    for row in &decision.results {
        dependencies.insert(row.key.clone());
        dependencies.extend(row.parents.iter().cloned());
        if let Some(candidate) = decision.trace.candidates.iter().find(|c| c.key == row.key) {
            dependencies.extend(candidate.paths.iter().flatten().cloned());
        }
    }
    // Bind supporting versions even when the supporting message itself
    // did not fit the reply budget or made no channel hit.
    if decision.trace.trigger != Trigger::Explicit {
        let witnesses: Vec<_> = dependencies
            .iter()
            .filter_map(|k| policy.signals.get(k))
            .flat_map(|s| {
                s.formation_sources.iter().chain(
                    s.lifecycle
                        .iter()
                        .flat_map(|curve| curve.supporting_records()),
                )
            })
            .cloned()
            .collect();
        dependencies.extend(witnesses);
    }
    // Every contextualized score depends on the full cohort. Also retain
    // transitive ancestors, including a parent with no channel hit of its own.
    let mut pending: Vec<_> = dependencies.iter().cloned().collect();
    while let Some(k) = pending.pop() {
        if let Some(doc) = docs.get(&k) {
            for ancestor in doc.record.parents.iter().chain(
                doc.record
                    .evidence
                    .iter()
                    .filter_map(|e| e.amendment.as_ref()),
            ) {
                if dependencies.insert(ancestor.clone()) {
                    pending.push(ancestor.clone());
                }
            }
        }
    }
    Ok(dependencies)
}

fn proofs(
    docs: &network::Records,
    keys: BTreeSet<RecordRef>,
    pictures: &[RecordRef],
) -> Result<Vec<(RecordRef, String)>> {
    keys.into_iter()
        .filter(|k| !pictures.contains(k))
        .map(|k| {
            let doc = docs.get(&k).ok_or(StoreError::Stale)?;
            Ok((k, records::fingerprint(doc)?))
        })
        .collect()
}

fn search(
    db: &Connection,
    s: &Snapshot,
    ctx: &Context,
    tool: Option<&MemoryQuery>,
    host: Option<&Ledger>,
    images: Option<(&crate::VisualBasis, &[visual::VisualItem])>,
    at: i64,
) -> Result<Option<TurnRecall>> {
    let started = Instant::now();
    let Some((mut r, intent)) = request(db, s, ctx, tool, at)? else {
        return Ok(None);
    };
    let scope = &r.authority.partition.scope;
    let Some(chat) = ctx.chat.as_ref() else {
        return Ok(None);
    };
    let ambiguous = matches!(
        chat.recall_target,
        Some(RecallTarget::Unknown | RecallTarget::Ambiguous)
    );
    let view = Transcript::new(&s.subject, scope, Some(&ctx.question.id));
    let selected = if let Some(tool) = tool {
        topics::Selection::resolve(s, &view, ctx, tool, r.known_at)?
    } else {
        topics::Selection::default()
    };
    r.target = selected.target;
    let mut policy = Policy {
        preferences: s.subject.library.settings().preferences,
        identity_ambiguous: ambiguous,
        spontaneous_allowed: r.trigger == Trigger::Spontaneous,
        ..Policy::default()
    };
    let mut meta = ReadMeta {
        event: ctx.question.id.clone(),
        offered: if tool.is_none() {
            topics::offer(s, ctx)?
        } else {
            vec![]
        },
        selected_lines: selected.proofs,
        known_at: r.known_at,
        historical: r.historical,
        ..Default::default()
    };
    if tool.is_none() && policy.preferences.recall_limit == 0 {
        // Keep only the turn authority and issued history positions so an
        // explicit read can still use the one-call continuation.
        let empty = policy::select(&r, &r.authority, &[], &Default::default(), &policy, at)
            .map_err(|_| StoreError::Budget("memory selection"))?;
        return Ok(Some(TurnRecall {
            trace: empty.trace,
            results: empty.results,
            meta,
        }));
    }
    meta.presentation = Some(presentation(db, s, scope)?);
    let mut docs = capacity::documents(db, s, scope)?;
    let mut position = BTreeMap::new();
    if let Some((basis, pictures)) = images.filter(|_| tool.is_none() && r.target.is_none()) {
        if visual::turn_basis_valid(db, s, scope, basis, &ctx.question.id)? {
            meta.visual = Some(basis.clone());
            r.allow_media = true;
            policy.media_query = true;
            for (i, picture) in pictures.iter().enumerate() {
                if picture.event == ctx.question.id || !basis.sources.contains(&picture.evidence())
                {
                    continue;
                }
                let Some(seq) = s
                    .trace()
                    .iter()
                    .position(|t| t.event == picture.event && t.stage == crate::Stage::Observed)
                else {
                    continue;
                };
                if let Some(record) =
                    media::memory_record(picture, &r.authority.partition, seq as u64 + 1)
                {
                    position.insert(record.key.clone(), i + 1);
                    docs.insert(record.key.clone(), Document::new(record, Origin::Picture));
                }
            }
        }
    }
    // A follow-up cannot expose another speaker's commitments, resurrect
    // an expired item, or disclose post-cutoff status as historical truth.
    let goals =
        if r.operation == Operation::Commitments && tool.is_some_and(|t| t.known_at_ms.is_none()) {
            let offered = chat.commitments.as_deref().unwrap_or_default();
            s.scheduled_items(scope, at)
                .into_iter()
                .filter(|v| {
                    matches!(
                        v.status,
                        initiative::CommitmentStatus::Pending
                            | initiative::CommitmentStatus::Unscheduled
                    ) && v.commitment.speaker == r.requester
                        && offered.contains(&v.commitment)
                })
                .map(|v| v.commitment)
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
    let count = docs.len();
    docs.retain(|key, d| {
        if d.origin == Origin::Commitment
            && !goals.iter().any(|goal| {
                d.record.body == goal.item
                    && [&goal.origin, &goal.anchor]
                        .iter()
                        .all(|id| d.record.evidence.iter().any(|e| &e.event == *id))
            })
        {
            return false;
        }
        let eligible = if d.origin == Origin::Picture {
            // The visual channel has a separate, live consent and version check.
            // Generic text eligibility must continue to reject every picture.
            r.allow_media
                && position.contains_key(key)
                && meta.visual.is_some()
                && d.record.evidence.iter().all(|e| view.has_source(&e.event))
        } else {
            allowed(d, s, &r, &view)
        };
        intent.accepts(&d.record)
            && eligible
            && r.admits(&d.record, &r.authority, at, |_| true, |_| true)
                .is_ok()
    });
    // A summary cannot widen the set of permitted sources, including when a
    // user disables one learning category between two turns.
    loop {
        let keys = docs.keys().cloned().collect::<BTreeSet<_>>();
        docs.retain(|_, d| d.record.parents.iter().all(|k| keys.contains(k)));
        if docs.len() == keys.len() {
            break;
        }
    }
    meta.filtered = count.saturating_sub(docs.len()) as u32;
    let visible = docs.keys().cloned().collect::<BTreeSet<_>>();
    let records = docs.values().map(|d| d.record.clone()).collect::<Vec<_>>();
    let lifecycles = network::active_lifecycles(db, &r.authority.partition, s, &docs)?;
    let recent = records::mentions(db, s, &r.authority, &view, &docs, at)?;
    let mut formation_sources = if tool.is_none() && policy.preferences.learning_threshold > 1 {
        formation::sources(s, &docs, r.known_at)
    } else {
        BTreeMap::new()
    };
    let cues = &selected.cues;
    policy.topics = cues
        .iter()
        .map(|cue| policy::Topic {
            key: cue.line.event.clone(),
            ..policy::Topic::default()
        })
        .collect();
    for (key, d) in &docs {
        let mut signal = if let Some(index) = position.get(key) {
            meta.pictures.push(key.clone());
            // Only a scoped reference, never a copy of the OCR or description.
            Signal::approved(format!(
                "See approved chat.pictures entry {index} (one-based)."
            ))
        } else {
            Signal::approved(summary(d))
        };
        signal.lifecycle = lifecycles.get(key).cloned();
        signal.formation_sources = formation_sources.remove(key).unwrap_or_default();
        signal.last_mentioned = recent.get(key).copied();
        signal.disputed = d.record.status == Status::Disputed;
        if d.origin == Origin::Commitment {
            signal.protected = true;
        }
        policy.signals.insert(key.clone(), signal);
    }
    let gate = policy::trigger(&r, &policy, at);
    let channels = if gate.empty.is_some() {
        std::array::from_fn(|_| None)
    } else {
        let (mut channels, generation) = ordered(
            SearchView {
                records: &records,
                intent: &intent,
                request: &r,
                context: ctx,
                tool,
                visible: &visible,
                docs: &docs,
                db,
                dense_query: host.and_then(|h| h.dense_query.as_ref()),
                cues,
                started,
                at,
            },
            &mut policy,
        )?;
        if meta.visual.is_some() {
            let mut photos = meta
                .pictures
                .iter()
                .map(|k| hit(k, 9500 - position[k].min(3) as u16 * 300))
                .collect::<Vec<_>>();
            sort(&mut photos);
            channels[Channel::Multimodal as usize] = Some(photos);
        }
        meta.dense = generation;
        for (k, v) in rerank::scores(db, &r, &records, &channels, &policy) {
            if let Some(s) = policy.signals.get_mut(&k) {
                s.rerank = Some(v);
            }
        }
        channels
    };
    #[cfg(feature = "ethos5m")]
    if let Some(rank) = host
        .and_then(|h| h.memory_ranking.as_ref())
        .filter(|v| v.is_current())
    {
        meta.personality_adjusted =
            rank.apply_ranked(&r, &r.authority, &records, &channels, &mut policy);
        if !rank.is_current() {
            policy.personality_enabled = false;
            for signal in policy.signals.values_mut() {
                signal.personality = None;
            }
            meta.personality_adjusted = 0;
            meta.personality_observed = 0;
        }
    }
    let mut decision = policy::select(&r, &r.authority, &records, &channels, &policy, at)
        .map_err(|_| StoreError::Budget("memory selection"))?;
    let baseline_keys = dependencies(&docs, &decision, &policy, BTreeSet::new())?;
    meta.proofs = proofs(&docs, baseline_keys, &meta.pictures)?;
    let baseline_ms = started.elapsed().as_millis() as u64;
    if at.saturating_add(baseline_ms as i64) >= r.budget.deadline_ms {
        decision.results.clear();
        decision.trace.tokens = 0;
        decision.trace.empty = Some(EmptyReason::Budget);
        meta.proofs.clear();
    }
    #[cfg(feature = "ethos5m")]
    if let Some(rank) = host
        .and_then(|h| h.memory_ranking.as_ref())
        .filter(|v| v.selector.is_some())
    {
        // The baseline is complete before spending any of the additional
        // local-encoder allowance. Never extend the message's own lifetime.
        let mut set_request = r.clone();
        let due = match ctx.question.kind {
            EventKind::Initiative { deadline, .. } | EventKind::Message { deadline, .. } => {
                deadline
            }
            _ => r.budget.deadline_ms,
        };
        set_request.budget.deadline_ms = due.min(
            at.saturating_add(baseline_ms as i64)
                .saturating_add(if tool.is_some() { 1200 } else { 750 }),
        );
        let selection = neural::Selection {
            db,
            state: s,
            request: &set_request,
            context: ctx,
            records: &records,
            docs: &docs,
            policy: &policy,
            started,
            at,
        };
        let mut proposed = decision.clone();
        if let Some((mut audit, keys)) = selection.run(rank, &mut proposed) {
            let evaluated = if audit.steps > 0 && audit.fallback.is_none() {
                dependencies(&docs, &proposed, &policy, keys)
                    .and_then(|k| proofs(&docs, k, &meta.pictures))
            } else {
                Ok(Vec::new())
            };
            let failure = if evaluated.is_err() {
                Some("incomplete")
            } else if !rank.is_current() || !audit.current(db, s) {
                Some("stale")
            } else if started.elapsed().as_millis()
                >= set_request.budget.deadline_ms.saturating_sub(at).max(0) as u128
            {
                Some("timeout")
            } else {
                None
            };
            if let Some(reason) = failure {
                audit.fallback = Some(reason.into());
                audit.stopped = "fallback".into();
                audit.personal = false;
                audit.order.clear();
                audit.graph = None;
            } else if audit.applies() {
                meta.proofs = evaluated?;
                decision = proposed;
            } else if audit.mode == rank_policy::Setting::Observe && audit.fallback.is_none() {
                meta.personality_observed = audit.candidates;
                audit.observed = evaluated?;
            }
            meta.set_ranker = Some(audit);
        }
    }
    decision.trace.elapsed_ms = started.elapsed().as_millis() as u64;
    meta.recall = if r.trigger == Trigger::Implicit {
        decision
            .scores
            .values()
            .map(|s| s.relevance)
            .max()
            .unwrap_or_default()
    } else {
        decision.recall
    };
    // Topic keys are opaque. Resolve approved labels only in the local UI.
    meta.topics = decision.topics;
    meta.excluded = decision
        .scores
        .iter()
        .filter_map(|(key, s)| Some((key.clone(), s.excluded?)))
        .collect();
    meta.duplicates = meta
        .excluded
        .iter()
        .filter(|(_, r)| *r == policy::Exclusion::Duplicate)
        .count() as u32;
    for candidate in &mut decision.trace.candidates {
        candidate.injected = decision.results.iter().any(|r| r.key == candidate.key);
    }
    Ok(Some(TurnRecall {
        trace: decision.trace,
        results: decision.results,
        meta,
    }))
}

pub(in crate::store) fn search_tool(
    host: &Ledger,
    db: &Connection,
    s: &Snapshot,
    ctx: &Context,
    tool: &MemoryQuery,
    at: i64,
) -> Result<Option<TurnRecall>> {
    let Some(automatic) = ctx.chat.as_ref().and_then(|c| c.recall.as_ref()) else {
        return Ok(None);
    };
    if !tool_current(db, s, ctx, automatic, at)? {
        return Err(StoreError::Stale);
    }
    search(db, s, ctx, Some(tool), Some(host), None, at)
}

pub(in crate::store) fn tool_current(
    db: &Connection,
    state: &Snapshot,
    ctx: &Context,
    result: &TurnRecall,
    at: i64,
) -> Result<bool> {
    if result.meta.event != ctx.question.id
        || result.trace.authority.partition.scope != ctx.question.scope
        || result.meta.known_at > at
    {
        return Ok(false);
    }
    records::valid(db, state, &result.trace.authority, &result.meta, None)
}

impl Ledger {
    pub(in crate::store) fn recall_current(&self, ctx: &Context, now: i64) -> bool {
        let Some(read) = ctx.chat.as_ref().and_then(|c| c.recall.as_ref()) else {
            return true;
        };
        let check = || -> Result<bool> {
            let tx = self.connection.unchecked_transaction()?;
            let state = Self::read(&tx)?;
            let ok = tool_current(&tx, &state, ctx, read, now)?;
            tx.commit()?;
            Ok(ok)
        };
        check().unwrap_or(false)
    }

    pub(in crate::store) fn prepare_recall(
        &self,
        s: &Snapshot,
        ctx: &mut Context,
        at: i64,
        visual: Option<&crate::VisualBasis>,
    ) {
        if ctx.chat.is_none() || s.subject.external_profile(&ctx.question.scope).is_none() {
            return;
        }
        let p = partition(s, &ctx.question.scope);
        // Embeddings and the lexical index are optional at the call boundary.
        // A failed job cannot suppress the external planner.
        storage::warm(&self.connection, &p, 128);
        let visual = visual.filter(|_| s.subject.library.settings().preferences.recall_limit > 0);
        let photos = visual.and_then(|basis| {
            basis
                .sources
                .iter()
                .map(|source| {
                    self.lookup_picture(&basis.generation, &p.scope, &source.event)
                        .ok()
                        .flatten()
                        .filter(|v| v.evidence() == *source)
                })
                .collect::<Option<Vec<_>>>()
        });
        let images = visual.zip(photos.as_deref());
        let load = || -> Result<Option<TurnRecall>> {
            let tx = self.connection.unchecked_transaction()?;
            let live = Self::read(&tx)?;
            if live.birth().life_id != s.birth().life_id
                || live.event(&ctx.question.id) != Some(&ctx.question)
                || live.source_access(&ctx.question.scope)?
                    != s.source_access(&ctx.question.scope)?
                || recipient(&tx, s, &ctx.question.scope)?
                    != recipient(&tx, &live, &ctx.question.scope)?
            {
                return Err(StoreError::Stale);
            }
            let result = search(&tx, &live, ctx, None, Some(self), images, at)?;
            tx.commit()?;
            Ok(result)
        };
        if let Ok(result) = load() {
            if let Some(view) = &mut ctx.chat {
                view.recall = result;
            }
        }
    }
}
