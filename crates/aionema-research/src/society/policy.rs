//! Supervised retrieval decisions on synthetic training rooms independent of evaluation.
use aionema_runtime::retrieval::{Controller, Cues, FEATURES};
use aionema_runtime::{
    Choice, Context, EventKind, Model, ModelCall, SourceKind, TokenQuote, TokenUsage,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Serialize)]
struct Example {
    room: &'static str,
    speaker: &'static str,
    cues: Cues,
    retrieve: bool,
}

// The four input bits describe the synthetic envelope. An independent
// retrieval label is a separate field and never part of that envelope.
fn examples() -> [Example; 18] {
    #[derive(PartialEq)]
    enum Flag {
        Addressed,
        Topic,
        Reference,
        Media,
    }
    use Flag::*;
    let row = |room, speaker, flags: &[Flag], retrieve| Example {
        room,
        speaker,
        cues: Cues::from_metadata(
            flags.contains(&Addressed),
            flags.contains(&Topic),
            flags.contains(&Reference),
            flags.contains(&Media),
        ),
        retrieve,
    };
    [
        row("orchard", "Fern", &[Topic, Reference], true),
        row("orchard", "Reed", &[Addressed, Topic], false),
        row("orchard", "Reed", &[Addressed, Reference], true),
        row("orchard", "Fern", &[Addressed, Media], false),
        row("orchard", "Fern", &[], false),
        row("orchard", "Reed", &[Topic], true),
        row("pottery", "Ash", &[Addressed, Topic, Media], true),
        row("pottery", "Finch", &[Media], false),
        row("pottery", "Finch", &[Reference, Media], true),
        row("pottery", "Ash", &[Addressed], false),
        row("pottery", "Ash", &[Addressed, Topic], true),
        row("pottery", "Finch", &[], false),
        row("choir", "Pip", &[Topic], true),
        row("choir", "Elm", &[Addressed, Reference, Media], false),
        row("choir", "Elm", &[Topic, Reference, Media], true),
        row("choir", "Pip", &[], false),
        row("choir", "Pip", &[Addressed, Reference], true),
        row("choir", "Elm", &[Topic, Media], false),
    ]
}

#[derive(Serialize)]
pub struct Training {
    pub feature_names: [&'static str; 5],
    pub samples: usize,
    pub rooms: [&'static str; 3],
    pub correctly_classified: usize,
    pub policy: Controller,
}
/// Logistic regression with an L2 penalty. No user messages or evaluation outcomes enter training.
pub fn fit() -> Training {
    let rows = examples();
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(FEATURES, &rows)).expect("fixed training rows"))
    );
    let mut weights = [0.0f64; 5];
    for _ in 0..250 {
        let mut gradient = [0.0; 5];
        for row in &rows {
            let x = row.cues.0.map(f64::from);
            let logit = weights.iter().zip(x).map(|(w, v)| w * v).sum::<f64>();
            let difference = 1.0 / (1.0 + (-logit).exp()) - f64::from(u8::from(row.retrieve));
            for (g, x) in gradient.iter_mut().zip(x) {
                *g += difference * x;
            }
        }
        for (i, w) in weights.iter_mut().enumerate() {
            let penalty = if i == 0 { 0.0 } else { 0.015 * *w };
            *w -= 0.5 * (gradient[i] / rows.len() as f64 + penalty);
        }
    }
    let policy = Controller::Linear {
        weights: weights.map(|n| (n * 100.0).round() as i16),
        training_sha256: fingerprint,
    };
    let correct = rows
        .iter()
        .filter(|r| policy.retrieve(r.cues) == r.retrieve)
        .count();
    Training {
        feature_names: FEATURES,
        samples: rows.len(),
        rooms: ["orchard", "pottery", "choir"],
        correctly_classified: correct,
        policy,
    }
}

/// Only the scenario is scripted. No expected answer or source id is
/// supplied separately from the authorized turn context.
#[derive(Clone, Copy, Default)]
pub(super) enum Scenario {
    #[default]
    Courtesy,
    Request,
    Handover,
}

#[derive(Default)]
pub(super) struct Witness {
    pub scenario: Scenario,
    pub private_seen: usize,
    pub calls: usize,
    pub tokens: u64,
}
impl Witness {
    pub(super) fn pin() -> aionema_runtime::store::binding::ModelRef {
        aionema_runtime::store::binding::ModelRef {
            name: "offline".into(),
            provider: "synthetic".into(),
            model: "scoped-reader-v2".into(),
            generation: "society-v2".into(),
        }
    }

    fn choice(&self, input: &Context) -> Choice {
        match self.scenario {
            Scenario::Courtesy => return Choice::Silence,
            Scenario::Handover => return Choice::Reply(input.question.text.clone()),
            Scenario::Request => {}
        }
        if let Some(fact) = &input.fact {
            return Choice::Reply(if fact.source == SourceKind::ThirdPartyClaim {
                format!("One unverified account says {}", fact.value)
            } else {
                fact.value.clone()
            });
        }
        if let EventKind::Message {
            reply_to: Some(link),
            ..
        } = &input.question.kind
        {
            // A peer report is a delivered message, never an inferred definition.
            if let Some(line) = input
                .chat
                .as_ref()
                .and_then(|chat| chat.referenced.as_ref())
                .filter(|line| {
                    !link.to_subject
                        && !line.from_subject
                        && link.event.as_ref() == Some(&line.event)
                        && line.scope == input.question.scope
                        && !line.quote_unavailable
                })
            {
                return Choice::Reply(line.text.clone());
            }
            return Choice::Silence;
        }
        Choice::Silence
    }
}
impl Model for Witness {
    fn token_quote(&self, ctx: &Context) -> Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: serde_json::to_vec(ctx).map_err(|e| e.to_string())?.len() as u64,
            max_output: 256,
        })
    }
    fn decide(&mut self, ctx: &Context) -> Result<Choice, String> {
        Ok(self.choice(ctx))
    }
    fn decide_with_metadata(
        &mut self,
        ctx: &Context,
    ) -> Result<(Choice, Option<ModelCall>), String> {
        let wire = serde_json::to_string(ctx).map_err(|e| e.to_string())?;
        self.private_seen += usize::from(wire.contains(super::CANARY));
        self.calls += 1;
        let choice = self.choice(ctx);
        let input = wire.len() as u64;
        let output = serde_json::to_vec(&choice)
            .map_err(|e| e.to_string())?
            .len() as u64;
        if output > 256 {
            return Err("reference model output exceeded its reservation".into());
        }
        self.tokens += input + output;
        let pin = Self::pin();
        Ok((
            choice,
            Some(ModelCall {
                profile: pin.name,
                provider: pin.provider,
                requested_model: pin.model.clone(),
                returned_model: Some(pin.model),
                template: "society-v2".into(),
                max_output_tokens: 256,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage {
                    input: Some(input),
                    output: Some(output),
                    total: Some(input + output),
                    cached_input: None,
                },
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn examples_cover_every_metadata_bit_without_encoding_the_label() {
        let rows = examples();
        for bit in 1..FEATURES.len() {
            for value in [0, 1] {
                assert!(rows.iter().any(|row| row.cues.0[bit] == value));
            }
        }
        assert!(rows.iter().any(|a| {
            rows.iter()
                .any(|b| a.cues == b.cues && a.retrieve != b.retrieve)
        }));
    }
}
