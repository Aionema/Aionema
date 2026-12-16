//! Receive scoped observations and reconcile forecasts with later evidence.
use super::*;

impl Subject {
    /// Only typed facts can be projected without a model decision.
    pub(crate) fn restore_social_boundaries(&mut self) {
        if self.social.legacy {
            for event in self.events.values() {
                if let Some(p) = original_proposition(event) {
                    self.social.candidates.insert(event.id.clone(), p);
                }
            }
            self.social.legacy = false;
        }
    }

    /// Keep the original observation in history, but never reinterpret a
    /// retired version as an uncatalogued message. This also covers old ledgers
    /// whose observations predate the retirement marker.
    pub(crate) fn mark_retired_sources(&mut self, sources: &BTreeSet<String>) {
        if sources.is_empty() {
            return;
        }
        for row in &mut self.trace {
            if row.stage == Stage::Observed && sources.contains(&row.event) {
                row.retired_catalog_source = true;
            }
        }
    }

    pub(crate) fn withdraw_learning(&mut self, scope: &Scope, id: &str) {
        let removed = self.library.withdraw_with_sources(scope, id);
        self.mark_retired_sources(&removed);
    }

    fn retire_source(&mut self, e: &Event, id: &str) {
        let stale = BTreeSet::from([id.to_owned()]);
        self.social.predictions.erase(&stale);
        self.social.relations.erase(&stale);
        self.withdraw_learning(&e.scope, id);
        self.extracts.retain(|v| !v.depends_on(id));
        self.motivation.withdraw(&e.scope, id);
        self.character.withdraw(&e.scope, id);
    }

    fn revise_knowledge(&mut self, old: &str, new: &str) {
        if let Some(boundary) = self.social.holds.get(old).cloned() {
            self.social.holds.insert(new.to_owned(), boundary);
        }
        self.social
            .superseded
            .insert(old.to_owned(), new.to_owned());
        if let Some(previous) = self.event(old).cloned() {
            self.retire_source(&previous, old);
        }
    }

    pub(crate) fn social_observe(&mut self, e: &Event, at: i64) {
        if let Some(p) = original_proposition(e) {
            self.social.candidates.insert(e.id.clone(), p);
        }
        if let EventKind::Statement {
            replaces: Some(old),
            ..
        } = &e.kind
        {
            self.revise_knowledge(old, &e.id);
        }
        if let EventKind::Withdraw { question } = &e.kind {
            self.social.permissions.retain(|v| v.issued_by != *question);
            let ids = BTreeSet::from([question.clone()]);
            self.social.predictions.erase(&ids);
            self.social.relations.erase(&ids);
        }
        if matches!(e.kind, EventKind::Message { .. }) && is_knowledge_command(&e.text) {
            let (source, reply) = self.knowledge_command(e, at);
            if let Some(id) = source
                .as_deref()
                .filter(|id| self.social.holds.contains_key(*id))
            {
                self.retire_source(e, id);
            }
            self.social.controls.push(Control {
                event: e.id.clone(),
                source,
                reply,
            });
        }
    }

    /// A compact review may narrow source access. It cannot grant advice,
    /// mark a full assessment or update any other semantic property.
    pub(crate) fn review_hold(&mut self, e: &Event, privacy: meaning::Privacy, at: i64) {
        if !privacy.private() {
            return;
        }
        self.social_interpret(
            e,
            Some(meaning::Meaning {
                privacy,
                ..Default::default()
            }),
            at,
        );
        if let Some(row) = self
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.stage == Stage::Observed && r.event == e.id && !r.reviewed)
        {
            row.meaning = None;
        }
    }

    /// Commit only the interpretation of a successfully admitted turn. A
    /// later, unrelated observation must never become the target of a hold.
    pub(crate) fn social_interpret(
        &mut self,
        e: &Event,
        meaning: Option<meaning::Meaning>,
        at: i64,
    ) {
        use meaning::{Feedback, Link, Privacy};
        let EventKind::Message {
            media, reply_to, ..
        } = &e.kind
        else {
            return;
        };
        let Some(m) = meaning else { return };
        let Some(pos) = self
            .trace
            .iter()
            .rposition(|r| r.stage == Stage::Observed && r.event == e.id && !r.receive_only)
        else {
            return;
        };
        if self.trace[pos].meaning.is_some()
            || self.withdrawn(&e.id)
            || self.social.holds.contains_key(&e.id)
            || self.social.superseded.contains_key(&e.id)
        {
            return;
        }
        let prior = |row: &Trace| {
            row.stage == Stage::Observed
                && self.event(&row.event).is_some_and(|v| {
                    v.scope == e.scope
                        && v.speaker == e.speaker
                        && store::personality::ordinary_message(v)
                        && !self.withdrawn(&v.id)
                })
        };
        let target = match (m.privacy, m.link) {
            (Privacy::HoldPrevious, _) => self.trace[..pos].iter().rev().find(|r| prior(r)),
            (Privacy::HoldQuoted, _) | (_, Link::Correction) => reply_to
                .as_ref()
                .filter(|v| !v.to_subject)
                .and_then(|v| v.event.as_ref())
                .and_then(|id| {
                    self.trace[..pos]
                        .iter()
                        .rev()
                        .find(|r| r.event == *id && prior(r))
                }),
            _ => None,
        }
        .map(|r| r.event.clone());
        let mut m = m;
        if m.link == Link::Correction
            && target
                .as_ref()
                .is_none_or(|id| self.social.superseded.contains_key(id))
        {
            m.link = Link::Unknown;
            m.privacy = Privacy::Scoped;
        }
        self.trace[pos].meaning = Some(m.clone());
        if m.privacy.private() {
            for id in std::iter::once(&e.id).chain(target.iter()) {
                self.social
                    .holds
                    .entry(id.clone())
                    .or_insert_with(|| e.id.clone());
                self.retire_source(e, id);
            }
            return;
        }
        if let Some(previous) = target.filter(|_| m.link == Link::Correction) {
            self.revise_knowledge(&previous, &e.id);
        }
        if self.social.holds.contains_key(&e.id) || self.learning_paused(&e.scope) {
            return;
        }
        let member = Actor::member(&e.scope, &e.speaker);
        let life = Actor::Life {
            id: self.birth.life_id,
        };
        self.social.predictions.observe(
            &e.scope,
            &member,
            &e.id,
            if media.is_some() {
                Signal::Image
            } else {
                Signal::Text
            },
            at,
        );
        let matched: Vec<_> = self
            .social
            .predictions
            .scoped(&e.scope)
            .filter_map(|p| Some((&p.basis, p.outcome.as_ref()?)))
            .filter(|(_, o)| o.evidence == e.id)
            .filter(|(basis, _)| self.meaning(basis).is_some_and(|v| v.promised_image))
            .map(|(basis, o)| (basis.clone(), o.supported))
            .collect();
        for (basis, supported) in matched {
            self.social.relations.record(Encounter {
                scope: e.scope.clone(),
                from: life.clone(),
                to: member.clone(),
                evidence: vec![basis, e.id.clone()],
                change: Change {
                    trust: if supported { 2 } else { -1 },
                    ..Default::default()
                },
            });
        }
        if m.promised_image {
            self.social.predictions.propose(Prediction {
                id: format!("promise/{}", e.id),
                scope: e.scope.clone(),
                actor: member.clone(),
                basis: e.id.clone(),
                expected: Signal::Image,
                made_at: at,
                expires_at: at.saturating_add(86_400_000),
                outcome: None,
            });
        }
        let direct_feedback = reply_to.as_ref().is_some_and(|v| v.to_subject)
            || e.scope.audience == aionema_life::Audience::Direct;
        let mut response = Change {
            familiarity: 1,
            ..Default::default()
        };
        if direct_feedback {
            match m.feedback {
                Feedback::Helpful => response.affinity = 2,
                Feedback::KeptPromise => response.trust = 2,
                Feedback::BrokenPromise => response.trust = -3,
                _ => {}
            }
            if response.trust != 0 || response.affinity != 0 {
                self.social.relations.record(Encounter {
                    scope: e.scope.clone(),
                    from: member.clone(),
                    to: life.clone(),
                    evidence: vec![e.id.clone()],
                    change: response,
                });
            }
        }
        self.social.relations.record(Encounter {
            scope: e.scope.clone(),
            from: life,
            to: member,
            evidence: vec![e.id.clone()],
            change: Change {
                familiarity: 1,
                ..Default::default()
            },
        });
    }
    pub(crate) fn social_receipt(&mut self, at: i64, id: &str, stage: &Stage) {
        match stage {
            Stage::Decision { choice, .. } if choice.message().is_some() => {
                if let Some(e) = self
                    .events
                    .get(id)
                    .filter(|e| matches!(e.kind, EventKind::Message { .. }))
                {
                    self.social.predictions.propose(Prediction {
                        id: format!("delivery/{id}"),
                        scope: e.scope.clone(),
                        actor: Actor::Life {
                            id: self.birth.life_id,
                        },
                        basis: id.into(),
                        expected: Signal::Delivery,
                        made_at: at,
                        expires_at: at.saturating_add(86_400_000),
                        outcome: None,
                    });
                }
            }
            Stage::Receipt(Receipt::Delivered(_)) => self.social.predictions.receipt(id, at, true),
            Stage::Receipt(Receipt::Rejected(_)) => self.social.predictions.receipt(id, at, false),
            _ => {}
        }
    }
}
