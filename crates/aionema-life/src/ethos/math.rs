//! Batch-one FP32 operators. PyTorch stores each affine matrix in [output, input] order.
use super::{Error, Result, Tensor, finite};
use std::collections::BTreeMap;

pub(super) fn dot(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    // Independent accumulators expose SIMD without a platform-specific dependency.
    let mut lanes = [0.0; 8];
    let mut left = a.chunks_exact(8);
    let mut right = b.chunks_exact(8);
    for (x, y) in left.by_ref().zip(right.by_ref()) {
        for j in 0..8 {
            lanes[j] += x[j] * y[j];
        }
    }
    let tail: f32 = left
        .remainder()
        .iter()
        .zip(right.remainder())
        .map(|(x, y)| x * y)
        .sum();
    lanes.iter().sum::<f32>() + tail
}

pub(super) fn norm(x: &[f32]) -> Result<f32> {
    let n = x
        .chunks(128)
        .map(|block| dot(block, block))
        .sum::<f32>()
        .sqrt();
    if n.is_finite() {
        Ok(n)
    } else {
        Err(Error::new("non-finite FP32 norm"))
    }
}

pub(super) fn normalize(mut x: Vec<f32>, eps: f32) -> Result<Vec<f32>> {
    let n = norm(&x)?.max(eps);
    for v in &mut x {
        *v /= n;
    }
    Ok(x)
}

pub(super) fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

pub(crate) fn silu(x: &mut [f32]) {
    for v in x {
        *v *= sigmoid(*v);
    }
}

fn take(weights: &mut BTreeMap<String, Tensor>, name: &str) -> Vec<f32> {
    weights
        .remove(name)
        .expect("validated architecture parameter")
        .values
}

pub(crate) struct Linear {
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl Linear {
    pub(crate) fn load(weights: &mut BTreeMap<String, Tensor>, name: &str) -> Self {
        Self::parts(weights, &format!("{name}.weight"), &format!("{name}.bias"))
    }

    fn parts(weights: &mut BTreeMap<String, Tensor>, weight: &str, bias: &str) -> Self {
        Self {
            weight: take(weights, weight),
            bias: take(weights, bias),
        }
    }

    pub(crate) fn forward(&self, x: &[f32]) -> Result<Vec<f32>> {
        debug_assert_eq!(self.weight.len(), self.bias.len() * x.len());
        let y: Vec<f32> = self
            .weight
            .chunks_exact(x.len())
            .zip(&self.bias)
            .map(|(row, b)| dot(row, x) + b)
            .collect();
        finite(&y, "affine output")?;
        Ok(y)
    }
}

pub(super) struct Block {
    linear: Linear,
    scale: Vec<f32>,
    offset: Vec<f32>,
}

impl Block {
    pub(super) fn load(weights: &mut BTreeMap<String, Tensor>, name: &str) -> Self {
        Self {
            linear: Linear::load(weights, &format!("{name}.0")),
            scale: take(weights, &format!("{name}.1.weight")),
            offset: take(weights, &format!("{name}.1.bias")),
        }
    }

    pub(super) fn forward(&self, x: &[f32], eps: f32) -> Result<Vec<f32>> {
        let mut y = self.linear.forward(x)?;
        // Population variance, as in PyTorch LayerNorm. Centered accumulation also
        // keeps a constant large affine output exactly centered.
        let mut mean = 0.0;
        let mut m2 = 0.0;
        for (index, &value) in y.iter().enumerate() {
            let delta = value - mean;
            mean += delta / (index + 1) as f32;
            m2 += delta * (value - mean);
        }
        let variance = m2 / y.len() as f32;
        if !variance.is_finite() {
            return Err(Error::new("non-finite layer variance"));
        }
        let inv = (variance + eps).sqrt().recip();
        for ((v, scale), offset) in y.iter_mut().zip(&self.scale).zip(&self.offset) {
            *v = ((*v - mean) * inv) * scale + offset;
        }
        silu(&mut y);
        finite(&y, "normalized block output")?;
        Ok(y)
    }
}

pub(super) struct Gru {
    input: Linear,
    hidden: Linear,
}

impl Gru {
    pub(super) fn load(weights: &mut BTreeMap<String, Tensor>, name: &str) -> Self {
        Self {
            input: Linear::parts(
                weights,
                &format!("{name}.weight_ih"),
                &format!("{name}.bias_ih"),
            ),
            hidden: Linear::parts(
                weights,
                &format!("{name}.weight_hh"),
                &format!("{name}.bias_hh"),
            ),
        }
    }

    pub(super) fn forward(&self, x: &[f32], old: &[f32]) -> Result<Vec<f32>> {
        let input = self.input.forward(x)?;
        let hidden = self.hidden.forward(old)?;
        let h = old.len();
        let mut next = Vec::with_capacity(h);
        for j in 0..h {
            let reset = sigmoid(input[j] + hidden[j]);
            let update = sigmoid(input[h + j] + hidden[h + j]);
            // PyTorch applies reset AFTER the recurrent candidate affine, including its bias.
            let candidate = (input[2 * h + j] + reset * hidden[2 * h + j]).tanh();
            next.push(candidate + update * (old[j] - candidate));
        }
        finite(&next, "GRU output")?;
        Ok(next)
    }
}

pub(super) fn join(parts: &[&[f32]]) -> Vec<f32> {
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}
