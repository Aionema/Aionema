//! Native event ingestion, evidence assembly and the boundary around simulated actions.

mod dialogue;
mod event;
pub mod meaning;
pub mod social;
pub use aionema_memory::learning::{
    Basis as LearningBasis, Hint, Kind as LearnedKind, Learned, MediaPresentation, MediaRef,
};
#[cfg(feature = "ethos5m")]
pub mod ethos;
pub mod provider;
pub mod retrieval;
pub mod store;
pub use aionema_memory::SourceKind;
pub use event::*;

use aionema_life::character::{Appraisal, Character, TraitView};
use aionema_life::motivation::Motivation;
use aionema_life::{Birth, BirthProfile, Scope};
use aionema_memory::{Fact, Memory, MemoryError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid birth: {0}")]
    Birth(&'static str),
    #[error("unsupported event version {0}")]
    Version(u16),
    #[error("an event requires an identifier, a speaker and valid content")]
    InvalidEvent,
    #[error("this scope has no current observation grant")]
    Scope,
    #[error("an event identifier was reused with different content")]
    Conflict,
    #[error("host time moved backwards")]
    Clock,
    #[error(transparent)]
    Memory(#[from] MemoryError),
    #[error("invalid appraisal: {0}")]
    Appraisal(&'static str),
    #[error("model failed: {0}")]
    Model(String),
    #[error(transparent)]
    Encoding(#[from] serde_json::Error),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Queued {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    burst: Option<store::participation::Burst>,
    #[serde(default)]
    binding_version: i64,
    #[serde(default)]
    guidance_revision: [i64; 2],
    #[serde(default, skip_serializing_if = "is_zero_version")]
    learning_version: i64,
    #[serde(default, skip_serializing_if = "is_zero_version")]
    room_generation: i64,
    #[serde(default, skip_serializing_if = "is_zero_version")]
    personality_version: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    personality_sources: Vec<String>,
    /// Ordered storage dependencies followed by the invoking command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plugin_sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recalled_answers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recall_proofs: Vec<String>,
    /// Original direction matters when a historical answer loses its sources.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plugin_history: Vec<LineRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plugin_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hook_generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    visual_basis: Option<VisualBasis>,
    #[serde(default)]
    expected_chat: Option<Vec<(String, u64)>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_language: Vec<Learned>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_topic: Option<TopicView>,
    #[serde(default)]
    expected_evidence: Option<Vec<String>>,
    #[serde(default)]
    decision_cursor: usize,
    #[serde(default)]
    related: Vec<String>,
    #[serde(default)]
    deadline: Option<i64>,
    #[serde(default)]
    dispositions: Vec<TraitView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    knowledge: Vec<social::Use>,
    action: Action,
    evidence: Vec<String>,
}

fn is_zero_version(version: &i64) -> bool {
    *version == 0
}

/// Single-subject actor. Operators can inspect its ledger. Models receive only a Context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    birth: Birth,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    room_options: Vec<store::options::Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_binding: Option<store::binding::ModelBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    learner: Option<store::chat_roles::Replyer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    personality: Option<store::personality::Control>,
    // Inert archive references. They never authorize observation, model use or delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    continuation: Option<store::personality::continuation::Pending>,
    #[serde(default = "social::legacy")]
    social: social::Social,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grants: Option<Vec<aionema_life::Grant>>,
    gate: Gate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    persona: Option<(String, aionema_life::persona::Persona)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<store::persona::Control>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompts: Option<store::prompts::Saved>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retrieval: Option<retrieval::Controller>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retrieval_schema: Option<u8>,
    memory: Memory,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    extracts: Vec<aionema_memory::reflection::IndexEntry>,
    #[serde(default)]
    library: aionema_memory::learning::Library,
    #[serde(default)]
    character: Character,
    #[serde(default)]
    motivation: Motivation,
    events: BTreeMap<String, Event>,
    pending: BTreeSet<String>,
    outbox: BTreeMap<String, Queued>,
    trace: Vec<Trace>,
}

struct PlannedTurn {
    context: Context,
    decision: DecisionPlan,
    input_bytes: usize,
}

impl Subject {
    /// Start with empty native storage and append the birth record.
    pub fn born(profile: BirthProfile, clock: &impl Clock, gate: Gate) -> Result<Self, Error> {
        Ok(Self {
            grants: None,
            room_options: vec![],
            model_binding: None,
            learner: None,
            personality: None,
            continuation: None,
            social: social::Social::default(),
            persona: None,
            profile: None,
            prompts: None,
            birth: Birth::register(profile, clock.now()).map_err(Error::Birth)?,
            gate,
            retrieval: None,
            retrieval_schema: None,
            memory: Memory::default(),
            extracts: vec![],
            library: Default::default(),
            character: Character::default(),
            motivation: Motivation::default(),
            events: BTreeMap::new(),
            pending: BTreeSet::new(),
            outbox: BTreeMap::new(),
            trace: Vec::new(),
        })
    }

    pub fn birth(&self) -> &Birth {
        &self.birth
    }
    pub fn event(&self, id: &str) -> Option<&Event> {
        self.events.get(id)
    }
    pub fn memory(&self) -> &Memory {
        &self.memory
    }
    pub fn character(&self) -> &Character {
        &self.character
    }

    fn appraise(&mut self, proposal: Appraisal, at: i64) -> Result<(), Error> {
        let valid=self.event(&proposal.evidence).is_some_and(|e| {
            e.scope==proposal.scope && matches!(&e.kind, EventKind::Statement {key,source,..}
                if *source != SourceKind::ThirdPartyClaim && self.memory.as_of(&e.scope,key,at,at).is_some_and(|f| f.event==e.id))
        });
        if !valid || self.grant(&proposal.scope).is_none() {
            return Err(Error::Appraisal("expected current, authorized evidence"));
        }
        self.character.appraise(proposal).map_err(Error::Appraisal)
    }

    pub fn trace(&self) -> &[Trace] {
        &self.trace
    }

    fn grant(&self, scope: &Scope) -> Option<&aionema_life::Grant> {
        self.grants().iter().find(|g| g.scope == *scope)
    }

    pub fn grants(&self) -> &[aionema_life::Grant] {
        self.grants.as_deref().unwrap_or(&self.birth.profile.grants)
    }

    fn check_time(&self, at: i64) -> Result<(), Error> {
        if at < self.trace.last().map_or(self.birth.at, |t| t.at) {
            return Err(Error::Clock);
        }
        Ok(())
    }

    fn log(&mut self, at: i64, id: &str, stage: Stage, evidence: Vec<String>) {
        self.social_receipt(at, id, &stage);
        let disabled_learning = if stage == Stage::Observed {
            self.event(id)
                .filter(|e| matches!(e.kind, EventKind::Message { .. }))
                .map(|event| {
                    let settings = self.library.settings();
                    let paused = self.learning_paused(&event.scope);
                    [
                        LearnedKind::Expression,
                        LearnedKind::Jargon,
                        LearnedKind::Sticker,
                        LearnedKind::Person,
                        LearnedKind::Memory,
                    ]
                    .into_iter()
                    .filter(|kind| paused || !settings.category(*kind).learn)
                    .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.trace.push(Trace {
            target: Default::default(),
            reviewed: false,
            cancelled_review: None,
            preference: None,
            preference_sources: Vec::new(),
            observation_offset_minutes: None,
            observed_group_mode: None,
            sampling: None,
            meaning: None,
            filters: None,
            learner: None,
            observed_learner: (stage == Stage::Observed)
                .then(|| {
                    self.learner
                        .as_ref()
                        .filter(|role| !role.invalidated && role.target.is_some())
                        .map(|r| r.version)
                })
                .flatten(),
            plugin_image: None,
            offered_topics: None,
            commitments: None,
            commitment_slot: None,
            topic: None,
            disabled_learning,
            retired_catalog_source: false,
            receive_only: stage == Stage::Observed
                && self.event(id).is_some_and(|e| {
                    matches!(e.kind, EventKind::Message { .. })
                        && self.grant(&e.scope).is_none_or(|g| !g.can_send)
                }),
            participation_revision: 0,
            initiative_revision: 0,
            follow_up_seconds: None,
            reconciled: false,
            context_evidence_count: None,
            reply_evidence: Vec::new(),
            picture_evidence: Vec::new(),
            outdated_picture: false,
            catalog_inputs: vec![],
            outdated_catalog: false,
            personality_version: if stage == Stage::Observed {
                self.event(id)
                    .and_then(|event| self.observed_generation(event, at))
            } else {
                None
            },
            at,
            event: id.to_owned(),
            stage,
            evidence,
        });
    }

    /// The adapter authenticates platform, account and speaker before delivery.
    /// Identical redelivery is a no-op. A reused ID with different content is rejected.
    pub fn observe(&mut self, event: Event, clock: &impl Clock) -> Result<bool, Error> {
        self.ingest(event, clock, true)
    }

    fn ingest(&mut self, event: Event, clock: &impl Clock, nominate: bool) -> Result<bool, Error> {
        let at = clock.now();
        self.check_time(at)?;
        if event.version != EVENT_VERSION {
            return Err(Error::Version(event.version));
        }
        if self.grant(&event.scope).is_none() {
            return Err(Error::Scope);
        }
        if let Some(old) = self.events.get(&event.id) {
            return if *old == event {
                Ok(false)
            } else {
                Err(Error::Conflict)
            };
        }
        let empty_ref = match &event.kind {
            EventKind::Initiative { .. }
            | EventKind::ResearchRevision { .. }
            | EventKind::Inherited { .. }
            | EventKind::Continued { .. } => {
                return Err(Error::InvalidEvent);
            }
            EventKind::Statement { key, .. } => key.trim().is_empty(),
            EventKind::Question { key, .. } => key.as_ref().is_some_and(|s| s.trim().is_empty()),
            EventKind::Answer { question }
            | EventKind::FollowUp { question }
            | EventKind::Withdraw { question } => question.trim().is_empty(),
            EventKind::Chat => false,
            EventKind::Message {
                display,
                interaction,
                ..
            } => display.trim().is_empty() || interaction.as_ref().is_some_and(|v| !v.valid()),
        };
        if event.id.trim().is_empty()
            || event.speaker.trim().is_empty()
            || (event.text.trim().is_empty()
                && !matches!(
                    event.kind,
                    EventKind::Message { media: Some(_), .. }
                        | EventKind::Message {
                            interaction: Some(_),
                            ..
                        }
                ))
            || empty_ref
        {
            return Err(Error::InvalidEvent);
        }

        if let EventKind::Withdraw { question } = &event.kind {
            if !self.event(question).is_some_and(|target| {
                target.scope == event.scope
                    && target.speaker == event.speaker
                    && matches!(
                        target.kind,
                        EventKind::Question { .. }
                            | EventKind::Chat
                            | EventKind::FollowUp { .. }
                            | EventKind::Message { .. }
                    )
            }) {
                return Err(Error::InvalidEvent);
            }
        }
        let id = event.id.clone();
        let mut nomination = match &event.kind {
            EventKind::Message { .. }
            | EventKind::Question { .. }
            | EventKind::Chat
            | EventKind::FollowUp { .. } => self
                .admission_failure(&event)
                .map(|stage| (stage, vec![id.clone()])),
            _ => None,
        };
        let nominate = nominate && nomination.is_none();
        match &event.kind {
            EventKind::Withdraw { question } => {
                self.withdraw_learning(&event.scope, question);
                self.extracts
                    .retain(|v| v.scope != event.scope || !v.depends_on(question));
            }
            EventKind::Message { deadline, .. } if nominate => {
                // Admission schedules a planner opportunity. Neither message
                // wording nor a platform mention is a participation decision.
                let stage = if at >= *deadline {
                    Stage::Expired
                } else {
                    self.pending.insert(id.clone());
                    Stage::Nominated
                };
                nomination = Some((stage, vec![id.clone()]));
            }
            EventKind::Statement {
                key,
                replaces,
                source,
            } => {
                self.memory.record(
                    Fact {
                        scope: event.scope.clone(),
                        key: key.clone(),
                        value: event.text.clone(),
                        event: id.clone(),
                        speaker: event.speaker.clone(),
                        source: *source,
                        valid_from: event.platform_time,
                        recorded_at: at,
                        version: 0,
                    },
                    replaces.as_deref(),
                )?;
                if let Some(id) = replaces {
                    self.extracts
                        .retain(|v| v.scope != event.scope || !v.depends_on(id));
                    self.character.withdraw(&event.scope, id);
                    self.motivation.withdraw(&event.scope, id);
                }
            }
            EventKind::Question {
                key,
                addressed,
                deadline,
            } if nominate => {
                let fact = match self.gate {
                    Gate::MentionsOnly => None,
                    Gate::Relevant => key
                        .as_ref()
                        .and_then(|k| self.memory.as_of(&event.scope, k, at, at)),
                };
                let mut evidence = vec![id.clone()];
                evidence.extend(fact.map(|f| f.event.clone()));
                let stage = if at >= *deadline {
                    Stage::Expired
                } else if *addressed || fact.is_some() {
                    self.pending.insert(id.clone());
                    Stage::Nominated
                } else {
                    Stage::Gated
                };
                nomination = Some((stage, evidence));
            }
            _ => {}
        }
        self.social_observe(&event, at);
        self.events.insert(id.clone(), event);
        self.log(at, &id, Stage::Observed, vec![id.clone()]);
        if let Some((stage, evidence)) = nomination {
            self.log(at, &id, stage, evidence);
        }
        Ok(true)
    }

    fn context(&self, id: &str, at: i64) -> Context {
        let question = &self.events[id];
        if let EventKind::Initiative { anchor, reason, .. } = &question.kind {
            return self.initiative_context(question, anchor, *reason);
        }
        let key = match &question.kind {
            EventKind::Question { key, .. } => key.as_ref(),
            _ => None,
        };
        let lookup = self.retrieve_for(question)
            && (!matches!(question.kind, EventKind::Message { .. })
                || store::personality::ordinary_message(question)
                    && self.external_profile(&question.scope).is_some()
                    && !self.social.holds.contains_key(id));
        let fact = key
            .filter(|_| lookup)
            .and_then(|k| self.memory.as_of(&question.scope, k, at, at))
            .cloned();
        let dispositions = key
            .map(|key| self.character.about(&question.scope, key))
            .unwrap_or_default();
        let transcript = matches!(question.kind, EventKind::Message { .. })
            .then(|| dialogue::Transcript::new(self, &question.scope, Some(id)));
        let permits_item = |item: &Learned| {
            // Ordinary memory is admitted once by the versioned recall policy.
            // Neither the legacy catalog nor consolidated copies bypass it.
            if transcript.is_some() && item.kind == LearnedKind::Memory {
                return false;
            }
            transcript
                .as_ref()
                .is_none_or(|view| view.permits_item(item, question))
        };
        let chat = transcript.as_ref().map(|view| {
            let EventKind::Message { reply_to, .. } = &question.kind else {
                unreachable!()
            };
            let (history, referenced, thread, topic) =
                view.turn_context(question, reply_to.as_ref());
            let learned = if !lookup {
                Vec::new()
            } else {
                self.library.recall_where(
                    &question.scope,
                    &question.speaker,
                    &question.text,
                    &permits_item,
                )
            };
            let observed = self
                .trace
                .iter()
                .rev()
                .find(|row| row.event == id && row.stage == Stage::Observed);
            ChatView {
                required_retry: false,
                instructions: self.prompt_text(),
                aliases: self.aliases().to_vec(),
                group_mode: observed.and_then(|r| r.observed_group_mode),
                observed_at_ms: observed.map(|r| r.at),
                offset_minutes: observed.and_then(|r| r.observation_offset_minutes),
                subject_name: self.birth.profile.name.clone(),
                room_prompt: self.room_prompt(question),
                tools: vec![],
                tool_result: None,
                recall: None,
                commitments: self.commitment_context(question, view),
                topic,
                follow_up_seconds: observed.and_then(|row| row.follow_up_seconds),
                thread,
                pictures: Vec::new(),
                plugin_hints: Vec::new(),
                recall_target: None,
                referenced,
                history,
                learned,
            }
        });
        let consolidated = if lookup {
            self.matching_extracts(&question.scope, &question.text, permits_item)
        } else {
            Vec::new()
        };
        let mut question = question.clone();
        if chat.as_ref().is_some_and(|view| view.referenced.is_none()) {
            if let EventKind::Message { reply_to, .. } = &mut question.kind {
                *reply_to = None;
            }
        }
        Context {
            persona: self.persona_for(&question),
            knowledge: Vec::new(),
            consolidated,
            chat,
            related: self.group_following(&question),
            dispositions,
            question,
            fact,
        }
    }

    fn closed(&self, id: &str, at: i64) -> Option<(Stage, Vec<String>)> {
        let event = &self.events[id];
        if let Some(stage) = self.admission_failure(event) {
            return Some((stage, vec![id.into()]));
        }
        if let Some(retraction) = self.events.values().find(|e| {
            e.scope == event.scope
                && matches!(&e.kind,EventKind::Withdraw{question} if question==id)
        }) {
            return Some((Stage::Withdrawn, vec![id.into(), retraction.id.clone()]));
        }
        if let Some(answer) = self.events.values().find(|e| {
            e.scope == event.scope
                && matches!(&e.kind, EventKind::Answer { question } if question == id)
        }) {
            return Some((Stage::Answered, vec![id.to_owned(), answer.id.clone()]));
        }
        if matches!(event.kind, EventKind::Question { deadline, .. }|EventKind::Message{deadline,..}|EventKind::Initiative{deadline,..} if at >= deadline)
        {
            return Some((Stage::Expired, vec![id.to_owned()]));
        }
        None
    }

    pub fn decide(
        &mut self,
        id: &str,
        clock: &impl Clock,
        model: &mut impl Model,
    ) -> Result<(), Error> {
        let started = clock.now();
        self.check_time(started)?;
        if !self.pending.contains(id) {
            return Ok(());
        }
        // Only a live ledger can attest an enabled personality's revision.
        if model.personality_basis().is_some()
            || self.event(id).is_some_and(|e| {
                matches!(e.kind, EventKind::Initiative { .. })
                    || (store::personality::ordinary_message(e)
                        && self.personality_enabled(&e.scope))
            })
        {
            return Err(Error::Scope);
        }
        let turn = self.prepare_turn(id, started, model, |_| Ok(()))?;
        let finished = if turn.is_some() { clock.now() } else { started };
        if finished < started {
            return Err(Error::Clock);
        }
        self.finish_turn(id, finished, turn).map(|_| ())
    }

    fn prepare_turn(
        &self,
        id: &str,
        at: i64,
        model: &mut impl Model,
        prepare: impl FnOnce(&mut Context) -> Result<(), Error>,
    ) -> Result<Option<PlannedTurn>, Error> {
        if self.closed(id, at).is_some() {
            return Ok(None);
        }
        let mut context = self.context(id, at);
        prepare(&mut context)?;
        let input_bytes = serde_json::to_vec(&context)?.len() + context.recall_bytes();
        let decision = if let Some(reply) = self.control_feedback(id) {
            DecisionPlan {
                reply_to: Default::default(),
                meaning: None,
                tool: None,
                commitments: vec![],
                topic: None,
                choice: Choice::Reply(reply.into()),
                model: None,
                learning: vec![],
                knowledge: None,
            }
        } else {
            model.plan(&context).map_err(Error::Model)?
        };
        self.check_model_call(&context.question, &decision)?;
        self.validate_plan(&decision, &context)?;
        Ok(Some(PlannedTurn {
            context,
            decision,
            input_bytes,
        }))
    }

    fn finish_turn(
        &mut self,
        id: &str,
        at: i64,
        turn: Option<PlannedTurn>,
    ) -> Result<Vec<CommitmentChange>, Error> {
        self.pending.remove(id);
        if let Some((stage, evidence)) = self.closed(id, at) {
            self.log(at, id, stage, evidence);
            return Ok(vec![]);
        }
        let turn = turn.ok_or(Error::InvalidEvent)?;
        if turn.decision.tool.is_some() {
            return Err(Error::Model("unresolved tool request".into()));
        }
        let evidence = turn.context.evidence();
        if !turn.context.matches_base(self.context(id, at)) {
            self.log(at, id, Stage::EvidenceChanged, evidence);
            return Ok(vec![]);
        }
        Ok(self.record_choice(id, at, turn.context, turn.decision, turn.input_bytes, None))
    }

    fn record_interpretation(
        &mut self,
        context: &Context,
        meaning: Option<meaning::Meaning>,
        learning: &[Hint],
        at: i64,
    ) -> Option<store::persona::Proposal> {
        if let Some(row) = self
            .trace
            .iter_mut()
            .rev()
            .find(|row| row.event == context.question.id && row.stage == Stage::Observed)
        {
            row.reviewed = true;
        }
        let mut interpretation = meaning.and_then(|m| m.checked(&context.question));
        // A targeted personal correction updates only that claim. It
        // cannot supersede every other fact in the quoted turn.
        if learning.iter().any(|hint| {
            hint.kind == LearnedKind::Person && hint.claim.as_ref().is_some_and(|c| c.correction)
        }) {
            if let Some(m) = interpretation
                .as_mut()
                .filter(|v| v.link == meaning::Link::Correction)
            {
                m.link = meaning::Link::Unknown;
                m.privacy = meaning::Privacy::Scoped;
            }
        }
        let preference = interpretation.as_mut().and_then(|v| v.preference.take());
        self.social_interpret(&context.question, interpretation, at);
        preference
    }

    fn learn_input(
        &mut self,
        context: &Context,
        learning: &[Hint],
        at: i64,
    ) -> Option<store::learner::Audit> {
        if self
            .learner
            .as_ref()
            .is_some_and(|role| role.target.is_some())
        {
            self.prepare_learning(context, None)
        } else {
            let before = self.library.versions().count();
            self.apply_hints(&context.question, learning, at);
            if self.library.versions().count() != before {
                self.prepare_learning(context, Some(before))
            } else {
                None
            }
        }
    }

    fn record_choice(
        &mut self,
        id: &str,
        at: i64,
        context: Context,
        decision: DecisionPlan,
        input_bytes: usize,
        deadline: Option<i64>,
    ) -> Vec<CommitmentChange> {
        let DecisionPlan {
            reply_to,
            tool: _,
            meaning,
            mut commitments,
            topic,
            choice,
            model: model_call,
            learning,
            knowledge,
        } = decision;
        let media = self.chosen_media(&choice, &context);
        let personal = context
            .chat
            .as_ref()
            .is_some_and(|v| v.recall_target.is_some());
        let assessed = model_call.is_some()
            && store::personality::ordinary_message(&context.question)
            && self.external_profile(&context.question.scope).is_some();
        let preference = if assessed {
            self.record_interpretation(&context, meaning, &learning, at)
        } else {
            None
        };
        let permitted = assessed
            && !personal
            && context.knowledge.is_empty()
            && self.hint_permitted(&context.question);
        let mut learner = None;
        let catalog_start = self.library.versions().count();
        if permitted {
            learner = self.learn_input(&context, &learning, at);
            self.save_candidate(&context.question, knowledge);
            if let Some(proposal) = preference {
                self.propose_preference(&context.question, proposal);
            }
        } else {
            commitments.clear();
        }
        // The reply may cite the exact record this use reinforces. Publishing
        // the revision before handoff would retire its own recall proof.
        let pending_language = if choice.message().is_some() {
            self.library.defer_language_revisions(catalog_start)
        } else {
            Vec::new()
        };
        let personality_sources = self.personality_sources(&context.question);
        let mut evidence = context.evidence();
        let context_evidence_count = (!personality_sources.is_empty()).then_some(evidence.len());
        let reply_evidence = context.reply_evidence();
        let catalog_inputs = context
            .chat
            .iter()
            .flat_map(|chat| &chat.learned)
            .chain(&context.consolidated)
            .map(|item| item.id.clone())
            .chain(context.fact.iter().map(|fact| format!("fact:{}", fact.key)))
            .collect();
        if !personality_sources.is_empty() {
            let known: BTreeSet<_> = evidence.iter().cloned().collect();
            evidence.extend(
                personality_sources
                    .iter()
                    .filter(|id| !known.contains(*id))
                    .cloned(),
            );
        }
        let (expected_chat, expected_evidence) = if context.chat.is_some() {
            let mut fresh = self.context(id, at);
            fresh.related = context.related.clone();
            (
                fresh.chat.as_ref().map(|c| {
                    c.learned
                        .iter()
                        .map(|k| (k.id.clone(), k.version))
                        .collect()
                }),
                Some(fresh.evidence()),
            )
        } else {
            (None, None)
        };
        if let Some(text) = choice.message() {
            self.outbox.insert(
                id.to_owned(),
                Queued {
                    burst: None,
                    binding_version: self.model_version(&context.question.scope),
                    guidance_revision: self.guidance_revision(),
                    learning_version: self.learning_version(),
                    room_generation: self.room_generation(&context.question.scope),
                    personality_version: self.personality_version(&context.question.scope),
                    personality_sources,
                    plugin_sources: Vec::new(),
                    recalled_answers: vec![],
                    recall_proofs: vec![],
                    plugin_history: Vec::new(),
                    plugin_id: None,
                    hook_generation: None,
                    visual_basis: None,
                    knowledge: context.knowledge.iter().map(|s| s.permit.clone()).collect(),
                    expected_chat,
                    pending_language,
                    expected_topic: context.chat.as_ref().and_then(|chat| chat.topic.clone()),
                    expected_evidence,
                    decision_cursor: self.trace.len(),
                    action: Action {
                        reply_to: reply_to.clone(),
                        media,
                        life_id: self.birth.life_id,
                        question: id.into(),
                        scope: context.question.scope,
                        text: text.into(),
                    },
                    dispositions: context.dispositions,
                    related: context.related.into_iter().map(|e| e.id).collect(),
                    evidence: evidence.clone(),
                    deadline,
                },
            );
        }
        self.log(
            at,
            id,
            Stage::Decision {
                choice,
                input_bytes,
                model_call: model_call.map(Box::new),
            },
            evidence,
        );
        if let Some(row) = self.trace.last_mut() {
            row.learner = learner;
            if topic.is_some() {
                row.offered_topics = context.chat.and_then(|chat| chat.topic);
            }
            row.target = reply_to;
            row.topic = topic;
            row.context_evidence_count = context_evidence_count;
            row.reply_evidence = reply_evidence;
            row.catalog_inputs = catalog_inputs;
            row.preference_sources = context
                .persona
                .map(|p| p.preference_sources)
                .unwrap_or_default();
        }
        commitments
    }

    fn commit_delivered_language(&mut self, id: &str, rows: Vec<Learned>, at: i64) {
        if rows.is_empty() {
            return;
        }
        let Some(event) = self.events.get(id).filter(|e| self.hint_permitted(e)) else {
            return;
        };
        if let Some(obs) = Self::hint_observation(event, at) {
            self.library.commit_language_revisions(&obs, rows);
        }
    }

    fn block_delivery(&self, queued: &Queued, at: i64) -> Option<(Stage, Vec<String>)> {
        let id = &queued.action.question;
        let decision = self
            .trace
            .iter()
            .rev()
            .find(|row| row.event == *id && matches!(row.stage, Stage::Decision { .. }));
        if decision.is_some_and(|row| row.outdated() || !self.preference_dependencies_current(row))
        {
            return Some((Stage::EvidenceChanged, queued.evidence.clone()));
        }
        if !store::plugins::sources_valid(self, queued) {
            return Some((Stage::SendDenied, queued.evidence.clone()));
        }
        if self.event(id).is_none()
            || self.model_version(&queued.action.scope) != queued.binding_version
            || self.guidance_revision() != queued.guidance_revision
            || self.learning_version() != queued.learning_version
            || (self.event(id).is_some_and(store::personality::model_turn)
                && self.room_generation(&queued.action.scope) != queued.room_generation)
            || self.personality_version(&queued.action.scope) != queued.personality_version
            || (!cfg!(feature = "ethos5m") && !queued.personality_sources.is_empty())
            || self
                .event(id)
                .is_some_and(|event| self.personality_sources(event) != queued.personality_sources)
        {
            return Some((Stage::EvidenceChanged, queued.evidence.clone()));
        }
        if let Some(closed) = self.closed(id, at) {
            return Some(closed);
        }
        if !self.grant(&queued.action.scope).is_some_and(|g| g.can_send) {
            return Some((Stage::SendDenied, queued.evidence.clone()));
        }
        if queued.deadline.is_some_and(|end| at >= end) {
            return Some((Stage::Expired, queued.evidence.clone()));
        }
        if queued.deadline.is_some() {
            for event in self
                .trace
                .iter()
                .skip(queued.decision_cursor)
                .filter(|t| t.stage == Stage::Observed)
                .filter_map(|t| self.event(&t.event))
            {
                if event.scope != queued.action.scope {
                    continue;
                }
                let refers =
                    |target: &str| target == id || queued.related.iter().any(|e| e == target);
                let stage = match &event.kind {
                    EventKind::Answer { question } if refers(question) => Stage::Answered,
                    EventKind::Withdraw { question } if refers(question) => Stage::Withdrawn,
                    EventKind::FollowUp { question } if refers(question) => Stage::EvidenceChanged,
                    EventKind::Question { .. } if event.scope.topic.is_some() => {
                        Stage::EvidenceChanged
                    }
                    _ => continue,
                };
                return Some((stage, vec![id.clone(), event.id.clone()]));
            }
        }
        let mut context = self.context(id, at);
        if decision.is_none_or(|row| row.target != queued.action.reply_to)
            || !self.target_current(&context, &queued.action.reply_to)
        {
            return Some((Stage::EvidenceChanged, queued.evidence.clone()));
        }
        if store::personality::ordinary_message(&context.question)
            && context.related.iter().map(|e| &e.id).ne(&queued.related)
        {
            return Some((Stage::EvidenceChanged, queued.evidence.clone()));
        }
        context.related = queued
            .related
            .iter()
            .filter_map(|id| self.event(id).cloned())
            .collect();
        let current = context.evidence();
        (current.as_slice()
            != queued
                .expected_evidence
                .as_deref()
                .unwrap_or(&queued.evidence)
            || decision.is_some_and(|row| {
                let mut expected = context.reply_evidence();
                for answer in &queued.recalled_answers {
                    if !expected.contains(answer) {
                        expected.push(answer.clone());
                    }
                }
                store::plugins::append_answers(&mut expected, &queued.plugin_history);
                row.reply_evidence != expected
            })
            || queued.expected_topic.as_ref()
                != context.chat.as_ref().and_then(|c| c.topic.as_ref())
            || queued.knowledge.first().is_some_and(|first| {
                if first.is_cross_chat_read() {
                    return !self.member_read_current(&context.question, &queued.knowledge, at);
                }
                self.consider_knowledge(&context.question, at, first.purpose)
                    .iter()
                    .filter(|s| s.permit.decision.permits())
                    .map(|s| &s.permit)
                    .ne(&queued.knowledge)
            })
            || context.dispositions != queued.dispositions
            || queued.expected_chat.as_ref().is_some_and(|expected| {
                context.chat.as_ref().is_none_or(|c| {
                    c.learned
                        .iter()
                        .map(|k| (&k.id, k.version))
                        .ne(expected.iter().map(|(id, v)| (id, *v)))
                })
            }))
        .then_some((Stage::EvidenceChanged, current))
    }

    fn cancel_work(&mut self, at: i64) {
        for id in std::mem::take(&mut self.pending) {
            self.log(at, &id, Stage::Cancelled, vec![id.clone()]);
        }
        for (id, queued) in std::mem::take(&mut self.outbox) {
            self.log(at, &id, Stage::Cancelled, queued.evidence);
        }
    }

    pub fn dispatch(
        &mut self,
        id: &str,
        clock: &impl Clock,
        sender: &mut impl SimulatedSender,
    ) -> Result<(), Error> {
        let at = clock.now();
        self.check_time(at)?;
        let Some(queued) = self.outbox.remove(id) else {
            return Ok(());
        };
        let (stage, evidence) = self
            .block_delivery(&queued, at)
            .unwrap_or_else(|| (Stage::Receipt(sender.send(&queued.action)), queued.evidence));
        if matches!(stage, Stage::Receipt(Receipt::Delivered(_))) {
            self.commit_delivered_language(id, queued.pending_language, at);
        }
        self.log(at, id, stage, evidence);
        Ok(())
    }
}
