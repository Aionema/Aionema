//! Versioned graph projections and authorized, bounded memory search.
//!
//! Nodes are local to the exact partition of their incident edge. Entity keys
//! are host identifiers, never names, query fragments or inferred aliases.
//! A walk ranks relevance only. Neither co-occurrence nor a high score changes
//! the provenance or truth of a claim.

use super::*;
use std::collections::BTreeMap;

mod access;
#[cfg(test)]
mod tests;
mod walk;

/// The host supplies stable entity keys for explicit links. A Record keeps
/// the exact memory version, even if several versions share a title.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Node {
    Life,
    Conversation,
    Person(String),
    Message(EvidenceRef),
    Record(RecordRef),
    Episode(String),
    Fact(String),
    Concept(String),
    Location(String),
    Object(String),
    Goal(String),
    Commitment(String),
    Image(String),
    Reflection(String),
}

impl Node {
    fn valid(&self) -> bool {
        match self {
            Self::Life | Self::Conversation => true,
            Self::Record(key) => key.valid(),
            Self::Message(e) => identifier(&e.event) && e.revision > 0,
            Self::Person(id)
            | Self::Episode(id)
            | Self::Fact(id)
            | Self::Concept(id)
            | Self::Location(id)
            | Self::Object(id)
            | Self::Goal(id)
            | Self::Commitment(id)
            | Self::Image(id)
            | Self::Reflection(id) => identifier(id),
        }
    }

    fn key(&self) -> Option<&RecordRef> {
        if let Self::Record(key) = self {
            Some(key)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Participated,
    Experienced,
    Mentioned,
    Claimed,
    About,
    ReplyTo,
    Promises,
    OccurredAt,
    MemberOf,
    Causes,
    Supports,
    Refutes,
    Corrects,
    Supersedes,
    Precedes,
    Similar,
    SharedExperience,
    Associated,
    EvidenceFor,
    DerivedFrom,
    MediaFor,
}

impl Relation {
    fn conflict(self) -> bool {
        matches!(self, Self::Refutes | Self::Corrects | Self::Supersedes)
    }

    // Reverse navigation is explicit in the proof. A reverse lookup never
    // creates a new factual assertion or inverts a causal or temporal arrow.
    fn reversible(self) -> bool {
        matches!(
            self,
            Self::Participated
                | Self::Experienced
                | Self::Mentioned
                | Self::Claimed
                | Self::About
                | Self::OccurredAt
                | Self::MemberOf
                | Self::Similar
                | Self::SharedExperience
                | Self::Associated
                | Self::EvidenceFor
                | Self::DerivedFrom
                | Self::MediaFor
        )
    }
}

/// A directed assertion owned by one record revision. The primary evidence
/// points into that record. Its entire evidence set, all parents and all
/// additional supporting or conflicting versions must remain authorized.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub schema: u16,
    pub partition: Partition,
    pub owner: RecordRef,
    pub from: Node,
    pub relation: Relation,
    pub to: Node,
    pub evidence: EvidenceRef,
    pub supports: Vec<RecordRef>,
    pub conflicts: Vec<RecordRef>,
    pub known: Period,
    pub valid: Option<Period>,
    pub sequence: u64,
    pub confidence: u16,
}

impl Edge {
    /// Bind an explicit, host-verified relation to its owning evidence.
    /// The caller can select another primary evidence item of the same version
    /// and supply additional source dependencies before persisting the edge.
    pub fn new(
        record: &MemoryRecord,
        from: Node,
        relation: Relation,
        to: Node,
    ) -> Result<Self, MemoryError> {
        record.validate()?;
        if matches!(
            record.status,
            Status::Erased | Status::Revoked | Status::PendingReview
        ) {
            return Err(MemoryError::Unavailable);
        }
        if !from.valid()
            || !to.valid()
            || from == to
            || (relation.conflict() && (from.key().is_none() || to.key().is_none()))
        {
            return Err(MemoryError::Invalid);
        }
        Ok(Self::bind(record, from, relation, to, &record.evidence[0]))
    }

    fn bind(
        record: &MemoryRecord,
        from: Node,
        relation: Relation,
        to: Node,
        evidence: &EvidenceRef,
    ) -> Self {
        Self {
            schema: CONTRACT,
            partition: record.partition.clone(),
            owner: record.key.clone(),
            from,
            relation,
            to,
            evidence: evidence.clone(),
            supports: vec![],
            conflicts: vec![],
            known: record.known,
            valid: record.valid,
            sequence: record.sequence,
            confidence: record.confidence,
        }
    }

    /// Reverse-index these keys along with the owning record's ordinary
    /// evidence dependencies. Duplicates may be collapsed by the store.
    pub fn dependencies(&self) -> impl Iterator<Item = &RecordRef> {
        std::iter::once(&self.owner)
            .chain(self.from.key())
            .chain(self.to.key())
            .chain(self.evidence.amendment.as_ref())
            .chain(&self.supports)
            .chain(&self.conflicts)
    }
}

/// Project only structural links. There is deliberately no extraction of
/// identity, causation, promise, location or claim polarity from free text.
pub fn project(record: &MemoryRecord) -> Result<Vec<Edge>, MemoryError> {
    record.validate()?;
    if matches!(
        record.status,
        Status::Erased | Status::Revoked | Status::PendingReview
    ) {
        return Ok(vec![]);
    }
    let here = Node::Record(record.key.clone());
    let mut edges = vec![];
    let first = &record.evidence[0];
    for id in record.participants.iter().collect::<BTreeSet<_>>() {
        edges.push(Edge::bind(
            record,
            Node::Person(id.clone()),
            Relation::Participated,
            here.clone(),
            first,
        ));
    }
    // Only participants carry the contract's verified account keys. A free
    // subject label must never become an identity or an alias.
    if let Some(person) = record
        .claimant
        .as_ref()
        .filter(|id| record.participants.contains(id))
    {
        edges.push(Edge::bind(
            record,
            Node::Person(person.clone()),
            Relation::Claimed,
            here.clone(),
            first,
        ));
    }
    if let Some(person) = record
        .subject
        .as_ref()
        .filter(|id| record.participants.contains(id))
    {
        edges.push(Edge::bind(
            record,
            here.clone(),
            Relation::About,
            Node::Person(person.clone()),
            first,
        ));
    }
    for source in &record.evidence {
        edges.push(Edge::bind(
            record,
            Node::Message(source.clone()),
            Relation::EvidenceFor,
            here.clone(),
            source,
        ));
        if let Some(digest) = &source.media_sha256 {
            edges.push(Edge::bind(
                record,
                Node::Image(digest.clone()),
                Relation::MediaFor,
                here.clone(),
                source,
            ));
        }
    }
    for parent in &record.parents {
        edges.push(Edge::bind(
            record,
            here.clone(),
            Relation::DerivedFrom,
            Node::Record(parent.clone()),
            first,
        ));
    }
    Ok(edges)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    pub node: Node,
    pub weight: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Local,
    Deep,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub edge: Edge,
    pub reversed: bool,
}

impl Step {
    pub fn from(&self) -> &Node {
        if self.reversed {
            &self.edge.to
        } else {
            &self.edge.from
        }
    }
    pub fn to(&self) -> &Node {
        if self.reversed {
            &self.edge.from
        } else {
            &self.edge.to
        }
    }
}

/// A bounded witness for reachability, not an attribution of all PageRank
/// mass. A seed record has a zero-hop path. Never expose raw keys to a model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hit {
    pub key: RecordRef,
    pub score: f64,
    pub path: Vec<Step>,
    pub disputed: bool,
    pub conflicts: Vec<RecordRef>,
}

impl Hit {
    /// Compact versioned witness for Candidate.paths, in traversal order.
    pub fn record_path(&self) -> Vec<RecordRef> {
        let mut path = vec![];
        for step in &self.path {
            if let Some(key) = step.from().key() {
                path.push(key.clone());
            }
            path.push(step.edge.owner.clone());
        }
        path.push(self.key.clone());
        path.dedup();
        path
    }
}

/// A caller-supplied view of one retrieval channel. Visibility is a fresh
/// allow-list of exact versions whose complete sources the host has verified
/// for this recipient and purpose. Graph rows themselves grant no authority.
pub struct Graph<'a> {
    pub records: &'a [MemoryRecord],
    pub visible: &'a BTreeSet<RecordRef>,
    pub edges: &'a [Edge],
}

impl Graph<'_> {
    /// Check the current authority before search and recheck it at disclosure.
    /// A timeout discards the entire channel rather than returning partial paths.
    pub fn search(
        &self,
        request: &RecallRequest,
        current: &Authority,
        seeds: &[Seed],
        mode: Mode,
        mut now: impl FnMut() -> i64,
    ) -> Result<Vec<Hit>, MemoryError> {
        request.check(current, now())?;
        let budget = request.budget;
        if seeds.is_empty() || budget.hops == 0 || budget.nodes < 2 || budget.edges == 0 {
            return Ok(vec![]);
        }
        let approved = access::Approved::new(self, request, current, &mut now)?;
        let hits = walk::search(&approved, request, seeds, mode, &mut || {
            request.check(current, now())
        })?;
        request.check(current, now())?;
        Ok(hits)
    }

    /// Recheck a previously selected witness against freshly authorized rows
    /// and edges. A path is evidence of reachability, not of its former rank.
    pub fn verify_path(
        &self,
        request: &RecallRequest,
        current: &Authority,
        seeds: &[Seed],
        mode: Mode,
        hit: &Hit,
        mut now: impl FnMut() -> i64,
    ) -> Result<(), MemoryError> {
        request.check(current, now())?;
        let limit = request
            .budget
            .hops
            .min(if mode == Mode::Local { 2 } else { 4 });
        if limit == 0
            || request.budget.nodes < 2
            || hit.path.len() > limit
            || hit.path.len() >= request.budget.nodes
            || hit.path.len() > request.budget.edges
            || request.budget.edges == 0
        {
            return Err(MemoryError::Budget);
        }
        let approved = access::Approved::new(self, request, current, &mut now)?;
        let record = approved
            .records
            .get(&hit.key)
            .ok_or(MemoryError::Unavailable)?;
        let conflicts = approved.disputes(&hit.key, request.budget.edges)?;
        if hit.conflicts != conflicts
            || hit.disputed != (record.status == Status::Disputed || !conflicts.is_empty())
        {
            return Err(MemoryError::Stale);
        }
        let target = Node::Record(hit.key.clone());
        let mut node = &target;
        for step in hit.path.iter().rev() {
            if step.to() != node
                || (step.reversed && !step.edge.relation.reversible())
                || !approved.links.contains(&&step.edge)
            {
                return Err(MemoryError::Unavailable);
            }
            node = step.from();
        }
        if !seeds
            .iter()
            .any(|seed| seed.weight > 0 && &seed.node == node)
        {
            return Err(MemoryError::Unavailable);
        }
        request.check(current, now())
    }
}
