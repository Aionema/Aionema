//! Request-local authorization. No graph-wide centrality, degree, path or
//! entity statistics survive across two authorization decisions.
use super::*;
use std::collections::VecDeque;

type Records<'a> = BTreeMap<&'a RecordRef, &'a MemoryRecord>;

pub(super) struct Approved<'a> {
    pub records: Records<'a>,
    pub links: Vec<&'a Edge>,
    conflicts: Vec<&'a Edge>,
}

impl<'a> Approved<'a> {
    pub fn new(
        graph: &Graph<'a>,
        request: &RecallRequest,
        current: &Authority,
        now: &mut impl FnMut() -> i64,
    ) -> Result<Self, MemoryError> {
        let mut candidates = Records::new();
        let mut ambiguous = BTreeSet::new();
        for row in graph.records {
            if row.partition != current.partition || !graph.visible.contains(&row.key) {
                continue;
            }
            let at = now();
            request.check(current, at)?;
            // Visibility vouches for complete evidence. Reapply the built-in
            // recipient, media, version, time and target filters independently.
            if request
                .admits(row, current, at, |_| true, |p| graph.visible.contains(p))
                .is_ok()
                && candidates
                    .insert(&row.key, row)
                    .is_some_and(|prior| prior != row)
            {
                ambiguous.insert(&row.key);
            }
        }
        candidates.retain(|key, _| !ambiguous.contains(key));
        let records = closed(candidates);
        request.check(current, now())?;
        let mut links = vec![];
        let mut conflicts = vec![];
        for edge in graph.edges {
            if edge.partition != current.partition || !records.contains_key(&edge.owner) {
                continue;
            }
            if !usable(edge, &records, request) {
                continue;
            }
            if edge.relation.conflict() || !edge.conflicts.is_empty() {
                conflicts.push(edge);
            }
            if !edge.relation.conflict() && edge.confidence != 0 {
                links.push(edge);
            }
            if (links.len() + conflicts.len()) % 64 == 0 {
                request.check(current, now())?;
            }
        }
        Ok(Self {
            records,
            links,
            conflicts,
        })
    }

    /// Counterevidence never increases a target's score. A correction contests
    /// the old version; symmetric disagreement is reported on both claims.
    pub fn disputes(&self, key: &RecordRef, limit: usize) -> Result<Vec<RecordRef>, MemoryError> {
        let mut refs = BTreeSet::new();
        for e in &self.conflicts {
            if &e.owner == key {
                refs.extend(e.conflicts.iter());
            }
            if e.relation.conflict() && e.to.key() == Some(key) {
                refs.extend(e.from.key());
            }
            if e.relation == Relation::Refutes && e.from.key() == Some(key) {
                refs.extend(e.to.key());
            }
            if refs.len() > limit {
                return Err(MemoryError::Budget);
            }
        }
        Ok(refs.into_iter().cloned().collect())
    }
}

// Topological admission fails closed on missing ancestors, cycles and stale
// amendment references. No recursion on potentially deep imported lineages.
fn closed(input: Records<'_>) -> Records<'_> {
    let mut remaining = BTreeMap::new();
    let mut children: BTreeMap<&RecordRef, Vec<&RecordRef>> = BTreeMap::new();
    let mut queue = VecDeque::new();
    for (&key, row) in &input {
        let parents: BTreeSet<_> = row
            .parents
            .iter()
            .chain(row.evidence.iter().filter_map(|e| e.amendment.as_ref()))
            .filter(|&p| p != key)
            .collect();
        if parents.is_empty() {
            queue.push_back(key);
        } else {
            remaining.insert(key, parents.len());
            for parent in parents {
                children.entry(parent).or_default().push(key);
            }
        }
    }
    let mut approved = Records::new();
    while let Some(key) = queue.pop_front() {
        approved.insert(key, input[key]);
        for child in children.remove(key).unwrap_or_default() {
            let count = remaining.get_mut(child).expect("registered dependency");
            *count -= 1;
            if *count == 0 {
                queue.push_back(child);
            }
        }
    }
    approved
}

fn within(inner: Period, outer: Period) -> bool {
    inner.valid()
        && inner.from >= outer.from
        && outer
            .until
            .is_none_or(|end| inner.until.is_some_and(|t| t <= end))
}

fn usable(edge: &Edge, records: &Records<'_>, request: &RecallRequest) -> bool {
    let Some(owner) = records.get(&edge.owner) else {
        return false;
    };
    if edge.schema != CONTRACT
        || edge.from == edge.to
        || !edge.from.valid()
        || !edge.to.valid()
        || edge.supports.len() > 4096
        || edge.conflicts.len() > 4096
        || edge.confidence > owner.confidence
        || edge.sequence < owner.sequence
        || edge.sequence > request.authority.watermark
        || !within(edge.known, owner.known)
        || !edge.known.contains(request.known_at)
        || !owner.evidence.contains(&edge.evidence)
        || edge.dependencies().any(|key| !records.contains_key(key))
        || (edge.relation.conflict() && (edge.from.key().is_none() || edge.to.key().is_none()))
    {
        return false;
    }
    match (edge.valid, owner.valid) {
        (Some(t), Some(parent))
            if within(t, parent) && request.valid.is_none_or(|range| range.intersects(t)) => {}
        (None, None) if request.valid.is_none() => {}
        _ => return false,
    }
    // A verified account, message or image must be attested by this edge's
    // own sources. A match in a remote partition or an unrelated row is inert.
    [&edge.from, &edge.to].into_iter().all(|node| {
        std::iter::once(*owner)
            .chain(edge.supports.iter().map(|k| records[k]))
            .any(|row| match node {
                Node::Person(id) => row.participants.contains(id),
                Node::Message(e) => row.evidence.contains(e),
                Node::Image(digest) => {
                    request.allow_media
                        && row
                            .evidence
                            .iter()
                            .any(|e| e.media_sha256.as_ref() == Some(digest))
                }
                _ => true,
            })
    })
}
