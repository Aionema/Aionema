//! A rebuildable vector index for a single authorized embedding space.
//!
//! The host supplies a fresh visibility decision for each source version. It
//! also owns the trusted watermark, publication transaction and current grants.
//! Keep partition keys opaque and unique across lives, branches and purposes.

mod codec;
mod hnsw;
#[cfg(test)]
mod tests;

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use hnsw::Graph;
use serde::{Deserialize, Serialize};

const EXACT_LIMIT: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Space {
    /// Host-defined source and audience partition.
    pub partition: String,
    pub model: String,
    /// Fingerprint of the weights or service deployment.
    pub model_generation: String,
    pub dimensions: usize,
    /// Includes tokenizer and preprocessing revisions.
    pub preprocessing: String,
    pub authorization_generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    pub generation: u64,
    pub watermark: u64,
    pub generated_at: i64,
}

#[derive(Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub version: u64,
    pub values: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: String,
    pub version: u64,
    pub score: f64,
}

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum VectorError {
    #[error("the vector space or authorization partition does not match")]
    Space,
    #[error("invalid vector dimensions, coordinates or norm")]
    Vector,
    #[error("the generation, watermark or source revision conflicts with the index")]
    Conflict,
    #[error("the index has been invalidated")]
    Invalidated,
    #[error("the original vector is unavailable for exact scoring")]
    MissingOriginal,
    #[error("the vector index or its external values failed verification")]
    Corrupt,
}

type Result<T> = std::result::Result<T, VectorError>;

/// Only the metadata and adjacency lists use JSON. Vector blocks follow
/// separately so f32 bit patterns survive without decimal conversions.
#[derive(Serialize, Deserialize)]
struct Entry {
    id: String,
    version: u64,
    checksum: u32,
    external: bool,
    #[serde(skip)]
    raw: Vec<f32>,
    #[serde(skip)]
    code: Vec<i8>,
    #[serde(skip)]
    length: f64,
}

#[derive(Default, Serialize, Deserialize)]
struct Segment {
    rows: Vec<Entry>,
    quantized: bool,
    graph: Option<Graph>,
}

#[derive(Serialize, Deserialize)]
struct State {
    space: Space,
    stamp: Stamp,
    segments: Vec<Segment>,
    /// Revocation floors also fence jobs that finish after a restart.
    revoked: BTreeMap<String, u64>,
}

pub struct Index {
    state: State,
    locations: HashMap<String, (usize, usize)>,
    active: bool,
}

impl Index {
    pub fn new(space: Space, stamp: Stamp) -> Result<Self> {
        if !(1..=16_384).contains(&space.dimensions)
            || [
                &space.model,
                &space.partition,
                &space.model_generation,
                &space.preprocessing,
            ]
            .iter()
            .any(|field| field.trim().is_empty())
        {
            return Err(VectorError::Space);
        }
        Ok(Self {
            state: State {
                space,
                stamp,
                segments: Vec::new(),
                revoked: BTreeMap::new(),
            },
            locations: HashMap::new(),
            active: true,
        })
    }

    /// Build a replacement offline from a freshly authorized source snapshot.
    /// The caller can quarantine a rejected blob without reading any of its rows.
    pub fn rebuild(space: Space, stamp: Stamp, rows: Vec<Row>, quantize: bool) -> Result<Self> {
        let mut index = Self::new(space, stamp)?;
        index.append(rows, quantize)?;
        Ok(index)
    }

    pub fn space(&self) -> &Space {
        &self.state.space
    }

    pub fn stamp(&self) -> Stamp {
        self.state.stamp
    }

    pub fn len(&self) -> usize {
        self.locations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.locations.is_empty()
    }

    fn check(&self, space: &Space, stamp: Stamp) -> Result<()> {
        if !self.active {
            return Err(VectorError::Invalidated);
        }
        if self.space() != space {
            return Err(VectorError::Space);
        }
        if stamp.generation != self.stamp().generation || stamp.watermark < self.stamp().watermark {
            return Err(VectorError::Conflict);
        }
        Ok(())
    }

    fn get(&self, id: &str) -> Option<&Entry> {
        self.locations
            .get(id)
            .map(|&(s, i)| &self.state.segments[s].rows[i])
    }

    fn remove(&mut self, id: &str) {
        if let Some((s, i)) = self.locations.remove(id) {
            let segment = &mut self.state.segments[s];
            // Even surviving links may encode decisions made using the old row.
            // Retire this graph immediately and use exact search until merge.
            segment.graph = None;
            segment.rows.swap_remove(i);
            if let Some(moved) = segment.rows.get(i) {
                self.locations.insert(moved.id.clone(), (s, i));
            }
        }
    }

    /// Apply a batch atomically. Replaying a source revision is idempotent.
    pub fn upsert(&mut self, space: &Space, stamp: Stamp, rows: Vec<Row>) -> Result<()> {
        self.check(space, stamp)?;
        self.append(rows, false)?;
        self.state.stamp = stamp;
        Ok(())
    }

    fn append(&mut self, rows: Vec<Row>, quantize: bool) -> Result<()> {
        if rows.iter().map(|row| &row.id).collect::<HashSet<_>>().len() != rows.len() {
            return Err(VectorError::Conflict);
        }
        let mut pending = Vec::with_capacity(rows.len());
        for row in rows {
            let length = norm(&row.values, self.space().dimensions)?;
            let checksum = codec::fingerprint(&row.values);
            if self
                .state
                .revoked
                .get(&row.id)
                .is_some_and(|&v| row.version <= v)
            {
                return Err(VectorError::Conflict);
            }
            if let Some(old) = self.get(&row.id) {
                if old.version == row.version
                    && old.checksum == checksum
                    && (old.external || old.raw == row.values)
                {
                    continue;
                }
                if old.version >= row.version {
                    return Err(VectorError::Conflict);
                }
            }
            let mut entry = Entry {
                id: row.id,
                version: row.version,
                checksum,
                length,
                raw: row.values,
                external: false,
                code: Vec::new(),
            };
            entry.set_quantized(quantize);
            pending.push(entry);
        }
        if pending.is_empty() {
            return Ok(());
        }
        for entry in &pending {
            self.remove(&entry.id);
        }
        let segments = &mut self.state.segments;
        if !segments
            .last()
            .is_some_and(|s| !s.quantized && s.rows.len() <= EXACT_LIMIT)
        {
            segments.push(Segment {
                quantized: quantize,
                ..Segment::default()
            });
        }
        let s = segments.len() - 1;
        let segment = &mut segments[s];
        for entry in pending {
            self.locations
                .insert(entry.id.clone(), (s, segment.rows.len()));
            segment.rows.push(entry);
        }
        segment.graph = Graph::build(&segment.rows);
        Ok(())
    }

    /// Fence every revision through the supplied version, including work in flight.
    pub fn revoke(&mut self, space: &Space, stamp: Stamp, id: &str, version: u64) -> Result<()> {
        self.check(space, stamp)?;
        if self.get(id).is_some_and(|e| e.version > version)
            || self.state.revoked.get(id).is_some_and(|&v| v > version)
        {
            return Err(VectorError::Conflict);
        }
        self.remove(id);
        self.state.revoked.insert(id.to_owned(), version);
        self.state.stamp = stamp;
        Ok(())
    }

    /// Compact live revisions into one segment. Quantization only affects
    /// navigation. Exact values remain local until explicitly moved out.
    pub fn merge(&mut self, quantize: bool) -> Result<()> {
        self.check(self.space(), self.stamp())?;
        if !quantize
            && self
                .state
                .segments
                .iter()
                .flat_map(|s| &s.rows)
                .any(|e| e.external)
        {
            return Err(VectorError::MissingOriginal);
        }
        let mut rows = Vec::with_capacity(self.len());
        for mut entry in self.state.segments.drain(..).flat_map(|s| s.rows) {
            entry.set_quantized(quantize);
            *self.locations.get_mut(&entry.id).expect("live row") = (0, rows.len());
            rows.push(entry);
        }
        if !rows.is_empty() {
            let graph = Graph::build(&rows);
            self.state.segments.push(Segment {
                rows,
                graph,
                quantized: quantize,
            });
        }
        Ok(())
    }

    /// Move full precision values into host-managed cold storage. Persist them
    /// together with the index and purge them on correction or revocation.
    pub fn take_cold_rows(&mut self) -> Vec<Row> {
        self.state
            .segments
            .iter_mut()
            .filter(|s| s.quantized)
            .flat_map(|s| &mut s.rows)
            .filter(|e| !e.external)
            .map(|e| {
                e.external = true;
                Row {
                    id: e.id.clone(),
                    version: e.version,
                    values: std::mem::take(&mut e.raw),
                }
            })
            .collect()
    }

    /// Disable reads and writes immediately, including serialization.
    pub fn invalidate(&mut self) {
        self.active = false;
        self.state.segments.clear();
        self.locations.clear();
    }

    /// Install a complete, validated generation after checking the base stamp.
    /// The host must also verify current grants and source coverage on publication.
    pub fn switch(&mut self, expected: Stamp, mut replacement: Index) -> Result<()> {
        replacement.check(replacement.space(), replacement.stamp())?;
        if self.space().partition != replacement.space().partition {
            return Err(VectorError::Space);
        }
        if expected != self.stamp()
            || replacement.stamp().generation <= expected.generation
            || replacement.stamp().watermark < expected.watermark
            || replacement.space().authorization_generation < self.space().authorization_generation
        {
            return Err(VectorError::Conflict);
        }
        for (id, &floor) in &self.state.revoked {
            if replacement
                .get(id)
                .is_some_and(|entry| entry.version <= floor)
            {
                return Err(VectorError::Conflict);
            }
            let next = replacement.state.revoked.entry(id.clone()).or_default();
            *next = (*next).max(floor);
        }
        if replacement
            .state
            .segments
            .iter()
            .flat_map(|s| &s.rows)
            .any(|row| {
                self.get(&row.id)
                    .is_some_and(|old| old.version > row.version)
            })
        {
            return Err(VectorError::Conflict);
        }
        *self = replacement;
        Ok(())
    }

    pub fn search(
        &self,
        space: &Space,
        query: &[f32],
        k: usize,
        visible: impl Fn(&str, u64) -> bool,
    ) -> Result<Vec<Hit>> {
        self.search_with(space, query, k, visible, |_, _| None)
    }

    /// Supply original f32 values for externally stored candidates. A missing
    /// or mismatched original fails the channel instead of returning an i8 score.
    pub fn search_with<'a>(
        &'a self,
        space: &Space,
        query: &[f32],
        k: usize,
        visible: impl Fn(&str, u64) -> bool,
        mut resolve: impl FnMut(&str, u64) -> Option<Vec<f32>>,
    ) -> Result<Vec<Hit>> {
        self.check(space, self.stamp())?;
        let length = norm(query, space.dimensions)?;
        if k == 0 || self.is_empty() {
            return Ok(Vec::new());
        }
        // Decide eligibility once, before touching any graph. One denied row
        // forces an exact pass across the whole visible set, including deltas.
        let entries = self.state.segments.iter().flat_map(|s| &s.rows);
        let mut remaining = entries.clone().enumerate();
        let first_denied = remaining.find(|(_, e)| !visible(&e.id, e.version));
        let mut best = BinaryHeap::new();
        let mut score = |entry: &'a Entry| -> Result<()> {
            let original;
            let values = if entry.external {
                original = resolve(&entry.id, entry.version).ok_or(VectorError::MissingOriginal)?;
                if codec::fingerprint(&original) != entry.checksum {
                    return Err(VectorError::Corrupt);
                }
                &original
            } else {
                &entry.raw
            };
            let n = if entry.code.is_empty() {
                entry.length
            } else {
                norm(values, space.dimensions).map_err(|_| VectorError::Corrupt)?
            };
            let score = (dot(query, values) / (length * n)).clamp(-1.0, 1.0);
            let candidate = Rank {
                score,
                key: (&entry.id, entry.version),
            };
            if best.len() < k || best.peek().is_some_and(|Reverse(worst)| candidate > *worst) {
                best.push(Reverse(candidate));
                if best.len() > k {
                    best.pop();
                }
            }
            Ok(())
        };
        if let Some((prefix, _)) = first_denied {
            // Reuse the already checked prefix without a per-query list of all IDs.
            for entry in entries.take(prefix) {
                score(entry)?;
            }
            for (_, entry) in remaining {
                if visible(&entry.id, entry.version) {
                    score(entry)?;
                }
            }
        } else {
            for segment in &self.state.segments {
                let rows = &segment.rows;
                let width = k.saturating_mul(3).max(EXACT_LIMIT);
                if let Some(graph) = segment.graph.as_ref().filter(|_| width < rows.len()) {
                    for i in graph.search(rows, query, width) {
                        score(&rows[i])?;
                    }
                } else {
                    for entry in rows {
                        score(entry)?;
                    }
                }
            }
        }
        Ok(best
            .into_sorted_vec()
            .into_iter()
            .map(
                |Reverse(Rank {
                     score,
                     key: (id, version),
                 })| Hit {
                    id: id.clone(),
                    version,
                    score,
                },
            )
            .collect())
    }
}

fn dot<T: Copy + Into<f64>, U: Copy + Into<f64>>(left: &[T], right: &[U]) -> f64 {
    left.iter()
        .zip(right)
        .map(|(&a, &b)| a.into() * b.into())
        .sum()
}

fn norm(values: &[f32], dimensions: usize) -> Result<f64> {
    let n = dot(values, values).sqrt();
    if values.len() != dimensions || !n.is_finite() || n == 0.0 {
        return Err(VectorError::Vector);
    }
    Ok(n)
}

fn quantize(values: &[f32]) -> Vec<i8> {
    let max = values.iter().copied().map(f32::abs).fold(0.0, f32::max);
    values
        .iter()
        .map(|&x| (x / max * 127.0).round() as i8)
        .collect()
}

impl Entry {
    fn set_quantized(&mut self, enabled: bool) {
        if enabled && self.code.is_empty() {
            self.code = quantize(&self.raw);
            self.length = dot(&self.code, &self.code).sqrt();
        } else if !enabled && !self.code.is_empty() {
            self.code = Vec::new();
            self.length = dot(&self.raw, &self.raw).sqrt();
        }
    }

    // The query norm is constant during a graph walk.
    fn similarity(&self, query: &[f32]) -> f64 {
        let product = if self.code.is_empty() {
            dot(query, &self.raw)
        } else {
            dot(query, &self.code)
        };
        product / self.length
    }

    fn peer(&self, other: &Self) -> f64 {
        let product = if self.code.is_empty() {
            dot(&self.raw, &other.raw)
        } else {
            dot(&self.code, &other.code)
        };
        product / other.length
    }
}

// Greater means a better score, then a smaller stable key.
#[derive(Clone, Copy)]
struct Rank<T> {
    score: f64,
    key: T,
}

impl<T: Ord> Ord for Rank<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .total_cmp(&other.score)
            .then_with(|| other.key.cmp(&self.key))
    }
}
impl<T: Ord> PartialOrd for Rank<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<T: Ord> PartialEq for Rank<T> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl<T: Ord> Eq for Rank<T> {}
