use super::*;
use aionema_memory::learning::{Basis, Observation, PersonalQuery};

impl Subject {
    /// Resolve mentions using the full visible conversation before applying
    /// the short context window. A name is never an account identifier.
    pub(super) fn resolve_person(
        query: &PersonalQuery,
        e: &Event,
        history: &[DialogueLine],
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
            if let Some(line) = history
                .iter()
                .find(|line| !line.from_subject && line.scope == e.scope && line.event == *id)
            {
                if let named @ RecallTarget::Named { .. } =
                    query.resolve([(line.speaker.as_str(), line.display.as_str())])
                {
                    return named;
                }
            }
        }
        query.resolve(
            history
                .iter()
                .filter(|line| !line.from_subject && line.scope == e.scope)
                .map(|line| (line.speaker.as_str(), line.display.as_str()))
                .chain(std::iter::once((e.speaker.as_str(), display.as_str()))),
        )
    }

    pub(super) fn chat_invitation(&self, e: &Event, at: i64) -> bool {
        if let Some(query) = PersonalQuery::parse(&e.text) {
            let history = self.dialogue_history(&e.scope, Some(&e.id));
            let target = Self::resolve_person(&query, e, &history);
            return target.speaker(&e.speaker).is_some_and(|speaker| {
                !self
                    .library
                    .personal_recall(&e.scope, speaker, &query)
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
        self.library.observe(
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
        );
    }

    pub(super) fn validate_plan(&self, p: &DecisionPlan, c: &Context) -> Result<(), Error> {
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
    pub(super) fn apply_hints(&mut self, e: &Event, hints: &[Hint], at: i64) {
        let EventKind::Message { display, media, .. } = &e.kind else {
            return;
        };
        let observation = Observation {
            scope: &e.scope,
            event: &e.id,
            speaker: &e.speaker,
            display,
            text: &e.text,
            media: media.as_ref(),
            basis: Basis::Inference,
            at,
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
        let mut lines = vec![];
        let mut replies = BTreeMap::new();
        let hidden: std::collections::BTreeSet<_> = self
            .events
            .values()
            .filter_map(|e| match &e.kind {
                EventKind::Withdraw { question } if e.scope == *scope => Some(question.as_str()),
                _ => None,
            })
            .collect();
        // A later reply may quote OCR long after its source has fallen out
        // of the history window. Follow decision evidence in trace order, but
        // leave delivered messages intact in the operator's transcript.
        let mut restricted = std::collections::BTreeSet::new();
        let mut hidden_answers = std::collections::BTreeSet::new();
        if before.is_some() {
            for id in hidden
                .iter()
                .copied()
                .chain(self.social.holds.keys().map(String::as_str))
                .chain(self.social.superseded.keys().map(String::as_str))
            {
                if self.event(id).is_some_and(|e| {
                    e.scope == *scope && matches!(e.kind, EventKind::Message { media: Some(_), .. })
                }) {
                    restricted.insert(id);
                }
            }
        }
        for row in &self.trace {
            if before == Some(&row.event) && row.stage == Stage::Observed {
                break;
            }
            if hidden.contains(row.event.as_str()) || restricted.contains(row.event.as_str()) {
                continue;
            }
            let Some(e) = self.event(&row.event).filter(|e| e.scope == *scope) else {
                continue;
            };
            let EventKind::Message { display, media, .. } = &e.kind else {
                continue;
            };
            if before.is_some()
                && (crate::social::is_knowledge_command(&e.text)
                    || crate::store::plugins::command(&e.text).is_some())
            {
                continue;
            }
            match &row.stage {
                Stage::Observed => lines.push(DialogueLine {
                    event: e.id.clone(),
                    scope: scope.clone(),
                    speaker: e.speaker.clone(),
                    display: display.clone(),
                    at: row.at,
                    from_subject: false,
                    text: e.text.clone(),
                    media: media.clone(),
                }),
                Stage::Decision { choice, .. } => {
                    if (before.is_some() && row.outdated_picture)
                        || row
                            .evidence
                            .iter()
                            .any(|id| restricted.contains(id.as_str()))
                        || row
                            .reply_evidence
                            .iter()
                            .any(|id| hidden_answers.contains(id.as_str()))
                    {
                        hidden_answers.insert(row.event.as_str());
                        continue;
                    }
                    replies.insert(&e.id, choice);
                }
                Stage::Receipt(Receipt::Delivered(_)) => {
                    if before.is_some() && self.used_elsewhere(&e.id) {
                        continue;
                    }
                    if let Some(choice) = replies.remove(&e.id) {
                        if let Some(text) = choice.message() {
                            let media = match choice {
                                Choice::Sticker { digest, .. } => self
                                    .library
                                    .all(scope)
                                    .into_iter()
                                    .filter_map(|x| x.media.as_ref())
                                    .find(|m| m.digest == *digest)
                                    .cloned(),
                                _ => None,
                            };
                            lines.push(DialogueLine {
                                event: e.id.clone(),
                                scope: scope.clone(),
                                speaker: self.birth.life_id.to_string(),
                                display: self.birth.profile.name.clone(),
                                at: row.at,
                                from_subject: true,
                                text: text.into(),
                                media,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests;
