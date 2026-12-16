//! Directed features, with availability separate from both value and visibility.
use super::*;
use std::collections::VecDeque;

type Pair<'a> = (&'a str, &'a str);
#[derive(Default)]
pub(super) struct Index<'a> {
    nodes: BTreeSet<&'a str>,
    outgoing: BTreeMap<&'a str, Vec<&'a str>>,
    edges: BTreeSet<(&'a str, &'a str, Edge)>,
    hidden: BTreeSet<Pair<'a>>,
    exclusive: BTreeSet<Pair<'a>>,
}

fn same(a: &Option<String>, b: &Option<String>) -> Option<f32> {
    a.as_ref().zip(b.as_ref()).map(|(x, y)| f32::from(x == y))
}

fn gap(a: &Candidate, b: &Candidate) -> Option<f32> {
    let (a, b) = a
        .valid_at
        .zip(b.valid_at)
        .or_else(|| a.recorded_at.zip(b.recorded_at))?;
    let days = (a.abs_diff(b) as f64 / 86_400_000.).min(3650.);
    let magnitude = (days.ln_1p() / 3650_f64.ln_1p()) as f32;
    Some(if a < b { -magnitude } else { magnitude })
}

impl<'a> Index<'a> {
    pub(super) fn new(graph: Option<&'a Graph>) -> Result<Self> {
        let mut out = Self::default();
        let Some(g) = graph else { return Ok(out) };
        for node in &g.nodes {
            require(!node.trim().is_empty(), "invalid graph node")?;
            out.nodes.insert(node);
        }
        for (src, dst) in &g.hidden {
            out.hidden.insert((src, dst));
        }
        for (src, dst) in &g.exclusive {
            require(src != dst, "invalid self exclusion")?;
            out.exclusive.insert((src, dst));
            out.exclusive.insert((dst, src));
        }
        for (src, dst, kind) in &g.edges {
            require(
                g.nodes.contains(src) && g.nodes.contains(dst),
                "unverified relation endpoint",
            )?;
            if !out.hidden.contains(&(src, dst)) && out.edges.insert((src, dst, *kind)) {
                out.outgoing.entry(src).or_default().push(dst);
            }
        }
        Ok(out)
    }

    pub(super) fn distances<'b>(&'b self, root: &'b str) -> BTreeMap<&'b str, u8> {
        let mut dist = BTreeMap::from([(root, 0)]);
        let mut queue = VecDeque::from([root]);
        while let Some(node) = queue.pop_front() {
            let depth = dist[node];
            if depth == 4 {
                continue;
            }
            for &next in self.outgoing.get(node).into_iter().flatten() {
                if !dist.contains_key(next) && !self.hidden.contains(&(root, next)) {
                    dist.insert(next, depth + 1);
                    queue.push_back(next);
                }
            }
        }
        dist
    }

    pub(super) fn populate(&self, rows: &[Candidate], input: &mut Input) -> Result<()> {
        for (i, a) in rows.iter().enumerate() {
            let src = a.id.as_str();
            let dist = self.distances(src);
            for (j, b) in rows.iter().enumerate() {
                let dst = b.id.as_str();
                input.exclude[i][j] = self.exclusive.contains(&(src, dst));
                if self.hidden.contains(&(src, dst)) {
                    continue;
                }
                input.visible[i][j] = true;
                let measured = self.nodes.contains(src) && self.nodes.contains(dst);
                let related = |x: &str, y: &str, kind| {
                    measured.then(|| f32::from(self.edges.contains(&(x, y, kind))))
                };
                let cosine = input.v[i]
                    .iter()
                    .zip(&input.v[j])
                    .map(|(&x, &y)| f64::from(x) * f64::from(y))
                    .sum::<f64>()
                    .clamp(-1., 1.) as f32;
                let common = a.evidence.intersection(&b.evidence).count();
                let union = a.evidence.len() + b.evidence.len() - common;
                let values = [
                    Some(f32::from(i == j)),
                    same(&a.episode, &b.episode),
                    same(&a.subject, &b.subject),
                    same(&a.fact, &b.fact),
                    related(src, dst, Edge::Supports),
                    related(src, dst, Edge::Refutes),
                    related(src, dst, Edge::Revises),
                    related(dst, src, Edge::Revises),
                    related(src, dst, Edge::Causes),
                    related(dst, src, Edge::Causes),
                    same(&a.goal, &b.goal),
                    related(src, dst, Edge::Quotes),
                    gap(a, b),
                    measured.then(|| dist.get(dst).map_or(0., |&d| 1. / (1. + d as f32))),
                    Some(cosine),
                    (union != 0).then(|| common as f32 / union as f32),
                ];
                let rel = &mut input.rel[i][j];
                for (k, v) in values.into_iter().enumerate() {
                    if let Some(v) = v {
                        rel[k] = v;
                        rel[k + 16] = 1.;
                    }
                }
            }
        }
        // Independent source partitions cannot be joined through a third
        // candidate in the next attention layer. The host must split them.
        for (i, row) in input.visible.iter().enumerate().take(rows.len()) {
            for (j, &visible) in row.iter().enumerate().take(rows.len()) {
                if !visible && i != j {
                    require(
                        !(0..rows.len()).any(|k| row[k] && input.visible[k][j]),
                        "non-transitive visibility boundary",
                    )?;
                }
            }
        }
        Ok(())
    }
}
