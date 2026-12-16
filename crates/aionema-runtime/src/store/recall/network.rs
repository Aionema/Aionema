//! Evidence-bearing graph and lazy accessibility states. Ownership stays
//! with the record. Stale edges cannot seed a search or link two visible rows.
use super::*;
use aionema_memory::long_term::{
    graph::{self, Edge, Node, Relation},
    policy,
};
use std::collections::{BTreeSet, HashMap};

pub(super) fn prepare(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS lm_edges(
          partition TEXT NOT NULL, id TEXT NOT NULL, version TEXT NOT NULL,
          digest TEXT NOT NULL, source TEXT NOT NULL, target TEXT NOT NULL,
          payload TEXT NOT NULL, PRIMARY KEY(partition,digest),
          FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS lm_edges_owner ON lm_edges(partition,id,version);
         CREATE INDEX IF NOT EXISTS lm_edges_out ON lm_edges(partition,source);
         CREATE INDEX IF NOT EXISTS lm_edges_in ON lm_edges(partition,target);
         CREATE TABLE IF NOT EXISTS lm_edge_links(
          partition TEXT NOT NULL,digest TEXT NOT NULL,ref TEXT NOT NULL,ref_version TEXT NOT NULL,
          PRIMARY KEY(partition,digest,ref,ref_version),
          FOREIGN KEY(partition,digest) REFERENCES lm_edges ON DELETE CASCADE,
          FOREIGN KEY(partition,ref,ref_version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS lm_edges_dependency ON lm_edge_links(partition,ref,ref_version);
         CREATE TABLE IF NOT EXISTS lm_lifecycle(
          partition TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,state TEXT NOT NULL,
          PRIMARY KEY(partition,id,version),
          FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;"
    )?;
    Ok(())
}

pub(super) type Records = BTreeMap<RecordRef, Document>;

pub(super) fn edges(state: &Snapshot, docs: &Records) -> impl Iterator<Item = Edge> {
    let mut by_event = HashMap::new();
    let mut by_claim = HashMap::new();
    let mut prev = HashMap::new();
    let mut prior = BTreeMap::new();
    for (key, d) in docs {
        if let Some(claim) = &d.claim {
            by_claim.insert(claim.source.clone(), key.clone());
        }
        if let Some(old) = prev.insert(&key.id, key) {
            prior.insert(key.clone(), old.clone());
        }
        if let Some(source) = d.record.evidence.first() {
            if matches!(
                d.origin,
                Origin::Message | Origin::Catalog(_) | Origin::Delivered | Origin::Commitment
            ) {
                by_event.insert(
                    (source.event.clone(), d.origin == Origin::Delivered),
                    key.clone(),
                );
            }
        }
    }
    docs.iter().flat_map(move |(key, d)| {
        let r = &d.record;
        let here = Node::Record(key.clone());
        let mut edges = graph::project(r).unwrap_or_default();
        let mut add = |relation, node| {
            if let Ok(e) = Edge::new(r, here.clone(), relation, node) {
                edges.push(e);
            }
        };
        match d.origin {
            Origin::Commitment => add(Relation::Promises, Node::Commitment(key.id.clone())),
            Origin::Decision | Origin::Delivered | Origin::Unconfirmed => {
                add(Relation::Experienced, Node::Life)
            }
            Origin::Episode => add(
                if d.shared {
                    Relation::SharedExperience
                } else {
                    Relation::About
                },
                Node::Episode(key.id.clone()),
            ),
            Origin::Review => add(Relation::About, Node::Reflection(key.id.clone())),
            Origin::Fact => add(Relation::About, Node::Fact(r.title.clone())),
            Origin::Catalog(LearnedKind::Jargon) => {
                add(Relation::About, Node::Concept(r.title.to_lowercase()))
            }
            _ => {}
        }
        if let Some(claim) = &d.claim {
            if claim.positive && claim.subject.is_some() {
                let node = match claim.predicate {
                    aionema_memory::learning::claims::Predicate::Residence => {
                        Node::Location(claim.value.clone())
                    }
                    aionema_memory::learning::claims::Predicate::Preference
                    | aionema_memory::learning::claims::Predicate::Skill => {
                        Node::Concept(claim.value.to_lowercase())
                    }
                    _ => Node::Fact(key.id.clone()),
                };
                add(Relation::About, node);
            }
            for conflict in &claim.conflicts {
                if let Some(id) = by_claim.get(conflict) {
                    add(Relation::Refutes, Node::Record(id.clone()));
                }
            }
        }
        if let Some(old) = prior.get(key) {
            add(
                if r.provenance == Provenance::ResearchEdit {
                    Relation::Corrects
                } else {
                    Relation::Supersedes
                },
                Node::Record(old.clone()),
            );
        }
        if let Some(imported) = &d.imported {
            for event in &imported.episode_parents {
                if let Some(parent) = by_event.get(&(event.clone(), false)) {
                    add(Relation::MemberOf, Node::Record(parent.clone()));
                }
            }
        }
        if let Some(group) = &d.group {
            if let Some(id) = &group.parent_id {
                add(Relation::MemberOf, Node::Episode(id.clone()));
            }
            if group.level == Some(episode::Level::Goal) {
                add(Relation::About, Node::Goal(key.id.clone()));
            }
        }
        if matches!(d.origin, Origin::Message | Origin::Catalog(_)) {
            if let Some(e) = r.evidence.first().and_then(|v| state.event(&v.event)) {
                if let crate::EventKind::Message {
                    reply_to: Some(link),
                    ..
                } = &e.kind
                {
                    if let Some(other) = link
                        .event
                        .as_ref()
                        .and_then(|id| by_event.get(&(id.clone(), link.to_subject)))
                    {
                        add(Relation::ReplyTo, Node::Record(other.clone()));
                    }
                }
            }
            for term in super::chronicle::tags(&r.body) {
                add(Relation::Mentioned, Node::Concept(term.to_lowercase()));
            }
        }
        edges
    })
}

pub(super) fn write(tx: &Transaction<'_>, state: &Snapshot, p: &str, docs: &Records) -> Result<()> {
    let mut existing = {
        let mut stmt = tx.prepare("SELECT digest FROM lm_edges WHERE partition=?1")?;
        stmt.query_map([p], |r| r.get(0))?
            .collect::<rusqlite::Result<BTreeSet<String>>>()?
    };
    let mut insert = tx.prepare("INSERT OR IGNORE INTO lm_edges VALUES(?1,?2,?3,?4,?5,?6,?7)")?;
    let mut reverse = tx.prepare("INSERT OR IGNORE INTO lm_edge_links VALUES(?1,?2,?3,?4)")?;
    for edge in edges(state, docs) {
        if !edge.dependencies().all(|k| docs.contains_key(k)) {
            continue;
        }
        let payload = serde_json::to_string(&edge)?;
        let digest = archive::sha(payload.as_bytes());
        if existing.remove(&digest) {
            continue;
        }
        insert.execute(params![
            p,
            edge.owner.id,
            edge.owner.version.to_string(),
            digest,
            archive::digest(&edge.from)?,
            archive::digest(&edge.to)?,
            payload
        ])?;
        for key in edge.dependencies() {
            reverse.execute(params![p, digest, key.id, key.version.to_string()])?;
        }
    }
    for digest in existing {
        tx.execute(
            "DELETE FROM lm_edges WHERE partition=?1 AND digest=?2",
            params![p, digest],
        )?;
    }
    evolution(tx, p, docs)?;
    Ok(())
}

pub(super) fn read(
    db: &Connection,
    partition: &Partition,
    approved: &BTreeSet<RecordRef>,
) -> Result<Vec<Edge>> {
    let mut q =
        db.prepare("SELECT digest,payload,id,version,source,target FROM lm_edges WHERE partition=?1 ORDER BY digest")?;
    let mut rows = q.query([serde_json::to_string(partition)?])?;
    let mut result = vec![];
    let mut remaining = capacity::BYTES;
    while let Some(row) = rows.next()? {
        let payload: String = row.get(1)?;
        if archive::sha(payload.as_bytes()) != row.get::<_, String>(0)? {
            return Err(StoreError::Format);
        }
        let edge: Edge = serde_json::from_str(&payload)?;
        if edge.partition != *partition
            || row.get::<_, String>(2)? != edge.owner.id
            || row.get::<_, String>(3)? != edge.owner.version.to_string()
            || row.get::<_, String>(4)? != archive::digest(&edge.from)?
            || row.get::<_, String>(5)? != archive::digest(&edge.to)?
        {
            return Err(StoreError::Format);
        }
        if edge.dependencies().all(|k| approved.contains(k)) {
            // Only eligible edges consume this local traversal allowance.
            if result.len() >= 4096 || payload.len() > remaining {
                // Incomplete adjacency cannot be interpreted as a known
                // absence of support, conflict, dependency or path.
                return Err(StoreError::Budget("index payload"));
            }
            remaining -= payload.len();
            result.push(edge);
        }
    }
    Ok(result)
}

/// A second account can independently attest to an observation. Reinforcement
/// is recomputed from still-usable inputs, so a withdrawal reverses the boost.
fn evolution(tx: &Transaction<'_>, partition: &str, docs: &Records) -> Result<()> {
    let mut groups: BTreeMap<_, Vec<&MemoryRecord>> = BTreeMap::new();
    for doc in docs.values() {
        let r = &doc.record;
        if r.status == Status::Current
            && matches!(
                doc.origin,
                Origin::Message | Origin::Fact | Origin::Catalog(LearnedKind::Memory)
            )
            && r.evidence.len() == 1
            && r.evidence[0].direction == Direction::Incoming
            && matches!(
                r.provenance,
                Provenance::Observation | Provenance::SelfReport
            )
        {
            groups
                .entry((
                    r.kind,
                    r.title.trim().to_lowercase(),
                    r.body.trim().to_lowercase(),
                ))
                .or_default()
                .push(r);
        }
    }
    let mut old = {
        let mut stmt =
            tx.prepare("SELECT id,version,state FROM lm_lifecycle WHERE partition=?1")?;
        stmt.query_map([partition], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?
    };
    let mut write = tx.prepare(
        "INSERT INTO lm_lifecycle VALUES(?1,?2,?3,?4)
        ON CONFLICT(partition,id,version) DO UPDATE SET state=excluded.state",
    )?;
    for members in groups.values_mut().filter(|v| v.len() > 1) {
        members.sort_by_key(|r| r.sequence);
        for (i, &r) in members.iter().enumerate() {
            let mut life = policy::Lifecycle::new(r);
            let mut actors = BTreeSet::new();
            actors.extend(r.claimant.iter());
            let mut changed = false;
            for &next in members.iter().skip(i + 1).take(64) {
                if let Some(person) = next.claimant.as_ref() {
                    if actors.insert(person) {
                        changed |= life
                            .reinforce(
                                r,
                                next,
                                policy::Reason::IndependentConfirmation,
                                next.known.from,
                            )
                            .unwrap_or(false);
                    }
                }
            }
            if changed {
                let key = (r.key.id.clone(), r.key.version.to_string());
                let json = serde_json::to_string(&life)?;
                if old.remove(&key).as_ref() != Some(&json) {
                    write.execute(params![partition, key.0, key.1, json])?;
                }
            }
        }
    }
    for (id, version) in old.into_keys() {
        tx.execute(
            "DELETE FROM lm_lifecycle WHERE partition=?1 AND id=?2 AND version=?3",
            params![partition, id, version],
        )?;
    }
    Ok(())
}

pub(super) fn lifecycles(
    db: &Connection,
    p: &Partition,
) -> Result<BTreeMap<RecordRef, policy::Lifecycle>> {
    let mut q = db.prepare("SELECT id,version,state FROM lm_lifecycle WHERE partition=?1")?;
    let mut rows = q.query([serde_json::to_string(p)?])?;
    let mut list = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let version = row
            .get::<_, String>(1)?
            .parse()
            .map_err(|_| StoreError::Format)?;
        list.insert(
            RecordRef {
                id: row.get(0)?,
                version,
            },
            serde_json::from_str(&row.get::<_, String>(2)?)?,
        );
    }
    Ok(list)
}

#[derive(Clone, Debug, Serialize)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub relation: Relation,
    pub directed: bool,
    pub record: Document,
}
#[derive(Clone, Debug, Serialize)]
pub struct Vertex {
    pub id: String,
    pub kind: &'static str,
    pub label: String,
    pub key: Option<RecordRef>,
}
#[derive(Debug, Serialize)]
pub struct Map {
    pub nodes: Vec<Vertex>,
    pub edges: Vec<Link>,
}

fn vertex(node: &Node, docs: &Records) -> Result<Vertex> {
    let id = archive::digest(node)?;
    let (kind, label) = match node {
        Node::Life => ("life", "Life".into()),
        Node::Conversation => ("conversation", "Conversation".into()),
        Node::Person(value) => ("person", value.to_owned()),
        Node::Message(e) => (
            "message",
            e.event
                .chars()
                .rev()
                .take(12)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
        ),
        Node::Record(key) => {
            let doc = docs.get(key).ok_or(StoreError::Stale)?;
            let row = &doc.record;
            let name = if row.title.is_empty() {
                &row.body
            } else {
                &row.title
            };
            let kind = match row.kind {
                MemoryKind::Social => "claim",
                MemoryKind::Autobiographical => "action",
                MemoryKind::Prospective => "commitment",
                MemoryKind::Semantic => "fact",
                MemoryKind::Episodic => "episode",
                MemoryKind::Expressive if doc.origin == Origin::Picture => "image",
                MemoryKind::Expressive => "expression",
            };
            (kind, name.chars().take(48).collect())
        }
        Node::Location(s) => ("location", s.clone()),
        Node::Object(s) => ("object", s.clone()),
        Node::Fact(s) => ("fact", s.clone()),
        Node::Concept(s) => ("concept", s.clone()),
        Node::Goal(_) => ("goal", "Goal".into()),
        Node::Commitment(_) => ("commitment", "Commitment".into()),
        Node::Image(s) => ("image", s.chars().take(12).collect()),
        Node::Reflection(_) => ("reflection", "Review".into()),
        Node::Episode(_) => ("episode", "Episode".into()),
    };
    Ok(Vertex {
        id,
        kind,
        label,
        key: if let Node::Record(k) = node {
            Some(k.clone())
        } else {
            None
        },
    })
}

pub(super) fn neighborhood(
    db: &Connection,
    state: &Snapshot,
    p: &Partition,
    docs: &Records,
    focus: &[RecordRef],
) -> Result<Map> {
    let visible = docs.keys().cloned().collect();
    let mut list = capacity::graph(db, p, &visible).unwrap_or_default();
    // Visual rows and their edges are scoped to this grant and this page.
    list.extend(media::edges(docs)?);
    // Archive-only annotations are available for this local operator view,
    // with an independent namespace for every supporting paragraph. They
    // are never used as accounts, independent corroboration or prompt text.
    let transcript = crate::dialogue::Transcript::new(&state.subject, &p.scope, None);
    let links = archive::semantic_links(db, &p.scope, |id| transcript.has_source(id))?;
    let by_event: HashMap<_, _> = docs
        .values()
        .filter(|d| d.imported.is_some())
        .filter_map(|d| {
            d.record
                .evidence
                .first()
                .map(|e| (e.event.as_str(), &d.record))
        })
        .collect();
    let mut annotation = BTreeMap::new();
    for link in links {
        if !link
            .paragraphs
            .iter()
            .all(|id| by_event.contains_key(id.as_str()))
        {
            continue;
        }
        for paragraph in &link.paragraphs {
            let r = by_event[paragraph.as_str()];
            let mut endpoint = |label: &str| {
                let node = Node::Object(format!(
                    "archive-{}",
                    archive::digest(&(paragraph, label)).unwrap_or_default()
                ));
                annotation.insert(node.clone(), label.chars().take(60).collect::<String>());
                node
            };
            let mut arrows = vec![];
            match &link.value {
                archive::ArchiveValue::Entity { name } => arrows.push((
                    Node::Record(r.key.clone()),
                    Relation::Mentioned,
                    endpoint(name),
                )),
                archive::ArchiveValue::Triple {
                    subject, object, ..
                } => {
                    arrows.push((
                        Node::Record(r.key.clone()),
                        Relation::Mentioned,
                        endpoint(subject),
                    ));
                    arrows.push((endpoint(subject), Relation::Associated, endpoint(object)));
                }
            }
            for (from, rel, to) in arrows {
                if let Ok(e) = Edge::new(r, from, rel, to) {
                    list.push(e);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut nodes = BTreeMap::new();
    let mut edges = Vec::new();
    let mut frontier: BTreeSet<_> = focus.iter().map(|k| Node::Record(k.clone())).collect();
    let mut visited = BTreeSet::new();
    for _ in 0..3 {
        if frontier.is_empty() {
            break;
        }
        let mut next = BTreeSet::new();
        for edge in &list {
            if !frontier.contains(&edge.from) && !frontier.contains(&edge.to) {
                continue;
            }
            if !seen.insert((&edge.from, edge.relation, &edge.to, &edge.owner)) {
                continue;
            }
            if edges.len() >= 48 || nodes.len() + 2 > 32 {
                break;
            }
            let mut from = vertex(&edge.from, docs)?;
            let mut to = vertex(&edge.to, docs)?;
            if let Some(label) = annotation.get(&edge.from) {
                from.label = label.clone();
            }
            if let Some(label) = annotation.get(&edge.to) {
                to.label = label.clone();
            }
            edges.push(Link {
                from: from.id.clone(),
                to: to.id.clone(),
                relation: edge.relation,
                directed: !matches!(
                    edge.relation,
                    Relation::Similar | Relation::SharedExperience | Relation::Associated
                ),
                record: docs[&edge.owner].clone(),
            });
            nodes.insert(from.id.clone(), from);
            nodes.insert(to.id.clone(), to);
            next.insert(edge.from.clone());
            next.insert(edge.to.clone());
        }
        visited.extend(frontier);
        frontier = next.difference(&visited).cloned().collect();
    }
    Ok(Map {
        nodes: nodes.into_values().collect(),
        edges,
    })
}
