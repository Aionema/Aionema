//! Per-turn local memory ordering. No transition, encoder, action head,
//! external request, persistent diagnostic, or model-facing serialization.
mod verified;
pub use verified::{Failure, Verified};
#[cfg(test)]
mod tests;

use crate::store::personality::PersonalityBasis;
use aionema_life::memory_rank::{Inputs, Signals, features::Measurements};
use aionema_memory::long_term::{
    Authority, Direction, MemoryKind, MemoryRecord, Operation, Purpose, RecallRequest, Status,
    Trigger,
    policy::{self, Disclosure, Exclusion, Policy},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

type Guard = Box<dyn Fn() -> bool + Send + Sync>;

/// A transient, non-serializable view of the existing cache. The key binds
/// each same-room vector to one exact event and the text it originally encoded.
pub(crate) struct Frozen {
    pub(super) state: Signals,
    vectors: BTreeMap<[u8; 32], Arc<[f32]>>,
}

fn key(event: &str, text: &str) -> [u8; 32] {
    let mut sha = Sha256::new();
    sha.update((event.len() as u64).to_le_bytes());
    sha.update(event.as_bytes());
    sha.update(text.trim().as_bytes());
    sha.finalize().into()
}

impl Frozen {
    pub(super) fn new(state: Signals) -> Self {
        Self {
            state,
            vectors: BTreeMap::new(),
        }
    }
    pub(super) fn remember(&mut self, event: &str, text: &str, unit: Arc<[f32]>) {
        self.vectors.insert(key(event, text), unit);
    }
    pub(super) fn vector(&self, event: &str, text: &str) -> Option<&[f32]> {
        self.vectors.get(&key(event, text)).map(AsRef::as_ref)
    }
}

/// Turn-local observation only. Values are uncalibrated personal head scores
/// in basis points. The report holds neither candidate keys nor raw state.
#[derive(Clone, Copy)]
pub struct Diagnostics {
    pub count: usize,
    pub lowest: u16,
    pub highest: u16,
}

/// An opaque read lease. Owned by the planning stack and dropped with it.
pub struct MemoryRanking {
    basis: PersonalityBasis,
    watermark: u64,
    authorization: u64,
    frozen: Frozen,
    observer: Option<Arc<Verified>>,
    guard: Guard,
    now: fn() -> i64,
    diagnostics: Mutex<Option<Diagnostics>>,
}

impl MemoryRanking {
    pub(crate) fn new(
        basis: PersonalityBasis,
        watermark: u64,
        authorization: u64,
        frozen: Frozen,
        observer: Option<Arc<Verified>>,
        guard: Guard,
        now: fn() -> i64,
    ) -> Self {
        Self {
            basis,
            watermark,
            authorization,
            frozen,
            observer,
            guard,
            now,
            diagnostics: Mutex::new(None),
        }
    }

    /// Check the local settings generation again before accepting a result.
    /// The caller also rechecks source, personality and model authority in the
    /// existing planning transaction.
    pub fn is_current(&self) -> bool {
        (self.guard)()
    }

    pub fn diagnostics(&self) -> Option<Diagnostics> {
        if !self.is_current() {
            return None;
        }
        *self.diagnostics.lock().ok()?
    }

    fn accepts(&self, request: &RecallRequest, current: &Authority, now: i64) -> bool {
        request.check(current, now).is_ok()
            && matches!(current.purpose, Purpose::Planning | Purpose::Reply)
            && !request.historical
            && current.partition.life_id == self.basis.life
            && current.partition.scope == self.basis.scope
            && current.partition.branch == "native"
            && current.watermark == self.watermark
            && current.authorization == self.authorization
            && request.current_event.as_deref() == Some(self.basis.event.as_str())
            && self.is_current()
    }

    /// The host supplies the exact approved channels before final fusion.
    /// The baseline gate removes unqualified records first. Observation
    /// computes diagnostics only and leaves the policy completely untouched.
    pub fn apply_ranked(
        &self,
        request: &RecallRequest,
        current: &Authority,
        records: &[MemoryRecord],
        channels: &policy::Channels,
        policy: &mut Policy,
    ) -> usize {
        if self.observer.is_none() {
            clear(policy);
        }
        if let Ok(mut report) = self.diagnostics.lock() {
            *report = None;
        }
        let now = (self.now)();
        if !self.accepts(request, current, now) {
            return 0;
        }
        let Ok(baseline) = policy::select(request, current, records, channels, policy, now) else {
            return 0;
        };
        if let Some(observer) = &self.observer {
            self.observe(observer, request, current, records, &baseline, policy);
            return 0;
        }
        let mut count = 0;
        for (k, score) in baseline.scores {
            if score.protected || !matches!(score.excluded, None | Some(Exclusion::Budget)) {
                continue;
            }
            let Some(signal) = policy.signals.get_mut(&k) else {
                continue;
            };
            let Some(record) = records
                .iter()
                .find(|r| r.key == k && r.partition == current.partition)
            else {
                continue;
            };
            if !eligible(record, request, signal) {
                continue;
            }
            if let Some(delta) =
                adjustment(&self.frozen.state, record.importance, score.accessibility)
            {
                signal.personality = Some(delta);
                count += 1;
            }
        }
        if !self.accepts(request, current, (self.now)()) {
            clear(policy);
            return 0;
        }
        policy.personality_enabled = count > 0;
        count
    }

    fn observe(
        &self,
        model: &Verified,
        request: &RecallRequest,
        current: &Authority,
        records: &[MemoryRecord],
        baseline: &policy::Decision,
        policy: &Policy,
    ) {
        let Some(q) = self.frozen.vector(&self.basis.event, &request.query) else {
            return;
        };
        let mut report = Diagnostics {
            count: 0,
            lowest: 10000,
            highest: 0,
        };
        // Only direct, approved text already present in the frozen same-room
        // cache can be matched. Never encode a new query or an unseen document.
        for selected in baseline.results.iter().take(4) {
            if !self.accepts(request, current, (self.now)()) {
                return;
            }
            let [source] = selected.evidence.as_slice() else {
                continue;
            };
            if source.direction != Direction::Incoming
                || source.revision != u64::from(crate::EVENT_VERSION)
                || source.amendment.is_some()
                || source.span.is_some()
                || source.media_sha256.is_some()
                || !selected.parents.is_empty()
                || selected.item.disputed
                || !selected.item.mention
            {
                continue;
            }
            let Some(signal) = policy.signals.get(&selected.key) else {
                continue;
            };
            if !matches!(signal.disclosure, Disclosure::Approved(_)) {
                continue;
            }
            let Some(v) = self.frozen.vector(&source.event, &selected.item.summary) else {
                continue;
            };
            let Some(record) = records.iter().find(|r| {
                r.partition == current.partition
                    && r.key == selected.key
                    && r.status == Status::Current
            }) else {
                continue;
            };
            let Some(candidate) = baseline
                .trace
                .candidates
                .iter()
                .find(|c| c.key == selected.key)
            else {
                continue;
            };
            let Some(scores) = baseline.scores.get(&record.key) else {
                continue;
            };
            let mut features = Measurements {
                ranks: candidate.ranks,
                same_target: request
                    .target
                    .as_ref()
                    .zip(record.subject.as_ref())
                    .map(|(target, subject)| target == subject),
                same_topic: current.partition.scope.topic.as_ref().map(|_| true),
                quoted_ancestor: false,
                time_match: request
                    .valid
                    .and_then(|period| record.valid.map(|v| period.intersects(v))),
                participated: false,
                shared: false,
                open_goal: false,
                commitment: false,
                latest_revision: false,
                direct_evidence: true,
                conflict: false,
                independent_support: 0,
                age_ms: record
                    .valid
                    .filter(|v| v.from <= request.known_at)
                    .map(|v| request.known_at.abs_diff(v.from)),
                importance: f32::from(record.importance) / 10000.,
                accessibility: f32::from(scores.accessibility) / 10000.,
                explicit: request.trigger == Trigger::Explicit,
                original: true,
            }
            .features();
            // A direct source alone does not establish a quote, the Life’s
            // participation, shared experience, a goal, a commitment, the
            // latest confirmed revision or an independent support count.
            for i in [9, 11, 12, 13, 14, 15, 18] {
                features[i] = None;
            }
            let Ok(inputs) = Inputs::pack(q, v, &features, Some(&self.frozen.state), None) else {
                continue;
            };
            let Ok(scores) = model.ranker.infer(&inputs) else {
                return;
            };
            let score = (scores.personal * 10000.).round() as u16;
            report.count += 1;
            report.lowest = report.lowest.min(score);
            report.highest = report.highest.max(score);
        }
        if report.count > 0 && self.accepts(request, current, (self.now)()) {
            if let Ok(mut target) = self.diagnostics.lock() {
                *target = Some(report);
            }
        }
    }
}

fn clear(policy: &mut Policy) {
    policy.personality_enabled = false;
    for signal in policy.signals.values_mut() {
        signal.personality = None;
    }
}

fn eligible(r: &MemoryRecord, q: &RecallRequest, s: &policy::Signal) -> bool {
    r.status == Status::Current
        && r.confidence >= 5000
        && r.kind != MemoryKind::Prospective
        && !s.protected
        && !s.mismatch
        && !s.disputed
        && s.conflicts.is_empty()
        && matches!(s.disclosure, Disclosure::Approved(_))
        && q.target.is_none()
        && q.valid.is_none()
        && !matches!(
            q.operation,
            Operation::Person | Operation::Timeline | Operation::Evidence | Operation::Commitments
        )
}

// The magnitude of the change, relative to the current reading, scales a
// centered blend of importance and accessibility. No affect axis is given a
// semantic label. LM6 still applies the smaller query-specific contribution.
fn adjustment(state: &Signals, importance: u16, accessibility: u16) -> Option<i16> {
    if importance > 10000
        || accessibility > 10000
        || !state
            .z
            .iter()
            .chain(&state.affect)
            .chain(&state.change)
            .all(|x| x.is_finite())
    {
        return None;
    }
    let magnitude = |v: &[f32; 8]| v.iter().map(|x| f64::from(x.abs())).sum::<f64>() / 8.;
    let movement = magnitude(&state.change);
    let scale = movement / (1. + movement + magnitude(&state.affect));
    let priority = (0.6 * f64::from(importance) + 0.4 * f64::from(accessibility)) / 5000. - 1.;
    let delta = (1000. * scale * priority).round().clamp(-1000., 1000.) as i16;
    (delta != 0).then_some(delta)
}
