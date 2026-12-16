//! Explicit synthetic decisions for ledger contracts. The fixture never
//! infers an action, a record type or a relationship from the incoming text.
use super::*;
use crate::meaning::{Link, Meaning, Privacy};
use crate::{
    Choice, Context, DecisionPlan, EventKind, Hint, LearnedKind, ModelCall, TokenQuote, TokenUsage,
};
use aionema_life::Scope;
use aionema_memory::knowledge::{Candidate, Kind};
use binding::ModelRef;

pub(crate) fn pin() -> ModelRef {
    ModelRef {
        name: "fixture".into(),
        provider: "synthetic".into(),
        model: "test".into(),
        generation: "one".into(),
    }
}

pub(crate) fn bind(db: &mut Ledger, scope: &Scope, clock: &impl Clock) {
    db.select_room_model(scope, 0, Some(pin()), "owner", clock)
        .unwrap();
}

pub(crate) fn call(pin: &ModelRef) -> ModelCall {
    ModelCall {
        profile: pin.name.clone(),
        provider: pin.provider.clone(),
        requested_model: pin.model.clone(),
        returned_model: None,
        template: "conversation-fixture".into(),
        max_output_tokens: 4,
        temperature: None,
        reasoning_effort: None,
        usage: TokenUsage {
            input: Some(6),
            output: Some(2),
            total: Some(8),
            cached_input: None,
        },
    }
}

pub(crate) fn plan(choice: Choice) -> DecisionPlan {
    DecisionPlan {
        reply_to: Default::default(),
        choice,
        model: Some(call(&pin())),
        meaning: None,
        tool: None,
        topic: None,
        commitments: vec![],
        learning: vec![],
        knowledge: None,
    }
}

pub(crate) struct Planner(pub DecisionPlan, pub Option<personality::PersonalityBasis>);
impl Model for Planner {
    fn personality_basis(&self) -> Option<&personality::PersonalityBasis> {
        self.1.as_ref()
    }
    fn token_quote(&self, _: &Context) -> std::result::Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: 6,
            max_output: 4,
        })
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(self.0.choice.clone())
    }
    fn plan(&mut self, _: &Context) -> std::result::Result<DecisionPlan, String> {
        Ok(std::mem::replace(&mut self.0, plan(Choice::Silence)))
    }
}

pub(crate) fn decide(db: &mut Ledger, id: &str, clock: &impl Clock, mut proposal: DecisionPlan) {
    let state = db.snapshot().unwrap();
    let binding = state.global_model_binding();
    let target = binding
        .target
        .expect("bind the fixture before receiving a message");
    let scope = state.event(id).unwrap().scope.clone();
    let info = state.personality(&scope).unwrap();
    let basis = info
        .binding_sha256
        .map(|digest| personality::PersonalityBasis {
            life: state.birth().life_id,
            scope,
            revision: state.revision(),
            event: id.into(),
            version: info.version,
            binding_sha256: digest,
        });
    proposal.model = Some(call(&target));
    db.decide_with_binding(
        id,
        Some(binding.version),
        clock,
        &mut Planner(proposal, basis),
    )
    .unwrap();
}

pub(crate) fn annotate(db: &mut Ledger, id: &str, clock: &impl Clock, meaning: Meaning) {
    let mut p = plan(Choice::Silence);
    p.meaning = Some(meaning);
    decide(db, id, clock, p);
}

pub(crate) fn hold(db: &mut Ledger, id: &str, clock: &impl Clock, privacy: Privacy) {
    annotate(
        db,
        id,
        clock,
        Meaning {
            privacy,
            ..Meaning::default()
        },
    );
}

pub(crate) fn claim(
    db: &mut Ledger,
    id: &str,
    clock: &impl Clock,
    topic: &str,
    value: &str,
    link: Link,
) {
    let mut p = plan(Choice::Silence);
    p.meaning = Some(Meaning {
        link,
        source: Some(Kind::Claim),
        privacy: Privacy::General,
        ..Meaning::default()
    });
    p.knowledge = Some(Candidate {
        topic: topic.into(),
        content: value.into(),
        quote: db.snapshot().unwrap().event(id).unwrap().text.clone(),
    });
    decide(db, id, clock, p);
}

pub(crate) fn quote(kind: LearnedKind, label: &str, text: &str) -> Hint {
    Hint {
        kind,
        label: label.into(),
        detail: text.into(),
        quote: text.into(),
        claim: None,
    }
}

pub(crate) fn learn(db: &mut Ledger, id: &str, clock: &impl Clock, kind: LearnedKind, label: &str) {
    let state = db.snapshot().unwrap();
    let e = state.event(id).unwrap();
    let mut p = plan(Choice::Silence);
    let mut hint = quote(kind, label, &e.text);
    if kind == LearnedKind::Sticker {
        let EventKind::Message {
            media: Some(asset), ..
        } = &e.kind
        else {
            panic!("missing sticker")
        };
        hint.quote = asset.digest.clone();
        hint.detail = label.into();
    }
    p.learning = vec![hint];
    decide(db, id, clock, p);
}
