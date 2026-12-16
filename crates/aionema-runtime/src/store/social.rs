//! Source-scoped operator views and governance of sharing permissions.
use super::*;
use crate::{
    EventKind, MediaRef,
    social::{Knowledge, Mode, Permission, Use},
};
use aionema_life::{
    Scope,
    social::{Actor, Prediction, Relationship, Signal},
};
pub use aionema_memory::knowledge::Purpose;

#[derive(Serialize)]
pub struct SocialView<'a> {
    pub mode: Mode,
    pub knowledge: Vec<Knowledge<'a>>,
    pub relationships: Vec<Relationship>,
    pub predictions: Vec<&'a Prediction>,
    pub permissions: Vec<&'a Permission>,
    pub uses: Vec<&'a Use>,
}
impl Snapshot {
    pub fn social_view<'a>(&'a self, scope: &'a Scope) -> Result<SocialView<'a>> {
        let s = &self.subject;
        if s.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        Ok(SocialView {
            mode: s.knowledge_mode(scope),
            knowledge: s
                .trace()
                .iter()
                .rev()
                .filter(|t| t.stage == crate::Stage::Observed)
                .filter_map(|t| s.event(&t.event))
                .filter(|e| e.scope == *scope)
                .filter_map(|e| s.knowledge(e))
                .collect(),
            relationships: s.social.relations.scoped(scope),
            predictions: s.social.predictions.scoped(scope).collect(),
            permissions: s
                .social
                .permissions
                .iter()
                .filter(|p| s.event(&p.source).is_some_and(|e| e.scope == *scope))
                .collect(),
            uses: s
                .social
                .uses
                .iter()
                .filter(|v| {
                    v.target == *scope || s.event(&v.source).is_some_and(|e| e.scope == *scope)
                })
                .collect(),
        })
    }
    pub fn knowledge_feedback(&self, id: &str) -> Option<&str> {
        self.subject.control_feedback(id)
    }
}
impl Ledger {
    pub fn sharing_mode(&mut self, scope: &Scope, mode: Mode, clock: &impl Clock) -> Result<()> {
        self.change(clock, "sharing_mode", |_, s, _| {
            if s.subject.grant(scope).is_none() {
                return Err(Error::Scope.into());
            }
            if s.subject.knowledge_mode(scope) == mode {
                return Ok(((), false));
            }
            s.subject.social.modes.retain(|(sc, _)| sc != scope);
            s.subject.social.modes.push((scope.clone(), mode));
            Ok(((), true))
        })
    }
    pub fn revoke_knowledge(
        &mut self,
        scope: &Scope,
        id: &str,
        target: &Scope,
        purpose: Purpose,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, "knowledge_revocation", |_, s, _| {
            let e = s
                .event(id)
                .filter(|e| e.scope == *scope)
                .ok_or(Error::Scope)?;
            if s.subject.grant(target).is_none() || scope == target {
                return Err(Error::Scope.into());
            }
            let version = s.subject.knowledge(e).ok_or(Error::InvalidEvent)?.version;
            let ids = &mut s.subject.social.permissions;
            if ids
                .iter()
                .rev()
                .find(|p| {
                    p.source == id
                        && p.version == version
                        && p.target == *target
                        && p.purpose == purpose
                })
                .is_some_and(|v| !v.allowed)
            {
                return Ok(((), false));
            }
            ids.push(Permission {
                source: id.into(),
                version,
                target: target.clone(),
                purpose,
                issued_by: "administrator".into(),
                expires_at: i64::MAX,
                allowed: false,
            });
            Ok(((), true))
        })
    }
    /// Forecast the modality of this participant's next observed message using a prior observation.
    pub fn predict_next(
        &mut self,
        scope: &Scope,
        basis: &str,
        expires_at: i64,
        clock: &impl Clock,
    ) -> Result<String> {
        self.change(clock, "world_prediction", |tx, s, at| {
            s.active()?;
            editor::writable(tx, scope, at)?;
            let e = s
                .event(basis)
                .filter(|e| e.scope == *scope && !s.subject.withdrawn(basis))
                .ok_or(Error::Scope)?;
            let EventKind::Message { media, .. } = &e.kind else {
                return Err(Error::InvalidEvent.into());
            };
            if expires_at <= at
                || expires_at > at.saturating_add(86_400_000)
                || s.subject.control_feedback(basis).is_some()
            {
                return Err(Error::InvalidEvent.into());
            }
            let id = format!("next/{basis}/{expires_at}");
            let actor = Actor::member(scope, &e.speaker);
            if s.subject
                .social
                .predictions
                .scoped(scope)
                .any(|p| p.id == id)
            {
                return Ok((id, false));
            }
            let expected = match media {
                Some(MediaRef { .. }) => Signal::Image,
                None => Signal::Text,
            };
            s.subject.social.predictions.propose(Prediction {
                id: id.clone(),
                scope: scope.clone(),
                actor,
                basis: basis.into(),
                expected,
                made_at: at,
                expires_at,
                outcome: None,
            });
            Ok((id, true))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Choice, Context, Event, Gate, Model, Receipt, ReplyRef, Sender, Stage};
    use crate::{
        meaning::{Link, Privacy},
        store::fixture,
    };
    use aionema_life::{Audience, BirthProfile, Grant};

    fn room(name: &str) -> Scope {
        Scope {
            platform: "synthetic".into(),
            account: "local-test".into(),
            audience: if name == "a" {
                Audience::Direct
            } else {
                Audience::Group
            },
            conversation: name.into(),
            topic: None,
        }
    }
    fn start(path: &std::path::Path) -> Ledger {
        let grants = ["a", "b", "c"]
            .map(|n| Grant {
                scope: room(n),
                can_send: true,
            })
            .to_vec();
        let mut db = Ledger::create(
            path,
            BirthProfile {
                name: "Aster".into(),
                source: "synthetic/social-v1".into(),
                grants,
            },
            &Timestamp(1),
            Gate::Relevant,
        )
        .unwrap();
        db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
        fixture::bind(&mut db, &room("a"), &Timestamp(2));
        db
    }
    fn msg(room: &str, id: &str, text: &str, link: Option<(&str, bool)>) -> Event {
        Event {
            version: 1,
            id: id.into(),
            scope: self::room(room),
            speaker: format!("author-{room}"),
            platform_time: None,
            text: text.into(),
            kind: EventKind::Message {
                interaction: None,
                reply_to: link.map(|(id, own)| ReplyRef {
                    event: Some(id.into()),
                    platform_message: id.into(),
                    to_subject: own,
                }),
                display: format!("Member-{room}"),
                addressed: true,
                deadline: 500_000,
                media: None,
            },
        }
    }
    struct Answer(Purpose, Option<&'static str>);
    impl Model for Answer {
        fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
            unreachable!()
        }
        fn plan(&mut self, c: &Context) -> std::result::Result<crate::DecisionPlan, String> {
            let mut p = fixture::plan(Choice::Silence);
            if c.chat.as_ref().unwrap().tool_result.is_none() {
                assert!(c.knowledge.is_empty());
                p.tool = super::super::tools::shared::decode(serde_json::json!({"purpose":self.0}));
            } else if let Some(topic) = self.1 {
                if let Some(entry) = c
                    .knowledge
                    .iter()
                    .find(|k| k.view.proposition.topic == topic)
                {
                    p.choice = Choice::Reply(entry.view.proposition.content.clone());
                }
            } else {
                assert!(c.knowledge.is_empty());
            }
            Ok(p)
        }
    }
    #[derive(Default)]
    struct Sink(usize);
    impl Sender for Sink {
        fn send(&mut self, _: &Action) -> Receipt {
            self.0 += 1;
            Receipt::Delivered(format!("receipt-{}", self.0))
        }
    }
    #[test]
    fn changing_knowledge_fences_a_queued_action_and_erases_quoted_descendants_across_rooms() {
        sharing_cascade(false);
    }

    #[test]
    fn room_cleanup_erases_shared_answers_and_quotes_but_keeps_independent_questions() {
        sharing_cascade(true);
    }

    fn sharing_cascade(room_cleanup: bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life.db");
        let mut db = start(&path);
        let at = Timestamp(10);
        let a = room("a");
        let b = room("b");
        let c = room("c");
        db.observe(
            msg("a", "source", "Moonbell means invented-cobalt-tide.", None),
            &at,
        )
        .unwrap();
        fixture::claim(
            &mut db,
            "source",
            &at,
            "Moonbell",
            "invented-cobalt-tide",
            Link::Independent,
        );
        db.observe(msg("b", "use", "What does Moonbell mean?", None), &at)
            .unwrap();
        db.decide("use", &at, &mut Answer(Purpose::Explain, Some("Moonbell")))
            .unwrap();
        assert_eq!(
            db.snapshot().unwrap().queued_action("use").unwrap().text,
            "invented-cobalt-tide"
        );
        db.revoke_knowledge(&a, "source", &b, Purpose::Explain, &at)
            .unwrap();
        let lease = db.acquire(200_000, &at).unwrap();
        let mut sink = Sink::default();
        assert_eq!(
            db.dispatch("use", &lease, &at, &mut sink).unwrap(),
            Some(super::super::DeliveryStatus::Suppressed)
        );
        assert_eq!(sink.0, 0);
        db.observe(
            msg(
                "a",
                "corrected",
                "Correction: Moonbell means invented-opal-tide.",
                Some(("source", false)),
            ),
            &at,
        )
        .unwrap();
        fixture::claim(
            &mut db,
            "corrected",
            &at,
            "Moonbell",
            "invented-opal-tide",
            Link::Correction,
        );
        let view = db.snapshot().unwrap();
        let rows = view.social_view(&a).unwrap().knowledge;
        assert!(rows.iter().any(|k| k.event == "source" && k.superseded));
        assert!(
            rows.iter()
                .any(|k| k.event == "corrected" && k.version == 2)
        );
        db.observe(msg("b", "approved", "What does Moonbell mean?", None), &at)
            .unwrap();
        db.decide(
            "approved",
            &at,
            &mut Answer(Purpose::Explain, Some("Moonbell")),
        )
        .unwrap();
        db.dispatch("approved", &lease, &at, &mut sink).unwrap();
        assert_eq!(sink.0, 1);
        db.sharing_mode(&a, Mode::StrictConsent, &at).unwrap();
        db.observe(
            msg(
                "b",
                "echo",
                "Moonbell means invented-opal-tide.",
                Some(("approved", true)),
            ),
            &at,
        )
        .unwrap();
        fixture::claim(
            &mut db,
            "echo",
            &at,
            "Moonbell",
            "invented-opal-tide",
            Link::Independent,
        );
        db.observe(msg("c", "offer", "What does Moonbell mean?", None), &at)
            .unwrap();
        db.decide("offer", &at, &mut Answer(Purpose::Explain, None))
            .unwrap();
        assert!(db.snapshot().unwrap().queued_action("offer").is_none());
        let cp = db.checkpoint().unwrap();
        let eid = cp.birth().life_id;
        if room_cleanup {
            let who = editor::EditorIdentity {
                operator: "synthetic".into(),
                login: "daily".into(),
                expected_branch: None,
            };
            let preview = db.preview_room_cleanup(&who, &a, &at).unwrap();
            db.clean_room(&who, &preview, true, &at).unwrap();
        } else {
            db.erase_evidence(eid, &a, "source", &at).unwrap();
        }
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        let s = db.snapshot().unwrap();
        for key in ["source", "corrected", "echo"] {
            assert!(s.event(key).is_none());
        }
        assert!(s.event("approved").is_some());
        assert!(s.event("offer").is_some());
        assert!(!serde_json::to_string(&s).unwrap().contains("invented-"));
        assert!(s.social_view(&c).unwrap().uses.is_empty());
        if room_cleanup {
            let copy = dir.path().join("restored");
            Ledger::restore_life_archive(&copy, &db.export_life_archive().unwrap()).unwrap();
            let restored = Ledger::open(&copy).unwrap().snapshot().unwrap();
            assert!(restored.room_deleted(&a));
            assert!(restored.event("approved").is_some());
            assert!(restored.event("echo").is_none());
        }
        assert!(db.load_checkpoint(cp.revision()).unwrap().is_none());
        assert!(
            db.observe(
                msg(
                    "b",
                    "echo",
                    "Moonbell means invented-opal-tide.",
                    Some(("approved", true))
                ),
                &at
            )
            .is_err()
        );
    }
    #[test]
    fn observations_claims_and_attitudes_yield_different_subject_choices() {
        use crate::social::Decision;
        use aionema_life::character::{Appraisal, Dimension, TraitKey};
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"));
        let at = Timestamp(10);
        let mut observed = msg("a", "sky", "blue", None);
        observed.platform_time = Some(8);
        observed.kind = EventKind::Statement {
            key: "Skyglass".into(),
            source: crate::SourceKind::Observation,
            replaces: None,
        };
        db.observe(observed, &at).unwrap();
        let decision = |db: &mut Ledger, id: &str| {
            db.observe(msg("b", id, "What is Skyglass?", None), &at)
                .unwrap();
            db.decide(id, &at, &mut Answer(Purpose::Answer, Some("Skyglass")))
                .unwrap();
            db.snapshot()
                .unwrap()
                .subject
                .social
                .uses
                .iter()
                .find(|r| r.request == id && r.source == "sky")
                .unwrap()
                .clone()
        };
        assert_eq!(decision(&mut db, "single").decision, Decision::Use);
        db.observe(msg("c", "rumor", "Skyglass is amber.", None), &at)
            .unwrap();
        fixture::claim(
            &mut db,
            "rumor",
            &at,
            "Skyglass",
            "amber",
            Link::Independent,
        );
        let conflict = decision(&mut db, "contested");
        assert_eq!(conflict.decision, Decision::Retell);
        assert_eq!(conflict.reason, "conflicting_accounts");
        db.appraise(
            Appraisal {
                scope: room("a"),
                key: TraitKey {
                    dimension: Dimension::Attitude,
                    target: "Skyglass".into(),
                },
                expected_revision: 0,
                delta: -10,
                evidence: "sky".into(),
            },
            &at,
        )
        .unwrap();
        assert_eq!(decision(&mut db, "preference").decision, Decision::Defer);
        db.observe(msg("c", "keep", "/knowledge hold rumor", None), &at)
            .unwrap();
        db.observe(msg("b", "bounded", "What is Skyglass?", None), &at)
            .unwrap();
        db.decide("bounded", &at, &mut Answer(Purpose::Explain, None))
            .unwrap();
        let snapshot = db.snapshot().unwrap();
        assert!(snapshot.queued_action("bounded").is_none());
        assert!(
            snapshot
                .subject
                .social
                .uses
                .iter()
                .any(|r| r.request == "bounded"
                    && r.source == "rumor"
                    && r.decision == Decision::KeepLocal)
        );
    }
    #[test]
    fn confidentiality_and_open_claims_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life.db");
        let mut db = start(&path);
        let at = Timestamp(10);
        db.observe(
            msg("a", "held", "Velvetlamp means evening tide.", None),
            &at,
        )
        .unwrap();
        fixture::claim(
            &mut db,
            "held",
            &at,
            "Velvetlamp",
            "evening tide",
            Link::Independent,
        );
        db.observe(msg("a", "boundary", "Please keep this private.", None), &at)
            .unwrap();
        fixture::hold(&mut db, "boundary", &at, Privacy::HoldPrevious);
        db.observe(msg("a", "open", "Daylamp means morning tide.", None), &at)
            .unwrap();
        fixture::claim(
            &mut db,
            "open",
            &at,
            "Daylamp",
            "morning tide",
            Link::Independent,
        );
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        for (id, term, visible) in [("q1", "Velvetlamp", false), ("q2", "Daylamp", true)] {
            db.observe(msg("b", id, &format!("What does {term} mean?"), None), &at)
                .unwrap();
            db.decide(id, &at, &mut Answer(Purpose::Explain, Some(term)))
                .unwrap();
            assert_eq!(db.snapshot().unwrap().queued_action(id).is_some(), visible);
        }
        let s = db.snapshot().unwrap();
        assert!(s.trace().iter().any(|v| v.event == "q1"
            && matches!(
                v.stage,
                Stage::Decision {
                    choice: Choice::Silence,
                    ..
                }
            )));
    }
}
