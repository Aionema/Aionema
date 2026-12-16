use super::*;
use crate::store::attention::{Limits, Policy};
use crate::{Choice, Context, EventKind, ModelCall, Stage, TokenQuote, TokenUsage};
use aionema_life::{Audience, Grant};
fn scope(name: &str) -> Scope {
    Scope {
        platform: "fixture".into(),
        account: "lab".into(),
        audience: Audience::Group,
        conversation: name.into(),
        topic: None,
    }
}
fn ledger(path: &Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Aster".into(),
            source: "synthetic/binding-v1".into(),
            grants: ["alpha", "other"]
                .map(|n| Grant {
                    scope: scope(n),
                    can_send: true,
                })
                .to_vec(),
        },
        &Timestamp(1),
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(1)).unwrap();
    db
}
fn pin() -> ModelRef {
    ModelRef {
        name: "original".into(),
        generation: "fixture-1".into(),
        provider: "synthetic".into(),
        model: "reference".into(),
    }
}
fn event(id: &str, room: &Scope) -> Event {
    Event {
        version: 1,
        id: id.into(),
        scope: room.clone(),
        speaker: "operator".into(),
        platform_time: Some(2),
        text: "where?".into(),
        kind: EventKind::Message {
            interaction: None,
            reply_to: None,
            display: "Operator".into(),
            addressed: true,
            deadline: 500,
            media: None,
        },
    }
}
struct Reply;
impl Model for Reply {
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(Choice::Reply("visible".into()))
    }
    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
        Ok((self.decide(c)?, Some(crate::store::fixture::call(&pin()))))
    }
}
struct Interleave {
    peer: Ledger,
    scope: Scope,
}
impl Model for Interleave {
    fn token_quote(&self, _: &Context) -> std::result::Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: 10,
            max_output: 4,
        })
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(Choice::Reply("obsolete".into()))
    }
    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
        self.peer
            .select_room_model(&self.scope, 1, None, "operator", &Timestamp(3))
            .unwrap();
        Ok((
            self.decide(c)?,
            Some(ModelCall {
                profile: "original".into(),
                provider: "synthetic".into(),
                requested_model: "reference".into(),
                returned_model: None,
                template: "test".into(),
                max_output_tokens: 4,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage {
                    input: Some(10),
                    output: Some(2),
                    total: Some(12),
                    cached_input: None,
                },
            }),
        ))
    }
}
#[test]
fn old_inflight_results_are_fenced_in_both_schedulers_and_usage_is_settled() {
    for scheduled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life.db");
        let mut db = ledger(&path);
        let s = scope("alpha");
        if scheduled {
            db.configure_attention(
                Policy::EveryBatch,
                Limits {
                    retained_bytes: 100_000,
                    conversation_bytes: 80_000,
                    checkpoint_bytes: 200_000,
                    hot_bytes: 4096,
                    turn_tokens: 50,
                    online_tokens_per_day: 100,
                    calls_per_group_per_day: 5,
                    unaddressed_replies_per_group_per_day: 2,
                    background_jobs_per_day: 2,
                    background_tokens_per_day: 100,
                    batch_ms: 0,
                    window_ms: 50,
                },
                &Timestamp(1),
            )
            .unwrap();
        }
        db.select_room_model(&s, 0, Some(pin()), "operator", &Timestamp(1))
            .unwrap();
        db.observe(event("question", &s), &Timestamp(2)).unwrap();
        let mut model = Interleave {
            peer: Ledger::open(&path).unwrap(),
            scope: scope("other"),
        };
        let result = db.decide_with_binding("question", Some(1), &Timestamp(3), &mut model);
        let snap = db.snapshot().unwrap();
        assert_eq!(snap.model_binding(&s).unwrap().version, 2);
        assert!(snap.queued_action("question").is_none());
        assert!(!snap.trace().iter().any(
            |t| matches!(&t.stage,Stage::Decision{choice:Choice::Reply(v),..} if v=="obsolete")
        ));
        if scheduled {
            result.unwrap();
            let budget = snap.budget().unwrap().unwrap();
            assert_eq!(budget.days[&0].tokens, 12);
        } else {
            assert!(matches!(result, Err(StoreError::Stale)));
        }
    }
}
#[test]
fn a_change_cancels_every_outbox_and_fences_a_claimed_copy_from_another_room() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir.path().join("life.db"));
    let s = scope("alpha");
    let other = scope("other");
    db.select_room_model(&s, 0, Some(pin()), "operator", &Timestamp(1))
        .unwrap();
    for (id, sc) in [("held", &s), ("other", &other)] {
        db.observe(event(id, sc), &Timestamp(2)).unwrap();
        db.decide_with_binding(id, Some(1), &Timestamp(2), &mut Reply)
            .unwrap();
    }
    let frozen = db.snapshot().unwrap();
    assert!(frozen.queued_action("held").is_some());
    let claimed = frozen.subject.outbox.get("other").unwrap().clone();
    db.select_room_model(&s, 1, None, "operator", &Timestamp(3))
        .unwrap();
    let live = db.snapshot().unwrap();
    assert!(live.queued_action("other").is_none());
    assert!(live.queued_action("held").is_none());
    assert!(matches!(
        live.subject.block_delivery(&claimed, 4),
        Some((Stage::EvidenceChanged, _))
    ));
    assert_eq!(live.birth().life_id, frozen.birth().life_id);
}

#[test]
fn new_grants_share_one_model_version_and_cross_room_rollback_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = ledger(&path);
    let first = scope("alpha");
    let private = Scope {
        audience: Audience::Direct,
        ..scope("late")
    };
    let registry = Registry::from([(pin().name, pin())]);
    db.select_room_model(&first, 0, Some(pin()), "owner", &Timestamp(1))
        .unwrap();
    assert!(db.snapshot().unwrap().model_binding(&private).is_err());
    db.grant_chat_scope(
        Grant {
            scope: private.clone(),
            can_send: true,
        },
        &Timestamp(2),
    )
    .unwrap();
    let active = db.snapshot().unwrap();
    assert_eq!(active.model_bindings().len(), 3);
    for view in active.model_bindings() {
        assert_eq!((view.version, view.target), (1, Some(pin())));
    }
    assert!(
        db.select_room_model(&private, 0, None, "owner", &Timestamp(3))
            .is_err()
    );
    db.select_room_model(&private, 1, None, "owner", &Timestamp(3))
        .unwrap();
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(db.snapshot().unwrap().global_model_binding().version, 2);
    db.rollback_room_model(&first, 2, Some(1), &registry, "owner", &Timestamp(4))
        .unwrap();
    assert_eq!(
        db.snapshot()
            .unwrap()
            .model_binding(&private)
            .unwrap()
            .target,
        Some(pin())
    );
    assert_eq!(db.model_history(&private).unwrap().len(), 3);
    db.sync_model_registry(&Registry::new(), &Timestamp(5))
        .unwrap();
    let retired = db.snapshot().unwrap();
    assert!(
        retired
            .model_bindings()
            .iter()
            .all(|b| b.version == 4 && b.target.is_none())
    );
}

#[test]
fn a_research_login_cannot_change_the_selection_via_another_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir.path().join("life.db"));
    let who = editor::EditorIdentity {
        operator: "reviewer".into(),
        login: "same-login".into(),
        expected_branch: None,
    };
    let room = scope("alpha");
    let other = scope("other");
    let now = Timestamp(2);
    db.select_room_model_as(&room, 0, Some(pin()), &who, &now)
        .unwrap();
    let mut claim = event("profile", &room);
    claim.text = "I like orchids".into();
    db.observe(claim, &now).unwrap();
    crate::store::fixture::learn(
        &mut db,
        "profile",
        &now,
        crate::LearnedKind::Person,
        "orchids",
    );
    db.enable_editor(&who, &room, "branch-only", 100, &now)
        .unwrap();
    assert!(
        db.select_room_model_as(&other, 1, None, &who, &now)
            .is_err()
    );
    assert!(
        db.rollback_room_model_as(&other, 1, None, &Registry::new(), &who, &now)
            .is_err()
    );
    let request = ReviewRequest {
        id: Uuid::new_v4(),
        expected_version: 1,
        candidate: ModelRef {
            name: "candidate".into(),
            ..pin()
        },
        objects: vec![],
        prompts: std::array::from_fn(|i| format!("probe {i}")),
    };
    assert!(
        db.prepare_model_review(&who, &other, request, 100, &now)
            .is_err()
    );
    assert_eq!(db.snapshot().unwrap().global_model_binding().version, 1);
    db.disable_editor(&who, Some(&room)).unwrap();
    db.select_room_model_as(&other, 1, None, &who, &now)
        .unwrap();
    assert!(
        db.snapshot()
            .unwrap()
            .model_binding(&room)
            .unwrap()
            .target
            .is_none()
    );
}

#[test]
fn a_new_catalog_version_during_shadow_inference_prevents_commit_and_activation() {
    use crate::store::{
        editor::EditorIdentity,
        study::{StudyChoice, StudyInput, StudyModel},
    };
    use crate::{Action, Receipt, Sender, SimulatedSender};
    struct Modify {
        peer: Ledger,
        scope: Scope,
        calls: u32,
    }
    impl StudyModel for Modify {
        fn choose(
            &mut self,
            _: &StudyInput,
        ) -> std::result::Result<(StudyChoice, ModelCall), String> {
            self.calls += 1;
            let mut revised = event("definition-2", &self.scope);
            revised.text = "moonstep means a dusk walk".into();
            self.peer.observe(revised, &Timestamp(4)).unwrap();
            crate::store::fixture::learn(
                &mut self.peer,
                "definition-2",
                &Timestamp(4),
                crate::LearnedKind::Jargon,
                "moonstep",
            );
            Ok((
                StudyChoice::Decline,
                ModelCall {
                    profile: "local".into(),
                    provider: "local".into(),
                    requested_model: "local-chat".into(),
                    returned_model: None,
                    template: "local-checkpoint-v1".into(),
                    max_output_tokens: 0,
                    temperature: None,
                    reasoning_effort: None,
                    usage: TokenUsage::default(),
                },
            ))
        }
    }
    struct Sink;
    impl Sender for Sink {
        fn send(&mut self, _: &Action) -> Receipt {
            panic!("stale comparison reached the simulated sender")
        }
    }
    impl SimulatedSender for Sink {}
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = ledger(&path);
    let s = scope("alpha");
    let mut first = event("definition-1", &s);
    first.text = "moonstep means a night walk".into();
    crate::store::fixture::bind(&mut db, &s, &Timestamp(2));
    db.observe(first, &Timestamp(2)).unwrap();
    crate::store::fixture::learn(
        &mut db,
        "definition-1",
        &Timestamp(2),
        crate::LearnedKind::Jargon,
        "moonstep",
    );
    let pick = db
        .snapshot()
        .unwrap()
        .binding_evidence(&s)
        .unwrap()
        .into_iter()
        .find(|e| e.label == "moonstep")
        .unwrap()
        .pick;
    let who = EditorIdentity {
        operator: "reader".into(),
        login: "fixture-login".into(),
        expected_branch: None,
    };
    let id = Uuid::new_v4();
    db.prepare_model_review(
        &who,
        &s,
        ReviewRequest {
            id,
            expected_version: 1,
            candidate: pin(),
            objects: vec![pick],
            prompts: std::array::from_fn(|i| format!("prompt {i}")),
        },
        200,
        &Timestamp(3),
    )
    .unwrap();
    let mut a = Modify {
        peer: Ledger::open(&path).unwrap(),
        scope: s.clone(),
        calls: 0,
    };
    let mut b = Modify {
        peer: Ledger::open(&path).unwrap(),
        scope: s.clone(),
        calls: 0,
    };
    assert!(
        db.run_model_review(&who, &s, id, (&mut a, &mut b), &Timestamp(4), &mut Sink)
            .is_err()
    );
    assert_eq!((a.calls, b.calls), (1, 0));
    assert!(
        db.activate_model_review(&who, &s, id, &Timestamp(5))
            .is_err()
    );
    assert!(
        db.pending_model_review(&who, &s, &Timestamp(5))
            .unwrap()
            .is_none()
    );
    assert_eq!(db.snapshot().unwrap().model_binding(&s).unwrap().version, 1);
}

#[test]
fn a_comparison_cannot_outlive_its_login_deadline_or_an_observed_expiry() {
    use crate::store::editor::EditorIdentity;
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir.path().join("life.db"));
    let s = scope("alpha");
    let who = EditorIdentity {
        operator: "tester".into(),
        login: "specific-login".into(),
        expected_branch: None,
    };
    let id = Uuid::new_v4();
    db.prepare_model_review(
        &who,
        &s,
        ReviewRequest {
            id,
            expected_version: 0,
            candidate: pin(),
            objects: vec![],
            prompts: std::array::from_fn(|i| format!("probe {i}")),
        },
        5,
        &Timestamp(2),
    )
    .unwrap();
    assert!(db.model_review(&who, &s, id, &Timestamp(5)).is_err());
    assert!(db.model_review(&who, &s, id, &Timestamp(4)).is_err());
    assert!(
        db.snapshot()
            .unwrap()
            .model_binding(&s)
            .unwrap()
            .target
            .is_none()
    );
}
