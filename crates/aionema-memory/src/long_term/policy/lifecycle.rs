//! Accessibility is a lazy, reversible projection. Its inputs never modify a
//! record's confidence, validity, importance or authorization.
use super::*;

const DAY: i64 = 86_400_000;
const MAX_BOOSTS: usize = 8;
const FLOOR: f64 = 300.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Active,
    Stable,
    Dormant,
    Archived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Availability {
    pub stage: Stage,
    pub accessibility: u16,
    pub half_life_ms: i64,
    pub independent_events: usize,
}

/// Host judgments about a genuinely new, directly observed event. The
/// retrieval pipeline cannot award itself reinforcement.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    IndependentConfirmation,
    Participation,
    AffectChange,
    GoalProgress,
    ConfirmedBenefit,
    Retrieved,
    Injected,
    RepeatedByModel,
}

impl Reason {
    fn increase(self) -> Option<u16> {
        match self {
            Self::IndependentConfirmation | Self::ConfirmedBenefit => Some(320),
            Self::Participation | Self::GoalProgress => Some(250),
            Self::AffectChange => Some(160),
            Self::Retrieved | Self::Injected | Self::RepeatedByModel => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    record: RecordRef,
    evidence: EvidenceRef,
    /// The second pointer attests a direct reply. It is not a second vote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link: Option<EvidenceRef>,
    reason: Reason,
    recorded_at: i64,
}

/// Persist pointers, never bodies or permanent credits. Missing, retired
/// and no longer permitted inputs cease to contribute on the next read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifecycle {
    partition: Partition,
    owner: RecordRef,
    pub half_life_ms: i64,
    receipts: Vec<Receipt>,
}

impl Lifecycle {
    pub fn new(record: &MemoryRecord) -> Self {
        let days = match record.kind {
            MemoryKind::Expressive => 7,
            MemoryKind::Episodic => 14,
            MemoryKind::Semantic => 30,
            MemoryKind::Social => 45,
            MemoryKind::Autobiographical => 60,
            MemoryKind::Prospective => 21,
        };
        Self {
            partition: record.partition.clone(),
            owner: record.key.clone(),
            half_life_ms: days * DAY,
            receipts: vec![],
        }
    }

    /// Scale the reference episodic half-life without rewriting the ledger.
    /// Each category retains its relative duration. A copy avoids compounding
    /// changes across repeated reads or configuration revisions.
    pub fn adjusted(&self, preferences: crate::learning::MemoryPreferences) -> Self {
        let mut curve = self.clone();
        if preferences.valid() && preferences.half_life_days != 14 {
            let ms = i128::from(curve.half_life_ms) * i128::from(preferences.half_life_days) / 14;
            curve.half_life_ms = ms.clamp(1, i128::from(i64::MAX) / 2) as i64;
        }
        curve
    }

    fn check(&self, record: &MemoryRecord, at: i64) -> Result<(), MemoryError> {
        record.validate()?;
        if self.owner != record.key || self.partition != record.partition {
            return Err(MemoryError::Scope);
        }
        if self.half_life_ms <= 0
            || self.half_life_ms > i64::MAX / 2
            || self.receipts.len() > MAX_BOOSTS
        {
            return Err(MemoryError::Invalid);
        }
        if !record.known.contains(at)
            || matches!(
                record.status,
                Status::PendingReview | Status::Revoked | Status::Erased
            )
        {
            return Err(MemoryError::Unavailable);
        }
        Ok(())
    }

    /// The caller attests relevance and current permission. Enforce an
    /// independent source lineage and count a source event at most once.
    pub fn reinforce(
        &mut self,
        owner: &MemoryRecord,
        event: &MemoryRecord,
        reason: Reason,
        at: i64,
    ) -> Result<bool, MemoryError> {
        self.record(owner, event, reason, at, None)
    }

    /// The host has verified the choice, receipt and direction of a native
    /// follow-up. Count only its new incoming source, never the quoted parent.
    pub fn reinforce_reply(
        &mut self,
        owner: &MemoryRecord,
        event: &MemoryRecord,
        reason: Reason,
        at: i64,
    ) -> Result<bool, MemoryError> {
        let [_, link] = event.evidence.as_slice() else {
            return Ok(false);
        };
        self.record(owner, event, reason, at, Some(link))
    }

    fn record(
        &mut self,
        owner: &MemoryRecord,
        event: &MemoryRecord,
        reason: Reason,
        at: i64,
        link: Option<&EvidenceRef>,
    ) -> Result<bool, MemoryError> {
        self.check(owner, at)?;
        if owner.status != Status::Current
            || owner.valid.is_none_or(|p| !p.contains(at))
            || reason.increase().is_none()
            || self.receipts.len() == MAX_BOOSTS
            || !independent(owner, event, at, reason, link)
        {
            return Ok(false);
        }
        let source = &event.evidence[0];
        if self
            .receipts
            .iter()
            .any(|r| r.evidence.event == source.event || r.record == event.key)
        {
            return Ok(false);
        }
        self.receipts.push(Receipt {
            record: event.key.clone(),
            evidence: source.clone(),
            link: link.cloned(),
            reason,
            recorded_at: at,
        });
        Ok(true)
    }

    /// Referenced support revisions, for the host's contextual proof.
    pub fn supporting_records(&self) -> impl Iterator<Item = &RecordRef> {
        self.receipts.iter().map(|receipt| &receipt.record)
    }

    /// Use the same authorized prefix as retrieval. The host can delete
    /// obsolete references by key without retaining old content.
    pub fn retain(&mut self, mut permitted: impl FnMut(&RecordRef, &EvidenceRef) -> bool) {
        self.receipts.retain(|r| {
            permitted(&r.record, &r.evidence)
                && r.link
                    .as_ref()
                    .is_none_or(|link| permitted(&r.record, link))
        });
    }

    pub fn at<'a>(
        &self,
        record: &MemoryRecord,
        at: i64,
        mut lookup: impl FnMut(&RecordRef) -> Option<&'a MemoryRecord>,
    ) -> Result<Availability, MemoryError> {
        self.check(record, at)?;
        let mut active = Vec::new();
        let mut seen = BTreeSet::new();
        for r in &self.receipts {
            let Some(increase) = r.reason.increase() else {
                continue;
            };
            let Some(event) = lookup(&r.record) else {
                continue;
            };
            if event.key == r.record
                && r.recorded_at <= at
                && record.valid.is_some_and(|p| p.contains(r.recorded_at))
                && independent(record, event, r.recorded_at, r.reason, r.link.as_ref())
                && independent(record, event, at, r.reason, r.link.as_ref())
                && event.evidence[0] == r.evidence
                && seen.insert(&r.evidence.event)
            {
                active.push((r.recorded_at, event.sequence, increase));
            }
        }
        active.sort_unstable();
        let mut half = self.half_life_ms;
        let mut value = 10_000.0;
        let mut last = record.known.from;
        for &(time, _, bump) in &active {
            value = (decay(value, last, time, half) + f64::from(bump)).min(10_000.0);
            half = (half + self.half_life_ms / 8).min(self.half_life_ms * 2);
            last = time;
        }
        let accessibility = decay(value, last, at, half).round() as u16;
        let stage = match accessibility {
            7000.. => Stage::Active,
            4000.. => Stage::Stable,
            1000.. => Stage::Dormant,
            _ => Stage::Archived,
        };
        Ok(Availability {
            stage,
            accessibility,
            half_life_ms: half,
            independent_events: active.len(),
        })
    }
}

fn decay(value: f64, from: i64, to: i64, half: i64) -> f64 {
    FLOOR + (value - FLOOR) * (-(to.saturating_sub(from) as f64) / half as f64).exp2()
}

fn independent(
    owner: &MemoryRecord,
    event: &MemoryRecord,
    at: i64,
    reason: Reason,
    link: Option<&EvidenceRef>,
) -> bool {
    let valid_source = match link {
        None => event.evidence.len() == 1,
        Some(parent) => {
            event.evidence.len() == 2
                && event.evidence[1] == *parent
                && parent.event != event.evidence[0].event
                && parent.amendment.is_none()
                && parent.media_sha256.is_none()
                && parent.span.is_none()
                && event.provenance == Provenance::Observation
                && match reason {
                    Reason::ConfirmedBenefit => {
                        parent.direction == Direction::Delivery
                            && owner.evidence.iter().all(|e| e.event != parent.event)
                    }
                    Reason::Participation | Reason::AffectChange | Reason::GoalProgress => {
                        matches!(parent.direction, Direction::Incoming | Direction::Delivery)
                            && owner.evidence.iter().any(|e| e.event == parent.event)
                    }
                    _ => false,
                }
        }
    };
    valid_source
        && event.partition == owner.partition
        && event.key.id != owner.key.id
        && event.status == Status::Current
        && event.sequence > owner.sequence
        && event.known.from >= owner.known.from
        && event.known.contains(at)
        && event.valid.is_some_and(|p| p.contains(at))
        && event.validate().is_ok()
        && event.parents.is_empty()
        && matches!(
            event.provenance,
            Provenance::Observation | Provenance::SelfReport
        )
        && event.evidence[0].direction == Direction::Incoming
        && event.evidence[0].amendment.is_none()
        && owner
            .evidence
            .iter()
            .all(|e| e.event != event.evidence[0].event)
}
