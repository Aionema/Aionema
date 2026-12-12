//! Convert one bounded, authorized research trace into ordinary offline replay frames.
//! Inputs never grant delivery, tool access, identity writes or access to a live ledger.

use super::{
    Audience, Candidate, EventInput, LifeId, MAX_CANDIDATES, Mode, Request, Result, Scope,
    candidate_features, frame_features, require, tag,
};
use aionema_life::ethos::{self, InferenceConfig, assets::MemoryProjection};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod retrieval;
#[cfg(test)]
pub(super) mod tests;
pub(super) use retrieval::History;
pub use retrieval::{Strategy, Trace};

pub const MAX_EVENTS: usize = 128;
pub const MAX_TEXT_BYTES: usize = 16 * 1024;
pub const MAX_TOTAL_TEXT_BYTES: usize = 64 * 1024;
const SEMANTIC: usize = 384;

// Scope is also used in older, extensible protocols. This input grammar is closed.
#[derive(Deserialize)]
#[serde(remote = "Scope", deny_unknown_fields)]
struct ExactScope {
    platform: String,
    account: String,
    audience: Audience,
    conversation: String,
    topic: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextRequest {
    pub life: LifeId,
    #[serde(deserialize_with = "ExactScope::deserialize")]
    pub scope: Scope,
    pub branch: String,
    pub events: Vec<TextEvent>,
    #[serde(default)]
    pub candidates: Vec<TextCandidate>,
}

/// Discriminants are the event slots in the frozen v1 feature schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum TextKind {
    #[serde(alias = "OBSERVATION")]
    Observation = 0,
    #[serde(alias = "ACTION_EXECUTED")]
    ActionExecuted = 1,
    #[serde(alias = "OUTCOME")]
    Outcome = 2,
    #[serde(alias = "SELF_TICK")]
    SelfTick = 3,
    #[serde(alias = "IDLE_ADVANCE")]
    IdleAdvance = 4,
    #[serde(alias = "SELF_REPORT")]
    SelfReport = 5,
    #[serde(alias = "RESEARCH_INTERVENTION")]
    ResearchIntervention = 6,
    #[serde(alias = "OTHER_EVENT")]
    OtherEvent = 7,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextEvent {
    pub sequence: u64,
    pub id: String,
    pub kind: TextKind,
    #[serde(default)]
    pub text: String,
    pub dt_seconds: f32,
    #[serde(default)]
    pub metadata: EventMetadata,
    /// Permit retrieval by later events in this request, never by the event itself.
    #[serde(default)]
    pub remember: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventMetadata {
    pub time_phase_sin: Option<f32>,
    pub time_phase_cos: Option<f32>,
    pub direct_mention: Option<f32>,
    pub reply_to_self: Option<f32>,
    pub group_chat: Option<f32>,
    pub private_chat: Option<f32>,
    pub self_initiated: Option<f32>,
    pub observable_novelty: Option<f32>,
    #[serde(alias = "goal_relevance")]
    pub explicit_goal_relevance: Option<f32>,
    pub partner_reliability_est: Option<f32>,
    pub observable_action_cost: Option<f32>,
    pub observed_resource_delta: Option<f32>,
    pub observed_goal_progress: Option<f32>,
    pub observed_social_feedback: Option<f32>,
    pub observed_outcome_success: Option<f32>,
    pub past_event_repetition: Option<f32>,
    pub past_failure_rate_est: Option<f32>,
    pub observed_resource_sufficiency: Option<f32>,
    pub observed_available_goals_norm: Option<f32>,
    pub permitted_candidates_norm: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextCandidate {
    pub type_id: u8,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub metadata: CandidateMetadata,
    #[serde(default = "valid_candidate")]
    pub valid: bool,
}

fn valid_candidate() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateMetadata {
    pub cost: Option<f32>,
    pub complexity: Option<f32>,
    pub urgency: Option<f32>,
    pub goal_relevance: Option<f32>,
    pub requires_llm: Option<f32>,
    pub requires_external_effect: Option<f32>,
    pub relationship_relevance: Option<f32>,
    pub estimated_latency: Option<f32>,
}

#[derive(Debug)]
pub struct Prepared {
    pub request: Request,
    pub traces: Vec<Trace>,
}

impl TextRequest {
    fn validate(&self) -> Result<()> {
        let scope = &self.scope;
        require(
            tag(&self.branch, 256)
                && tag(&scope.platform, 256)
                && tag(&scope.account, 256)
                && tag(&scope.conversation, 512)
                && scope.topic.as_deref().is_none_or(|v| tag(v, 512)),
            "text replay requires a complete scope and research branch",
        )?;
        require(
            (1..=MAX_EVENTS).contains(&self.events.len())
                && self.candidates.len() <= MAX_CANDIDATES,
            "text replay requires 1–128 events and at most 32 candidates",
        )?;
        let mut ids = BTreeSet::new();
        let mut seconds = 0.;
        for (i, event) in self.events.iter().enumerate() {
            require(
                event.sequence == i as u64 + 1 && tag(&event.id, 512) && ids.insert(&event.id),
                "expected unique event IDs and consecutive sequences starting at one",
            )?;
            require(
                event.kind != TextKind::IdleAdvance || event.text.trim().is_empty(),
                "idle advances cannot contain text",
            )?;
            let next = seconds + f64::from(event.dt_seconds);
            require(
                next.is_finite() && (event.dt_seconds == 0. || next > seconds),
                "invalid elapsed time or logical clock precision exhausted",
            )?;
            seconds = next;
        }
        let mut total = 0;
        for text in self
            .events
            .iter()
            .map(|e| &e.text)
            .chain(self.candidates.iter().map(|c| &c.text))
        {
            require(text.len() <= MAX_TEXT_BYTES, "text exceeds 16 KiB")?;
            total += text.len();
        }
        require(
            total <= MAX_TOTAL_TEXT_BYTES,
            "combined text exceeds 64 KiB",
        )
    }
}

// Missing coordinates have zero value and zero mask. Only an observed value
// (including an explicit zero) sets the corresponding mask.
fn coordinate(
    x: &mut [f32],
    slot: usize,
    width: usize,
    value: Option<f32>,
    min: f32,
) -> Result<()> {
    if let Some(value) = value {
        require(value.is_finite(), "metadata must be finite")?;
        x[slot] = value.clamp(min, 1.);
        x[slot + width] = 1.;
    }
    Ok(())
}

impl TextEvent {
    pub(super) fn frame(&self, scope: &Scope, config: &InferenceConfig) -> Result<EventInput> {
        let m = &self.metadata;
        require(
            m.group_chat
                .is_none_or(|v| v == f32::from(scope.audience == Audience::Group))
                && m.private_chat
                    .is_none_or(|v| v == f32::from(scope.audience == Audience::Direct)),
            "chat metadata disagrees with the request scope",
        )?;
        let mut x = vec![0.; 512];
        x[384 + self.kind as usize] = 1.;
        x[392] = (f64::from(self.dt_seconds).ln_1p() / 2_592_000_f64.ln_1p()).min(1.) as f32;
        x[416..425].fill(1.);
        x[440..442].fill(1.);
        for (index, value) in [
            (9, m.time_phase_sin),
            (10, m.time_phase_cos),
            (11, m.direct_mention),
            (12, m.reply_to_self),
            (13, m.group_chat),
            (14, m.private_chat),
            (15, m.self_initiated),
            (16, m.observable_novelty),
            (17, m.explicit_goal_relevance),
            (18, m.partner_reliability_est),
            (19, m.observable_action_cost),
            (20, m.observed_resource_delta),
            (21, m.observed_goal_progress),
            (22, m.observed_social_feedback),
            (23, m.observed_outcome_success),
            (26, m.past_event_repetition),
            (27, m.past_failure_rate_est),
            (28, m.observed_resource_sufficiency),
            (29, m.observed_available_goals_norm),
            (30, m.permitted_candidates_norm),
        ] {
            let min = if matches!(index, 9 | 10 | 18 | 20..=22) {
                -1.
            } else {
                0.
            };
            coordinate(&mut x, 384 + index, 32, value, min)?;
        }
        let idle = self.kind == TextKind::IdleAdvance;
        let frame = EventInput {
            sequence: self.sequence,
            id: self.id.clone(),
            mode: if idle { Mode::Idle } else { Mode::Active },
            x,
            dt_seconds: self.dt_seconds,
            caps: if idle {
                [0.; 3]
            } else {
                [config.caps_max.slow, 0., config.caps_max.plastic]
            },
            evidence: None,
            candidates: None,
        };
        frame_features(&frame, scope)?;
        Ok(frame)
    }
}

impl TextCandidate {
    fn candidate(&self) -> Result<Candidate> {
        require(self.type_id < 16, "invalid action type")?;
        let mut features = vec![0.; 416];
        features[384 + usize::from(self.type_id)] = 1.;
        let m = &self.metadata;
        for (index, value) in [
            m.cost,
            m.complexity,
            m.urgency,
            m.goal_relevance,
            m.requires_llm,
            m.requires_external_effect,
            m.relationship_relevance,
            m.estimated_latency,
        ]
        .into_iter()
        .enumerate()
        {
            coordinate(&mut features, 400 + index, 8, value, 0.)?;
        }
        if !self.valid {
            features.fill(0.);
        }
        Ok(Candidate {
            features,
            type_id: self.type_id,
            valid: self.valid,
        })
    }
}

pub(super) fn semantic(
    text: &str,
    encode: &mut impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<Vec<f32>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(vec![0.; SEMANTIC]);
    }
    let mut vector = encode(text)?;
    require(
        vector.len() == SEMANTIC && vector.iter().all(|v| v.is_finite()),
        "encoder must return 384 finite values",
    )?;
    retrieval::normalize(&mut vector);
    Ok(vector)
}

impl History {
    /// Attach only earlier observations. The caller commits the new row after accepting the frame.
    pub(super) fn fill(
        &self,
        frame: &mut EventInput,
        scope: &Scope,
        vector: &[f32],
        projection: &MemoryProjection,
    ) -> Result<Trace> {
        let present = super::unit_or_zero(vector)?;
        frame.x[..SEMANTIC].copy_from_slice(vector);
        frame.x[408] = f32::from(present);
        let (memory, trace) = self.query(frame.sequence, vector, present, projection)?;
        frame.x[448..].copy_from_slice(&memory);
        frame.x[409] = f32::from(trace.memory_valid);
        frame_features(frame, scope)?;
        Ok(trace)
    }
}

/// Validate the entire input before encoding. The encoder receives trimmed raw
/// text and owns chunking, tokenization and pooling. Retrieval state is local to
/// this invocation and is discarded on success or failure.
pub fn prepare<F>(
    request: TextRequest,
    projection: &MemoryProjection,
    config: &InferenceConfig,
    mut encode: F,
) -> Result<Prepared>
where
    F: FnMut(&str) -> ethos::Result<Vec<f32>>,
{
    try_prepare(request, projection, config, |text| Ok(encode(text)?))
}

/// Like [`prepare`], with a fallible host callback for cancellation and time budgets.
pub fn try_prepare<F>(
    request: TextRequest,
    projection: &MemoryProjection,
    config: &InferenceConfig,
    mut encode: F,
) -> Result<Prepared>
where
    F: FnMut(&str) -> Result<Vec<f32>>,
{
    request.validate()?;
    let mut events = request
        .events
        .iter()
        .map(|event| event.frame(&request.scope, config))
        .collect::<Result<Vec<_>>>()?;
    let mut candidates = request
        .candidates
        .iter()
        .map(TextCandidate::candidate)
        .collect::<Result<Vec<_>>>()?;
    candidate_features(&candidates)?;
    let mut history = retrieval::History::default();
    let mut traces = Vec::with_capacity(events.len());
    for (event, frame) in request.events.iter().zip(&mut events) {
        let vector = semantic(&event.text, &mut encode)?;
        let mut trace = history.fill(frame, &request.scope, &vector, projection)?;
        if frame.x[408] == 1. && frame.mode == Mode::Active && event.remember {
            history.commit(event.sequence, vector.into());
            trace.committed = true;
        }
        traces.push(trace);
    }
    for (input, candidate) in request.candidates.iter().zip(&mut candidates) {
        if input.valid {
            candidate.features[..SEMANTIC].copy_from_slice(&semantic(&input.text, &mut encode)?);
        }
    }
    candidate_features(&candidates)?;
    Ok(Prepared {
        request: Request {
            life: request.life,
            scope: request.scope,
            branch: request.branch,
            initial_state: None,
            candidates,
            events,
        },
        traces,
    })
}
