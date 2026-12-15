//! Deterministic HNSW with bounded neighbor lists and a connected base layer.
use super::{BinaryHeap, EXACT_LIMIT, Entry, Rank, Reverse};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const M: usize = 8;
const EF_CONSTRUCTION: usize = 64;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Graph {
    entry: usize,
    /// Node -> level (base first) -> adjacent node indices.
    links: Vec<Vec<Vec<usize>>>,
}

fn degree(layer: usize) -> usize {
    if layer == 0 { 2 * M } else { M }
}

// SplitMix64 of the insertion ordinal. Each additional level is reached
// with probability 1/M, independently of the shape of the source keys.
fn levels(i: usize) -> usize {
    let mut x = (i as u64).wrapping_add(0x9e3779b97f4a7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    1 + ((x ^ (x >> 31)).trailing_zeros() / M.ilog2()).min(12) as usize
}

impl Graph {
    pub(super) fn build(rows: &[Entry]) -> Option<Self> {
        if rows.len() <= EXACT_LIMIT {
            return None;
        }
        let mut graph = Self::default();
        for (i, row) in rows.iter().enumerate() {
            let count = levels(i);
            let mut neighbors = vec![vec![]; count];
            let score = |j: usize| row.peer(&rows[j]);
            let top = graph.links.get(graph.entry).map_or(0, Vec::len);
            let mut start = graph.entry;
            for layer in (count..top).rev() {
                start = graph.greedy(start, layer, &score);
            }
            for layer in (0..count.min(top)).rev() {
                let mut peers = graph.beam(start, layer, EF_CONSTRUCTION, &score);
                start = peers[0];
                peers.truncate(M);
                // Keep both directions of the insertion chain at layer zero.
                // Near-identical clusters cannot orphan newer nodes on pruning.
                if layer == 0 && !peers.contains(&(i - 1)) {
                    peers.push(i - 1);
                }
                for &j in &peers {
                    let links = &mut graph.links[j][layer];
                    links.push(i);
                    if links.len() > degree(layer) {
                        let drop = links
                            .iter()
                            .enumerate()
                            .filter(|&(_, &p)| layer != 0 || p.abs_diff(j) != 1)
                            .min_by_key(|&(_, &p)| Rank {
                                score: rows[j].peer(&rows[p]),
                                key: p,
                            })
                            .expect("at most two protected links")
                            .0;
                        links.swap_remove(drop);
                    }
                }
                neighbors[layer] = peers;
            }
            graph.links.push(neighbors);
            if count > top {
                graph.entry = i;
            }
        }
        Some(graph)
    }

    pub(super) fn search(&self, rows: &[Entry], query: &[f32], width: usize) -> Vec<usize> {
        let score = |i: usize| rows[i].similarity(query);
        let mut start = self.entry;
        for layer in (1..self.links[start].len()).rev() {
            start = self.greedy(start, layer, &score);
        }
        self.beam(start, 0, width, &score)
    }

    fn greedy(&self, start: usize, layer: usize, score: &impl Fn(usize) -> f64) -> usize {
        let mut best = Rank {
            score: score(start),
            key: start,
        };
        loop {
            let previous = best.key;
            for &key in &self.links[previous][layer] {
                best = best.max(Rank {
                    score: score(key),
                    key,
                });
            }
            if best.key == previous {
                return previous;
            }
        }
    }

    fn beam(
        &self,
        start: usize,
        layer: usize,
        width: usize,
        score: &impl Fn(usize) -> f64,
    ) -> Vec<usize> {
        let seed = Rank {
            score: score(start),
            key: start,
        };
        let mut frontier = BinaryHeap::from([seed]);
        let mut best = BinaryHeap::from([Reverse(seed)]);
        let mut seen = HashSet::from([start]);
        while let Some(node) = frontier.pop() {
            if best.len() == width && best.peek().is_some_and(|worst| node < worst.0) {
                break;
            }
            for &key in &self.links[node.key][layer] {
                if !seen.insert(key) {
                    continue;
                }
                let candidate = Rank {
                    score: score(key),
                    key,
                };
                if best.len() < width || best.peek().is_some_and(|worst| candidate > worst.0) {
                    frontier.push(candidate);
                    best.push(Reverse(candidate));
                    if best.len() > width {
                        best.pop();
                    }
                }
            }
        }
        best.into_sorted_vec()
            .into_iter()
            .map(|rank| rank.0.key)
            .collect()
    }

    pub(super) fn valid(&self, n: usize) -> bool {
        if self.entry >= n || n <= EXACT_LIMIT || self.links.len() != n {
            return false;
        }
        let top = self.links[self.entry].len();
        self.links.iter().enumerate().all(|(i, layers)| {
            layers.len() == levels(i)
                && layers.len() <= top
                && layers.iter().enumerate().all(|(layer, peers)| {
                    peers.len() <= degree(layer)
                        && peers.iter().enumerate().all(|(k, &p)| {
                            p != i
                                && p < n
                                && self.links[p].len() > layer
                                && !peers[..k].contains(&p)
                        })
                        && (layer > 0
                            || ((i == 0 || peers.contains(&(i - 1)))
                                && (i + 1 == n || peers.contains(&(i + 1)))))
                })
        })
    }

    #[cfg(test)]
    pub(super) fn height(&self) -> usize {
        self.links[self.entry].len()
    }
}
