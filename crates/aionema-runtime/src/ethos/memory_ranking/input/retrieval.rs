//! Local candidate generation before supervision. Each source group gets
//! an isolated native partition, a fresh lexical index and no send grant.
use super::*;
use crate::store::recall::sparse;
use aionema_life::{Audience, Birth, BirthProfile, Grant, Scope, recall_features::Measurements};
use aionema_memory::long_term::{
    CONTRACT, Direction, EvidenceRef, MemoryKind, MemoryRecord, Operation, Partition, Period,
    Provenance, Recollection, RecordRef, Status, policy, temporal,
};

pub struct Pool<'a> {
    pub scope: &'a str,
    pub query: &'a str,
    pub vector: &'a [f32],
    pub now_ms: Option<i64>,
    pub explicit: bool,
    pub texts: Vec<&'a str>,
}

fn partition(name: &str) -> Result<Partition> {
    let scope = Scope {
        platform: "offline".into(),
        account: "synthetic".into(),
        audience: Audience::Group,
        conversation: name.into(),
        topic: None,
    };
    let birth = Birth::register(
        BirthProfile {
            name: "Synthetic".into(),
            source: "memory-set".into(),
            grants: vec![Grant {
                scope: scope.clone(),
                can_send: false,
            }],
        },
        0,
    )
    .map_err(Error::Invalid)?;
    Ok(Partition {
        life_id: birth.life_id,
        branch: "source".into(),
        scope,
    })
}

fn record(partition: &Partition, c: &Candidate, text: &str, position: usize) -> MemoryRecord {
    let key = RecordRef {
        id: c.id.clone(),
        version: c.revision,
    };
    MemoryRecord {
        schema: CONTRACT,
        partition: partition.clone(),
        key,
        kind: MemoryKind::Episodic,
        title: String::new(),
        body: text.into(),
        participants: vec![],
        claimant: None,
        subject: None,
        evidence: vec![EvidenceRef::new(&c.id, Direction::Incoming, c.revision)],
        parents: vec![],
        provenance: Provenance::Observation,
        confidence: 10000,
        importance: 0,
        valid: c.valid_at.map(|from| Period { from, until: None }),
        // Ordinal-only records use sequence for ordering and are never
        // offered to a temporal channel or to the personality clock.
        known: Period {
            from: c.recorded_at.unwrap_or_default(),
            until: None,
        },
        sequence: position as u64 + 1,
        status: Status::Current,
    }
}

fn lexical(
    partition: &Partition,
    records: &[MemoryRecord],
    query: &str,
) -> crate::store::Result<Vec<sparse::Hit>> {
    let db = rusqlite::Connection::open_in_memory()?;
    let tx = db.unchecked_transaction()?;
    sparse::prepare(&tx)?;
    let mut keys = BTreeSet::new();
    for row in records {
        sparse::upsert(&tx, row)?;
        keys.insert(row.key.clone());
    }
    sparse::search(&tx, partition, query, &keys, MAX_CANDIDATES)
}

fn order(rows: &[Candidate], scores: impl Iterator<Item = (usize, f64)>) -> Vec<usize> {
    let mut scores: Vec<_> = scores.collect();
    scores.sort_unstable_by(|(i, a), (j, b)| {
        b.total_cmp(a).then_with(|| rows[*i].id.cmp(&rows[*j].id))
    });
    scores
        .into_iter()
        .take(MAX_CANDIDATES)
        .map(|p| p.0)
        .collect()
}

/// Return up to 64 indices using native search weights and reciprocal ranks.
/// Context-only events do not enter this pool. No inaccessible or historical
/// version can take a position in the lexical or semantic channels.
pub fn retrieve(
    pool: Pool<'_>,
    rows: &mut [Candidate],
    graph: Option<&Graph>,
) -> Result<Vec<usize>> {
    require(
        pool.texts.len() == rows.len() && rows.len() <= 16_384,
        "invalid retrieval pool",
    )?;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let query = unit(pool.vector)?;
    let part = partition(pool.scope)?;
    let records: Vec<_> = rows
        .iter()
        .zip(&pool.texts)
        .enumerate()
        .map(|(i, (c, text))| record(&part, c, text, i))
        .collect();
    let ids: BTreeMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.clone(), i))
        .collect();
    require(
        ids.len() == rows.len()
            && rows.iter().all(|r| {
                r.revision > 0
                    && r.recorded_at
                        .is_none_or(|t| pool.now_ms.is_some_and(|now| t < now))
            }),
        "duplicate or future offline evidence",
    )?;
    let mut channels: [Option<Vec<usize>>; 7] = Default::default();
    let lower = pool.query.to_lowercase();
    channels[0] = Some(order(
        rows,
        pool.texts.iter().enumerate().filter_map(|(i, text)| {
            let text = text.trim().to_lowercase();
            (text.chars().count() >= 2 && lower.contains(&text)).then_some((i, text.len() as f64))
        }),
    ));
    let hits = lexical(&part, &records, pool.query)
        .map_err(|_| Error::Invalid("offline lexical retrieval failed"))?;
    channels[1] = Some(hits.iter().map(|hit| ids[&hit.key.id]).collect());
    let mut similarity = Vec::with_capacity(rows.len());
    for r in rows.iter() {
        let v = unit(&r.vector)?;
        similarity.push(
            query
                .iter()
                .zip(v)
                .map(|(&x, y)| f64::from(x) * f64::from(y))
                .sum::<f64>(),
        );
    }
    channels[2] = Some(order(rows, similarity.iter().copied().enumerate()));
    // Score each episode by its strongest semantic witness. Use only
    // provided episode membership, never a support slot or answer span.
    let mut episodes = BTreeMap::new();
    for (i, c) in rows.iter().enumerate() {
        if let Some(key) = &c.episode {
            let score = episodes.entry(key).or_insert(f64::NEG_INFINITY);
            *score = score.max(similarity[i]);
        }
    }
    if !episodes.is_empty() {
        channels[3] = Some(order(
            rows,
            rows.iter()
                .enumerate()
                .filter_map(|(i, c)| Some((i, episodes[c.episode.as_ref()?]))),
        ));
    }
    let mut support = vec![BTreeSet::new(); rows.len()];
    let mut quoted = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    let mut revised = BTreeSet::new();
    if let Some(graph) = graph {
        let index = relations::Index::new(Some(graph))?;
        let mut scores = BTreeMap::<usize, f64>::new();
        for (rank, seed) in channels[1]
            .iter()
            .chain(&channels[2])
            .flat_map(|lane| lane.iter().take(4))
            .enumerate()
        {
            for (dst, d) in index.distances(&rows[*seed].id) {
                if let Some(&j) = ids.get(dst).filter(|_| d != 0) {
                    *scores.entry(j).or_default() += 1. / ((rank + 1) as f64 * (1. + d as f64));
                }
            }
        }
        channels[4] = Some(order(rows, scores.into_iter()));
        for (src, dst, kind) in &graph.edges {
            match kind {
                Edge::Supports => {
                    if let Some(&j) = ids.get(dst) {
                        support[j].insert(src);
                    }
                }
                Edge::Refutes => {
                    conflicts.insert(src);
                    conflicts.insert(dst);
                }
                Edge::Quotes => {
                    quoted.insert(src);
                }
                Edge::Revises => {
                    revised.insert(src);
                }
                _ => (),
            }
        }
    }
    let intent = pool.now_ms.map(|now| temporal::parse(pool.query, now, 0));
    if let Some(time) = intent.as_ref().filter(|t| t.has_time()) {
        channels[5] = Some(
            temporal::hits(time, &records, MAX_CANDIDATES)
                .iter()
                .map(|h| ids[&h.key.id])
                .collect(),
        );
    }
    // Text-only packages have no multimodal channel. Keep unknown measurements
    // masked even when the remaining channels were searched successfully.
    let mut ranks = vec![[None; 7]; rows.len()];
    let mut fused = vec![0.; rows.len()];
    let weights = policy::weights(Operation::Search, false);
    for (lane, ordered) in channels.iter().enumerate() {
        let Some(items) = ordered else { continue };
        for r in &mut ranks {
            r[lane] = Some(0);
        }
        for (j, &i) in items.iter().enumerate() {
            ranks[i][lane] = Some(j as u32 + 1);
            fused[i] += f64::from(weights[lane]) / (61. + j as f64);
        }
    }
    let selected = order(
        rows,
        fused
            .into_iter()
            .enumerate()
            .filter(|(_, score)| *score > 0.),
    );
    for &i in &selected {
        let c = &mut rows[i];
        let direct = !quoted.contains(&c.id);
        let mut f = Measurements {
            ranks: ranks[i],
            same_target: None,
            same_topic: None,
            quoted_ancestor: false,
            time_match: intent
                .as_ref()
                .and_then(|v| v.valid)
                .zip(c.valid_at)
                .map(|(period, at)| period.contains(at)),
            participated: false,
            shared: false,
            open_goal: false,
            commitment: false,
            latest_revision: revised.contains(&c.id),
            direct_evidence: direct,
            conflict: conflicts.contains(&c.id),
            independent_support: support[i].len() as u32,
            age_ms: pool.now_ms.zip(c.recorded_at).map(|(a, b)| a.abs_diff(b)),
            importance: 0.,
            accessibility: 0.,
            explicit: pool.explicit,
            original: direct,
        }
        .features();
        for j in [9, 11, 12, 13, 14, 20, 21] {
            f[j] = None;
        }
        if !revised.contains(&c.id) {
            f[15] = None;
        }
        if graph.is_none_or(|g| !g.nodes.contains(&c.id)) {
            for j in [17, 18] {
                f[j] = None;
            }
        }
        c.features = f;
        if f[0].is_some_and(|v| v > 0.) || f[10].is_some() {
            c.cap = 0.;
        }
        let item = Recollection {
            ticket: 16,
            kind: records[i].kind,
            summary: records[i].body.clone(),
            provenance: Provenance::Observation,
            when: records[i].valid,
            participation: Direction::Incoming,
            disputed: conflicts.contains(&c.id),
            certainty: 10000,
            mention: true,
        };
        c.cost = 1 + serde_json::to_vec(&item)?.len();
    }
    Ok(selected)
}
