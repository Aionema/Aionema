//! A single append-only prefix of a synthetic trace.
use super::{MemoryProjection, Result, SEMANTIC, require};
use serde::Serialize;

const K: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    None,
    Mean,
    CenteredTop4,
    CosineTop4,
}

/// Source sequences are local to the supplied trace. No text or embeddings are logged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trace {
    pub sequence: u64,
    pub available: usize,
    pub selected: Vec<u64>,
    pub strategy: Strategy,
    pub residual_fallback: bool,
    pub memory_valid: bool,
    pub committed: bool,
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(&x, &y)| f64::from(x) * f64::from(y))
        .sum()
}

pub(super) fn normalize(vector: &mut [f32]) {
    let length = dot(vector, vector).sqrt();
    if length <= 1e-6 {
        vector.fill(0.);
    } else {
        for value in vector {
            *value = (f64::from(*value) / length) as f32;
        }
    }
}

struct Row {
    sequence: u64,
    unit: Vec<f32>,
}

pub(super) struct History {
    rows: Vec<Row>,
    sum: [f64; SEMANTIC],
}

impl Default for History {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            sum: [0.; SEMANTIC],
        }
    }
}

impl History {
    pub(super) fn commit(&mut self, sequence: u64, unit: Vec<f32>) {
        for (sum, &value) in self.sum.iter_mut().zip(&unit) {
            *sum += f64::from(value);
        }
        self.rows.push(Row { sequence, unit });
    }

    pub(super) fn query(
        &self,
        sequence: u64,
        query: &[f32],
        present: bool,
        projection: &MemoryProjection,
    ) -> Result<(Vec<f32>, Trace)> {
        require(
            self.rows.last().is_none_or(|row| row.sequence < sequence),
            "retrieval requires strictly earlier observations",
        )?;
        let mut trace = Trace {
            sequence,
            available: self.rows.len(),
            selected: Vec::new(),
            strategy: Strategy::None,
            residual_fallback: false,
            memory_valid: false,
            committed: false,
        };
        if self.rows.is_empty() || !present {
            return Ok((vec![0.; 64], trace));
        }
        let mean = self.sum.map(|sum| (sum / self.rows.len() as f64) as f32);
        let readout = if self.rows.len() <= K {
            trace.strategy = Strategy::Mean;
            trace
                .selected
                .extend(self.rows.iter().map(|row| row.sequence));
            mean.to_vec()
        } else {
            self.top_four(query, &mean, &mut trace)
        };
        let mut projection = projection
            .project_readout(&readout)
            .map_err(aionema_life::ethos::Error::from)?;
        normalize(&mut projection);
        trace.memory_valid = projection.iter().any(|&v| v != 0.);
        Ok((projection, trace))
    }

    fn top_four(&self, query: &[f32], mean: &[f32], trace: &mut Trace) -> Vec<f32> {
        let mut direction: Vec<_> = query.iter().zip(mean).map(|(q, m)| q - m).collect();
        let centered = dot(&direction, &direction).sqrt() > 1e-5;
        trace.strategy = if centered {
            normalize(&mut direction);
            Strategy::CenteredTop4
        } else {
            Strategy::CosineTop4
        };
        let offset = dot(mean, &direction);
        let mean_sq = dot(mean, mean);
        let mut scores: Vec<_> = self
            .rows
            .iter()
            .map(|row| {
                let score = if centered {
                    let norm_sq = 1. - 2. * dot(&row.unit, mean) + mean_sq;
                    (dot(&row.unit, &direction) - offset) / norm_sq.max(1e-8).sqrt()
                } else {
                    dot(&row.unit, query)
                };
                (score, row)
            })
            .collect();
        // A tie at the cutoff selects the earliest committed source, including ±0.
        scores.sort_by(|(a, x), (b, y)| {
            b.partial_cmp(a)
                .expect("finite unit-vector similarity")
                .then_with(|| x.sequence.cmp(&y.sequence))
        });
        let mut raw = vec![0.; SEMANTIC];
        for (_, row) in scores.into_iter().take(K) {
            trace.selected.push(row.sequence);
            for (sum, &value) in raw.iter_mut().zip(&row.unit) {
                *sum += value / K as f32;
            }
        }
        let residual: Vec<_> = raw.iter().zip(mean).map(|(v, m)| v - m).collect();
        if dot(&residual, &residual).sqrt() > 1e-4 {
            residual
        } else {
            trace.residual_fallback = true;
            raw
        }
    }
}
