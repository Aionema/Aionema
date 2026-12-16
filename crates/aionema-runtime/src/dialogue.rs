mod thread;
pub(crate) use thread::Transcript;

use super::*;
use aionema_memory::learning::{Basis, Observation};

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
            persona: self.persona_for(event),
            chat: Some(ChatView {
                required_retry: false,
                instructions: self.prompt_text(),
                aliases: self.aliases().to_vec(),
                group_mode: None,
                observed_at_ms: None,
                offset_minutes: None,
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
        self.extract_candidates(scope, query, |_| true)
    }

    pub(super) fn matching_extracts(
        &self,
        scope: &Scope,
        query: &str,
        allowed: impl Fn(&Learned) -> bool,
    ) -> Vec<Learned> {
        self.extract_candidates(scope, query, |item| {
            item.kind != LearnedKind::Person && allowed(item)
        })
    }

    fn extract_candidates(
        &self,
        scope: &Scope,
        query: &str,
        allowed: impl Fn(&Learned) -> bool,
    ) -> Vec<Learned> {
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
                    && item.overlap(query) > 0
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

    pub(super) fn validate_plan(&self, p: &DecisionPlan, c: &Context) -> Result<(), Error> {
        self.validate_reply_target(p, c)?;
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

    pub(crate) fn hint_permitted(&self, e: &Event) -> bool {
        self.event(&e.id) == Some(e)
            && !matches!(&e.kind,EventKind::Message {interaction:Some(v),..} if v.notice())
            && store::personality::ordinary_message(e)
            && self.external_profile(&e.scope).is_some()
            && self.grant(&e.scope).is_some_and(|g| g.can_send)
            && !self.learning_paused(&e.scope)
            && !self.withdrawn(&e.id)
            && !self.social.holds.contains_key(&e.id)
            && !self.social.superseded.contains_key(&e.id)
            && self
                .trace
                .iter()
                .any(|row| row.event == e.id && row.stage == Stage::Observed && !row.receive_only)
    }

    /// Resolve an incoming reply to an earlier visible message by this author.
    /// No account identifier or earlier source comes from a model field.
    pub(crate) fn hint_reference<'a>(&self, e: &'a Event) -> Option<&'a str> {
        let EventKind::Message {
            reply_to: Some(link),
            ..
        } = &e.kind
        else {
            return None;
        };
        if link.to_subject {
            return None;
        }
        let id = link.event.as_deref()?;
        let view = Transcript::new(self, &e.scope, Some(&e.id));
        view.speakers()
            .any(|(line, _)| line.id == id && line.speaker == e.speaker)
            .then_some(id)
    }

    /// Called only after the external provider call and its bound request have
    /// been validated. Filters may omit hints but cannot create or edit them.
    pub(super) fn apply_hints(&mut self, e: &Event, hints: &[Hint], at: i64) {
        if hints.is_empty() || !self.hint_permitted(e) {
            return;
        }
        let Some(observation) = Self::hint_observation(e, at) else {
            return;
        };
        let corrected = self.hint_reference(e);
        let Some(row) = self
            .trace
            .iter()
            .rev()
            .find(|t| t.stage == Stage::Observed && t.event == e.id)
        else {
            return;
        };
        for hint in hints
            .iter()
            .take(4)
            .filter(|h| !row.disabled_learning.contains(&h.kind))
        {
            self.library
                .propose_with_reference(&observation, hint, corrected);
        }
    }

    /// The transcript contains observed messages and replies with a delivery receipt.
    pub fn dialogue_history(&self, scope: &Scope, before: Option<&str>) -> Vec<DialogueLine> {
        Transcript::new(self, scope, before).all(before.is_none())
    }
}

#[cfg(test)]
mod tests;
