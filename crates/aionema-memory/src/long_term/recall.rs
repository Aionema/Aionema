use super::*;

/// Rank positions 0..7 also define the signal order in ranker features v1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(usize)]
pub enum Channel {
    Exact,
    Sparse,
    Dense,
    Episode,
    Graph,
    Time,
    Multimodal,
}
impl Channel {
    pub const ALL: [Self; 7] = [
        Self::Exact,
        Self::Sparse,
        Self::Dense,
        Self::Episode,
        Self::Graph,
        Self::Time,
        Self::Multimodal,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Search,
    Timeline,
    Episode,
    Person,
    Relations,
    Evidence,
    SelfHistory,
    Commitments,
}
impl Operation {
    pub const ALL: [Self; 8] = [
        Self::Search,
        Self::Timeline,
        Self::Episode,
        Self::Person,
        Self::Relations,
        Self::Evidence,
        Self::SelfHistory,
        Self::Commitments,
    ];
    pub fn tool(self) -> &'static str {
        match self {
            Self::Search => "memory.search",
            Self::Timeline => "memory.timeline",
            Self::Episode => "memory.episode",
            Self::Person => "memory.person",
            Self::Relations => "memory.relations",
            Self::Evidence => "memory.evidence",
            Self::SelfHistory => "memory.self_history",
            Self::Commitments => "memory.commitments",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Planning,
    Reply,
    Maintenance,
    Reflection,
    Investigation,
    Projection,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    Explicit,
    Implicit,
    Spontaneous,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    pub partition: Partition,
    pub purpose: Purpose,
    pub authorization: u64,
    pub recipient: String,
    pub index_generation: u64,
    pub watermark: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub limit: usize,
    pub tokens: u32,
    pub hops: usize,
    pub nodes: usize,
    pub edges: usize,
    pub deadline_ms: i64,
}

impl Budget {
    pub fn daily(deadline_ms: i64) -> Self {
        Self {
            limit: 4,
            tokens: 1200,
            hops: 2,
            nodes: 256,
            edges: 1024,
            deadline_ms,
        }
    }
    pub fn deep(deadline_ms: i64) -> Self {
        Self {
            limit: 16,
            tokens: 4096,
            hops: 4,
            nodes: 1024,
            edges: 4096,
            deadline_ms,
        }
    }
}

/// Constructed by the host. An external model may supply a query but never a
/// partition, an authority, a requester, a stable object ID or a budget.
#[derive(Clone, Debug)]
pub struct RecallRequest {
    pub authority: Authority,
    pub operation: Operation,
    pub trigger: Trigger,
    pub query: String,
    pub requester: String,
    pub target: Option<String>,
    pub current_event: Option<String>,
    pub known_at: i64,
    pub valid: Option<Period>,
    pub historical: bool,
    pub allow_media: bool,
    pub budget: Budget,
}

impl RecallRequest {
    pub fn check(&self, current: &Authority, now: i64) -> Result<(), MemoryError> {
        if current != &self.authority {
            return Err(MemoryError::Stale);
        }
        if !current.partition.scope.is_complete()
            || !identifier(&current.partition.branch)
            || !identifier(&current.recipient)
            || !identifier(&self.requester)
            || self.target.as_ref().is_some_and(|s| !identifier(s))
            || self.query.len() > 65536
            || self.valid.is_some_and(|v| !v.valid())
            || self.known_at > now
        {
            return Err(MemoryError::Invalid);
        }
        let b = &self.budget;
        if b.deadline_ms <= now
            || !(1..=16).contains(&b.limit)
            || !(1..=4096).contains(&b.tokens)
            || b.hops > 4
            || b.nodes > 4096
            || b.edges > 16384
        {
            return Err(MemoryError::Budget);
        }
        Ok(())
    }

    /// Apply this filter before scoring, expansion and diversification. Call
    /// again on the current authority and complete evidence before disclosure.
    pub fn admits(
        &self,
        record: &MemoryRecord,
        current: &Authority,
        now: i64,
        mut permits: impl FnMut(&EvidenceRef) -> bool,
        mut parent: impl FnMut(&RecordRef) -> bool,
    ) -> Result<(), MemoryError> {
        self.check(current, now)?;
        if record.partition != current.partition {
            return Err(MemoryError::Scope);
        }
        record.validate()?;
        if matches!(
            record.status,
            Status::Erased | Status::Revoked | Status::PendingReview
        ) || (!self.allow_media
            && record
                .evidence
                .iter()
                .any(|e| e.direction == Direction::Media || e.media_sha256.is_some()))
            || self.target.as_ref().is_some_and(|id| {
                record
                    .subject
                    .as_ref()
                    .map_or_else(|| !record.participants.contains(id), |s| s != id)
            })
        {
            return Err(MemoryError::Unavailable);
        }
        if record.sequence > current.watermark
            || !record.known.contains(self.known_at)
            || (record.status == Status::Superseded && !self.historical)
            || self
                .valid
                .is_some_and(|p| record.valid.is_none_or(|v| !p.intersects(v)))
        {
            return Err(MemoryError::Time);
        }
        if record
            .evidence
            .iter()
            .any(|r| self.current_event.as_ref() == Some(&r.event) || !permits(r))
            || record.parents.iter().any(|r| !parent(r))
        {
            return Err(MemoryError::Unavailable);
        }
        Ok(())
    }
}

/// Minimal and deliberately identifier-free external payload. The ticket is a
/// one-based position in this turn, re-resolved by the host before use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recollection {
    pub ticket: u16,
    pub kind: MemoryKind,
    pub summary: String,
    pub provenance: Provenance,
    pub when: Option<Period>,
    pub participation: Direction,
    pub disputed: bool,
    pub certainty: u16,
    pub mention: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallResult {
    pub key: RecordRef,
    pub evidence: Vec<EvidenceRef>,
    pub parents: Vec<RecordRef>,
    pub item: Recollection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub key: RecordRef,
    /// None means unavailable, zero means searched and absent.
    pub ranks: [Option<u32>; 7],
    pub base: u16,
    pub personality_delta: i16,
    pub score: u16,
    pub paths: Vec<Vec<RecordRef>>,
    pub injected: bool,
    pub cited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmptyReason {
    NoEvidence,
    Budget,
    UncertainIdentity,
    Unrelated,
    AlreadyMentioned,
    ModelStop,
    Declined,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallTrace {
    pub schema: u16,
    pub authority: Authority,
    pub operation: Operation,
    pub trigger: Trigger,
    pub channels: [Option<u32>; 7],
    pub candidates: Vec<Candidate>,
    pub empty: Option<EmptyReason>,
    pub tokens: u32,
    pub elapsed_ms: u64,
}
