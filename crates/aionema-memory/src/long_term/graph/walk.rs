use super::*;
use access::Approved;
use std::cmp::Reverse;

const ALPHA: f64 = 0.85;
const TOLERANCE: f64 = 1e-5;
const ROUNDS: usize = 20;

#[derive(Clone, Copy)]
struct Arc<'a> {
    edge: &'a Edge,
    reverse: bool,
    weight: u64,
}

impl<'a> Arc<'a> {
    fn from(self) -> &'a Node {
        if self.reverse {
            &self.edge.to
        } else {
            &self.edge.from
        }
    }
    fn to(self) -> &'a Node {
        if self.reverse {
            &self.edge.from
        } else {
            &self.edge.to
        }
    }
    fn order(self) -> (Relation, &'a RecordRef, &'a EvidenceRef, bool) {
        (
            self.edge.relation,
            &self.edge.owner,
            &self.edge.evidence,
            self.reverse,
        )
    }
}

fn weight(relation: Relation, operation: Operation) -> u64 {
    use Relation::*;
    match (operation, relation) {
        (_, Refutes | Corrects | Supersedes) => 0,
        (Operation::Timeline, Precedes | OccurredAt)
        | (Operation::Commitments, Promises)
        | (
            Operation::Person | Operation::Relations,
            About | Claimed | Participated | SharedExperience,
        )
        | (Operation::Evidence, EvidenceFor | DerivedFrom | MediaFor | Supports)
        | (Operation::Episode, MemberOf | Experienced | SharedExperience)
        | (Operation::SelfHistory, Experienced) => 10,
        (_, Similar | Associated) => 2,
        (_, Mentioned | Participated | MemberOf) => 4,
        _ => 7,
    }
}

fn arcs<'a>(graph: &Approved<'a>, op: Operation) -> impl Iterator<Item = Arc<'a>> {
    graph.links.iter().flat_map(move |&edge| {
        let arc = Arc {
            edge,
            reverse: false,
            weight: weight(edge.relation, op) * u64::from(edge.confidence),
        };
        std::iter::once(arc).chain(edge.relation.reversible().then_some(Arc {
            reverse: true,
            ..arc
        }))
    })
}

struct Vertex<'a> {
    depth: usize,
    strength: u128,
    via: Option<Arc<'a>>,
}

type Vertices<'a> = BTreeMap<&'a Node, Vertex<'a>>;
type Links<'a> = BTreeMap<(&'a Node, &'a Node), Arc<'a>>;

fn origins<'a>(graph: &Approved<'a>, request: &RecallRequest, seeds: &[Seed]) -> Vertices<'a> {
    let mut wanted = BTreeMap::new();
    for seed in seeds.iter().filter(|s| s.weight != 0) {
        let n = wanted.entry(&seed.node).or_insert(0_u64);
        *n = n.saturating_add(u64::from(seed.weight));
    }
    // A non-existent or invisible seed cannot consume a seat or dilute mass.
    let mut available = BTreeSet::new();
    for arc in arcs(graph, request.operation) {
        for node in [arc.from(), arc.to()] {
            if let Some(&w) = wanted.get(node) {
                available.insert((Reverse(w), node));
            }
        }
    }
    available
        .into_iter()
        .take(request.budget.nodes)
        .map(|(Reverse(w), node)| {
            (
                node,
                Vertex {
                    depth: 0,
                    strength: u128::from(w),
                    via: None,
                },
            )
        })
        .collect()
}

// Keep only the best incoming witness per new vertex, and at most one
// frontier's remaining capacity. Ties are independent of SQL row order.
fn expand<'a>(
    graph: &Approved<'a>,
    request: &RecallRequest,
    hops: usize,
    vertices: &mut Vertices<'a>,
    check: &mut impl FnMut() -> Result<(), MemoryError>,
) -> Result<Links<'a>, MemoryError> {
    let mut selected = Links::new();
    for depth in 1..=hops {
        check()?;
        let cap =
            (request.budget.nodes - vertices.len()).min(request.budget.edges - selected.len());
        if cap == 0 {
            break;
        }
        let mut next = Vertices::new();
        let mut order = BTreeSet::new();
        for (i, arc) in arcs(graph, request.operation).enumerate() {
            if i % 128 == 0 {
                check()?;
            }
            let Some(parent) = vertices.get(arc.from()) else {
                continue;
            };
            let node = arc.to();
            if parent.depth + 1 != depth || vertices.contains_key(node) {
                continue;
            }
            let strength = parent.strength.saturating_mul(u128::from(arc.weight));
            if let Some(prior) = next.get(node) {
                if prior.strength > strength
                    || (prior.strength == strength
                        && prior
                            .via
                            .is_some_and(|p| (p.from(), p.order()) <= (arc.from(), arc.order())))
                {
                    continue;
                }
                order.remove(&(prior.strength, Reverse(node)));
            }
            next.insert(
                node,
                Vertex {
                    depth,
                    strength,
                    via: Some(arc),
                },
            );
            order.insert((strength, Reverse(node)));
            if order.len() > cap {
                let (_, Reverse(last)) = order.pop_first().expect("nonempty frontier");
                next.remove(last);
            }
        }
        if next.is_empty() {
            break;
        }
        for (node, vertex) in next {
            let arc = vertex.via.expect("non-seed witness");
            selected.insert((arc.from(), node), arc);
            vertices.insert(node, vertex);
        }
    }

    // Add edges of the induced subgraph without displacing its witnesses.
    // Parallel role labels on a pair are not independent endorsements.
    let cap = request.budget.edges - selected.len();
    let mut extra = Links::new();
    let mut order = BTreeSet::new();
    for (i, arc) in arcs(graph, request.operation).enumerate() {
        if i % 128 == 0 {
            check()?;
        }
        let pair = (arc.from(), arc.to());
        if !vertices.contains_key(pair.0) || !vertices.contains_key(pair.1) {
            continue;
        }
        if selected.contains_key(&pair) || cap == 0 {
            continue;
        }
        if let Some(prior) = extra.get(&pair) {
            if (arc.weight, Reverse(arc.order())) <= (prior.weight, Reverse(prior.order())) {
                continue;
            }
            order.remove(&(prior.weight, Reverse(pair)));
        }
        order.insert((arc.weight, Reverse(pair)));
        extra.insert(pair, arc);
        if order.len() > cap {
            let (_, Reverse(last)) = order.pop_first().expect("nonempty links");
            extra.remove(&last);
        }
    }
    selected.append(&mut extra);
    Ok(selected)
}

fn scores(
    vertices: &Vertices<'_>,
    links: &Links<'_>,
    mode: Mode,
    hops: usize,
    check: &mut impl FnMut() -> Result<(), MemoryError>,
) -> Result<Vec<f64>, MemoryError> {
    let n = vertices.len();
    let mut index = BTreeMap::new();
    let mut seeds = vec![0.0; n];
    for (i, (&key, vertex)) in vertices.iter().enumerate() {
        index.insert(key, i);
        if vertex.depth == 0 {
            seeds[i] = vertex.strength as f64;
        }
    }
    normalize(&mut seeds);

    // Penalize hubs only by incoming degree in this authorized, bounded view.
    let mut degree = vec![0_usize; n];
    for (_, to) in links.keys() {
        degree[index[to]] += 1;
    }
    let mut adjacency = vec![Vec::new(); n];
    for ((from, to), arc) in links {
        let target = index[to];
        let adjusted = arc.weight as f64 / (degree[target] as f64).sqrt();
        adjacency[index[from]].push((target, adjusted));
    }
    for row in &mut adjacency {
        let sum: f64 = row.iter().map(|(_, w)| w).sum();
        for (_, weight) in row {
            *weight /= sum;
        }
    }

    let mut p = seeds.clone();
    let mut local = seeds.clone();
    let deep = mode == Mode::Deep;
    let rounds = if deep { ROUNDS } else { hops };
    for round in 1..=rounds {
        check()?;
        let mut next = vec![0.0; n];
        let mut dangling = 0.0;
        for (i, row) in adjacency.iter().enumerate() {
            if row.is_empty() {
                dangling += p[i];
            }
            for &(j, probability) in row {
                next[j] += p[i] * probability;
            }
        }
        if deep {
            let mut delta = 0.0;
            for i in 0..n {
                next[i] = (1.0 - ALPHA) * seeds[i] + ALPHA * (next[i] + dangling * seeds[i]);
                delta += (next[i] - p[i]).abs();
            }
            p = next;
            if delta < TOLERANCE {
                break;
            }
        } else {
            for i in 0..n {
                local[i] += 0.7_f64.powi(round as i32) * next[i];
            }
            p = next;
        }
    }
    if deep {
        Ok(p)
    } else {
        normalize(&mut local);
        Ok(local)
    }
}

fn normalize(values: &mut [f64]) {
    let total: f64 = values.iter().sum();
    for value in values {
        *value /= total;
    }
}

pub(super) fn search(
    graph: &Approved<'_>,
    request: &RecallRequest,
    seeds: &[Seed],
    mode: Mode,
    check: &mut impl FnMut() -> Result<(), MemoryError>,
) -> Result<Vec<Hit>, MemoryError> {
    let hops = request
        .budget
        .hops
        .min(if mode == Mode::Deep { 4 } else { 2 });
    let mut vertices = origins(graph, request, seeds);
    if vertices.is_empty() {
        return Ok(vec![]);
    }
    let links = expand(graph, request, hops, &mut vertices, check)?;
    if links.is_empty() {
        return Ok(vec![]);
    }
    let scores = scores(&vertices, &links, mode, hops, check)?;
    let mut ranked: Vec<_> = vertices
        .keys()
        .zip(scores)
        .filter_map(|(&node, score)| {
            node.key()
                .filter(|_| score > 0.0)
                .map(|key| (node, key, score))
        })
        .collect();
    ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.1.cmp(b.1)));
    let mut hits = vec![];
    for (mut node, key, score) in ranked.into_iter().take(request.budget.limit) {
        check()?;
        let mut path = vec![];
        while let Some(arc) = vertices[node].via {
            path.push(Step {
                edge: arc.edge.clone(),
                reversed: arc.reverse,
            });
            node = arc.from();
        }
        path.reverse();
        let conflicts = graph.disputes(key, request.budget.edges)?;
        let disputed = graph.records[key].status == Status::Disputed || !conflicts.is_empty();
        hits.push(Hit {
            key: key.clone(),
            score,
            path,
            disputed,
            conflicts,
        });
    }
    Ok(hits)
}
