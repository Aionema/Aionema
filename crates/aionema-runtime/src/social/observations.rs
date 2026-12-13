//! Receive scoped observations and reconcile forecasts with later evidence.
use super::*;

impl Subject {
    /// Recover previously expressed boundaries before the first cross-room lookup on an older ledger.
    pub(crate) fn restore_social_boundaries(&mut self) {
        if !self.social.legacy {
            return;
        }
        let mut previous = BTreeMap::new();
        for row in self.trace.iter().filter(|t| t.stage == Stage::Observed) {
            let Some(e) = self.events.get(&row.event) else {
                continue;
            };
            if let Some(p) = original_proposition(e) {
                self.social.candidates.insert(e.id.clone(), p);
            }
            let EventKind::Message { reply_to, .. } = &e.kind else {
                continue;
            };
            let owner = (room_key(&e.scope), e.speaker.clone());
            if knowledge::confidential(&e.text) {
                self.social.holds.insert(e.id.clone(), e.id.clone());
                let prior = reply_to
                    .as_ref()
                    .filter(|l| !l.to_subject)
                    .and_then(|l| l.event.as_ref())
                    .and_then(|id| self.events.get(id))
                    .filter(|v| v.scope == e.scope && v.speaker == e.speaker)
                    .map(|v| v.id.clone())
                    .or_else(|| {
                        if standalone_hold(&e.text) {
                            previous.get(&owner).cloned()
                        } else {
                            None
                        }
                    });
                if let Some(id) = prior {
                    self.social.holds.insert(id, e.id.clone());
                }
            }
            if !e.text.trim_start().starts_with('/') {
                previous.insert(owner, e.id.clone());
            }
        }
        self.social.legacy = false;
    }
    fn revise_knowledge(&mut self, old: &str, new: &str) {
        if let Some(boundary) = self.social.holds.get(old).cloned().or_else(|| {
            self.event(old)
                .filter(|e| knowledge::confidential(&e.text))
                .map(|e| e.id.clone())
        }) {
            self.social.holds.insert(new.to_owned(), boundary);
        }
        self.social
            .superseded
            .insert(old.to_owned(), new.to_owned());
        let stale = BTreeSet::from([old.to_owned()]);
        self.social.predictions.erase(&stale);
        self.social.relations.erase(&stale);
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
        let EventKind::Message {
            media, reply_to, ..
        } = &e.kind
        else {
            return;
        };
        if is_knowledge_command(&e.text) {
            let (source, reply) = self.knowledge_command(e, at);
            self.social.controls.push(Control {
                event: e.id.clone(),
                source,
                reply,
            });
            return;
        }
        let previous = reply_to
            .as_ref()
            .filter(|l| !l.to_subject)
            .and_then(|l| l.event.as_ref())
            .and_then(|id| self.event(id))
            .filter(|old| old.scope == e.scope && old.speaker == e.speaker)
            .map(|old| old.id.clone());
        if e.text.starts_with("Correction: ") || e.text.starts_with("更正：") {
            if let Some(old) = previous
                .as_ref()
                .filter(|id| !self.social.superseded.contains_key(*id))
            {
                self.revise_knowledge(old, &e.id);
            }
        }
        if knowledge::confidential(&e.text) {
            self.social.holds.insert(e.id.clone(), e.id.clone());
            let standalone = standalone_hold(&e.text);
            if let Some(id) = previous.or_else(|| standalone.then(|| self.last_item(e)).flatten()) {
                self.social.holds.insert(id, e.id.clone());
            }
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
        let lower = e.text.to_lowercase();
        let matched: Vec<_> = self
            .social
            .predictions
            .scoped(&e.scope)
            .filter_map(|p| Some((&p.basis, p.outcome.as_ref()?)))
            .filter(|(_, o)| o.evidence == e.id)
            .filter(|(basis, _)| self.event(basis).is_some_and(|v| promised_image(&v.text)))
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
        if promised_image(&e.text) {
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
            if ["that was helpful", "thanks for helping", "谢谢你帮忙"]
                .iter()
                .any(|p| lower.contains(p))
            {
                response.affinity = 2;
            }
            if ["you kept your word", "你遵守了承诺", "你守约了"]
                .iter()
                .any(|p| lower.contains(p))
            {
                response.trust = 2;
            }
            if ["you broke your word", "你失约了", "你泄密了"]
                .iter()
                .any(|p| lower.contains(p))
            {
                response.trust = -3;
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

fn promised_image(text: &str) -> bool {
    let v = text.to_lowercase();
    [
        "my next message will be a photo",
        "i will send a photo next",
        "i'll send a photo next",
        "我下一条发图",
        "下一条我会发照片",
    ]
    .iter()
    .any(|k| v.contains(k))
}
