//! Native long-term memory. The host supplies authority and binds every read
//! to a committed prefix. Only the small public projection can enter a prompt.
use aionema_life::{LifeId, Scope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub mod episode;
pub mod graph;
pub mod policy;
mod recall;
pub mod temporal;
pub use recall::*;

pub const CONTRACT: u16 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Episodic,
    Semantic,
    Social,
    Autobiographical,
    Prospective,
    Expressive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Observation,
    SelfReport,
    ThirdPartyClaim,
    Inference,
    Hypothesis,
    Fiction,
    Inherited,
    Continued,
    ResearchEdit,
    SubjectDecision,
    ConfirmedDelivery,
    VisualDescription,
}

impl From<crate::learning::Basis> for Provenance {
    fn from(value: crate::learning::Basis) -> Self {
        use crate::learning::Basis;
        match value {
            Basis::Observation => Self::Observation,
            Basis::SelfReport => Self::SelfReport,
            Basis::ThirdPartyClaim => Self::ThirdPartyClaim,
            Basis::Inference => Self::Inference,
            Basis::ResearchEdit => Self::ResearchEdit,
            Basis::Inherited => Self::Inherited,
            Basis::Continued => Self::Continued,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Current,
    Disputed,
    Superseded,
    PendingReview,
    Revoked,
    Erased,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Incoming,
    Decision,
    Delivery,
    Import,
    Revision,
    Media,
    Reflection,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordRef {
    pub id: String,
    pub version: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRef {
    pub event: String,
    pub direction: Direction,
    pub revision: u64,
    /// UTF-8 byte offsets, start inclusive and end exclusive.
    pub span: Option<[u32; 2]>,
    pub media_sha256: Option<String>,
    pub amendment: Option<RecordRef>,
}

impl EvidenceRef {
    pub fn new(event: impl Into<String>, direction: Direction, revision: u64) -> Self {
        Self {
            event: event.into(),
            direction,
            revision,
            span: None,
            media_sha256: None,
            amendment: None,
        }
    }

    pub fn valid_for(&self, source: &str) -> bool {
        self.span
            .is_none_or(|[a, b]| a < b && source.get(a as usize..b as usize).is_some())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Partition {
    pub life_id: LifeId,
    pub branch: String,
    pub scope: Scope,
}

/// Times are UTC milliseconds. A missing interval is distinct from an event
/// with an open end. Both effective and knowledge intervals are half-open.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Period {
    pub from: i64,
    pub until: Option<i64>,
}

impl Period {
    pub fn contains(self, at: i64) -> bool {
        self.from <= at && self.until.is_none_or(|end| at < end)
    }

    pub fn intersects(self, other: Self) -> bool {
        self.until.is_none_or(|end| other.from < end)
            && other.until.is_none_or(|end| self.from < end)
    }

    pub fn valid(self) -> bool {
        self.until.is_none_or(|end| self.from < end)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRecord {
    pub schema: u16,
    pub partition: Partition,
    pub key: RecordRef,
    pub kind: MemoryKind,
    pub title: String,
    pub body: String,
    /// Account keys only. A display name is never an identity key.
    pub participants: Vec<String>,
    pub claimant: Option<String>,
    pub subject: Option<String>,
    pub evidence: Vec<EvidenceRef>,
    pub parents: Vec<RecordRef>,
    pub provenance: Provenance,
    /// Basis points on independent scales. Neither grants authority.
    pub confidence: u16,
    pub importance: u16,
    pub valid: Option<Period>,
    pub known: Period,
    /// Host receive order disambiguates observations at the same clock tick.
    pub sequence: u64,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MemoryError {
    #[error("unrecognized memory contract")]
    Contract,
    #[error("invalid memory record or evidence")]
    Invalid,
    #[error("memory is outside the authorized partition")]
    Scope,
    #[error("memory access changed")]
    Stale,
    #[error("source unavailable")]
    Unavailable,
    #[error("memory is outside the requested time range")]
    Time,
    #[error("recall budget exhausted")]
    Budget,
}

fn identifier(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
}
impl RecordRef {
    fn valid(&self) -> bool {
        self.version > 0 && identifier(&self.id)
    }
}
impl MemoryRecord {
    pub fn validate(&self) -> Result<(), MemoryError> {
        if self.schema != CONTRACT {
            return Err(MemoryError::Contract);
        }
        if !self.partition.scope.is_complete()
            || !identifier(&self.partition.branch)
            || !self.key.valid()
            || self.sequence == 0
            || self.confidence > 10_000
            || self.importance > 10_000
            || self.body.trim().is_empty()
            || self.body.len() > 262_144
            || self.title.len() > 4096
            || self
                .participants
                .iter()
                .chain(&self.claimant)
                .chain(&self.subject)
                .any(|s| !identifier(s))
            || !self.known.valid()
            || self.valid.is_some_and(|p| !p.valid())
            || self.evidence.is_empty()
            || self.evidence.len() > 4096
            || self.parents.iter().any(|r| !r.valid() || r == &self.key)
        {
            return Err(MemoryError::Invalid);
        }
        let mut unique = BTreeSet::new();
        for r in &self.evidence {
            if !identifier(&r.event)
                || r.revision == 0
                || !unique.insert(r)
                || r.span.is_some_and(|[a, b]| a >= b)
                || r.amendment.as_ref().is_some_and(|v| !v.valid())
                || r.media_sha256.as_ref().is_some_and(|v| {
                    v.len() != 64
                        || !v
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
            {
                return Err(MemoryError::Invalid);
            }
        }
        if self.provenance == Provenance::ConfirmedDelivery
            && !self
                .evidence
                .iter()
                .any(|e| e.direction == Direction::Delivery)
        {
            return Err(MemoryError::Invalid);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
