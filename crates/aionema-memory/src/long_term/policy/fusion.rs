use super::*;
use std::collections::VecDeque;

const PER_CHANNEL: u32 = 64;
const RRF_K: f64 = 60.0;
const FINALISTS: usize = 48;
pub(super) type Records<'a> = BTreeMap<&'a RecordRef, &'a MemoryRecord>;

/// Engineering priors in Channel::ALL order. A zero weight disables a lane.
pub fn weights(operation: Operation, media: bool) -> [u16; 7] {
    let mut w = match operation {
        Operation::Search => [16, 13, 12, 8, 7, 6, 6],
        Operation::Timeline => [20, 10, 8, 12, 7, 28, 5],
        Operation::Person | Operation::Commitments => [28, 12, 9, 10, 8, 18, 4],
        Operation::Evidence => [34, 12, 7, 8, 7, 16, 6],
        Operation::Episode => [12, 12, 21, 26, 10, 14, 9],
        Operation::Relations => [15, 10, 12, 12, 30, 9, 3],
        Operation::SelfHistory => [16, 10, 12, 22, 10, 17, 5],
    };
    if media {
        w[Channel::Multimodal as usize] = 35;
    }
    w
}

// Require complete parent and amendment closure before assigning ranks. Never
// let an unavailable row consume a position or leak into a diagnostic path.
pub(super) fn admitted<'a>(
    rows: &'a [MemoryRecord],
    request: &RecallRequest,
    current: &Authority,
    now: i64,
) -> Records<'a> {
    let mut candidates = Records::new();
    let mut ambiguous = BTreeSet::new();
    let mut versions = BTreeMap::new();
    for row in rows {
        if request
            .admits(row, current, now, |_| true, |_| true)
            .is_err()
        {
            continue;
        }
        // At one knowledge instant an object cannot have two active versions.
        // Reject inconsistent overlap instead of silently choosing a value.
        if let Some(other) = versions.insert(&row.key.id, &row.key) {
            if other != &row.key {
                ambiguous.insert(other);
                ambiguous.insert(&row.key);
            }
        }
        if candidates
            .insert(&row.key, row)
            .is_some_and(|prior| prior != row)
        {
            ambiguous.insert(&row.key);
        }
    }
    let mut unmet = BTreeMap::new();
    let mut children: BTreeMap<&RecordRef, Vec<&RecordRef>> = BTreeMap::new();
    let mut ready = VecDeque::new();
    for (&key, row) in &candidates {
        if ambiguous.contains(key) {
            continue;
        }
        let dependencies: BTreeSet<_> = row
            .parents
            .iter()
            .chain(row.evidence.iter().filter_map(|e| e.amendment.as_ref()))
            .filter(|&p| p != key)
            .collect();
        if dependencies.is_empty() {
            ready.push_back(key);
        } else {
            unmet.insert(key, dependencies.len());
            for parent in dependencies {
                children.entry(parent).or_default().push(key);
            }
        }
    }
    let mut visible = Records::new();
    while let Some(key) = ready.pop_front() {
        visible.insert(key, candidates[key]);
        for child in children.remove(key).unwrap_or_default() {
            let count = unmet.get_mut(child).expect("registered parent");
            *count -= 1;
            if *count == 0 {
                ready.push_back(child);
            }
        }
    }
    visible
}

struct Board {
    ranks: [Option<u32>; 7],
    strength: Option<u16>,
    rrf: f64,
}

fn paths(
    signal: &Signal,
    key: &RecordRef,
    visible: &Records<'_>,
    request: &RecallRequest,
) -> Vec<Vec<RecordRef>> {
    signal
        .paths
        .iter()
        .filter(|path| {
            request.budget.hops > 0
                && path.len() <= 2 * request.budget.hops + 1
                && path.last() == Some(key)
                && path.iter().all(|k| visible.contains_key(k))
        })
        .take(4)
        .cloned()
        .collect()
}

pub(super) fn rank(
    visible: &Records<'_>,
    request: &RecallRequest,
    channels: &Channels,
    policy: &Policy,
    now: i64,
    out: &mut Decision,
) {
    let mut w = policy
        .channel_weights
        .unwrap_or_else(|| weights(request.operation, policy.media_query));
    if !request.allow_media {
        w[Channel::Multimodal as usize] = 0;
    }
    if request.budget.hops == 0 {
        w[Channel::Graph as usize] = 0;
    }
    let empty = std::array::from_fn(|i| (channels[i].is_some() && w[i] > 0).then_some(0));
    let mut maximum = 0.0;
    let mut board = BTreeMap::<RecordRef, Board>::new();
    let mut withheld = false;
    for (i, channel) in channels.iter().enumerate() {
        let Some(items) = channel.as_ref().filter(|_| w[i] > 0) else {
            continue;
        };
        maximum += f64::from(w[i]) / (RRF_K + 1.0);
        let mut rank = 0;
        let mut seen = BTreeSet::new();
        for hit in items {
            if !visible.contains_key(&hit.key) || hit.strength.is_some_and(|v| v > 10000) {
                continue;
            }
            let Some(signal) = policy
                .signals
                .get(&hit.key)
                .filter(|s| !matches!(s.disclosure, Disclosure::Withhold))
            else {
                withheld = true;
                continue;
            };
            if i == Channel::Graph as usize && paths(signal, &hit.key, visible, request).is_empty()
            {
                continue;
            }
            if !seen.insert(&hit.key) {
                continue;
            }
            rank += 1;
            let row = board.entry(hit.key.clone()).or_insert(Board {
                ranks: empty,
                strength: None,
                rrf: 0.0,
            });
            row.ranks[i] = Some(rank);
            row.strength = row.strength.max(hit.strength);
            row.rrf += f64::from(w[i]) / (RRF_K + f64::from(rank));
            if rank == PER_CHANNEL {
                break;
            }
        }
        out.trace.channels[i] = Some(rank);
    }
    if board.is_empty() {
        out.trace.empty = Some(if withheld || maximum == 0.0 {
            EmptyReason::Unavailable
        } else {
            EmptyReason::NoEvidence
        });
        return;
    }
    let mut ranked = vec![];
    for (key, row) in board {
        let record = visible[&key];
        let signal = &policy.signals[&key];
        let rrf = (10_000.0 * row.rrf / maximum).round().min(10_000.0) as u16;
        let exact = row.ranks[Channel::Exact as usize].is_some_and(|r| r > 0);
        let mut info = Scores {
            rrf,
            relevance: signal
                .relevance
                .or(row.strength)
                .or(
                    (exact && signal.protected && request.trigger == Trigger::Explicit)
                        .then_some(10000),
                )
                .unwrap_or(0),
            protected: signal.protected
                || record.kind == MemoryKind::Prospective
                || record.provenance == Provenance::ResearchEdit
                || record
                    .evidence
                    .iter()
                    .any(|e| e.direction == Direction::Revision)
                || (exact && request.trigger == Trigger::Explicit),
            ..Scores::default()
        };
        let mut candidate = Candidate {
            key: key.clone(),
            ranks: row.ranks,
            base: 0,
            personality_delta: 0,
            score: 0,
            paths: if row.ranks[Channel::Graph as usize].is_some_and(|r| r > 0) {
                paths(signal, &key, visible, request)
            } else {
                vec![]
            },
            injected: false,
            cited: false,
        };
        info.excluded = score(
            record,
            visible,
            request,
            policy,
            now,
            &mut candidate,
            &mut info,
        )
        .err();
        ranked.push((candidate, info));
    }
    // Invalid items cannot displace eligible records from the rerank window.
    ranked.sort_by_cached_key(|(c, s)| {
        (
            s.excluded.is_some(),
            !s.protected,
            std::cmp::Reverse(s.rrf),
            c.key.clone(),
        )
    });
    ranked.truncate(if request.budget.hops > 2 {
        64
    } else {
        FINALISTS
    });
    ranked.sort_by_cached_key(|(c, s)| {
        (
            s.excluded.is_some(),
            !s.protected,
            std::cmp::Reverse(c.score),
            std::cmp::Reverse(s.rrf),
            c.key.clone(),
        )
    });
    for (candidate, info) in ranked {
        out.scores.insert(candidate.key.clone(), info);
        out.trace.candidates.push(candidate);
    }
}

fn personality_limit(request: &RecallRequest, record: &MemoryRecord, protected: bool) -> i32 {
    if protected
        || record.confidence < 5000
        || request.valid.is_some()
        || request.target.is_some()
        || matches!(
            request.operation,
            Operation::Person | Operation::Timeline | Operation::Evidence | Operation::Commitments
        )
    {
        0
    } else if request.authority.purpose == Purpose::Reflection
        || request.operation == Operation::SelfHistory
        || record.kind == MemoryKind::Autobiographical
    {
        4000
    } else if request.trigger == Trigger::Implicit {
        3000
    } else if request.operation == Operation::Episode || record.kind == MemoryKind::Episodic {
        2000
    } else {
        500
    }
}

fn corroborations(record: &MemoryRecord, signal: &Signal, visible: &Records<'_>, at: i64) -> usize {
    if record.kind != MemoryKind::Semantic
        || record.provenance != Provenance::Inference
        || record.claimant.is_none()
        || record.status != Status::Current
        || record.valid.is_none_or(|period| !period.contains(at))
    {
        return 0;
    }
    let mut speakers = BTreeSet::new();
    for key in &signal.formation_sources {
        let Some(next) = visible.get(key) else {
            continue;
        };
        let [source] = next.evidence.as_slice() else {
            continue;
        };
        if next.sequence > record.sequence
            && next.status == Status::Current
            && next.known.from >= record.known.from
            && next.key.id != record.key.id
            && matches!(
                next.provenance,
                Provenance::Observation | Provenance::Inference
            )
            && next.known.contains(at)
            && next.valid.is_some_and(|p| p.contains(at))
            && next.parents.is_empty()
            && source.direction == Direction::Incoming
            && source.amendment.is_none()
            && source.media_sha256.is_none()
            && record.evidence.iter().all(|e| e.event != source.event)
            && next.claimant != record.claimant
        {
            if let Some(person) = &next.claimant {
                speakers.insert(person);
            }
        }
    }
    speakers.len()
}

fn score(
    record: &MemoryRecord,
    visible: &Records<'_>,
    request: &RecallRequest,
    policy: &Policy,
    now: i64,
    candidate: &mut Candidate,
    s: &mut Scores,
) -> Result<(), Exclusion> {
    let signal = &policy.signals[&record.key];
    let explicit = request.trigger == Trigger::Explicit;
    let threshold = match request.trigger {
        Trigger::Explicit => 4000,
        Trigger::Implicit => 6000,
        Trigger::Spontaneous => 7500,
    };
    s.coverage = signal.coverage.unwrap_or(s.relevance);
    if signal.mismatch
        || s.relevance > 10000
        || s.coverage > 10000
        || s.relevance < threshold
        || s.coverage < 3500
        || record.confidence == 0
    {
        return Err(Exclusion::Unrelated);
    }
    if !explicit && topics::cooling(signal.last_mentioned, now, policy) {
        return Err(Exclusion::Cooling);
    }
    let initial = Lifecycle::new(record);
    let access = signal
        .lifecycle
        .as_ref()
        .unwrap_or(&initial)
        .adjusted(if explicit {
            Default::default()
        } else {
            policy.preferences
        })
        .at(record, request.known_at, |key| visible.get(key).copied())
        .map_err(|_| Exclusion::Unavailable)?;
    s.accessibility = access.accessibility;
    s.stage = Some(access.stage);
    if !explicit
        && !s.protected
        && !policy.preferences.learned(access.independent_events)
        && !policy
            .preferences
            .learned(corroborations(record, signal, visible, request.known_at))
    {
        return Err(Exclusion::Forming);
    }
    if !explicit && access.stage == Stage::Archived && !s.protected {
        return Err(Exclusion::Archived);
    }
    // An optional semantic reranker cannot turn an unrelated result into
    // evidence. Invalid scores abstain; measured zero is a real observation.
    let mut relevance = u32::from(s.relevance);
    if let Some(v) = signal.rerank.filter(|&v| v <= 10000 && !s.protected) {
        relevance = (3 * relevance + u32::from(v)) / 4;
    }
    s.use_score = ((65 * relevance
        + 15 * u32::from(s.coverage)
        + 10 * u32::from(record.confidence)
        + 5 * u32::from(access.accessibility)
        + 5 * u32::from(record.importance))
        / 100) as u16;
    if s.use_score < threshold - 500 {
        return Err(Exclusion::Unrelated);
    }
    s.mention = match &signal.disclosure {
        Disclosure::Withhold => return Err(Exclusion::Withheld),
        Disclosure::Hint(_) => 0,
        Disclosure::Approved(_) => {
            let score =
                ((8 * u32::from(s.use_score) + 2 * u32::from(record.confidence)) / 10) as u16;
            if score < threshold - 500 {
                return Err(Exclusion::Withheld);
            }
            score
        }
    };
    candidate.base = ((3 * u32::from(s.use_score) + u32::from(s.rrf)) / 4) as u16;
    if policy.personality_enabled {
        let lambda = personality_limit(request, record, s.protected);
        let delta = signal
            .personality
            .filter(|v| (-10000..=10000).contains(v))
            .unwrap_or(0);
        candidate.personality_delta = (lambda * i32::from(delta) / 10000) as i16;
    }
    if !explicit
        && !s.protected
        && signal
            .last_mentioned
            .is_some_and(|at| now.saturating_sub(at) < 86_400_000)
    {
        s.repeat_penalty = 600;
    }
    candidate.score = (i32::from(candidate.base) + i32::from(candidate.personality_delta)
        - i32::from(s.repeat_penalty))
    .clamp(0, 10000) as u16;
    Ok(())
}
