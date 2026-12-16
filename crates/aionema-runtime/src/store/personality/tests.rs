//! Native synthetic messages and a metered stand-in for the authorized provider.
use super::*;
use crate::meaning::Privacy;
#[cfg(feature = "ethos5m")]
use crate::meaning::{Link, Meaning};
use crate::store::fixture;
use crate::{Choice, Context, ModelCall, TokenQuote, TokenUsage};
use aionema_life::{Audience, Grant};
use attention::{Limits, Policy};
use binding::ModelRef;
use std::cell::Cell;

const NOW: Timestamp = Timestamp(50);
const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn room() -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "replay".into(),
        audience: Audience::Group,
        conversation: "42".into(),
        topic: Some("29".into()),
    }
}

fn other() -> Scope {
    Scope {
        topic: Some("30".into()),
        ..room()
    }
}

fn operator() -> EditorIdentity {
    EditorIdentity {
        operator: "owner".into(),
        login: "fixture".into(),
        expected_branch: None,
    }
}

fn pin() -> ModelRef {
    ModelRef {
        name: "fixture".into(),
        generation: "frozen".into(),
        provider: "openai_compatible".into(),
        model: "language-model".into(),
    }
}

fn start(path: &Path, scheduled: bool) -> Ledger {
    let profile = BirthProfile {
        name: "Synthetic".into(),
        source: "native/fixture".into(),
        grants: [room(), other()]
            .map(|scope| Grant {
                scope,
                can_send: true,
            })
            .to_vec(),
    };
    let mut db = Ledger::create(path, profile, &NOW, Gate::MentionsOnly).unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    if scheduled {
        db.configure_attention(
            Policy::MentionsOnly,
            Limits {
                retained_bytes: 100_000,
                conversation_bytes: 80_000,
                checkpoint_bytes: 200_000,
                hot_bytes: 8192,
                turn_tokens: 50,
                online_tokens_per_day: 100,
                calls_per_group_per_day: 5,
                unaddressed_replies_per_group_per_day: 2,
                background_jobs_per_day: 2,
                background_tokens_per_day: 100,
                batch_ms: 20,
                window_ms: 60,
            },
            &NOW,
        )
        .unwrap();
    }
    db.select_room_model(&room(), 0, Some(pin()), "owner", &NOW)
        .unwrap();
    db
}

fn message(scope: &Scope, id: &str, text: &str) -> Event {
    Event {
        id: id.into(),
        scope: scope.clone(),
        version: crate::EVENT_VERSION,
        speaker: "visitor".into(),
        text: text.into(),
        platform_time: None,
        kind: EventKind::Message {
            interaction: None,
            reply_to: None,
            display: "Mira".into(),
            addressed: false,
            deadline: 500,
            media: None,
        },
    }
}

fn observe(db: &mut Ledger, id: &str, text: &str) {
    assert!(db.observe(message(&room(), id, text), &NOW).unwrap());
}

fn consent(db: &Ledger, version: i64) -> PersonalityConsent<'static> {
    let state = db.snapshot().unwrap();
    PersonalityConsent {
        life: state.birth().life_id,
        version,
        model_version: state.subject.model_version(&room()),
        login_expires_at: 500,
        continuation: None,
    }
}

fn configure(db: &mut Ledger, version: i64, hash: Option<&str>) -> Result<PersonalitySettings> {
    db.set_personality(&operator(), &room(), consent(db, version), hash, &NOW)
}

#[test]
fn expired_or_rebound_consent_fails_at_install_check_and_at_commit() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life"), false);
    let expected = consent(&db, 0);
    let before = db.snapshot().unwrap().revision();
    #[cfg(feature = "ethos5m")]
    db.check_personality_install(&operator(), &room(), expected, &NOW)
        .unwrap();
    for (request, clock) in [
        (expected, Timestamp(expected.login_expires_at)),
        (
            PersonalityConsent {
                model_version: 99,
                login_expires_at: 600,
                ..expected
            },
            Timestamp(501),
        ),
    ] {
        assert!(matches!(
            db.check_personality_install(&operator(), &room(), request, &clock),
            Err(StoreError::Stale)
        ));
        assert!(matches!(
            db.set_personality(&operator(), &room(), request, Some(HASH), &clock),
            Err(StoreError::Stale)
        ));
    }
    let state = db.snapshot().unwrap();
    assert_eq!(state.revision(), before);
    assert!(!state.personality(&room()).unwrap().enabled);
}

#[derive(Default)]
struct Planner {
    hooks: bool,
    fail_quote: bool,
    basis: Option<PersonalityBasis>,
    quotes: Cell<usize>,
    calls: usize,
    no_meter: bool,
    switch: Option<Ledger>,
    quote_peer: Option<std::cell::RefCell<Ledger>>,
    pause: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
}

impl Model for Planner {
    fn hook_generation(&self) -> Option<&str> {
        self.hooks.then_some("fixture-generation")
    }
    fn personality_basis(&self) -> Option<&PersonalityBasis> {
        self.basis.as_ref()
    }

    fn token_quote(&self, _: &Context) -> std::result::Result<TokenQuote, String> {
        self.quotes.set(self.quotes.get() + 1);
        if self.fail_quote {
            return Err("interrupted during input preparation".into());
        }
        if let Some(peer) = &self.quote_peer {
            configure(&mut peer.borrow_mut(), 1, None).unwrap();
        }
        Ok(TokenQuote {
            input: 4,
            max_output: 4,
        })
    }

    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        self.calls += 1;
        if let Some((entered, release)) = &self.pause {
            entered.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        if let Some(peer) = &mut self.switch {
            configure(peer, 1, None).unwrap();
            configure(peer, 2, Some(HASH)).unwrap();
        }
        Ok(Choice::Reply("external reply".into()))
    }

    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
        let target = pin();
        let call = ModelCall {
            profile: target.name,
            provider: target.provider,
            requested_model: target.model,
            returned_model: None,
            template: "synthetic".into(),
            max_output_tokens: 4,
            temperature: None,
            reasoning_effort: None,
            usage: TokenUsage {
                input: Some(4),
                output: Some(2),
                total: Some(6),
                cached_input: None,
            },
        };
        Ok((self.decide(c)?, (!self.no_meter).then_some(call)))
    }
}

#[test]
fn read_only_plugin_events_recheck_their_own_source_before_running() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life"), false);
    observe(&mut db, "first", "Only this text");
    let snap = db.snapshot().unwrap();
    let life = snap.birth().life_id;
    let revision = snap.revision();
    let allowed = |db: &Ledger, with_text| {
        db.plugin_observation(life, "first", revision, with_text, &NOW)
            .unwrap()
    };
    assert!(allowed(&db, true).is_none());
    fixture::decide(&mut db, "first", &NOW, fixture::plan(Choice::Silence));
    assert_eq!(allowed(&db, true).unwrap().text, "Only this text");
    assert!(allowed(&db, false).unwrap().text.is_empty());
    db.grant_chat_scope(
        Grant {
            scope: other(),
            can_send: false,
        },
        &NOW,
    )
    .unwrap();
    assert!(allowed(&db, true).is_some());
    for can_send in [false, true] {
        db.grant_chat_scope(
            Grant {
                scope: room(),
                can_send,
            },
            &NOW,
        )
        .unwrap();
        assert!(allowed(&db, true).is_none());
    }
    observe(&mut db, "confidential", "Keep this private");
    fixture::hold(&mut db, "confidential", &NOW, Privacy::Hold);
    assert!(
        db.plugin_observation(
            life,
            "confidential",
            db.snapshot().unwrap().revision(),
            true,
            &NOW
        )
        .unwrap()
        .is_none()
    );
    observe(&mut db, "next", "The sky is clear.");
    fixture::decide(&mut db, "next", &NOW, fixture::plan(Choice::Silence));
    let rev = db.snapshot().unwrap().revision();
    assert!(
        db.plugin_observation(life, "next", rev, true, &NOW)
            .unwrap()
            .is_some()
    );
    observe(&mut db, "hold", "/knowledge hold next");
    assert!(
        db.plugin_observation(life, "next", rev, true, &NOW)
            .unwrap()
            .is_none()
    );
}

#[test]
fn scheduled_hooks_claim_once_before_the_quote_and_recheck_grants_at_delivery() {
    for fail_quote in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let mut db = start(&path, true);
        #[cfg(feature = "ethos5m")]
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "hooked", "Question");
        #[cfg(feature = "ethos5m")]
        let initial = enabled::planner(&db, "hooked");
        #[cfg(not(feature = "ethos5m"))]
        let initial = Planner::default();
        let mut model = Planner {
            hooks: true,
            fail_quote,
            ..initial
        };
        assert_eq!(
            db.decide_with_binding("hooked", Some(1), &NOW, &mut model)
                .is_err(),
            fail_quote
        );
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        db.decide_with_binding("hooked", Some(1), &NOW, &mut model)
            .unwrap();
        assert_eq!(model.quotes.get(), 1);
        assert_eq!(model.calls, usize::from(!fail_quote));
        if fail_quote {
            assert!(
                db.snapshot()
                    .unwrap()
                    .budget()
                    .unwrap()
                    .unwrap()
                    .days
                    .is_empty()
            );
        } else {
            assert!(db.snapshot().unwrap().queued_reply("hooked"));
            assert!(
                db.guard_plugin_handoff("hooked", Some("revoked"), &NOW)
                    .unwrap()
            );
        }
        assert_eq!(db.snapshot().unwrap().outstanding_topics(), 0);
    }
}

#[test]
fn concurrent_redelivery_cannot_issue_a_second_external_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = start(&path, false);
    #[cfg(feature = "ethos5m")]
    configure(&mut db, 0, Some(HASH)).unwrap();
    observe(&mut db, "same", "A single turn");
    let mut peer = Ledger::open(&path).unwrap();
    let (entered, wait) = std::sync::mpsc::channel();
    let (resume, release) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        #[cfg(feature = "ethos5m")]
        let initial = enabled::planner(&db, "same");
        #[cfg(not(feature = "ethos5m"))]
        let initial = Planner::default();
        let mut planner = Planner {
            pause: Some((entered, release)),
            ..initial
        };
        assert!(matches!(
            db.decide_with_binding("same", Some(1), &NOW, &mut planner),
            Err(StoreError::Stale)
        ));
        planner.calls
    });
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        !peer
            .observe(message(&room(), "same", "A single turn"), &NOW)
            .unwrap()
    );
    assert!(!peer.snapshot().unwrap().needs_plan("same"));
    let mut duplicate = Planner::default();
    peer.decide_with_binding("same", Some(1), &NOW, &mut duplicate)
        .unwrap();
    assert_eq!(duplicate.calls, 0);
    // Saving through another room changes this same life's policy.
    let mut settings = learning::LearningSettings::default();
    settings.expression.learn = false;
    peer.set_learning_settings(&operator(), &other(), 0, settings, &NOW)
        .unwrap();
    resume.send(()).unwrap();
    assert_eq!(worker.join().unwrap(), 1);
    let snap = peer.snapshot().unwrap();
    assert!(!snap.queued_reply("same"));
    assert!(
        snap.trace()
            .iter()
            .any(|row| row.event == "same" && matches!(row.stage, Stage::DiscardedModelCall(_)))
    );
    assert_eq!(
        snap.trace()
            .iter()
            .filter(|t| t.event == "same" && t.stage == Stage::ModelRequested)
            .count(),
        1
    );
}

#[test]
fn failed_or_interrupted_provider_attempts_do_not_retry_after_restart() {
    struct Fail(bool);
    impl Model for Fail {
        fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
            assert!(!self.0, "simulated worker crash");
            Err("unknown provider outcome".into())
        }
    }
    for interrupted in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let mut db = start(&path, false);
        observe(&mut db, "only", "No retry");
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            db.decide_with_binding("only", Some(1), &NOW, &mut Fail(interrupted))
        }));
        if interrupted {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().is_err());
        }
        drop(db);
        let mut db = Ledger::open(path).unwrap();
        assert!(
            !db.observe(message(&room(), "only", "No retry"), &NOW)
                .unwrap()
        );
        db.skip_chat_decision(&room(), "only", &NOW).unwrap();
        let mut duplicate = Planner::default();
        db.decide_with_binding("only", Some(1), &NOW, &mut duplicate)
            .unwrap();
        let snap = db.snapshot().unwrap();
        assert_eq!(duplicate.calls, 0);
        assert!(!snap.needs_plan("only") && !snap.queued_reply("only"));
        assert!(db.delivery_status("only").unwrap().is_none());
        assert_eq!(
            snap.trace()
                .iter()
                .filter(|r| r.stage == Stage::DecisionUnavailable)
                .count(),
            usize::from(!interrupted)
        );
    }
}

#[test]
fn ordinary_external_messages_always_get_a_turn_and_host_controls_remain_local() {
    for scheduled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), scheduled);
        let mut model = Planner::default();
        observe(&mut db, "first", "Sunrise.");
        observe(&mut db, "second", "Evening.");
        for id in ["first", "second"] {
            assert!(db.snapshot().unwrap().needs_plan(id));
            db.decide_with_binding(id, Some(1), &NOW, &mut model)
                .unwrap();
            assert!(!db.snapshot().unwrap().needs_plan(id));
        }
        assert_eq!(model.calls, 2);
        assert_eq!(model.quotes.get(), if scheduled { 2 } else { 0 });
        assert!(
            !db.observe(message(&room(), "first", "Sunrise."), &NOW)
                .unwrap()
        );
        db.decide_with_binding("first", Some(1), &NOW, &mut model)
            .unwrap();
        observe(&mut db, "control", "/knowledge room");
        db.decide_with_binding("control", Some(1), &NOW, &mut model)
            .unwrap();
        assert_eq!(model.calls, 2);
        assert_eq!(model.quotes.get(), if scheduled { 2 } else { 0 });
        db.observe(message(&other(), "other", "Dusk."), &NOW)
            .unwrap();
        assert!(db.snapshot().unwrap().needs_plan("other"));
        db.decide_with_binding("other", Some(1), &NOW, &mut model)
            .unwrap();
        observe(&mut db, "skip", "No service.");
        for _ in 0..2 {
            db.skip_chat_decision(&room(), "skip", &NOW).unwrap();
        }
        assert_eq!(
            db.snapshot()
                .unwrap()
                .trace()
                .iter()
                .filter(|t| t.event == "skip" && t.stage == Stage::DecisionUnavailable)
                .count(),
            1
        );
        db.decide_with_binding("skip", Some(1), &NOW, &mut model)
            .unwrap();
        assert_eq!(model.calls, 3);
        db.grant_chat_scope(
            Grant {
                scope: room(),
                can_send: false,
            },
            &NOW,
        )
        .unwrap();
        observe(&mut db, "read", "Moonlight means the silver path.");
        assert!(!db.snapshot().unwrap().needs_plan("read"));
        assert!(db.snapshot().unwrap().catalog(&room()).is_empty());
        assert_eq!(
            db.snapshot().unwrap().event("read").unwrap().text,
            "Moonlight means the silver path."
        );
        // A receive-only conversation cannot veto a life-wide preference.
        // Its own future observations still require an eligible grant.
        assert_eq!(
            configure(&mut db, 0, Some(HASH)).is_ok(),
            cfg!(feature = "ethos5m")
        );
        assert!(!db.snapshot().unwrap().needs_plan("read"));
    }
}

#[test]
fn checkpoint_and_live_binding_survive_restart_while_an_archive_copy_stays_unbound() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = start(&path, false);
    observe(&mut db, "first", "First observation.");
    let before = db.checkpoint().unwrap();
    assert_eq!(before.model_binding(&room()).unwrap().target, Some(pin()));
    assert!(!before.personality(&room()).unwrap().enabled);
    drop(db);
    let readonly = Ledger::open_read_only(&path).unwrap();
    assert_eq!(readonly.snapshot().unwrap(), before);
    let copy = dir.path().join("restore");
    Ledger::restore_life_archive(&copy, &readonly.export_life_archive().unwrap()).unwrap();
    drop(readonly);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(db.snapshot().unwrap(), before);
    assert_eq!(
        db.load_checkpoint(before.revision()).unwrap().unwrap(),
        before
    );
    observe(&mut db, "new", "Next.");
    assert_eq!(
        Ledger::restore_life_archive(&copy, &db.export_life_archive().unwrap()).unwrap(),
        life_archive::RestoreStatus::Advanced
    );
    let restored = Ledger::open_read_only(copy).unwrap();
    let state = restored.snapshot().unwrap();
    assert!(state.event("first").is_some() && state.event("new").is_some());
    assert!(state.model_binding(&room()).unwrap().target.is_none());
    assert!(!state.personality(&room()).unwrap().enabled);
    let frozen = restored
        .load_checkpoint(before.revision())
        .unwrap()
        .unwrap();
    assert!(frozen.event("first").is_some() && frozen.event("new").is_none());
    assert!(frozen.model_binding(&room()).unwrap().target.is_none());
}

#[cfg(not(feature = "ethos5m"))]
#[test]
fn a_build_without_the_optional_backend_does_not_replace_an_enabled_personality() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life"), false);
    assert!(configure(&mut db, 0, Some(HASH)).is_err());
    db.change(&NOW, "synthetic_existing_binding", |_, s, at| {
        s.subject.personality = Some(Control {
            version: 1,
            binding_sha256: Some(HASH.to_owned()),
            operator: "owner".into(),
            updated_at: at,
        });
        Ok(((), true))
    })
    .unwrap();
    observe(&mut db, "message", "No fallback.");
    let mut provider = Planner::default();
    assert!(
        db.decide_with_binding("message", Some(1), &NOW, &mut provider)
            .is_err()
    );
    assert_eq!(provider.calls, 0);
    assert!(!configure(&mut db, 1, None).unwrap().enabled);
    assert!(!db.snapshot().unwrap().needs_plan("message"));
}

#[cfg(feature = "ethos5m")]
mod enabled {
    use super::*;
    use crate::{Action, Receipt, ReplyRef, Sender};
    use std::collections::BTreeMap;

    pub(super) fn planner(db: &Ledger, id: &str) -> Planner {
        let state = db.snapshot().unwrap();
        let settings = state.personality(&room()).unwrap();
        Planner {
            basis: Some(PersonalityBasis {
                life: settings.life,
                scope: room(),
                event: id.to_owned(),
                revision: state.revision(),
                version: settings.version,
                binding_sha256: settings.binding_sha256.unwrap(),
            }),
            ..Planner::default()
        }
    }
    fn reviewed(db: &mut Ledger, id: &str) {
        fixture::decide(db, id, &NOW, fixture::plan(Choice::Silence));
    }
    fn ids(db: &Ledger, id: &str) -> Vec<String> {
        db.snapshot()
            .unwrap()
            .personality_events(&room(), id)
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect()
    }

    #[test]
    fn operator_can_inspect_a_local_model_call_after_a_different_room_changed_the_personality() {
        use crate::provider::turn_notes::{Detail, Notes, Recorded};
        struct Metered(Planner, Notes);
        impl Model for Metered {
            fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
                unreachable!()
            }
            fn personality_basis(&self) -> Option<&PersonalityBasis> {
                self.0.personality_basis()
            }
            fn token_quote(&self, c: &Context) -> std::result::Result<TokenQuote, String> {
                self.0.token_quote(c)
            }
            fn decide_with_metadata(
                &mut self,
                ctx: &Context,
            ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
                assert!(!ctx.evidence().iter().any(|id| id == "elsewhere"));
                let result = self.0.decide_with_metadata(ctx)?;
                self.1.0.push(Recorded {
                    event: ctx.question.id.clone(),
                    scope: ctx.question.scope.clone(),
                    call: result.1.clone().unwrap(),
                    detail: Detail {
                        text: Some("Approved local summary".into()),
                        summary: true,
                        truncated: false,
                        withheld: false,
                        tool: None,
                    },
                    cited: vec![],
                });
                Ok(result)
            }
            fn take_turn_notes(&mut self) -> Option<Notes> {
                Some(std::mem::take(&mut self.1))
            }
        }
        for scheduled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("life");
            let mut db = start(&path, scheduled);
            configure(&mut db, 0, Some(HASH)).unwrap();
            db.observe(
                message(&other(), "elsewhere", "Synthetic other-room experience"),
                &NOW,
            )
            .unwrap();
            reviewed(&mut db, "elsewhere");
            observe(&mut db, "local", "Local message");
            let mut model = Metered(planner(&db, "local"), Notes::default());
            db.decide_with_binding("local", Some(1), &NOW, &mut model)
                .unwrap();
            let snapshot = db.snapshot().unwrap();
            let row = snapshot
                .trace()
                .iter()
                .find(|r| r.event == "local" && r.metered_review())
                .unwrap();
            assert!(
                row.evidence[row.context_evidence_count.unwrap()..]
                    .iter()
                    .any(|id| id == "elsewhere")
            );
            drop(db);
            let mut db = Ledger::open(&path).unwrap();
            let report = db
                .turn_trace(&operator(), &room(), "local", None, &NOW)
                .unwrap()
                .unwrap();
            assert_eq!(report["state"], "available");
            assert_eq!(
                report["steps"][0]["reasoning"]["text"],
                "Approved local summary"
            );
            assert!(!report.to_string().contains("other-room"));
            assert!(
                db.turn_trace(&operator(), &other(), "local", None, &NOW)
                    .unwrap()
                    .is_none()
            );
            db.erase_evidence(snapshot.birth().life_id, &other(), "elsewhere", &NOW)
                .unwrap();
            assert!(
                !db.turn_trace(&operator(), &room(), "local", None, &NOW)
                    .unwrap()
                    .unwrap()
                    .to_string()
                    .contains("Approved local summary")
            );
        }
    }

    #[test]
    fn initiative_uses_the_latest_life_prefix_but_never_becomes_an_observation() {
        struct Wait(Planner);

        impl Model for Wait {
            fn personality_basis(&self) -> Option<&PersonalityBasis> {
                self.0.personality_basis()
            }

            fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
                Ok(Choice::Wait)
            }

            fn decide_with_metadata(
                &mut self,
                context: &Context,
            ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
                self.0
                    .decide_with_metadata(context)
                    .map(|(_, metadata)| (Choice::Wait, metadata))
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        let settings = configure(&mut db, 0, Some(HASH)).unwrap();
        db.set_initiative(
            &operator(),
            settings.life,
            0,
            crate::store::initiative::Policy {
                commitments: false,
                offset_minutes: 0,
                follow_up_seconds: 1,
                opening_seconds: 0,
                window_seconds: 3,
                daily_limit: 2,
            },
            &NOW,
        )
        .unwrap();
        db.authorize_initiative(&operator(), settings.life, 1, &room(), true, &NOW)
            .unwrap();
        observe(&mut db, "anchor", "A note to revisit.");
        let mut wait = Wait(planner(&db, "anchor"));
        db.decide_with_binding("anchor", Some(1), &NOW, &mut wait)
            .unwrap();
        db.observe(
            message(&other(), "elsewhere", "A separate real observation."),
            &Timestamp(100),
        )
        .unwrap();
        fixture::decide(
            &mut db,
            "elsewhere",
            &Timestamp(100),
            fixture::plan(Choice::Silence),
        );
        let due = Timestamp(1_050);
        let id = db.claim_initiative(&room(), &due).unwrap().unwrap();
        assert_eq!(ids(&db, "anchor"), ["anchor"]);
        assert_eq!(ids(&db, &id), ["anchor", "elsewhere"]);
        let state = db.snapshot().unwrap();
        assert_eq!(state.personality(&room()).unwrap().observations, 2);
        let event = state.event(&id).unwrap();
        assert_eq!(
            state.subject.personality_sources(event),
            ["anchor", "elsewhere"]
        );
        assert!(!ordinary_message(event));
        let payload = serde_json::to_string(&state.subject.context(&id, due.0)).unwrap();
        assert!(!payload.contains("elsewhere") && !payload.contains("separate real observation"));
        let mut unverified = Planner::default();
        assert!(
            db.decide_with_binding(&id, Some(1), &due, &mut unverified)
                .is_err()
        );
        assert_eq!(unverified.calls, 0);
        let mut verified = planner(&db, &id);
        db.decide_with_binding(&id, Some(1), &due, &mut verified)
            .unwrap();
        assert_eq!(verified.calls, 1);
        assert!(db.suppress_unavailable_chat(&id, true, None, &due).unwrap());
    }

    #[test]
    fn restart_without_matching_local_weights_retires_an_unsent_reply() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let mut db = start(&path, false);
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "request", "Hello");
        let mut model = planner(&db, "request");
        db.decide_with_binding("request", Some(1), &NOW, &mut model)
            .unwrap();
        assert!(db.snapshot().unwrap().queued_action("request").is_some());
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        assert!(
            !db.suppress_unavailable_chat("request", false, Some(HASH), &NOW)
                .unwrap()
        );
        assert!(
            db.suppress_unavailable_chat("request", false, None, &NOW)
                .unwrap()
        );
        assert!(db.snapshot().unwrap().queued_action("request").is_none());
        assert_eq!(
            db.delivery_status("request").unwrap(),
            Some(DeliveryStatus::Suppressed)
        );
        assert!(
            !db.suppress_unavailable_chat("request", false, Some(HASH), &NOW)
                .unwrap()
        );
    }

    #[test]
    fn archive_continuation_is_inert_and_requires_the_approved_prefix_and_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("source"), false);
        observe(&mut db, "before", "Earlier");
        let life = configure(&mut db, 0, Some(HASH)).unwrap().life;
        observe(&mut db, "a", "One");
        reviewed(&mut db, "a");
        observe(&mut db, "b", "Two");
        reviewed(&mut db, "b");
        db.select_room_model(&room(), 1, None, "owner", &NOW)
            .unwrap();
        let archive = db.export_life_archive_with_personality().unwrap();
        assert_eq!(archive.version(), 2);
        assert_eq!(archive.info().unwrap().counts["personality_rooms"], 1);
        let mut forged = serde_json::to_value(&archive).unwrap();
        forged["snapshot"]["subject"]["continuation"]["events"][0] = "before".into();
        assert!(
            serde_json::from_value::<life_archive::NativeArchive>(forged)
                .unwrap()
                .info()
                .is_err()
        );
        for mode in [ContinuationMode::Resume, ContinuationMode::Restart] {
            let path = dir.path().join(format!("{mode:?}"));
            Ledger::restore_life_archive(&path, &archive).unwrap();
            let mut copy = Ledger::open(&path).unwrap();
            let settings = copy.snapshot().unwrap().personality(&room()).unwrap();
            assert_eq!(settings.life, life);
            assert!(!settings.enabled && settings.binding_sha256.is_none());
            let pending = settings.continuation.unwrap();
            assert_eq!(pending.observations, 2);
            assert_eq!(copy.export_life_archive().unwrap().version(), 1);
            copy.grant_chat_scope(
                Grant {
                    scope: room(),
                    can_send: true,
                },
                &NOW,
            )
            .unwrap();
            let registry = [(pin().name, pin())].into_iter().collect();
            copy.rollback_room_model(&room(), 2, Some(1), &registry, "owner", &NOW)
                .unwrap();
            assert!(configure(&mut copy, 0, Some(HASH)).is_err());
            let choice = ContinuationChoice {
                mode,
                observations: 2,
                binding_sha256: HASH.into(),
                checksum: pending.checksum,
            };
            let approval = PersonalityConsent {
                continuation: Some(&choice),
                ..consent(&copy, 0)
            };
            if mode == ContinuationMode::Resume {
                assert!(
                    copy.set_personality(
                        &operator(),
                        &room(),
                        approval,
                        Some(&"b".repeat(64)),
                        &NOW
                    )
                    .is_err()
                );
            }
            let started = copy
                .set_personality(&operator(), &room(), approval, Some(HASH), &NOW)
                .unwrap();
            assert!(started.enabled && started.continuation.is_none());
            observe(&mut copy, "next", "Next");
            let expected = if mode == ContinuationMode::Resume {
                vec!["a", "b", "next"]
            } else {
                vec!["next"]
            };
            assert_eq!(ids(&copy, "next"), expected);
        }
    }

    #[test]
    fn consent_is_life_bound_versioned_and_never_granted_by_a_portable_archive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let mut db = start(&path, false);
        let expected = consent(&db, 0);
        observe(&mut db, "prior", "Moonbell means a night shift.");
        fixture::learn(
            &mut db,
            "prior",
            &NOW,
            crate::LearnedKind::Jargon,
            "Moonbell",
        );
        assert!(configure(&mut db, 0, Some("unverified")).is_err());
        assert!(
            db.set_personality(
                &operator(),
                &other(),
                PersonalityConsent {
                    model_version: 0,
                    ..expected
                },
                Some(HASH),
                &NOW
            )
            .is_err()
        );
        let stranger = start(&dir.path().join("other"), false)
            .snapshot()
            .unwrap()
            .birth()
            .life_id;
        assert!(
            db.set_personality(
                &operator(),
                &room(),
                PersonalityConsent {
                    life: stranger,
                    ..expected
                },
                Some(HASH),
                &NOW
            )
            .is_err()
        );
        db.enable_editor(&operator(), &room(), "experiment", 500, &NOW)
            .unwrap();
        assert!(configure(&mut db, 0, Some(HASH)).is_err());
        db.disable_editor(&operator(), Some(&room())).unwrap();
        let first = configure(&mut db, 0, Some(HASH)).unwrap();
        assert_eq!(first.observations, 0);
        assert!(configure(&mut db, 0, None).is_err());
        assert_eq!(first, configure(&mut db, 1, Some(HASH)).unwrap());
        assert!(!db.snapshot().unwrap().needs_plan("prior"));
        observe(&mut db, "one", "Fresh.");
        reviewed(&mut db, "one");
        db.observe(message(&other(), "unrelated", "Elsewhere."), &NOW)
            .unwrap();
        observe(&mut db, "two", "Current.");
        reviewed(&mut db, "unrelated");
        reviewed(&mut db, "two");
        let checkpoint = db.checkpoint().unwrap();
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        assert_eq!(ids(&db, "one"), ["one"]);
        assert_eq!(ids(&db, "two"), ["one", "unrelated", "two"]);
        assert_eq!(
            db.snapshot()
                .unwrap()
                .personality(&room())
                .unwrap()
                .observations,
            3
        );
        assert!(checkpoint.personality_events(&room(), "unrelated").is_err());
        let archive = db.export_life_archive().unwrap();
        let bytes = serde_json::to_string(&archive).unwrap();
        assert!(!bytes.contains(HASH) && !bytes.contains("personality_version"));
        let mut forged = serde_json::to_value(&archive).unwrap();
        forged["snapshot"]["subject"]["personality"] =
            serde_json::to_value(&checkpoint.subject.personality).unwrap();
        assert!(
            serde_json::from_value::<life_archive::NativeArchive>(forged)
                .unwrap()
                .info()
                .is_err()
        );
        let mut forged = serde_json::to_value(&archive).unwrap();
        forged["snapshot"]["subject"]["trace"][0]["personality_version"] = 1.into();
        assert!(
            serde_json::from_value::<life_archive::NativeArchive>(forged)
                .unwrap()
                .info()
                .is_err()
        );
        let copy = dir.path().join("copy");
        Ledger::restore_life_archive(&copy, &archive).unwrap();
        let restored = Ledger::open(&copy).unwrap();
        let settings = restored.snapshot().unwrap().personality(&room()).unwrap();
        assert!(!settings.enabled && settings.binding_sha256.is_none());
        assert!(restored.snapshot().unwrap().event("one").is_some());
        assert!(
            !restored
                .load_checkpoint(checkpoint.revision())
                .unwrap()
                .unwrap()
                .personality(&room())
                .unwrap()
                .enabled
        );
        configure(&mut db, 1, None).unwrap();
        configure(&mut db, 2, Some(HASH)).unwrap();
        observe(&mut db, "new", "Fresh again.");
        assert_eq!(ids(&db, "new"), ["new"]);
    }

    #[test]
    fn a_confidential_correction_can_be_planned_once_but_does_not_enter_the_next_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "first", "Keep this private");
        fixture::hold(&mut db, "first", &NOW, Privacy::Hold);
        let mut event = message(&room(), "correction", "Correction: A different time");
        if let EventKind::Message { reply_to, .. } = &mut event.kind {
            *reply_to = Some(ReplyRef {
                event: Some("first".into()),
                platform_message: "1".into(),
                to_subject: false,
            });
        }
        db.observe(event, &NOW).unwrap();
        assert_eq!(ids(&db, "correction"), ["correction"]);
        fixture::hold(&mut db, "correction", &NOW, Privacy::Hold);
        assert!(
            db.snapshot()
                .unwrap()
                .trace()
                .iter()
                .any(|r| r.event == "correction" && r.reviewed)
        );
        observe(&mut db, "later", "Hello.");
        assert_eq!(ids(&db, "later"), ["later"]);
        let mut hold = message(&room(), "hold-again", "Keep this private");
        if let EventKind::Message { reply_to, .. } = &mut hold.kind {
            *reply_to = Some(ReplyRef {
                event: Some("correction".into()),
                platform_message: "2".into(),
                to_subject: false,
            });
        }
        db.observe(hold, &NOW).unwrap();
        fixture::hold(&mut db, "hold-again", &NOW, Privacy::HoldQuoted);
        assert!(
            db.snapshot()
                .unwrap()
                .personality_events(&room(), "correction")
                .is_err()
        );
    }

    #[test]
    fn personality_trials_lose_held_evidence_and_cannot_resume_after_regrant() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "prior", "Moonbell means a night shift.");
        fixture::learn(
            &mut db,
            "prior",
            &NOW,
            crate::LearnedKind::Jargon,
            "Moonbell",
        );
        observe(&mut db, "second", "A later observation");
        reviewed(&mut db, "second");
        let mut who = operator();
        let branch = db
            .enable_editor(&who, &room(), "test", 500, &NOW)
            .unwrap()
            .branch;
        who.expected_branch = Some(branch.clone());
        let inspect = |db: &mut Ledger| db.personality_experiment(&who, &room(), HASH, 500, &NOW);
        let view = inspect(&mut db).unwrap();
        assert_eq!(view.offer.observations, 2);
        // A sentinel row is sufficient to check physical removal without weights.
        db.connection
            .execute(
                "INSERT INTO personality_trials VALUES(?1,'test',?2,1,2,'second','{}')",
                params![branch, serde_json::to_string(&room()).unwrap()],
            )
            .unwrap();
        let count = |db: &Ledger| {
            db.connection
                .query_row("SELECT count(*) FROM personality_trials", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        };
        observe(&mut db, "after", "A new observation");
        assert_eq!(count(&db), 1);
        observe(&mut db, "hold", "/knowledge hold prior");
        assert_eq!(count(&db), 0);
        assert!(inspect(&mut db).is_err());
        assert!(db.editor_status(&who, &room(), &NOW).unwrap().is_none());
        fixture::learn(
            &mut db,
            "after",
            &NOW,
            crate::LearnedKind::Memory,
            "observation",
        );
        let next = db
            .enable_editor(&operator(), &room(), "test", 500, &NOW)
            .unwrap();
        let new_who = EditorIdentity {
            expected_branch: Some(next.branch),
            ..operator()
        };
        assert!(
            db.personality_experiment(&new_who, &room(), HASH, 500, &NOW)
                .is_ok()
        );
        for can_send in [false, true] {
            db.grant_chat_scope(
                Grant {
                    scope: room(),
                    can_send,
                },
                &NOW,
            )
            .unwrap();
        }
        assert!(
            db.personality_experiment(&new_who, &room(), HASH, 500, &NOW)
                .is_err()
        );
    }

    #[test]
    fn a_recalled_parent_does_not_hide_unrelated_replies_via_state_only_dependencies() {
        struct Delivered;
        impl Sender for Delivered {
            fn send(&mut self, _: &Action) -> Receipt {
                Receipt::Delivered("synthetic-answer".into())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "root", "The old plan.");
        let mut comment = message(&room(), "comment", "That sounds good.");
        if let EventKind::Message { reply_to, .. } = &mut comment.kind {
            *reply_to = Some(ReplyRef {
                platform_message: "1".into(),
                event: Some("root".into()),
                to_subject: false,
            });
        }
        db.observe(comment, &NOW).unwrap();
        reviewed(&mut db, "comment");
        db.recall_chat(
            Event {
                kind: EventKind::Withdraw {
                    question: "root".into(),
                },
                ..message(&room(), "recall", "cancel")
            },
            &NOW,
        )
        .unwrap();
        observe(&mut db, "next", "What time is it?");
        let mut remote = planner(&db, "next");
        db.decide_with_binding("next", Some(1), &NOW, &mut remote)
            .unwrap();
        let lease = db.acquire(100, &NOW).unwrap();
        db.dispatch("next", &lease, &NOW, &mut Delivered).unwrap();
        let state = db.snapshot().unwrap();
        let line = |event: &str, from_subject| crate::LineRef {
            event: event.into(),
            from_subject,
        };
        assert!(!state.can_quote(&room(), &line("comment", false)));
        assert!(state.can_quote(&room(), &line("next", true)));
        let sources = state.reply_sources(&room(), "next").unwrap();
        assert_eq!(
            sources.iter().map(|s| s.event.as_str()).collect::<Vec<_>>(),
            ["next"]
        );
        let decision = state
            .trace()
            .iter()
            .find(|r| r.event == "next" && matches!(r.stage, Stage::Decision { .. }))
            .unwrap();
        assert_eq!(decision.context_evidence_count, Some(1));
        assert_eq!(decision.evidence, ["next", "comment"]);
    }

    #[test]
    fn source_corrections_withdrawals_and_holds_rebuild_the_allowed_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "source", "A");
        observe(&mut db, "command", "/source");
        observe(&mut db, "hold", "/knowledge hold source");
        observe(&mut db, "private", "keep this private");
        assert_eq!(ids(&db, "private"), ["private"]);
        fixture::hold(&mut db, "private", &NOW, Privacy::Hold);
        observe(&mut db, "old", "B");
        let mut correction = message(&room(), "new", "Correction: C");
        if let EventKind::Message { reply_to, .. } = &mut correction.kind {
            *reply_to = Some(ReplyRef {
                platform_message: "quoted".into(),
                event: Some("old".into()),
                to_subject: false,
            });
        }
        db.observe(correction, &NOW).unwrap();
        fixture::annotate(
            &mut db,
            "new",
            &NOW,
            Meaning {
                link: Link::Correction,
                ..Default::default()
            },
        );
        observe(&mut db, "withdrawn", "D");
        db.recall_chat(
            Event {
                kind: EventKind::Withdraw {
                    question: "withdrawn".into(),
                },
                ..message(&room(), "withdraw", "cancel")
            },
            &NOW,
        )
        .unwrap();
        observe(&mut db, "latest", "E");
        assert_eq!(ids(&db, "latest"), ["new", "latest"]);
        for excluded in ["source", "command", "hold", "old", "withdrawn"] {
            assert!(
                db.snapshot()
                    .unwrap()
                    .personality_events(&room(), excluded)
                    .is_err()
            );
        }
    }

    #[test]
    fn a_confidential_turn_never_reenters_the_prefix_after_a_dependency_is_erased() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        let life = configure(&mut db, 0, Some(HASH)).unwrap().life;
        observe(&mut db, "past", "Before.");
        observe(&mut db, "future", "Later.");
        let mut model = planner(&db, "future");
        db.decide_with_binding("future", Some(1), &NOW, &mut model)
            .unwrap();
        observe(&mut db, "hold", "/knowledge hold future");
        db.erase_evidence(life, &room(), "past", &NOW).unwrap();
        observe(&mut db, "next", "Next.");
        assert_eq!(ids(&db, "next"), ["next"]);
    }

    #[test]
    fn retired_prefixes_are_removed_from_the_local_cache_without_archiving_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        let life = configure(&mut db, 0, Some(HASH)).unwrap().life;
        observe(&mut db, "one", "First.");
        reviewed(&mut db, "one");
        observe(&mut db, "two", "Second.");
        reviewed(&mut db, "two");
        let insert = |db: &Ledger, last: &str, count: i64| {
            db.connection.execute(
                "INSERT INTO personality_cache(life,generation,binding,last_event,frame_count,payload)
                 VALUES(?1,1,?2,?3,?4,?5)",
                params![life.to_string(), HASH, last, count, b"private-derivative"],
            ).unwrap();
        };
        let cached = |db: &Ledger| -> i64 {
            db.connection
                .query_row("SELECT count(*) FROM personality_cache", [], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        insert(&db, "two", 2);
        assert_eq!(
            db.snapshot()
                .unwrap()
                .model_binding(&other())
                .unwrap()
                .target,
            Some(pin())
        );
        assert_eq!(cached(&db), 1);
        observe(&mut db, "three", "Third.");
        assert_eq!(cached(&db), 1);
        let archive = db.export_life_archive().unwrap();
        let copy = dir.path().join("restore");
        Ledger::restore_life_archive(&copy, &archive).unwrap();
        assert_eq!(cached(&Ledger::open(copy).unwrap()), 0);
        observe(&mut db, "hold", "/knowledge hold one");
        assert_eq!(cached(&db), 0);
        insert(&db, "three", 2);
        db.erase_evidence(life, &room(), "two", &NOW).unwrap();
        assert_eq!(cached(&db), 0);
        insert(&db, "three", 1);
        configure(&mut db, 1, None).unwrap();
        assert_eq!(cached(&db), 0);
    }

    #[test]
    fn a_model_switch_keeps_authorized_history_and_never_replays_an_unbound_message() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), true);
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "before", "Previous.");
        reviewed(&mut db, "before");
        db.select_room_model(&room(), 1, None, "owner", &NOW)
            .unwrap();
        assert!(!db.snapshot().unwrap().needs_plan("before"));
        observe(&mut db, "gap", "Unbound.");
        let mut local = Planner::default();
        db.decide("gap", &NOW, &mut local).unwrap();
        assert_eq!(local.calls, 0);
        assert!(
            db.snapshot()
                .unwrap()
                .trace()
                .iter()
                .any(|r| r.event == "gap" && r.stage == Stage::DecisionUnavailable)
        );
        let registry = BTreeMap::from([(pin().name.clone(), pin())]);
        db.rollback_room_model(&room(), 2, Some(1), &registry, "owner", &NOW)
            .unwrap();
        observe(&mut db, "after", "New.");
        assert_eq!(ids(&db, "after"), ["before", "after"]);
        assert_eq!(db.next_topic(&NOW).unwrap().as_deref(), Some("after"));
    }

    #[test]
    fn stale_basis_cannot_reach_a_token_counter_or_model_and_meterless_results_cannot_commit() {
        for scheduled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut db = start(&dir.path().join("life"), scheduled);
            configure(&mut db, 0, Some(HASH)).unwrap();
            observe(&mut db, "one", "Not addressed.");
            for change in 0..6 {
                let mut model = planner(&db, "one");
                let b = model.basis.as_mut().unwrap();
                match change {
                    0 => b.version += 1,
                    1 => b.scope = other(),
                    2 => b.revision += 1,
                    3 => b.binding_sha256 = "b".repeat(64),
                    4 => b.event = "other".into(),
                    _ => model.basis = None,
                }
                assert!(
                    db.decide_with_binding("one", Some(1), &NOW, &mut model)
                        .is_err()
                );
                assert_eq!((model.calls, model.quotes.get()), (0, 0));
            }
            let mut model = planner(&db, "one");
            model.no_meter = true;
            assert!(
                db.decide_with_binding("one", Some(1), &NOW, &mut model)
                    .is_err()
            );
            assert!(db.snapshot().unwrap().queued_action("one").is_none());
        }
    }

    #[test]
    fn revocation_during_a_token_quote_stops_the_plan_before_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let mut db = start(&path, true);
        configure(&mut db, 0, Some(HASH)).unwrap();
        observe(&mut db, "one", "No side effects.");
        let mut model = planner(&db, "one");
        model.quote_peer = Some(std::cell::RefCell::new(Ledger::open(path).unwrap()));
        assert!(
            db.decide_with_binding("one", Some(1), &NOW, &mut model)
                .is_err()
        );
        assert_eq!((model.quotes.get(), model.calls), (1, 0));
        let state = db.snapshot().unwrap();
        assert!(!state.needs_plan("one") && state.queued_action("one").is_none());
        assert!(state.budget().unwrap().unwrap().days.is_empty());
    }

    #[test]
    fn a_changed_generation_blocks_a_claimed_copy_and_preserves_a_real_unknown_handoff() {
        struct Handoff;
        impl Sender for Handoff {
            fn send(&mut self, _: &Action) -> Receipt {
                Receipt::Unknown
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life"), false);
        configure(&mut db, 0, Some(HASH)).unwrap();
        let lease = db.acquire(100, &NOW).unwrap();
        for id in ["unknown", "queued"] {
            observe(&mut db, id, "Authorized message");
            let mut model = planner(&db, id);
            db.decide_with_binding(id, Some(1), &NOW, &mut model)
                .unwrap();
            if id == "unknown" {
                assert_eq!(
                    db.dispatch(id, &lease, &NOW, &mut Handoff).unwrap(),
                    Some(DeliveryStatus::Uncertain)
                );
            }
        }
        let claimed = db.snapshot().unwrap().subject.outbox["queued"].clone();
        configure(&mut db, 1, None).unwrap();
        configure(&mut db, 2, Some(HASH)).unwrap();
        let current = db.snapshot().unwrap();
        assert!(current.subject.block_delivery(&claimed, NOW.0).is_some());
        assert!(current.queued_action("queued").is_none());
        assert_eq!(
            db.dispatch("unknown", &lease, &NOW, &mut NoSend).unwrap(),
            Some(DeliveryStatus::Uncertain)
        );
        assert_eq!(db.uncertain_deliveries().unwrap(), ["unknown"]);
    }

    #[test]
    fn pause_and_immediate_reenable_across_connections_discard_inflight_plans() {
        for scheduled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("life");
            let mut db = start(&path, scheduled);
            configure(&mut db, 0, Some(HASH)).unwrap();
            observe(&mut db, "one", "Hello");
            let mut model = planner(&db, "one");
            model.switch = Some(Ledger::open(&path).unwrap());
            let _ = db.decide_with_binding("one", Some(1), &NOW, &mut model);
            assert_eq!(model.calls, 1);
            let snap = db.snapshot().unwrap();
            assert_eq!(snap.personality(&room()).unwrap().version, 3);
            assert!(!snap.needs_plan("one") && snap.queued_action("one").is_none());
            assert!(
                !snap
                    .trace()
                    .iter()
                    .any(|t| matches!(t.stage, Stage::Decision { .. }))
            );
            if scheduled {
                assert_eq!(snap.budget().unwrap().unwrap().days[&0].tokens, 6);
            }
        }
    }

    struct NoSend;
    impl Sender for NoSend {
        fn send(&mut self, _: &Action) -> Receipt {
            panic!("stale personality reached the adapter")
        }
    }
    #[test]
    fn long_range_sources_fence_queued_actions_and_erase_derived_decisions() {
        for scheduled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut db = start(&dir.path().join("life"), scheduled);
            configure(&mut db, 0, Some(HASH)).unwrap();
            observe(&mut db, "early", "A distant note.");
            reviewed(&mut db, "early");
            for n in 0..14 {
                observe(&mut db, &format!("line-{n}"), &format!("background {n}"));
            }
            let id = "last";
            observe(&mut db, id, "Final note.");
            assert_eq!(ids(&db, id), ["early", "last"]);
            let mut model = planner(&db, id);
            db.decide_with_binding(id, Some(1), &NOW, &mut model)
                .unwrap();
            let snap = db.snapshot().unwrap();
            assert!(snap.queued_action(id).is_some());
            assert!(snap.trace().iter().any(|r| r.event == id
                && matches!(r.stage, Stage::Decision { .. })
                && r.evidence.iter().any(|v| v == "early")));
            let lease = db.acquire(100, &NOW).unwrap();
            observe(&mut db, "hold", "/knowledge hold early");
            assert_eq!(
                db.dispatch(id, &lease, &NOW, &mut NoSend).unwrap(),
                Some(DeliveryStatus::Suppressed)
            );
            db.erase_evidence(snap.birth().life_id, &room(), "early", &NOW)
                .unwrap();
            let clean = db.snapshot().unwrap();
            assert!(
                !clean
                    .trace()
                    .iter()
                    .any(|t| t.event == id && matches!(t.stage, Stage::Decision { .. }))
            );
            // The retained message lost its derived decision and can no longer
            // authorize a readout. Inspect the next admitted prefix instead.
            assert!(matches!(
                clean.personality_events(&room(), id),
                Err(StoreError::Stale)
            ));
            observe(&mut db, "next", "Another note.");
            assert_eq!(ids(&db, "next"), ["next"]);
        }
    }
}
