//! Frozen FP32 memory set ranker. The host supplies one already authorized
//! snapshot per query and retains control of disclosure, budget and delivery.
//! This module performs no I/O, training, state updates or model requests.
mod decoder;
mod golden;
mod loader;
mod network;
#[cfg(test)]
mod tests;

pub use golden::Report;
use ndarray::Array2;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt;

pub const MODEL_SCHEMA: &str = "aionema-memory-ranker-4m-v1";
pub const FEATURE_SCHEMA: &str = "aionema-memory-set-features-v1";
pub const PARAMETERS: usize = 4_152_158;
pub const TENSORS: usize = 114;
pub const MAX_CANDIDATES: usize = 64;
pub const MAX_PICKS: usize = 16;
pub const STATE_WIDTHS: [usize; 6] = [384, 128, 320, 192, 384, 16];
const WIDTH: usize = 256;
type Matrix = Array2<f32>;

/// Errors identify a failed contract without recording any input text or tensor.
#[derive(Debug)]
pub struct Error(String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

fn require(ok: bool, message: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(message.into()))
    }
}

/// Only serialize authorized synthetic examples for offline reference checks.
/// A live input may contain sensitive state and must remain local to the turn.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub q: Vec<f32>,
    pub v: Vec<Vec<f32>>,
    pub f: Vec<Vec<f32>>,
    pub known: Vec<Vec<bool>>,
    pub valid: Vec<bool>,
    /// Receiver, observed candidate, then 16 values and their 16 availability bits.
    pub rel: Vec<Vec<Vec<f32>>>,
    pub visible: Vec<Vec<bool>>,
    pub state: Vec<f32>,
    pub state_mask: [bool; 6],
    pub past: Vec<Vec<f32>>,
    pub person_ok: bool,
    pub pattern: u8,
    pub cost: Vec<usize>,
    /// Maximum picks and available token count after the host's reservations.
    pub budget: [usize; 2],
    pub cap: Vec<f32>,
    /// Stable evidence ranks, unique among valid rows. Lower wins ties.
    pub tie: Vec<usize>,
    pub entities: Vec<Vec<bool>>,
    pub exclude: Vec<Vec<bool>>,
}

fn unit(v: &[f32]) -> bool {
    (v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt() - 1.).abs() < 1e-3
}

impl Input {
    /// An empty set has no semantic, state or budget requirements.
    pub fn empty() -> Self {
        Self {
            q: vec![0.; 384],
            v: vec![],
            f: vec![],
            known: vec![],
            valid: vec![],
            rel: vec![],
            visible: vec![],
            state: vec![0.; STATE_WIDTHS.iter().sum()],
            state_mask: [false; 6],
            past: vec![],
            person_ok: false,
            pattern: 0,
            cost: vec![],
            budget: [0, 0],
            cap: vec![],
            tie: vec![],
            entities: vec![],
            exclude: vec![],
        }
    }

    /// Check every dimension and all masks before the first matrix multiply.
    pub fn validate(&self) -> Result<()> {
        let n = self.valid.len();
        require(
            n <= MAX_CANDIDATES
                && self.budget[0] <= MAX_PICKS
                && self.budget[1] <= i32::MAX as usize,
            "invalid set width or budget",
        )?;
        require(
            self.q.len() == 384
                && (unit(&self.q) || (n == 0 && self.q.iter().all(|&x| x == 0.)))
                && self.state.len() == STATE_WIDTHS.iter().sum::<usize>()
                && self.state.iter().all(|x| x.is_finite()),
            "invalid query or state",
        )?;
        let mut start = 0;
        let mut pattern = 0;
        for (i, width) in STATE_WIDTHS.into_iter().enumerate() {
            if self.state_mask[i] {
                pattern |= 1 << i;
            } else {
                require(
                    self.state[start..start + width].iter().all(|&x| x == 0.),
                    "masked state must be empty",
                )?;
            }
            start += width;
        }
        require(pattern == self.pattern, "state pattern mismatch")?;
        require(
            [
                self.v.len(),
                self.f.len(),
                self.known.len(),
                self.rel.len(),
                self.visible.len(),
                self.past.len(),
                self.cost.len(),
                self.cap.len(),
                self.tie.len(),
                self.entities.len(),
                self.exclude.len(),
            ]
            .into_iter()
            .all(|len| len == n),
            "inconsistent set lengths",
        )?;
        let mut ranks = HashSet::new();
        for i in 0..n {
            let valid = self.valid[i];
            require(
                self.v[i].len() == 384
                    && self.f[i].len() == 24
                    && self.known[i].len() == 24
                    && self.rel[i].len() == n
                    && self.visible[i].len() == n
                    && self.exclude[i].len() == n
                    && self.past[i].len() == 9
                    && self.entities[i].len() == 64,
                "invalid candidate shape",
            )?;
            if valid {
                require(
                    unit(&self.v[i])
                        && self.cost[i] > 0
                        && self.cost[i] <= i32::MAX as usize
                        && (0.0..=0.4).contains(&self.cap[i])
                        && self.tie[i] < (1 << 24)
                        && ranks.insert(self.tie[i]),
                    "invalid embedding, cost, cap or tie key",
                )?;
            } else {
                require(
                    self.v[i].iter().all(|&x| x == 0.)
                        && self.cost[i] == 0
                        && self.cap[i] == 0.
                        && !self.known[i].contains(&true)
                        && !self.entities[i].contains(&true),
                    "nonempty candidate padding",
                )?;
            }
            require(
                self.f[i]
                    .iter()
                    .zip(&self.known[i])
                    .all(|(&x, &known)| (0.0..=1.0).contains(&x) && (known || x == 0.)),
                "invalid feature or missing-value mask",
            )?;
            let past = &self.past[i];
            require(
                (past[8] == 1. && valid && past.iter().all(|x| x.is_finite()))
                    || past.iter().all(|&x| x == 0.),
                "invalid past affect mask",
            )?;
            for j in 0..n {
                let r = &self.rel[i][j];
                require(
                    r.len() == 32
                        && (0..16).all(|k| {
                            let lo = if k == 12 || k == 14 { -1. } else { 0. };
                            (lo..=1.).contains(&r[k])
                                && (r[k + 16] == 1. || (r[k + 16] == 0. && r[k] == 0.))
                        }),
                    "invalid relation values or masks",
                )?;
                if !valid || !self.valid[j] {
                    require(
                        !self.visible[i][j] && !self.exclude[i][j] && r.iter().all(|&x| x == 0.),
                        "nonempty relation padding",
                    )?;
                }
            }
        }
        Ok(())
    }
}

/// A STOP decision has no choice. Masked scores and unapplied deltas are zero.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub scores: Vec<f32>,
    pub delta: Vec<f32>,
    pub stop: f32,
    pub legal: Vec<bool>,
    pub decision_mask: Vec<bool>,
    pub choice: Option<usize>,
    pub pick_logits: Vec<f32>,
    pub stop_logit: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub order: Vec<usize>,
    pub selected: Vec<bool>,
    /// Head order is relevance, utility, mention and personal preference.
    pub logits: Vec<[f32; 4]>,
    /// Temperature-scaled, zero for padding. Do not apply a second calibration.
    pub probabilities: Vec<[f32; 4]>,
    pub steps: Vec<Step>,
}

struct Layer {
    weight: Matrix,
    bias: Vec<f32>,
}

struct Calibration {
    temperatures: [f32; 4],
    pick: f32,
    stop: f32,
    personal_scale: f32,
    patterns: Vec<u8>,
    empty_margin: f32,
    mention_threshold: f32,
}

/// Immutable parameters shared by otherwise independent query snapshots.
pub struct Model {
    layers: BTreeMap<String, Layer>,
    calibration: Calibration,
}

impl Model {
    pub fn mention_threshold(&self) -> f32 {
        self.calibration.mention_threshold
    }

    pub fn infer(&self, input: &Input) -> Result<Output> {
        self.batch(std::slice::from_ref(input))?
            .pop()
            .ok_or_else(|| Error("empty batch result".into()))
    }

    /// Ragged minibatches share the input and relation projections. Each
    /// attention matrix and selection history is confined to its own sample.
    pub fn batch(&self, inputs: &[Input]) -> Result<Vec<Output>> {
        let mut out = Vec::with_capacity(inputs.len());
        for batch in inputs.chunks(8) {
            let (x, bias) = self.project(batch)?;
            let (mut row, mut edge) = (0, 0);
            for input in batch {
                let n = input.valid.len();
                if n == 0 {
                    out.push(Output::default());
                    continue;
                }
                let h0 = x.slice(ndarray::s![row..row + n, ..]).to_owned();
                let b = bias.slice(ndarray::s![edge..edge + n * n, ..]);
                let encoded = self.encode(input, h0, b, None)?;
                out.push(self.select(input, encoded)?);
                row += n;
                edge += n * n;
            }
        }
        Ok(out)
    }
}

fn sigmoid(z: f32) -> f32 {
    1. / (1. + (-z).exp())
}
