//! Offline replay of explicitly provided, preencoded research frames. This API has no sender.
pub mod daily;
pub mod memory_ranking;
pub mod text;
use aionema_life::{
    Audience, LifeId, Scope,
    ethos::{
        Candidate, Heads, MAX_CANDIDATES, State, Step,
        assets::{Descriptor, LoadedCore},
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Model(#[from] aionema_life::ethos::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Active,
    Idle,
    Padding,
    SelfReflection,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventInput {
    pub sequence: u64,
    pub id: String,
    pub mode: Mode,
    pub x: Vec<f32>,
    pub dt_seconds: f32,
    pub caps: [f32; 3],
    pub evidence: Option<String>,
    pub candidates: Option<Vec<Candidate>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub life: LifeId,
    pub scope: Scope,
    pub branch: String,
    /// Optional synthetic research starting point for a fresh trace.
    pub initial_state: Option<State>,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    pub events: Vec<EventInput>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub version: u16,
    pub life: LifeId,
    pub scope: Scope,
    pub branch: String,
    pub model: Descriptor,
    /// Input stream position, including padding frames.
    pub sequence: u64,
    /// Last non-padding event position in that stream.
    pub committed_sequence: u64,
    pub event_count: u64,
    pub logical_seconds: f64,
    pub state: State,
    pub last_frame_sha256: Option<String>,
    pub last_event_sha256: Option<String>,
    pub event_chain_sha256: String,
    /// Digests prevent replaying a previously committed ID under a fresh sequence number.
    pub seen_event_ids: BTreeSet<String>,
    pub checksum: String,
}

#[derive(Debug, Serialize)]
pub struct Rank {
    pub sequence: u64,
    /// Index in the supplied candidate array, with ties resolved in the original order.
    pub best: usize,
    pub near_tie: bool,
    pub margin: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Replay {
    pub model: Descriptor,
    pub checkpoint: Checkpoint,
    pub z: Vec<f32>,
    pub heads: Option<Heads>,
    pub ranks: Vec<Rank>,
}

fn digest(value: &impl Serialize) -> Result<String> {
    let mut sha = Sha256::new();
    serde_json::to_writer(&mut sha, value)?;
    Ok(format!("{:x}", sha.finalize()))
}

fn tag(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.len() <= max
        && !text.chars().any(char::is_control)
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}
fn require(check: bool, error: &'static str) -> Result<()> {
    if check {
        Ok(())
    } else {
        Err(Error::Invalid(error))
    }
}

impl Checkpoint {
    fn new(
        core: &LoadedCore,
        life: LifeId,
        scope: Scope,
        branch: String,
        state: State,
    ) -> Result<Self> {
        core.model().validate_state(&state)?;
        let model = core.descriptor();
        let chain = digest(&(
            "ethos-offline-genesis-v1",
            model,
            life,
            &scope,
            &branch,
            &state,
        ))?;
        Ok(Self {
            version: 1,
            life,
            scope,
            branch,
            model: model.clone(),
            sequence: 0,
            committed_sequence: 0,
            event_count: 0,
            logical_seconds: 0.,
            state,
            last_frame_sha256: None,
            last_event_sha256: None,
            event_chain_sha256: chain,
            seen_event_ids: BTreeSet::new(),
            checksum: String::new(),
        })
    }

    fn checksum(&self) -> Result<String> {
        digest(&(
            "ethos-offline-checkpoint",
            self.version,
            self.life,
            &self.scope,
            &self.branch,
            &self.model,
            self.sequence,
            self.committed_sequence,
            self.event_count,
            self.logical_seconds,
            &self.state,
            &self.last_frame_sha256,
            &self.last_event_sha256,
            &self.event_chain_sha256,
            &self.seen_event_ids,
        ))
    }

    fn verify(&self, core: &LoadedCore, req: &Request) -> Result<()> {
        require(
            self.model.operators_sha256 == core.descriptor().operators_sha256,
            "checkpoint inference operators differ from this model",
        )?;
        require(
            self.version == 1
                && &self.model == core.descriptor()
                && self.life == req.life
                && self.scope == req.scope
                && self.branch == req.branch,
            "checkpoint model, life, scope or branch differs",
        )?;
        core.model().validate_state(&self.state)?;
        require(
            self.logical_seconds.is_finite()
                && self.logical_seconds >= 0.0
                && self.event_count <= self.committed_sequence
                && self.committed_sequence <= self.sequence
                && (self.event_count == 0) == (self.committed_sequence == 0)
                && self.event_count == self.seen_event_ids.len() as u64
                && (self.last_frame_sha256.is_some() == (self.sequence > 0))
                && (self.last_event_sha256.is_some() == (self.event_count > 0))
                && self.seen_event_ids.iter().all(|h| hash(h))
                && hash(&self.event_chain_sha256)
                && self.last_frame_sha256.as_deref().is_none_or(hash)
                && self.last_event_sha256.as_deref().is_none_or(hash)
                && self.checksum == self.checksum()?,
            "invalid offline checkpoint or checksum",
        )?;
        Ok(())
    }
}

fn binary(v: f32) -> bool {
    v == 0. || v == 1.
}

fn unit_or_zero(x: &[f32]) -> Result<bool> {
    let sum: f64 = x.iter().map(|&v| f64::from(v).powi(2)).sum();
    require(
        sum == 0. || (sum.sqrt() - 1.).abs() <= 1e-4,
        "embedding must be a finite unit vector or all zeros",
    )?;
    Ok(sum != 0.)
}

fn metadata(values: &[f32], masks: &[f32]) -> Result<()> {
    require(
        values
            .iter()
            .zip(masks)
            .all(|(&v, &m)| binary(m) && (-1.0..=1.0).contains(&v) && (m == 1. || v == 0.)),
        "invalid bounded features or missing-value masks",
    )
}

fn candidate_features(candidates: &[Candidate]) -> Result<()> {
    require(
        candidates.len() <= MAX_CANDIDATES
            && (candidates.is_empty() || candidates.iter().any(|c| c.valid)),
        "invalid candidate count or no valid option",
    )?;
    for c in candidates {
        require(
            c.type_id < 16 && c.features.len() == 416,
            "invalid candidate shape or action type",
        )?;
        if !c.valid && c.features.iter().all(|v| *v == 0.) {
            continue;
        }
        let x = &c.features;
        unit_or_zero(&x[..384])?;
        require(
            x[384..400]
                .iter()
                .enumerate()
                .all(|(i, &v)| v == if i == usize::from(c.type_id) { 1. } else { 0. }),
            "candidate one-hot action type differs from type_id",
        )?;
        metadata(&x[400..408], &x[408..416])?;
    }
    Ok(())
}

fn frame_features<'a>(input: &'a EventInput, scope: &Scope) -> Result<Step<'a>> {
    require(
        input.x.len() == 512 && tag(&input.id, 512),
        "invalid event features or frame identifier",
    )?;
    require(
        input.dt_seconds.is_finite() && input.dt_seconds >= 0.,
        "invalid elapsed seconds",
    )?;
    let x = &input.x;
    let values = &x[384..416];
    let masks = &x[416..448];
    metadata(values, masks)?;
    // Phase, reliability and signed deltas may be negative. Other v1 event slots are nonnegative.
    require(
        values
            .iter()
            .enumerate()
            .all(|(index, value)| matches!(index, 9 | 10 | 18 | 20..=22) || *value >= 0.),
        "negative value in an unsigned event feature",
    )?;
    require(
        values[11..16].iter().all(|&v| binary(v))
            && binary(values[23])
            && (values[13] == 0. || scope.audience == Audience::Group)
            && (values[14] == 0. || scope.audience == Audience::Direct),
        "invalid event flags or audience outside the replay scope",
    )?;
    require(
        masks[31] == 0.,
        "the reserved metadata field must be absent",
    )?;
    require(
        binary(values[24])
            && binary(values[25])
            && unit_or_zero(&x[..384])? == (values[24] == 1.)
            && unit_or_zero(&x[448..])? == (values[25] == 1.),
        "embedding availability flags disagree with the vectors",
    )?;
    if masks[8] == 1. {
        let expected = (input.dt_seconds.ln_1p() / (30.0f32 * 86400.).ln_1p()).min(1.0);
        require(
            (values[8] - expected).abs() <= 1e-5,
            "elapsed feature disagrees with raw elapsed seconds",
        )?;
    }
    require(
        values[..8].iter().all(|&v| binary(v))
            && values[..8].iter().filter(|&&v| v == 1.).count() <= 1,
        "event type flags must be one-hot when known",
    )?;
    if masks[..8].iter().all(|m| *m == 1.) {
        require(values[..8].contains(&1.), "observed event type is missing")?;
    }
    require(
        masks[23] == 0. || values[2] == 1.,
        "only an observed outcome can carry a success flag",
    )?;
    if let Some(evidence) = &input.evidence {
        require(tag(evidence, 1024), "invalid evidence reference")?;
    }
    let step = match input.mode {
        Mode::SelfReflection => {
            require(
                values[3] == 1.,
                "self-reflection requires an identified self tick",
            )?;
            Step::SelfReflection {
                evidence: input.evidence.as_deref().ok_or(Error::Invalid(
                    "self-reflection requires an evidence reference",
                ))?,
            }
        }
        Mode::Active => {
            require(values[4] != 1., "idle advance cannot be an active update")?;
            Step::Active
        }
        Mode::Idle => {
            require(
                input.caps == [0.; 3]
                    && (masks[4] == 0. || values[4] == 1.)
                    && !values[..4].contains(&1.)
                    && !values[5..8].contains(&1.),
                "idle frames require zero caps and an idle or missing event type",
            )?;
            Step::Idle
        }
        Mode::Padding => {
            require(input.caps == [0.; 3], "padding cannot request state writes")?;
            Step::Padding
        }
    };
    Ok(step)
}

fn ranking(sequence: u64, candidates: &[Candidate], heads: &Heads) -> Rank {
    let mut valid: Vec<_> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.valid)
        .map(|(i, _)| i)
        .collect();
    valid.sort_by(|&a, &b| {
        heads.scores[b]
            .total_cmp(&heads.scores[a])
            .then_with(|| a.cmp(&b))
    });
    let best = valid[0];
    let margin = valid
        .get(1)
        .map(|&second| f64::from(heads.scores[best]) - f64::from(heads.scores[second]));
    Rank {
        sequence,
        best,
        near_tie: margin.is_some_and(|m| m < 1e-4),
        margin,
    }
}

/// Run a pure offline trace. On any failure, the caller's previously saved checkpoint stays valid.
pub fn replay(core: &LoadedCore, req: Request, resume: Option<Checkpoint>) -> Result<Replay> {
    require(
        req.scope.is_complete() && tag(&req.branch, 256),
        "a complete scope and explicit research branch are required",
    )?;
    candidate_features(&req.candidates)?;
    let mut cp = if let Some(cp) = resume {
        require(
            req.initial_state.is_none(),
            "a resumed trace cannot replace its saved state",
        )?;
        cp.verify(core, &req)?;
        cp
    } else {
        Checkpoint::new(
            core,
            req.life,
            req.scope,
            req.branch,
            req.initial_state.unwrap_or_else(State::initial),
        )?
    };
    let mut z = core.model().readout(&cp.state)?;
    let mut heads = None;
    let mut ranks = Vec::new();
    for frame in &req.events {
        let step = frame_features(frame, &cp.scope)?;
        let candidates = frame.candidates.as_deref().unwrap_or(&req.candidates);
        if frame.candidates.is_some() {
            candidate_features(candidates)?;
        }
        let frame_hash = digest(&(
            "ethos-offline-frame-v1",
            frame.sequence,
            &frame.id,
            frame.mode,
            &frame.x,
            frame.dt_seconds,
            frame.caps,
            &frame.evidence,
            candidates,
        ))?;
        let duplicate = (frame.sequence == cp.sequence
            && cp.last_frame_sha256.as_ref() == Some(&frame_hash))
            || (frame.sequence == cp.committed_sequence
                && cp.last_event_sha256.as_ref() == Some(&frame_hash));
        if !duplicate {
            require(
                cp.sequence.checked_add(1) == Some(frame.sequence),
                "conflicting or non-consecutive frame sequence",
            )?;
            if frame.mode != Mode::Padding {
                let key = digest(&("ethos-offline-event-id", &frame.id))?;
                require(
                    cp.seen_event_ids.insert(key),
                    "previously committed event ID at a new sequence",
                )?;
                let next = cp.logical_seconds + f64::from(frame.dt_seconds);
                require(
                    next.is_finite() && (frame.dt_seconds == 0. || next > cp.logical_seconds),
                    "logical time overflow or precision exhausted",
                )?;
                cp.logical_seconds = next;
                cp.event_chain_sha256 = digest(&(&cp.event_chain_sha256, &frame_hash))?;
                cp.last_event_sha256 = Some(frame_hash.clone());
                cp.event_count += 1;
                cp.committed_sequence = frame.sequence;
                let transition = core.model().transition(
                    &cp.state,
                    &frame.x,
                    frame.dt_seconds,
                    step,
                    frame.caps,
                )?;
                cp.state = transition.state;
                z = transition.z;
            }
            cp.sequence = frame.sequence;
            cp.last_frame_sha256 = Some(frame_hash);
        }
        heads = if candidates.is_empty() {
            None
        } else {
            let scored = core.model().rank(&z, candidates)?;
            if !duplicate {
                ranks.push(ranking(frame.sequence, candidates, &scored));
            }
            Some(scored)
        };
    }
    if req.events.is_empty() && !req.candidates.is_empty() {
        let scored = core.model().rank(&z, &req.candidates)?;
        ranks.push(ranking(cp.sequence, &req.candidates, &scored));
        heads = Some(scored);
    }
    cp.checksum = cp.checksum()?;
    Ok(Replay {
        model: core.descriptor().clone(),
        checkpoint: cp,
        z,
        heads,
        ranks,
    })
}

#[cfg(test)]
mod tests;
