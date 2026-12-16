//! Synthetic ingress, a metered fixed planner and simulated delivery only.
use super::*;
use crate::{Action, Choice, Context, ModelCall, ReplyRef, Sender, TokenQuote, TokenUsage};
use aionema_life::Grant;

fn room() -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "test".into(),
        audience: Audience::Group,
        conversation: "42".into(),
        topic: Some("games".into()),
    }
}
fn topic() -> Scope {
    Scope {
        topic: Some("music".into()),
        ..room()
    }
}
fn other() -> Scope {
    Scope {
        account: "other".into(),
        ..room()
    }
}
fn direct() -> Scope {
    Scope {
        audience: Audience::Direct,
        topic: None,
        ..room()
    }
}
fn denied() -> Scope {
    Scope {
        platform: "read-only".into(),
        ..room()
    }
}
fn owner() -> editor::EditorIdentity {
    editor::EditorIdentity {
        operator: "owner".into(),
        login: "test".into(),
        expected_branch: None,
    }
}
fn open(path: &Path, scheduled: bool) -> (Ledger, LifeId, Lease) {
    let now = Timestamp(0);
    let grants = [room(), topic(), other(), direct(), denied()].map(|scope| Grant {
        can_send: scope != denied(),
        scope,
    });
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "native/test".into(),
            grants: grants.to_vec(),
        },
        &now,
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &now).unwrap();
    if scheduled {
        db.configure_attention(
            attention::Policy::MentionsOnly,
            attention::Limits {
                retained_bytes: 100_000,
                conversation_bytes: 80_000,
                checkpoint_bytes: 200_000,
                hot_bytes: 8192,
                turn_tokens: 50,
                online_tokens_per_day: 100,
                calls_per_group_per_day: 5,
                unaddressed_replies_per_group_per_day: 5,
                background_jobs_per_day: 2,
                background_tokens_per_day: 100,
                batch_ms: 20,
                window_ms: 60,
            },
            &now,
        )
        .unwrap();
    }
    db.select_room_model(
        &room(),
        0,
        Some(binding::ModelRef {
            name: "synthetic".into(),
            generation: "one".into(),
            provider: "fixture".into(),
            model: "fixed".into(),
        }),
        "owner",
        &now,
    )
    .unwrap();
    let life = db.snapshot().unwrap().birth().life_id;
    let lease = db.acquire(4 * DAY, &now).unwrap();
    (db, life, lease)
}
fn input(scope: &Scope, id: &str, text: &str, addressed: bool) -> chat::ChatInput {
    chat::ChatInput {
        interaction: None,
        platform_fingerprint: None,
        platform_media: None,
        reply_to: None,
        id: id.into(),
        scope: scope.clone(),
        speaker: "visitor".into(),
        display: "Mira".into(),
        text: text.into(),
        addressed,
        platform_time: Some(-1),
        attachment: None,
    }
}

#[derive(Default)]
struct Fixed {
    continuing: bool,
    learning: Vec<crate::Hint>,
    calls: usize,
    peer: Option<Ledger>,
    basis: Option<personality::PersonalityBasis>,
    next: Option<std::result::Result<Choice, String>>,
}
impl Model for Fixed {
    fn plan(&mut self, c: &Context) -> std::result::Result<crate::DecisionPlan, String> {
        let (choice, model) = self.decide_with_metadata(c)?;
        let mut p = crate::store::fixture::plan(choice);
        p.model = model;
        p.learning = std::mem::take(&mut self.learning);
        if self.continuing {
            p.meaning = Some(crate::meaning::Meaning {
                link: crate::meaning::Link::Continuation,
                ..Default::default()
            })
        }
        Ok(p)
    }
    fn personality_basis(&self) -> Option<&personality::PersonalityBasis> {
        self.basis.as_ref()
    }
    fn token_quote(&self, _: &Context) -> std::result::Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: 4,
            max_output: 4,
        })
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        self.calls += 1;
        if let Some(peer) = &mut self.peer {
            let old = peer.snapshot().unwrap().participation().unwrap();
            peer.set_participation(
                &owner(),
                old.life,
                old.version,
                Policy {
                    group_mode: GroupMode::Silent,
                    ..old.policy
                },
                &Timestamp(10),
            )
            .unwrap();
        }
        self.next
            .take()
            .unwrap_or_else(|| Ok(Choice::Reply("A fixed reply".into())))
    }
    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
        Ok((
            self.decide(c)?,
            Some(ModelCall {
                profile: "synthetic".into(),
                provider: "fixture".into(),
                requested_model: "fixed".into(),
                returned_model: None,
                template: "fixture".into(),
                max_output_tokens: 4,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage {
                    cached_input: None,
                    input: Some(4),
                    output: Some(2),
                    total: Some(6),
                },
            }),
        ))
    }
}
struct Adapter(Receipt);
impl Sender for Adapter {
    fn send(&mut self, _: &Action) -> Receipt {
        self.0.clone()
    }
}
impl crate::SimulatedSender for Adapter {}
impl ReceiptLookup for Adapter {
    fn lookup(&mut self, _: &str) -> Receipt {
        self.0.clone()
    }
}
struct Never;
impl Sender for Never {
    fn send(&mut self, _: &Action) -> Receipt {
        panic!("a withheld draft reached the adapter")
    }
}

fn plan(db: &mut Ledger, scope: &Scope, id: &str, at: i64) {
    let now = Timestamp(at);
    assert!(db.receive_chat(input(scope, id, id, false), &now).unwrap());
    let mut model = Fixed::default();
    db.decide(id, &now, &mut model).unwrap();
    assert_eq!(model.calls, 1);
    assert!(db.snapshot().unwrap().queued_reply(id));
}
fn send(db: &mut Ledger, lease: &Lease, id: &str, at: i64) {
    let status = db
        .dispatch(
            id,
            lease,
            &Timestamp(at),
            &mut Adapter(Receipt::Delivered(id.into())),
        )
        .unwrap();
    assert_eq!(status, Some(DeliveryStatus::Delivered(id.into())));
}
fn held(db: &mut Ledger, lease: &Lease, id: &str, clock: &impl Clock, reason: Reason) {
    assert_eq!(
        db.dispatch(id, lease, clock, &mut Never).unwrap(),
        Some(DeliveryStatus::Suppressed)
    );
    let state = db.snapshot().unwrap();
    assert_eq!(
        state.trace().last().unwrap().stage,
        Stage::ParticipationHeld(reason)
    );
    assert!(!state.queued_reply(id));
    assert!(
        !state
            .dialogue(&state.event(id).unwrap().scope)
            .iter()
            .any(|r| r.event == id && r.from_subject)
    );
}

#[test]
fn utc_usage_counts_handoffs_once_across_topics_and_connections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, life, lease) = open(&path, false);
    let now = Timestamp(1);
    db.set_participation(
        &owner(),
        life,
        0,
        Policy {
            group_interval_seconds: 10,
            group_daily_limit: 2,
            direct_interval_seconds: 2,
            ..Policy::default()
        },
        &now,
    )
    .unwrap();
    plan(&mut db, &room(), "rejected", 1);
    db.dispatch(
        "rejected",
        &lease,
        &now,
        &mut Adapter(Receipt::Rejected("offline".into())),
    )
    .unwrap();
    plan(&mut db, &room(), "unknown", 1);
    assert_eq!(
        db.dispatch("unknown", &lease, &now, &mut Adapter(Receipt::Unknown))
            .unwrap(),
        Some(DeliveryStatus::Uncertain)
    );
    let mut peer = Ledger::open(&path).unwrap();
    plan(&mut peer, &topic(), "too-soon", 10_000);
    held(
        &mut peer,
        &lease,
        "too-soon",
        &Timestamp(10_000),
        Reason::Cooldown,
    );
    let s = db
        .snapshot()
        .unwrap()
        .participation_status(&topic(), 10_000)
        .unwrap();
    assert_eq!(
        (s.today_unaddressed, s.last_reply_at, s.next_reply_at),
        (1, Some(1), Some(10_001))
    );
    plan(&mut db, &topic(), "ok", 10_001);
    send(&mut db, &lease, "ok", 10_001);
    assert_eq!(
        db.dispatch("ok", &lease, &Timestamp(10_001), &mut Never)
            .unwrap(),
        Some(DeliveryStatus::Delivered("ok".into()))
    );
    plan(&mut db, &room(), "over", 20_001);
    held(
        &mut db,
        &lease,
        "over",
        &Timestamp(20_001),
        Reason::DailyLimit,
    );
    plan(&mut peer, &other(), "different-account", 20_001);
    send(&mut peer, &lease, "different-account", 20_001);
    plan(&mut peer, &direct(), "private", 20_001);
    send(&mut peer, &lease, "private", 20_001);
    plan(&mut db, &direct(), "fast", 20_002);
    held(
        &mut db,
        &lease,
        "fast",
        &Timestamp(20_002),
        Reason::Cooldown,
    );
    let s = db
        .snapshot()
        .unwrap()
        .participation_status(&room(), 20_002)
        .unwrap();
    assert_eq!((s.today_unaddressed, s.next_reply_at), (2, Some(DAY)));
    assert!(
        db.snapshot()
            .unwrap()
            .dialogue(&room())
            .iter()
            .all(|l| l.scope == room())
    );
    drop(db);
    drop(peer);
    let mut db = Ledger::open(&path).unwrap();
    db.reconcile(
        "unknown",
        &Timestamp(DAY),
        &mut Adapter(Receipt::Delivered("found".into())),
    )
    .unwrap();
    let s = db
        .snapshot()
        .unwrap()
        .participation_status(&room(), DAY)
        .unwrap();
    assert_eq!(
        (s.today_unaddressed, s.last_reply_at, s.reason),
        (0, Some(10_001), None)
    );
    plan(&mut db, &room(), "tomorrow", DAY);
    send(&mut db, &lease, "tomorrow", DAY);
}

#[test]
fn quiet_time_uses_host_observation_and_actual_handoff_with_fixed_offset() {
    struct Boundary(std::cell::Cell<i64>);
    impl Clock for Boundary {
        fn now(&self) -> i64 {
            self.0.replace(self.0.get() + 1)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    let quiet = Quiet {
        start_minute: 1_439,
        end_minute: 1,
        offset_minutes: 60,
        groups_only: false,
        allow_mentions: true,
    };
    db.set_participation(
        &owner(),
        life,
        0,
        Policy {
            quiet: Some(quiet),
            ..Policy::default()
        },
        &Timestamp(0),
    )
    .unwrap();
    let start = DAY - 61 * MINUTE;
    let end = start + 2 * MINUTE;
    plan(&mut db, &room(), "boundary", start - 1);
    held(
        &mut db,
        &lease,
        "boundary",
        &Boundary(std::cell::Cell::new(start - 1)),
        Reason::QuietHours,
    );
    let snap = db.snapshot().unwrap();
    let status = snap.participation_status(&room(), start).unwrap();
    assert!(status.quiet_now);
    assert_eq!(
        (status.next_reply_at, status.today_unaddressed),
        (Some(end), 0)
    );
    assert!(snap.trace().iter().any(|t| t.stage == Stage::Dispatching));
    for (id, addressed) in [("tag", true), ("quote", false)] {
        let mut message = input(&room(), id, "Question", addressed);
        if !addressed {
            message.reply_to = Some(ReplyRef {
                platform_message: "bot-line".into(),
                event: None,
                to_subject: true,
            });
        }
        db.receive_chat(message, &Timestamp(start)).unwrap();
        db.decide(id, &Timestamp(start), &mut Fixed::default())
            .unwrap();
        send(&mut db, &lease, id, start);
    }
    assert_eq!(
        db.snapshot()
            .unwrap()
            .participation_status(&room(), start)
            .unwrap()
            .today_unaddressed,
        0
    );
    plan(&mut db, &direct(), "private", end - 1);
    held(
        &mut db,
        &lease,
        "private",
        &Timestamp(end),
        Reason::QuietHours,
    );
    plan(&mut db, &room(), "awake", end);
    send(&mut db, &lease, "awake", end);
}

#[test]
fn expired_or_cancelled_pause_never_releases_an_older_draft() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    let now = Timestamp(1);
    plan(&mut db, &topic(), "unaffected", 1);
    let status = db
        .pause_replies(&owner(), life, &room(), 0, 1, &now)
        .unwrap();
    assert_eq!(
        (status.paused_until, status.pause_version),
        (Some(1 + MINUTE), 1)
    );
    send(&mut db, &lease, "unaffected", 1);
    plan(&mut db, &room(), "sleep", 1);
    held(
        &mut db,
        &lease,
        "sleep",
        &Timestamp(1 + MINUTE),
        Reason::Paused,
    );
    let now = Timestamp(MINUTE + 1);
    plan(&mut db, &room(), "same-ms", now.0);
    db.pause_replies(&owner(), life, &room(), 1, 1, &now)
        .unwrap();
    assert!(matches!(
        db.pause_replies(&owner(), life, &room(), 1, 0, &now),
        Err(StoreError::Stale)
    ));
    db.pause_replies(&owner(), life, &room(), 2, 0, &now)
        .unwrap();
    held(&mut db, &lease, "same-ms", &now, Reason::SettingsChanged);
    plan(&mut db, &direct(), "private", now.0);
    db.set_participation(
        &owner(),
        life,
        0,
        Policy {
            group_mode: GroupMode::Addressed,
            ..Policy::default()
        },
        &now,
    )
    .unwrap();
    send(&mut db, &lease, "private", now.0);
    plan(&mut db, &room(), "uninvited", now.0);
    held(&mut db, &lease, "uninvited", &now, Reason::MentionsOnly);
    db.set_participation(&owner(), life, 1, Policy::default(), &now)
        .unwrap();
    assert_eq!(
        db.dispatch("uninvited", &lease, &now, &mut Never).unwrap(),
        Some(DeliveryStatus::Suppressed)
    );
}

#[test]
fn planning_and_learning_continue_during_a_concurrent_policy_change() {
    for scheduled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let (mut db, life, lease) = open(&path, scheduled);
        let now = Timestamp(10);
        let mut model = Fixed {
            peer: Some(Ledger::open(&path).unwrap()),
            learning: vec![crate::store::fixture::quote(
                crate::LearnedKind::Jargon,
                "Moonbell",
                "Moonbell means morning tide.",
            )],
            ..Fixed::default()
        };
        #[cfg(feature = "ethos5m")]
        db.set_personality(
            &owner(),
            &room(),
            personality::PersonalityConsent {
                life,
                version: 0,
                model_version: 1,
                login_expires_at: 300,
                continuation: None,
            },
            Some(&"a".repeat(64)),
            &now,
        )
        .unwrap();
        let message = || input(&room(), "word", "Moonbell means morning tide.", false);
        db.receive_chat(message(), &now).unwrap();
        #[cfg(feature = "ethos5m")]
        {
            let state = db.snapshot().unwrap();
            assert_eq!(state.personality_events(&room(), "word").unwrap().len(), 1);
            model.basis = Some(personality::PersonalityBasis {
                life,
                scope: room(),
                event: "word".into(),
                version: 1,
                binding_sha256: "a".repeat(64),
                revision: state.revision(),
            });
        }
        db.pause_replies(&owner(), life, &topic(), 0, 1, &now)
            .unwrap();
        db.decide_with_binding("word", Some(1), &now, &mut model)
            .unwrap();
        held(&mut db, &lease, "word", &now, Reason::GroupSilent);
        assert!(!db.receive_chat(message(), &now).unwrap());
        db.decide_with_binding("word", Some(1), &now, &mut model)
            .unwrap();
        assert_eq!(model.calls, 1);
        let snap = db.snapshot().unwrap();
        assert!(!snap.catalog(&room()).is_empty());
        assert!(snap.trace().iter().any(|t| matches!(
            &t.stage,
            Stage::Decision {
                model_call: Some(_),
                ..
            }
        )));
        assert!(!snap.needs_plan("word"));
    }
}

#[test]
fn explicit_commands_stay_available_during_a_pause_and_cannot_reclaim_a_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    let at = Timestamp(1);
    let scope = room();
    db.receive_chat(input(&scope, "tool", "/fixture:hello", false), &at)
        .unwrap();
    let claim = db
        .claim_plugin_command(&scope, "tool", "fixture", "v1", None, &at)
        .unwrap()
        .unwrap();
    db.pause_replies(&owner(), life, &scope, 0, 5, &at).unwrap();
    db.set_participation(
        &owner(),
        life,
        0,
        Policy {
            group_mode: GroupMode::Silent,
            ..Policy::default()
        },
        &at,
    )
    .unwrap();
    assert!(
        db.claim_plugin_command(&scope, "tool", "fixture", "v1", None, &at)
            .unwrap()
            .is_none()
    );
    db.commit_plugin_command(claim, "hello".into(), Default::default(), &at)
        .unwrap();
    assert!(!db.guard_plugin_handoff("tool", Some("v1"), &at).unwrap());
    send(&mut db, &lease, "tool", 1);
    for command in ["/source", "/knowledge room"] {
        db.receive_chat(input(&scope, command, command, false), &at)
            .unwrap();
        db.decide(command, &at, &mut Fixed::default()).unwrap();
        send(&mut db, &lease, command, 1);
    }
    let status = db
        .snapshot()
        .unwrap()
        .participation_status(&scope, 1)
        .unwrap();
    assert_eq!((status.today_unaddressed, status.last_reply_at), (0, None));
    db.receive_chat(input(&scope, "tag", "tag", true), &at)
        .unwrap();
    db.decide("tag", &at, &mut Fixed::default()).unwrap();
    held(&mut db, &lease, "tag", &at, Reason::Paused);
    db.receive_chat(input(&scope, "stale", "/fixture:hello", false), &at)
        .unwrap();
    let claim = db
        .claim_plugin_command(&scope, "stale", "fixture", "v1", None, &at)
        .unwrap()
        .unwrap();
    db.receive_chat(input(&topic(), "other", "other", false), &at)
        .unwrap();
    assert!(matches!(
        db.commit_plugin_command(claim, "hello".into(), Default::default(), &at),
        Err(StoreError::Stale)
    ));
}

#[test]
fn invalid_requests_are_atomic_and_a_read_only_source_still_cannot_plan() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, _) = open(&dir.path().join("life"), false);
    let now = Timestamp(10);
    let original = db.snapshot().unwrap();
    let policy = Policy {
        group_daily_limit: 1,
        ..Policy::default()
    };
    let foreign = serde_json::from_value(serde_json::json!(Uuid::new_v4())).unwrap();
    let research = editor::EditorIdentity {
        expected_branch: Some("study".into()),
        ..owner()
    };
    for (who, target) in [(&research, life), (&owner(), foreign)] {
        assert!(db.set_participation(who, target, 0, policy, &now).is_err());
        assert!(db.pause_replies(who, target, &room(), 0, 5, &now).is_err());
    }
    for invalid in [
        Policy {
            burst_wait_ms: 3_001,
            ..policy
        },
        Policy {
            group_interval_seconds: 3_601,
            ..policy
        },
        Policy {
            direct_interval_seconds: 3_601,
            ..policy
        },
        Policy {
            group_daily_limit: 10_001,
            ..policy
        },
        Policy {
            quiet: Some(Quiet {
                start_minute: 10,
                end_minute: 10,
                offset_minutes: 0,
                allow_mentions: false,
                groups_only: false,
            }),
            ..policy
        },
    ] {
        assert!(
            db.set_participation(&owner(), life, 0, invalid, &now)
                .is_err()
        );
    }
    assert!(
        db.pause_replies(&owner(), life, &room(), 0, 1_441, &now)
            .is_err()
    );
    db.set_participation(&owner(), life, 0, Policy::default(), &now)
        .unwrap();
    assert_eq!(db.snapshot().unwrap(), original);
    db.set_participation(&owner(), life, 0, policy, &now)
        .unwrap();
    assert!(matches!(
        db.set_participation(&owner(), life, 0, policy, &now),
        Err(StoreError::Stale)
    ));
    db.receive_chat(input(&denied(), "denied", "unavailable", true), &now)
        .unwrap();
    let state = db.snapshot().unwrap();
    assert!(!state.needs_plan("denied"));
    assert_eq!(state.trace().last().unwrap().stage, Stage::SendDenied);
    assert_eq!(
        state.participation_status(&denied(), 10).unwrap().reason,
        Some(Reason::SendDenied)
    );
}

#[test]
fn archive_restores_settings_and_pause_without_sending_authority() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    let now = Timestamp(1);
    let saved = db
        .set_participation(
            &owner(),
            life,
            0,
            Policy {
                group_interval_seconds: 3_600,
                group_daily_limit: 1,
                ..Policy::default()
            },
            &now,
        )
        .unwrap();
    plan(&mut db, &room(), "sent", 1);
    send(&mut db, &lease, "sent", 1);
    db.checkpoint().unwrap();
    db.pause_replies(&owner(), life, &topic(), 0, 1_440, &now)
        .unwrap();
    plan(&mut db, &topic(), "withheld", 1);
    held(&mut db, &lease, "withheld", &now, Reason::Paused);
    let archive = db.export_life_archive().unwrap();
    let copy = dir.path().join("copy");
    Ledger::restore_life_archive(&copy, &archive).unwrap();
    let mut restored = Ledger::open(&copy).unwrap();
    let snap = restored.snapshot().unwrap();
    assert_eq!(snap.participation().unwrap(), saved);
    let status = snap.participation_status(&topic(), 1).unwrap();
    assert_eq!(status.reason, Some(Reason::SendDenied));
    assert_eq!(
        (status.paused_until, status.today_unaddressed),
        (Some(1 + DAY), 1)
    );
    restored
        .grant_chat_scope(
            Grant {
                scope: topic(),
                can_send: true,
            },
            &now,
        )
        .unwrap();
    assert_eq!(
        restored
            .snapshot()
            .unwrap()
            .participation_status(&topic(), 1)
            .unwrap()
            .reason,
        Some(Reason::Paused)
    );
    for field in ["life", "policy", "pause", "scope"] {
        let mut forged = serde_json::to_value(&archive).unwrap();
        let control = &mut forged["snapshot"]["participation"];
        match field {
            "life" => control["settings"]["life"] = serde_json::json!(Uuid::new_v4()),
            "policy" => control["settings"]["policy"]["group_daily_limit"] = 10_001.into(),
            "pause" => control["pauses"][0]["until"] = (DAY + MINUTE + 1).into(),
            _ => control["pauses"][0]["scope"]["conversation"] = "foreign".into(),
        }
        let altered: life_archive::NativeArchive = serde_json::from_value(forged).unwrap();
        assert!(matches!(altered.info(), Err(StoreError::Format)));
    }
}

#[test]
fn crash_before_receipt_keeps_the_claim_until_reconciliation_without_a_second_debit() {
    struct Interrupted;
    impl Sender for Interrupted {
        fn send(&mut self, _: &Action) -> Receipt {
            panic!("simulated handoff interruption")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, life, lease) = open(&path, false);
    db.set_participation(
        &owner(),
        life,
        0,
        Policy {
            group_daily_limit: 1,
            ..Policy::default()
        },
        &Timestamp(1),
    )
    .unwrap();
    plan(&mut db, &room(), "attempt", 1);
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.dispatch("attempt", &lease, &Timestamp(1), &mut Interrupted)
            .unwrap();
    }));
    assert!(crash.is_err());
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(
        db.dispatch("attempt", &lease, &Timestamp(2), &mut Never)
            .unwrap(),
        Some(DeliveryStatus::Uncertain)
    );
    plan(&mut db, &topic(), "later", 2);
    held(&mut db, &lease, "later", &Timestamp(2), Reason::DailyLimit);
    db.reconcile(
        "attempt",
        &Timestamp(DAY),
        &mut Adapter(Receipt::Delivered("found".into())),
    )
    .unwrap();
    let s = db
        .snapshot()
        .unwrap()
        .participation_status(&room(), DAY)
        .unwrap();
    assert_eq!((s.today_unaddressed, s.last_reply_at), (0, Some(1)));
}

mod burst;

mod room_options;
