//! Host-only recall policy. No model calls, writes or background activity.
//! Scores are engineering thresholds in basis points, not probabilities.
//! The caller supplies complete, freshly authorized evidence and rechecks the
//! chosen versions at every subsequent use and delivery boundary.

use super::*;
use std::collections::BTreeMap;

mod fusion;
mod lifecycle;
mod selection;
#[cfg(test)]
mod tests;
mod topics;

pub use fusion::weights;
pub use lifecycle::{Availability, Lifecycle, Reason, Stage};
pub use selection::{SetWindow, set_window};
pub use topics::{Gate, Topic, trigger};

/// Position in a channel is ordinal. Strength is an optional, independent
/// absolute relevance assessment. Zero is measured, not missing. Without
/// strength or Signal.relevance only a protected explicit exact hit qualifies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hit {
    pub key: RecordRef,
    pub strength: Option<u16>,
}

/// In Channel::ALL order. None denotes unavailable; Some(empty) was searched.
pub type Channels = [Option<Vec<Hit>>; 7];

#[derive(Default, Clone, Debug, Eq, PartialEq)]
pub enum Disclosure {
    #[default]
    Withhold,
    /// Host-approved, mentionable summary for this exact audience.
    Approved(String),
    /// Separately authorized abstraction for context only.
    Hint(String),
}

/// Transient per-version judgments. An absent policy never licenses sending
/// the record body or title. Missing personality data always means zero delta.
#[derive(Clone, Default)]
pub struct Signal {
    pub disclosure: Disclosure,
    pub relevance: Option<u16>,
    pub coverage: Option<u16>,
    pub rerank: Option<u16>,
    /// Signed basis points in [-10000, 10000] from a qualified local ranker.
    pub personality: Option<i16>,
    pub protected: bool,
    /// A known contradiction of the requested polarity or other qualifier.
    pub mismatch: bool,
    pub disputed: bool,
    pub conflicts: Vec<RecordRef>,
    /// Verified graph witnesses ending at this record, newest authority only.
    pub paths: Vec<Vec<RecordRef>>,
    /// Optional host-verified semantic equivalence key. Never a display name.
    pub equivalent: Option<String>,
    /// Actual mention time, not lookup time or context injection time.
    pub last_mentioned: Option<i64>,
    pub lifecycle: Option<Lifecycle>,
    /// Live, independently grounded incoming sources for a catalog excerpt.
    /// These can meet a formation threshold but cannot raise confidence.
    pub formation_sources: Vec<RecordRef>,
}

impl Signal {
    pub fn approved(summary: impl Into<String>) -> Self {
        Self {
            disclosure: Disclosure::Approved(summary.into()),
            ..Self::default()
        }
    }

    pub fn hint(abstract_text: impl Into<String>) -> Self {
        Self {
            disclosure: Disclosure::Hint(abstract_text.into()),
            ..Self::default()
        }
    }
}

/// One request only. Never reuse topics or signal approvals across authority,
/// recipient, watermark, version, purpose or privacy changes.
#[derive(Default)]
pub struct Policy {
    pub signals: BTreeMap<RecordRef, Signal>,
    pub topics: Vec<Topic>,
    pub declined: bool,
    pub identity_ambiguous: bool,
    pub spontaneous_allowed: bool,
    pub personality_enabled: bool,
    pub media_query: bool,
    pub channel_weights: Option<[u16; 7]>,
    /// Defaults to ten minutes. Explicit requests bypass presentation cooldown.
    pub cooldown_ms: Option<i64>,
    /// Applied at read time. Persisted lifecycle records remain evidence-only.
    pub preferences: crate::learning::MemoryPreferences,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exclusion {
    Unrelated,
    Withheld,
    Cooling,
    Forming,
    Archived,
    Conflict,
    Duplicate,
    NotSelected,
    Budget,
    Unavailable,
}

/// Local explanation. RRF is normalized against the maximum for the enabled
/// channels. The absolute relevance gate is independent of that ordering.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Scores {
    pub rrf: u16,
    pub relevance: u16,
    pub coverage: u16,
    pub use_score: u16,
    pub mention: u16,
    pub repeat_penalty: u16,
    pub accessibility: u16,
    pub stage: Option<Stage>,
    pub protected: bool,
    pub excluded: Option<Exclusion>,
}

#[derive(Clone, Debug)]
pub struct Decision {
    /// Only each approved item may enter the prompt. Keys and dependencies
    /// stay with the host for revalidation, erasure and accounting.
    pub results: Vec<RecallResult>,
    pub trace: RecallTrace,
    pub recall: u16,
    pub topics: Vec<String>,
    pub scores: BTreeMap<RecordRef, Scores>,
}

impl Decision {
    /// Mark only approved items the host actually included. Selection by
    /// itself proves neither injection, citation nor a benefit to the user.
    pub fn mark_injected(&mut self, keys: &[RecordRef]) {
        for row in &mut self.trace.candidates {
            if keys.contains(&row.key) && self.results.iter().any(|r| r.key == row.key) {
                row.injected = true;
            }
        }
    }
}

/// Fuse the already-authorized prefix. Supply dependency versions alongside
/// derived candidates even if those dependencies have no channel hits.
pub fn select(
    request: &RecallRequest,
    current: &Authority,
    records: &[MemoryRecord],
    channels: &Channels,
    policy: &Policy,
    now_ms: i64,
) -> Result<Decision, MemoryError> {
    request.check(current, now_ms)?;
    let gate = trigger(request, policy, now_ms);
    let mut decision = Decision {
        results: vec![],
        recall: gate.recall,
        topics: gate.topics,
        scores: BTreeMap::new(),
        trace: RecallTrace {
            schema: CONTRACT,
            authority: current.clone(),
            operation: request.operation,
            trigger: request.trigger,
            channels: [None; 7],
            candidates: vec![],
            empty: gate.empty,
            tokens: 0,
            elapsed_ms: 0,
        },
    };
    if decision.trace.empty.is_some() {
        return Ok(decision);
    }
    let visible = fusion::admitted(records, request, current, now_ms);
    fusion::rank(&visible, request, channels, policy, now_ms, &mut decision);
    selection::pack(&visible, request, policy, &mut decision)?;
    Ok(decision)
}
