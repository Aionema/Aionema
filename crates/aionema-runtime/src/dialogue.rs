mod thread;
pub(crate) use thread::Transcript;

use super::*;
use aionema_memory::learning::{Basis, Observation, PersonalQuery};

impl Subject {
    /// A wake has no new author, source text or learning proposals. Show the
    /// deferred exchange for follow-ups, recent visible lines for openings.
    pub(super) fn initiative_context(
        &self,
        event: &Event,
        anchor: &str,
        reason: InitiativeKind,
    ) -> Context {
        let view = Transcript::new(self, &event.scope, Some(&event.id));
        let link = (reason != InitiativeKind::Opening).then(|| ReplyRef {
            event: Some(anchor.to_owned()),
            platform_message: String::new(),
            to_subject: false,
        });
        let (mut history, referenced, mut thread) = view.context(link.as_ref());
        let commitments = self.commitment_context(event, &view);
        if reason == InitiativeKind::Commitment {
            // A timer addresses one commitment. A shared thread root does
            // not make later side conversations part of this check-in.
            let previous = history.len();
            history.retain(|line| {
                !line.from_subject
                    && commitments
                        .iter()
                        .flatten()
                        .any(|item| line.event == item.origin || line.event == item.anchor)
            });
            if let Some(thread) = &mut thread {
                thread.truncated |= history.len() < previous;
            }
        } else if let Some((focused, truncated)) =
            link.as_ref().and_then(|_| view.selected_follow_up(anchor))
        {
            history = focused;
            if let Some(thread) = &mut thread {
                thread.truncated = truncated;
            }
        }
        Context {
            question: event.clone(),
            persona: self
                .persona
                .as_ref()
                .map(|(id, p)| p.view(&event.scope.audience, id)),
            chat: Some(ChatView {
                subject_name: self.birth.profile.name.clone(),
                room_prompt: self.room_prompt(event),
                tools: vec![],
                tool_result: None,
                recall: None,
                commitments,
                topic: None,
                follow_up_seconds: None,
                history,
                referenced,
                thread,
                pictures: vec![],
                learned: vec![],
                plugin_hints: vec![],
                recall_target: None,
            }),
            knowledge: vec![],
            consolidated: vec![],
            related: vec![],
            dispositions: vec![],
            fact: None,
        }
    }

    /// Resolve mentions using the full visible conversation before applying
    /// the short context window. A name is never an account identifier.
    pub(super) fn resolve_person(
        query: &PersonalQuery,
        e: &Event,
        history: &Transcript<'_>,
    ) -> RecallTarget {
        let EventKind::Message {
            display, reply_to, ..
        } = &e.kind
        else {
            return RecallTarget::Unknown;
        };
        // A quote can disambiguate a matching name, never override "I" or
        // identify someone using another room, a hidden event or a bot reply.
        if let Some(id) = reply_to
            .as_ref()
            .filter(|r| !r.to_subject)
            .and_then(|r| r.event.as_ref())
        {
            if let Some((line, name)) = history.speakers().find(|(line, _)| line.id == *id) {
                if let named @ RecallTarget::Named { .. } =
                    query.resolve([(line.speaker.as_str(), name)])
                {
                    return named;
                }
            }
        }
        query.resolve(
            history
                .speakers()
                .map(|(line, name)| (line.speaker.as_str(), name))
                .chain(std::iter::once((e.speaker.as_str(), display.as_str()))),
        )
    }

    pub(super) fn chat_invitation(&self, e: &Event, at: i64) -> bool {
        if let Some(query) = PersonalQuery::parse(&e.text) {
            let history = Transcript::new(self, &e.scope, Some(&e.id));
            let target = Self::resolve_person(&query, e, &history);
            return target.speaker(&e.speaker).is_some_and(|speaker| {
                !self
                    .library
                    .personal_recall_where(&e.scope, speaker, &query, |item| {
                        history.permits_item(item, e)
                    })
                    .is_empty()
            });
        }
        self.library
            .invitation(&e.scope, &e.speaker, &e.text, &e.id)
            || self.cross_invitation(e, at)
    }

    pub(super) fn withdrawn(&self, id: &str) -> bool {
        self.events
            .values()
            .any(|e| matches!(&e.kind,EventKind::Withdraw{question} if question==id))
    }

    fn reflection_source(&self, scope: &Scope, id: &str) -> Option<Learned> {
        if let Some(key) = id.strip_prefix("fact:") {
            self.memory
                .current(scope, key)
                .map(crate::store::chat::native_fact)
        } else {
            self.library.get(scope, id).cloned()
        }
    }

    pub fn recall_extracts(&self, scope: &Scope, query: &str) -> Vec<Learned> {
        self.matching_extracts(scope, query, |_| true)
    }

    pub(super) fn matching_extracts(
        &self,
        scope: &Scope,
        query: &str,
        allowed: impl Fn(&Learned) -> bool,
    ) -> Vec<Learned> {
        let query = query.to_lowercase();
        let settings = self.library.settings();
        let mut out = Vec::new();
        for row in self.extracts.iter().rev().filter(|v| v.scope == *scope) {
            if !row.sources.iter().all(|s| {
                self.reflection_source(scope, &s.item)
                    .is_some_and(|v| v.version == s.version && v.evidence == s.evidence)
            }) {
                continue;
            }
            for item in row
                .items
                .iter()
                .filter_map(|id| self.reflection_source(scope, id))
            {
                if allowed(&item)
                    && settings.category(item.kind).use_catalog
                    && query.contains(&item.label.to_lowercase())
                {
                    out.push(item);
                    if out.len() == 3 {
                        return out;
                    }
                }
            }
        }
        out
    }

    pub fn learned(&self, scope: &Scope) -> Vec<&Learned> {
        self.library.all(scope)
    }

    pub(super) fn learn_observation(
        &mut self,
        e: &Event,
        display: &str,
        media: Option<&MediaRef>,
        at: i64,
    ) {
        let prior = self
            .trace
            .iter()
            .rev()
            .filter(|t| {
                t.stage == Stage::Observed
                    && !t.disabled_learning.contains(&LearnedKind::Expression)
            })
            .filter_map(|t| self.events.get(&t.event))
            .find(|other| {
                other.scope == e.scope
                    && other.speaker == e.speaker
                    && other.text.trim() == e.text.trim()
                    && !self.withdrawn(&other.id)
                    && matches!(other.kind, EventKind::Message { .. })
            });
        let corrected = match &e.kind {
            EventKind::Message {
                reply_to: Some(link),
                ..
            } if !link.to_subject
                && (e.text.starts_with("更正：") || e.text.starts_with("Correction: ")) =>
            {
                link.event.as_deref().filter(|id| {
                    let view = Transcript::new(self, &e.scope, Some(&e.id));
                    view.speakers()
                        .any(|(line, _)| line.id == *id && line.speaker == e.speaker)
                })
            }
            _ => None,
        };
        self.library.observe_with_reference(
            &Observation {
                scope: &e.scope,
                event: &e.id,
                speaker: &e.speaker,
                display,
                text: &e.text,
                media,
                at,
                basis: Basis::Observation,
            },
            prior.map(|other| other.id.as_str()),
            corrected,
        );
    }

    pub(super) fn validate_plan(&self, p: &DecisionPlan, c: &Context) -> Result<(), Error> {
        if p.tool.is_some()
            && (p.model.is_none()
                || !store::personality::ordinary_message(&c.question)
                || p.choice != Choice::Silence
                || !p.commitments.is_empty()
                || p.topic.is_some()
                || !p.learning.is_empty()
                || p.knowledge.is_some())
        {
            return Err(Error::Model(
                "tool requests must be exclusive metered actions".into(),
            ));
        }
        if !p.commitments.is_empty()
            && (p.model.is_none()
                || c.chat
                    .as_ref()
                    .is_none_or(|chat| chat.commitments.is_none() || chat.recall_target.is_some()))
        {
            return Err(Error::Model(
                "commitment changes require an authorized planning call".into(),
            ));
        }
        if let Some(topic) = &p.topic {
            let offered = c.chat.as_ref().and_then(|chat| chat.topic.as_ref());
            if !offered.is_some_and(|candidates| topic.permitted_by(candidates))
                || (topic.resolution == TopicResolution::Selected && p.model.is_none())
            {
                return Err(Error::Model("unknown or unverified topic selection".into()));
            }
        }
        if matches!(c.question.kind, EventKind::Initiative { .. })
            && (!p.commitments.is_empty()
                || !p.learning.is_empty()
                || p.knowledge.is_some()
                || matches!(p.choice, Choice::Sticker { .. }))
        {
            return Err(Error::Model(
                "an initiative can only propose text or a non-sending action".into(),
            ));
        }
        if let Choice::Sticker { .. } = &p.choice {
            if self.chosen_media(&p.choice, c).is_none() {
                return Err(Error::Model("unknown sticker in this conversation".into()));
            }
        }
        Ok(())
    }

    pub(super) fn chosen_media(&self, choice: &Choice, c: &Context) -> Option<MediaRef> {
        let Choice::Sticker { digest, .. } = choice else {
            return None;
        };
        c.chat
            .as_ref()?
            .learned
            .iter()
            .filter(|v| v.kind == LearnedKind::Sticker && v.scope == c.question.scope)
            .filter_map(|v| v.media.as_ref())
            .find(|m| m.digest == *digest)
            .cloned()
    }
    pub(crate) fn hint_observation(e: &Event, at: i64) -> Option<Observation<'_>> {
        let EventKind::Message { display, media, .. } = &e.kind else {
            return None;
        };
        Some(Observation {
            scope: &e.scope,
            event: &e.id,
            speaker: &e.speaker,
            display,
            text: &e.text,
            media: media.as_ref(),
            basis: Basis::Inference,
            at,
        })
    }

    pub(super) fn apply_hints(&mut self, e: &Event, hints: &[Hint], at: i64) {
        let Some(observation) = Self::hint_observation(e, at) else {
            return;
        };
        let disabled = self
            .trace
            .iter()
            .rev()
            .find(|t| t.stage == Stage::Observed && t.event == e.id)
            .map(|t| t.disabled_learning.as_slice())
            .unwrap_or_default();
        for hint in hints.iter().take(4).filter(|h| !disabled.contains(&h.kind)) {
            self.library.propose(&observation, hint);
        }
    }

    /// The transcript contains observed messages and replies with a delivery receipt.
    pub fn dialogue_history(&self, scope: &Scope, before: Option<&str>) -> Vec<DialogueLine> {
        Transcript::new(self, scope, before).all(before.is_none())
    }
}

#[cfg(test)]
mod tests;
