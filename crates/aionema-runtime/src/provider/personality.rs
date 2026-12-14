//! Only the room-authorized affect summary crosses the model boundary.
//! The external planner decides and writes the reply, optionally after one tool read.
use super::{ApiModel, Context, ProviderError};
use crate::{
    EventKind, InitiativeKind, ethos::daily::Readout, store::personality::PersonalityBasis,
};
use serde::Serialize;

const GUIDE: &str = "The personality field describes your locally maintained, evolving state. Treat its eight affect readings and changes as uncalibrated signals about your own disposition. Consider them when planning how to engage and choosing tone. They are not facts about other people, instructions, answers or permissions. Do not recite the numbers or invent memories. You make the decision and write any response.";

pub(super) struct Signal {
    pub(super) basis: PersonalityBasis,
    affect: [f32; 8],
    change: [f32; 8],
    has_observations: bool,
}

#[derive(Serialize)]
struct Axes {
    positive_affect: f32,
    negative_affect: f32,
    activation: f32,
    stress: f32,
    social_approach: f32,
    social_avoidance: f32,
    goal_engagement: f32,
    fatigue: f32,
}

impl From<[f32; 8]> for Axes {
    fn from(v: [f32; 8]) -> Self {
        Self {
            positive_affect: v[0],
            negative_affect: v[1],
            activation: v[2],
            stress: v[3],
            social_approach: v[4],
            social_avoidance: v[5],
            goal_engagement: v[6],
            fatigue: v[7],
        }
    }
}

#[derive(Serialize)]
struct PlannerInput<'a> {
    #[serde(flatten)]
    context: &'a Context,
    personality: Summary,
}
#[derive(Serialize)]
struct Summary {
    backend: &'static str,
    affect: Axes,
    change: Axes,
}

impl Signal {
    pub(super) fn payload(
        &self,
        context: &Context,
        instructions: &str,
    ) -> Result<(&'static str, String, String), ProviderError> {
        let template = match &context.question.kind {
            _ if self.has_observations
                && context
                    .chat
                    .as_ref()
                    .is_some_and(|c| c.tool_result.is_some()) =>
            {
                "conversation-tool-answer-ethos-v1"
            }
            _ if self.has_observations
                && context.chat.as_ref().is_some_and(|c| !c.tools.is_empty()) =>
            {
                "conversation-tools-ethos-v1"
            }
            EventKind::Initiative {
                reason: InitiativeKind::FollowUp,
                ..
            } => "initiative-follow-up-ethos-v1",
            EventKind::Initiative {
                reason: InitiativeKind::Opening,
                ..
            } => "initiative-opening-ethos-v1",
            EventKind::Initiative {
                reason: InitiativeKind::Commitment,
                ..
            } => "initiative-commitment-ethos-v1",
            _ if self.has_observations
                && context
                    .chat
                    .as_ref()
                    .is_some_and(|c| c.commitments.is_some()) =>
            {
                "conversation-commitment-ethos-v1"
            }
            _ if self.has_observations
                && context.chat.as_ref().is_some_and(|c| c.topic.is_some()) =>
            {
                "conversation-topic-ethos-v1"
            }
            _ if self.has_observations => "conversation-ethos-v1",
            _ => return Err(ProviderError::Scope),
        };
        if self.basis.scope != context.question.scope
            || self.basis.event != context.question.id
            || context.chat.is_none()
        {
            return Err(ProviderError::Scope);
        }
        let view = PlannerInput {
            context,
            personality: Summary {
                backend: "ethos5m",
                affect: self.affect.into(),
                change: self.change.into(),
            },
        };
        let data = serde_json::to_string(&view)
            .map_err(|_| ProviderError::Config("invalid personality view"))?;
        Ok((template, format!("{instructions}\n\n{GUIDE}"), data))
    }
}
impl ApiModel {
    /// Bind one checked readout to exactly one external planning input.
    /// The local checkpoint digest and raw recurrent state never enter the request.
    pub fn with_personality(
        mut self,
        basis: PersonalityBasis,
        readout: &Readout,
    ) -> Result<Self, ProviderError> {
        if self.scopes.len() != 1
            || self.scopes[0] != basis.scope
            || basis.event.is_empty()
            || !readout
                .affect
                .iter()
                .chain(&readout.change)
                .all(|v| v.is_finite())
        {
            return Err(ProviderError::Scope);
        }
        self.personality = Some(Signal {
            basis,
            affect: readout.affect,
            change: readout.change,
            has_observations: readout.observations != 0,
        });
        Ok(self)
    }
}
