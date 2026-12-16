//! Per-turn rule adjustment and local, read-only memory set inference.
mod envelope;
pub mod input;
mod verified;
pub use verified::{Failure, MAX_ARCHIVE, PackageReport, Verified, read_package};
#[cfg(test)]
mod tests;

use aionema_life::recall_features::Signals;
use aionema_memory::long_term::{
    Authority, MemoryKind, MemoryRecord, Operation, Purpose, RecallRequest, Status,
    policy::{self, Disclosure, Exclusion, Policy},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;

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

/// A short-lived local neural selection. No database or archive stores the
/// six tokens, embedding rows or decoder tensors.
pub(crate) struct Selector {
    pub model: Arc<Verified>,
    pub encoder: Arc<aionema_life::ethos::e5::Bundle>,
    pub policy: crate::store::recall::rank_policy::Saved,
    pub signals: Option<input::State>,
}

/// An opaque read lease. Owned by the planning stack and dropped with it.
pub struct MemoryRanking {
    life: aionema_life::LifeId,
    scope: aionema_life::Scope,
    event: String,
    watermark: u64,
    authorization: u64,
    frozen: Option<Frozen>,
    pub(crate) selector: Option<Selector>,
    guard: Guard,
    now: fn() -> i64,
}

impl MemoryRanking {
    pub(crate) fn new(
        (life, scope, event): (aionema_life::LifeId, aionema_life::Scope, String),
        watermark: u64,
        authorization: u64,
        frozen: Option<Frozen>,
        selector: Option<Selector>,
        guard: Guard,
        now: fn() -> i64,
    ) -> Self {
        Self {
            life,
            scope,
            event,
            watermark,
            authorization,
            frozen,
            selector,
            guard,
            now,
        }
    }

    pub(crate) fn cached_vector(&self, event: &str, text: &str) -> Option<&[f32]> {
        self.frozen.as_ref()?.vector(event, text)
    }

    pub(crate) fn permits(&self, r: &RecallRequest) -> bool {
        self.accepts(r, &r.authority, (self.now)())
    }

    /// Check the local settings generation again before accepting a result.
    /// The caller also rechecks source, personality and model authority in the
    /// existing planning transaction.
    pub fn is_current(&self) -> bool {
        (self.guard)()
    }

    fn accepts(&self, request: &RecallRequest, current: &Authority, now: i64) -> bool {
        request.check(current, now).is_ok()
            && matches!(current.purpose, Purpose::Planning | Purpose::Reply)
            && !request.historical
            && current.partition.life_id == self.life
            && current.partition.scope == self.scope
            && current.partition.branch == "native"
            && current.watermark == self.watermark
            && current.authorization == self.authorization
            && request.current_event.as_deref() == Some(self.event.as_str())
            && self.is_current()
    }

    /// Lightweight rule adjustment only. Neural selection runs after the
    /// host has reserved mandatory evidence and removed unsuitable results.
    pub fn apply_ranked(
        &self,
        request: &RecallRequest,
        current: &Authority,
        records: &[MemoryRecord],
        channels: &policy::Channels,
        policy: &mut Policy,
    ) -> usize {
        if self.selector.is_some() {
            return 0;
        }
        let Some(frozen) = self.frozen.as_ref() else {
            return 0;
        };
        clear(policy);
        let now = (self.now)();
        if !self.accepts(request, current, now) {
            return 0;
        }
        let Ok(baseline) = policy::select(request, current, records, channels, policy, now) else {
            return 0;
        };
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
            if let Some(delta) = adjustment(&frozen.state, record.importance, score.accessibility) {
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
