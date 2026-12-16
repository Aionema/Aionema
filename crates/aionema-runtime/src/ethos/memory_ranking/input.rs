//! Shared feature assembly for one authorized query group. These types
//! contain no labels, disclosure decisions or user-supplied state tensors.
mod prefix;
mod relations;
mod retrieval;
#[cfg(test)]
mod tests;

use crate::ethos::{
    Error, Result,
    daily::identity::{Signals, Status},
    require,
};
use aionema_life::{
    memory_set::{Input, MAX_CANDIDATES, STATE_WIDTHS},
    recall_features::{Features, SIGNALS},
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub use prefix::{Observation, Prefix, Replay};
pub use retrieval::{Pool, retrieve};

pub const STATES: [&str; 6] = [
    "fast",
    "affect",
    "slow",
    "identity",
    "readout",
    "affect_change",
];
pub const RELATIONS: [&str; 16] = [
    "self",
    "same_episode",
    "same_subject",
    "same_fact",
    "supports",
    "refutes",
    "revises",
    "revised_by",
    "causes",
    "caused_by",
    "same_goal",
    "quotes",
    "time_gap",
    "path",
    "cosine",
    "evidence_jaccard",
];

pub fn relation_dictionary_sha256() -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&RELATIONS).expect("fixed names"))
    )
}

/// Bind the field order and actual extraction code, independently of labels.
pub fn extractor_sha256() -> String {
    let mut sha = Sha256::new();
    sha.update(
        serde_json::to_vec(&(SIGNALS, RELATIONS, STATES, STATE_WIDTHS)).expect("fixed names"),
    );
    for file in [
        include_str!("input.rs"),
        include_str!("input/relations.rs"),
        include_str!("input/prefix.rs"),
        include_str!("input/retrieval.rs"),
        include_str!("../../../../aionema-life/src/recall_features.rs"),
        include_str!("../../store/recall/sparse.rs"),
        include_str!("../../store/recall/sparse/text.rs"),
        include_str!("../text/retrieval.rs"),
    ] {
        let normalized = file.replace("\r\n", "\n");
        // The shared measurements keep their tests inline at the end.
        let production = normalized
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map_or(normalized.as_str(), |(source, _)| source)
            .trim_end();
        sha.update((production.len() as u64).to_le_bytes());
        sha.update(production.as_bytes());
    }
    format!("{:x}", sha.finalize())
}

/// Only the owner may supply the measurements, revision, common clock and
/// original evidence of an already authorized record. Entity IDs are the
/// intersection with resolved, visible query entities.
#[derive(Default)]
pub struct Candidate {
    pub id: String,
    pub revision: u64,
    pub vector: Vec<f32>,
    pub features: Features,
    pub past: Option<[f32; 8]>,
    pub episode: Option<String>,
    pub subject: Option<String>,
    pub fact: Option<String>,
    pub goal: Option<String>,
    pub valid_at: Option<i64>,
    pub recorded_at: Option<i64>,
    pub evidence: BTreeSet<String>,
    pub entities: BTreeSet<String>,
    pub cost: usize,
    pub cap: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Edge {
    Supports,
    Refutes,
    Revises,
    Causes,
    Quotes,
    Link,
}

/// An observed directed graph over the current permitted partition only.
/// A candidate outside nodes has unknown graph measurements. Negative
/// lookups are measured zeroes only within the supplied graph.
#[derive(Default)]
pub struct Graph {
    pub nodes: BTreeSet<String>,
    pub edges: Vec<(String, String, Edge)>,
    pub exclusive: BTreeSet<(String, String)>,
    pub hidden: BTreeSet<(String, String)>,
}

/// A non-serializable projection from ID-05 or a local causal replay.
/// No public constructor accepts an arbitrary personality tensor.
pub struct State {
    values: Vec<f32>,
    mask: [bool; 6],
}

impl State {
    pub fn mask(&self) -> [bool; 6] {
        self.mask
    }
    pub fn pattern(&self) -> u8 {
        self.mask
            .iter()
            .enumerate()
            .fold(0, |bits, (i, &on)| bits | (u8::from(on) << i))
    }
    pub(crate) fn from_signals(s: &Signals<'_>) -> Result<Self> {
        require(
            s.schema == "aionema-personality-signals-v1"
                && matches!(
                    s.access.status,
                    Status::Newborn | Status::Frozen | Status::Controlled
                )
                && s.access.watermark >= 0
                && s.access.identity_version >= 0
                && s.dependencies_sha256
                    .is_some_and(|p| p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit()))
                && (s.access.status != Status::Controlled || s.mask[3])
                && (s.access.status != Status::Newborn || !s.mask[3])
                && s.last_reflection_revision
                    .is_none_or(|rev| rev > 0 && rev <= s.access.watermark)
                && s.mask[3] == s.last_reflection_revision.is_some()
                && s.mask == s.tokens.map(|v| v.is_some()),
            "unavailable or inconsistent personality signal",
        )?;
        Self::project(s.tokens)
    }

    fn project(tokens: [Option<&[f32]>; 6]) -> Result<Self> {
        let mask = tokens.map(|t| t.is_some());
        let mut values = Vec::with_capacity(STATE_WIDTHS.iter().sum());
        for (item, width) in tokens.into_iter().zip(STATE_WIDTHS) {
            if let Some(v) = item {
                require(
                    v.len() == width && v.iter().all(|n| n.is_finite()),
                    "invalid personality signal",
                )?;
                values.extend_from_slice(v);
            } else {
                values.resize(values.len() + width, 0.);
            }
        }
        Ok(Self { values, mask })
    }
}

fn unit(vector: &[f32]) -> Result<Vec<f32>> {
    let norm = vector
        .iter()
        .map(|&v| f64::from(v).powi(2))
        .sum::<f64>()
        .sqrt();
    require(
        vector.len() == 384 && norm.is_finite() && norm > 1e-6,
        "invalid semantic vector",
    )?;
    Ok(vector
        .iter()
        .map(|&v| (f64::from(v) / norm) as f32)
        .collect())
}

/// Assemble only eligible records. The owner has already reserved exact
/// evidence, removed stale records and subtracted their cost from budget.
/// The model independently checks the calibrated state pattern at inference.
pub fn build(
    query: &[f32],
    rows: &[Candidate],
    graph: Option<&Graph>,
    state: Option<&State>,
    budget: [usize; 2],
    width: usize,
) -> Result<Input> {
    require(
        width <= MAX_CANDIDATES && rows.len() <= width,
        "invalid candidate bucket",
    )?;
    if rows.is_empty() {
        return Ok(Input::empty());
    }
    let mut input = Input::empty();
    input.q = unit(query)?;
    input.budget = budget;
    if let Some(view) = state {
        input.state.clone_from(&view.values);
        input.state_mask = view.mask();
        input.pattern = view.pattern();
        input.person_ok = input.pattern.count_ones() >= 2;
    }
    let mut ids = BTreeSet::new();
    let mut entities = BTreeSet::new();
    for row in rows {
        require(
            !row.id.trim().is_empty()
                && row.revision > 0
                && ids.insert(row.id.as_str())
                && [&row.episode, &row.subject, &row.fact, &row.goal]
                    .into_iter()
                    .flatten()
                    .all(|key| !key.trim().is_empty())
                && !row.evidence.is_empty()
                && row
                    .evidence
                    .iter()
                    .chain(&row.entities)
                    .all(|s| !s.trim().is_empty())
                && [0., 0.05, 0.2, 0.3, 0.4].contains(&row.cap),
            "invalid candidate revision, evidence, cap or duplicate key",
        )?;
        entities.extend(row.entities.iter().map(String::as_str));
    }
    require(entities.len() <= 64, "too many resolved query entities")?;
    let ranks: BTreeMap<_, _> = ids.into_iter().enumerate().map(|(i, id)| (id, i)).collect();
    let index = relations::Index::new(graph)?;
    for i in 0..width {
        let row = rows.get(i);
        input.valid.push(row.is_some());
        input.visible.push(vec![false; width]);
        input.exclude.push(vec![false; width]);
        input.rel.push(vec![vec![0.; 32]; width]);
        let mut past = vec![0.; 9];
        let mut bits = vec![false; 64];
        if let Some(row) = row {
            input.v.push(unit(&row.vector)?);
            input
                .f
                .push(row.features.iter().map(|v| v.unwrap_or_default()).collect());
            input
                .known
                .push(row.features.iter().map(Option::is_some).collect());
            input.cost.push(row.cost);
            input.cap.push(if row.features[14] == Some(1.) {
                0.
            } else {
                row.cap
            });
            input.tie.push(ranks[row.id.as_str()]);
            for (j, key) in entities.iter().enumerate() {
                bits[j] = row.entities.contains(*key);
            }
            if let Some(change) = row
                .past
                .filter(|_| state.is_some() && row.evidence.len() == 1)
            {
                past[..8].copy_from_slice(&change);
                past[8] = 1.;
            }
        } else {
            input.v.push(vec![0.; 384]);
            input.f.push(vec![0.; 24]);
            input.known.push(vec![false; 24]);
            input.cost.push(0);
            input.cap.push(0.);
            input.tie.push(0);
        }
        input.entities.push(bits);
        input.past.push(past);
    }
    index.populate(rows, &mut input)?;
    input
        .validate()
        .map_err(|_| Error::Invalid("invalid memory set input"))?;
    Ok(input)
}
