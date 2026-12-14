//! Version one of the native observation and action contracts.

use aionema_life::character::TraitView;
use aionema_life::{LifeId, Scope};
pub use aionema_memory::learning::RecallTarget;
use aionema_memory::learning::{Hint, Learned, MediaRef};
use aionema_memory::{Fact, SourceKind};
use serde::{Deserialize, Serialize};

pub const EVENT_VERSION: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyRef {
    pub platform_message: String,
    pub event: Option<String>,
    pub to_subject: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub version: u16,
    /// Stable within the source stream for this subject, including redeliveries.
    pub id: String,
    pub scope: Scope,
    pub speaker: String,
    pub platform_time: Option<i64>,
    pub text: String,
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum EventKind {
    Inherited {
        category: String,
        parents: Vec<String>,
    },
    /// An attributed source message received by the registered predecessor.
    Continued {
        category: String,
        parents: Vec<String>,
    },
    ResearchRevision {
        item: String,
        experiment: String,
        previous_version: u64,
    },
    Message {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<ReplyRef>,
        display: String,
        addressed: bool,
        deadline: i64,
        media: Option<MediaRef>,
    },
    Chat,
    FollowUp {
        question: String,
    },
    Withdraw {
        question: String,
    },
    Statement {
        key: String,
        replaces: Option<String>,
        source: SourceKind,
    },
    Question {
        key: Option<String>,
        addressed: bool,
        deadline: i64,
    },
    Answer {
        question: String,
    },
}

pub trait Clock {
    fn now(&self) -> i64;

    /// A process-local monotonic counter for measuring a live actor's active span.
    fn monotonic_ms(&self) -> u64 {
        use std::{sync::OnceLock, time::Instant};
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    MentionsOnly,
    Relevant,
}

/// A member's message and its delivered answer share an event id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineRef {
    pub event: String,
    pub from_subject: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogueLine {
    pub event: String,
    pub scope: Scope,
    pub speaker: String,
    pub display: String,
    pub at: i64,
    pub from_subject: bool,
    /// Explicit quote, only when the target is visible in this view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<LineRef>,
    /// The operator may inspect this historical line but cannot quote it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quote_unavailable: bool,
    pub text: String,
    pub media: Option<MediaRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyThread {
    pub anchor: LineRef,
    pub lines: Vec<DialogueLine>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadView {
    /// "linked", "partial" (an earlier link is missing), or "unavailable".
    pub resolution: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatView {
    /// Authorized image observations assembled for this request only.
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<crate::store::visual::VisualItem>,
    /// Ephemeral advice for the current model request. Never a source of evidence.
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub plugin_hints: Vec<String>,
    /// Personal recall is resolved against speakers observed in this room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall_target: Option<RecallTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referenced: Option<DialogueLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadView>,
    pub history: Vec<DialogueLine>,
    pub learned: Vec<Learned>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<aionema_life::persona::PersonaView>,
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "crate::social::serialize_views"
    )]
    pub knowledge: Vec<crate::social::Selection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consolidated: Vec<Learned>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatView>,
    pub question: Event,
    pub fact: Option<Fact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dispositions: Vec<TraitView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<Event>,
}

impl Context {
    /// Keep direction separate from event-level erasure dependencies.
    pub(crate) fn reply_evidence(&self) -> Vec<String> {
        let mut ids = Vec::new();
        if let Some(chat) = &self.chat {
            for line in chat.history.iter().chain(&chat.referenced) {
                if line.from_subject && !ids.contains(&line.event) {
                    ids.push(line.event.clone());
                }
            }
        }
        ids
    }

    pub fn evidence(&self) -> Vec<String> {
        let mut ids = vec![self.question.id.clone()];
        if let Some(persona) = &self.persona {
            if !persona.evidence.is_empty() {
                ids.push(persona.evidence.clone());
            }
        }
        ids.extend(self.fact.iter().map(|f| f.event.clone()));
        ids.extend(self.related.iter().map(|e| e.id.clone()));
        for id in self.dispositions.iter().flat_map(|t| &t.evidence) {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        for id in self.consolidated.iter().flat_map(|x| &x.evidence) {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        for id in self.knowledge.iter().flat_map(|v| &v.permit.evidence) {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        if let Some(chat) = &self.chat {
            for picture in &chat.pictures {
                if !ids.contains(&picture.event) {
                    ids.push(picture.event.clone());
                }
            }
            if let Some(line) = &chat.referenced {
                if !ids.contains(&line.event) {
                    ids.push(line.event.clone());
                }
            }
            for event in chat
                .history
                .iter()
                .map(|t| &t.event)
                .chain(chat.learned.iter().flat_map(|v| &v.evidence))
            {
                if !ids.contains(event) {
                    ids.push(event.clone());
                }
            }
        }
        ids
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Sticker { digest: String, text: String },
    Reply(String),
    Decline,
    Silence,
    Wait,
    Rest,
}

impl Choice {
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Reply(text) | Self::Sticker { text, .. } => Some(text),
            _ => None,
        }
    }
}

pub struct DecisionPlan {
    pub knowledge: Option<aionema_memory::knowledge::Candidate>,
    pub choice: Choice,
    pub model: Option<ModelCall>,
    pub learning: Vec<Hint>,
}

/// Usage reported by the selected service. Missing counters stay unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input: Option<u64>,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub total: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCall {
    pub profile: String,
    pub provider: String,
    pub requested_model: String,
    pub returned_model: Option<String>,
    pub template: String,
    pub max_output_tokens: u32,
    pub temperature: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    pub usage: TokenUsage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenQuote {
    pub input: u64,
    pub max_output: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureEvidence {
    pub event: String,
    pub source_revision: i64,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualBasis {
    pub generation: String,
    pub sources: Vec<PictureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_generation: Option<String>,
}

pub trait Model {
    /// Identifiers of image observations sent to the external planner.
    fn visual_basis(&self) -> Option<&VisualBasis> {
        None
    }

    /// Pin the exact ledger view before a quote or a reserved planning call.
    fn planning_revision(&mut self, _revision: i64) {}

    /// The active hook set used by this turn. Pin it until outbound handoff.
    fn hook_generation(&self) -> Option<&str> {
        None
    }

    /// Binding of the immutable personality readout used for this turn, when enabled.
    fn personality_basis(&self) -> Option<&crate::store::personality::PersonalityBasis> {
        None
    }

    /// Count the complete model-specific input and reserve the maximum output.
    /// Strictly budgeted calls require a verified counter for the selected backend.
    fn token_quote(&self, _input: &Context) -> Result<TokenQuote, String> {
        Err("no exact token counter configured for this model".into())
    }

    fn decide(&mut self, input: &Context) -> Result<Choice, String>;

    fn plan(&mut self, input: &Context) -> Result<DecisionPlan, String> {
        let (choice, model) = self.decide_with_metadata(input)?;
        Ok(DecisionPlan {
            choice,
            model,
            learning: vec![],
            knowledge: None,
        })
    }
    fn decide_with_metadata(
        &mut self,
        input: &Context,
    ) -> Result<(Choice, Option<ModelCall>), String> {
        self.decide(input).map(|choice| (choice, None))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaRef>,
    pub life_id: LifeId,
    pub question: String,
    pub scope: Scope,
    pub text: String,
}

impl Action {
    pub fn idempotency_key(&self) -> String {
        format!("{}/{}", self.life_id, self.question)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Receipt {
    Rejected(String),
    Delivered(String),
    Unknown,
}

pub trait Sender {
    fn send(&mut self, action: &Action) -> Receipt;
}

/// In-memory replay accepts only adapters designated for simulation.
pub trait SimulatedSender: Sender {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "stage", content = "detail")]
pub enum Stage {
    Topic {
        reason: String,
        version: u64,
        ready_at: i64,
        deadline: i64,
    },
    Coalesced,
    Withdrawn,
    Budget(String),
    Cancelled,
    /// An external planning attempt was claimed. No response is implied.
    ModelRequested,
    /// One explicitly addressed plugin component was claimed on the local host.
    PluginRequested,
    /// An admitted message could not receive an authorized model decision.
    DecisionUnavailable,
    Dispatching,
    Observed,
    Imported,
    Nominated,
    Gated,
    Expired,
    Answered,
    EvidenceChanged,
    SendDenied,
    /// A completed plan was withheld at an automatic reply boundary.
    ParticipationHeld(crate::store::participation::Reason),
    Decision {
        choice: Choice,
        input_bytes: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_call: Option<Box<ModelCall>>,
    },
    /// Usage returned by a provider whose output lost its room settings authorization.
    DiscardedModelCall(Box<ModelCall>),
    Receipt(Receipt),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trace {
    pub at: i64,
    pub event: String,
    #[serde(flatten)]
    pub stage: Stage,
    /// Categories excluded from automatic learning at the original message observation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_learning: Vec<crate::LearnedKind>,
    /// Generation of the local room consent at observation time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality_version: Option<i64>,
    /// Last relevant participation change at message observation. Zero is the original policy.
    #[serde(default, skip_serializing_if = "crate::is_zero_version")]
    pub participation_revision: i64,
    /// A lookup resolved an earlier attempt without another handoff.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reconciled: bool,
    /// Identifiers of the exact authorized observations used at this stage.
    pub evidence: Vec<String>,
    /// Length of the decision's original context before personality state
    /// dependencies were appended. Images are checked separately at settlement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_evidence_count: Option<usize>,
    /// A question and its delivered answer share an event id. Only these
    /// answers were actually present in the decision's conversation history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reply_evidence: Vec<String>,
    /// Only references are retained, never the description or OCR payload.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picture_evidence: Vec<PictureEvidence>,
    /// The original transcript remains viewable after a correction.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outdated_picture: bool,
}
