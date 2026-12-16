//! Frozen Ethos-5M inference for one life. The caller owns evidence, elapsed time and permissions.
pub mod assets;
mod config;
pub mod e5;
pub use config::InferenceConfig;
pub(crate) mod math;

use math::{Block, Gru, Linear, dot, join, norm, normalize, sigmoid, silu};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PARAMETER_COUNT: usize = 5_018_404;
pub const MAX_CANDIDATES: usize = 32;
pub const PLASTIC_WIDTH: usize = 128;

#[derive(Clone, Copy, Debug)]
pub struct ParameterSpec {
    pub name: &'static str,
    pub shape: &'static [usize],
}

macro_rules! parameters {
    ($($name:literal => [$($dim:expr),+]),+ $(,)?) => {
        &[$(ParameterSpec { name: $name, shape: &[$($dim),+] }),+]
    };
}

/// Exact FP32 PyTorch state_dict for the guide's reference architecture, in row-major layout.
pub const PARAMETERS: &[ParameterSpec] = parameters![
    "enc.0.weight" => [384,512], "enc.0.bias" => [384],
    "enc.1.weight" => [384], "enc.1.bias" => [384],
    "fast.weight_ih" => [1152,1152], "fast.bias_ih" => [1152],
    "fast.weight_hh" => [1152,384], "fast.bias_hh" => [1152],
    "affect.weight_ih" => [384,768], "affect.bias_ih" => [384],
    "affect.weight_hh" => [384,128], "affect.bias_hh" => [384],
    "slow.weight_ih" => [960,1024], "slow.bias_ih" => [960],
    "slow.weight_hh" => [960,320], "slow.bias_hh" => [960],
    "identity.weight_ih" => [576,832], "identity.bias_ih" => [576],
    "identity.weight_hh" => [576,192], "identity.bias_hh" => [576],
    "key.weight" => [128,384], "key.bias" => [128],
    "value.weight" => [128,384], "value.bias" => [128],
    "gate.weight" => [3,384], "gate.bias" => [3],
    "readout.0.weight" => [384,1024], "readout.0.bias" => [384],
    "readout.1.weight" => [384], "readout.1.bias" => [384],
    "action_type.weight" => [16,384], "action_type.bias" => [16],
    "candidate.weight" => [128,416], "candidate.bias" => [128],
    "query.weight" => [128,384], "query.bias" => [128],
    "outcome.0.weight" => [128,512], "outcome.0.bias" => [128],
    "outcome.2.weight" => [8,128], "outcome.2.bias" => [8],
    "next_event.weight" => [384,384], "next_event.bias" => [384],
    "affect_head.weight" => [8,384], "affect_head.bias" => [8],
    "attention.weight" => [1,384], "attention.bias" => [1],
];

#[derive(Debug)]
pub struct Tensor {
    pub shape: Vec<usize>,
    pub values: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);
impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

fn finite(x: &[f32], name: &str) -> Result<()> {
    if x.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(Error::new(format!("non-finite {name}")))
    }
}

fn vector(x: &[f32], length: usize, name: &str) -> Result<()> {
    if x.len() != length {
        return Err(Error::new(format!("invalid length for {name}")));
    }
    finite(x, name)
}

/// Individual FP32 state. P is a 128 by 128 row-major matrix, stored flat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub f: Vec<f32>,
    pub a: Vec<f32>,
    pub p: Vec<f32>,
    pub i: Vec<f32>,
    #[serde(rename = "P")]
    pub plastic: Vec<f32>,
}

impl State {
    pub fn initial() -> Self {
        Self {
            f: vec![0.; 384],
            a: vec![0.; 128],
            p: vec![0.; 320],
            i: vec![0.; 192],
            plastic: vec![0.; 128 * 128],
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_with_bound(InferenceConfig::default().plasticity.frobenius_bound)
    }

    fn validate_with_bound(&self, bound: f32) -> Result<()> {
        vector(&self.f, 384, "fast state")?;
        vector(&self.a, 128, "affective state")?;
        vector(&self.p, 320, "slow state")?;
        vector(&self.i, 192, "identity state")?;
        vector(&self.plastic, 128 * 128, "plastic state")?;
        // Margin covers FP32 rounding when a previous projection landed on the boundary.
        if norm(&self.plastic)? > bound * (1.0 + 1.25e-6) {
            return Err(Error::new("plastic state exceeds its Frobenius norm bound"));
        }
        Ok(())
    }
}

/// A host may mark a step as self-reflection after resolving its authorized evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step<'a> {
    Active,
    SelfReflection { evidence: &'a str },
    Idle,
    Padding,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub state: State,
    pub z: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub features: Vec<f32>,
    pub type_id: u8,
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Heads {
    pub scores: Vec<f32>,
    pub types: Vec<f32>,
    pub outcome: Vec<Vec<f32>>,
    pub next_event: Vec<f32>,
    pub affect: Vec<f32>,
    pub attention: Vec<f32>,
}

/// Shared frozen parameters. Individual state never resides in the model.
pub struct Ethos5M {
    config: InferenceConfig,
    encoder: Block,
    fast: Gru,
    affect: Gru,
    slow: Gru,
    identity: Gru,
    key: Linear,
    value: Linear,
    gate: Linear,
    readout: Block,
    action_type: Linear,
    candidate: Linear,
    query: Linear,
    outcome_hidden: Linear,
    outcome_head: Linear,
    next_event: Linear,
    affect_head: Linear,
    attention: Linear,
}

impl Ethos5M {
    pub fn config(&self) -> &InferenceConfig {
        &self.config
    }

    pub fn validate_state(&self, state: &State) -> Result<()> {
        state.validate_with_bound(self.config.plasticity.frobenius_bound)
    }

    /// Consume the exact named parameter set, checking every shape, element count and value.
    pub fn from_tensors(mut weights: BTreeMap<String, Tensor>) -> Result<Self> {
        if weights.len() != PARAMETERS.len() {
            return Err(Error::new("unexpected number of frozen parameter tensors"));
        }
        for spec in PARAMETERS {
            let tensor = weights
                .get(spec.name)
                .ok_or_else(|| Error::new(format!("missing {}", spec.name)))?;
            if tensor.shape != spec.shape {
                return Err(Error::new(format!("invalid shape for {}", spec.name)));
            }
            vector(&tensor.values, spec.shape.iter().product(), spec.name)?;
        }
        Ok(Self {
            config: InferenceConfig::default(),
            encoder: Block::load(&mut weights, "enc"),
            fast: Gru::load(&mut weights, "fast"),
            affect: Gru::load(&mut weights, "affect"),
            slow: Gru::load(&mut weights, "slow"),
            identity: Gru::load(&mut weights, "identity"),
            key: Linear::load(&mut weights, "key"),
            value: Linear::load(&mut weights, "value"),
            gate: Linear::load(&mut weights, "gate"),
            readout: Block::load(&mut weights, "readout"),
            action_type: Linear::load(&mut weights, "action_type"),
            candidate: Linear::load(&mut weights, "candidate"),
            query: Linear::load(&mut weights, "query"),
            outcome_hidden: Linear::load(&mut weights, "outcome.0"),
            outcome_head: Linear::load(&mut weights, "outcome.2"),
            next_event: Linear::load(&mut weights, "next_event"),
            affect_head: Linear::load(&mut weights, "affect_head"),
            attention: Linear::load(&mut weights, "attention"),
        })
    }

    /// Apply a single authorized event or elapsed idle period and return the resulting readout.
    /// Input features and raw elapsed seconds have already been assembled by the host.
    pub fn transition(
        &self,
        state: &State,
        x: &[f32],
        dt_seconds: f32,
        step: Step<'_>,
        caps: [f32; 3],
    ) -> Result<Transition> {
        self.validate_state(state)?;
        vector(x, 512, "event features")?;
        if !dt_seconds.is_finite() || dt_seconds < 0. {
            return Err(Error::new("elapsed seconds must be finite and nonnegative"));
        }
        let max = &self.config.caps_max;
        if !(0.0..=max.slow).contains(&caps[0])
            || !(0.0..=max.identity).contains(&caps[1])
            || !(0.0..=max.plastic).contains(&caps[2])
        {
            return Err(Error::new("update caps exceed the model contract"));
        }
        let reflection = match step {
            Step::SelfReflection { evidence } if evidence.trim().is_empty() => {
                return Err(Error::new("self-reflection requires an evidence reference"));
            }
            Step::SelfReflection { .. } => true,
            _ => false,
        };
        if !reflection && caps[1] != 0. {
            return Err(Error::new(
                "identity updates require evidenced self-reflection",
            ));
        }
        let mut next = state.clone();
        if step != Step::Padding {
            for (values, half_life) in [
                (&mut next.f, self.config.half_life_seconds.fast),
                (&mut next.a, self.config.half_life_seconds.affect),
                (&mut next.plastic, self.config.half_life_seconds.plastic),
            ] {
                let factor = (-std::f32::consts::LN_2 * dt_seconds / half_life).exp();
                for v in values {
                    *v *= factor;
                }
            }
            if step != Step::Idle {
                self.update(&mut next, x, caps)?;
            }
        }
        let z = self.readout.forward(
            &join(&[&next.f, &next.a, &next.p, &next.i]),
            self.config.layernorm_eps,
        )?;
        Ok(Transition { state: next, z })
    }

    /// Recompute the readout of a healthy checkpoint without consuming a frame or elapsed time.
    pub fn readout(&self, state: &State) -> Result<Vec<f32>> {
        self.validate_state(state)?;
        self.readout.forward(
            &join(&[&state.f, &state.a, &state.p, &state.i]),
            self.config.layernorm_eps,
        )
    }

    fn update(&self, s: &mut State, x: &[f32], caps: [f32; 3]) -> Result<()> {
        let e = self.encoder.forward(x, self.config.layernorm_eps)?;
        let key = normalize(self.key.forward(&e)?, self.config.plasticity.normalize_eps)?;
        let read: Vec<_> = s
            .plastic
            .chunks_exact(PLASTIC_WIDTH)
            .map(|row| dot(row, &key))
            .collect();
        let mut gates = self.gate.forward(&e)?;
        for (gate, cap) in gates.iter_mut().zip(caps) {
            *gate = sigmoid(*gate) * cap;
        }
        s.f = self
            .fast
            .forward(&join(&[&e, &read, &s.a, &s.p, &s.i]), &s.f)?;
        s.a = self.affect.forward(&join(&[&e, &s.f]), &s.a)?;
        let slow = self.slow.forward(&join(&[&e, &s.f, &s.a, &read]), &s.p)?;
        blend(&mut s.p, &slow, gates[0]);
        // A closed identity gate must preserve every bit, including signed
        // zero. Even adding a zero-valued delta can change its sign.
        if gates[1] != 0. {
            let identity = self.identity.forward(&join(&[&s.p, &s.f, &s.a]), &s.i)?;
            blend(&mut s.i, &identity, gates[1]);
        }
        let value = normalize(
            self.value.forward(&s.f)?,
            self.config.plasticity.normalize_eps,
        )?;
        let rate = self.config.plasticity.eta * gates[2];
        for ((row, target), prior) in s
            .plastic
            .chunks_exact_mut(PLASTIC_WIDTH)
            .zip(value)
            .zip(read)
        {
            let error = target - prior;
            for (cell, k) in row.iter_mut().zip(&key) {
                *cell += rate * (error * k);
            }
        }
        let scale = (self.config.plasticity.frobenius_bound
            / norm(&s.plastic)?.max(self.config.plasticity.normalize_eps))
        .min(1.0);
        for cell in &mut s.plastic {
            *cell *= scale;
        }
        self.validate_state(s)
    }

    /// Read only the eight affect coordinates, independently of any action candidates.
    pub fn affect_readout(&self, z: &[f32]) -> Result<Vec<f32>> {
        vector(z, 384, "model readout")?;
        self.affect_head.forward(z)
    }

    /// Score the supplied candidates and return every reference head, without changing state.
    pub fn rank(&self, z: &[f32], candidates: &[Candidate]) -> Result<Heads> {
        vector(z, 384, "model readout")?;
        if candidates.is_empty()
            || candidates.len() > MAX_CANDIDATES
            || !candidates.iter().any(|c| c.valid)
        {
            return Err(Error::new(
                "a decision requires 1 to 32 candidates and a valid option",
            ));
        }
        let query = normalize(self.query.forward(z)?, self.config.plasticity.normalize_eps)?;
        let types = self.action_type.forward(z)?;
        let mut outcome = Vec::with_capacity(candidates.len());
        let mut scores = Vec::with_capacity(candidates.len());
        for c in candidates {
            vector(&c.features, 416, "candidate features")?;
            if usize::from(c.type_id) >= types.len() {
                return Err(Error::new("candidate action type is out of range"));
            }
            let projected = self.candidate.forward(&c.features)?;
            let mut hidden = self.outcome_hidden.forward(&join(&[z, &projected]))?;
            silu(&mut hidden);
            outcome.push(self.outcome_head.forward(&hidden)?);
            let unit = normalize(projected, self.config.plasticity.normalize_eps)?;
            scores.push(if c.valid {
                types[usize::from(c.type_id)]
                    + self.config.score_temperature_scale * dot(&query, &unit)
            } else {
                self.config.invalid_candidate_fill
            });
        }
        finite(&scores, "candidate scores")?;
        Ok(Heads {
            scores,
            types,
            outcome,
            next_event: normalize(
                self.next_event.forward(z)?,
                self.config.plasticity.normalize_eps,
            )?,
            affect: self.affect_readout(z)?,
            attention: self.attention.forward(z)?,
        })
    }
}

fn blend(old: &mut [f32], proposed: &[f32], gate: f32) {
    for (a, b) in old.iter_mut().zip(proposed) {
        *a += gate * (*b - *a);
    }
}

#[cfg(test)]
mod tests;
