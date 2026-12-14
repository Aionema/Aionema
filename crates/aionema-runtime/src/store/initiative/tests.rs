//! Synthetic native ledgers, a fixed external contract and a local adapter.
use super::*;
use crate::{Action, Context, ModelCall, Sender, TokenQuote, TokenUsage};
use aionema_life::{Audience, Grant};

fn room(topic: &str) -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        audience: if topic == "direct" {
            Audience::Direct
        } else {
            Audience::Group
        },
        conversation: "observatory".into(),
        topic: Some(topic.into()),
    }
}
fn owner() -> editor::EditorIdentity {
    editor::EditorIdentity {
        operator: "owner".into(),
        login: "test".into(),
        expected_branch: None,
    }
}
fn profile() -> binding::ModelRef {
    binding::ModelRef {
        name: "fixture".into(),
        generation: "one".into(),
        provider: "synthetic".into(),
        model: "fixed".into(),
    }
}
fn policy() -> Policy {
    Policy {
        follow_up_seconds: 1,
        opening_seconds: 2,
        window_seconds: 3,
        daily_limit: 3,
    }
}

fn open(path: &Path, scheduled: bool) -> (Ledger, LifeId, Lease) {
    let now = Timestamp(0);
    let grants = ["first", "second", "direct", "read"]
        .map(|name| Grant {
            scope: room(name),
            can_send: name != "read",
        })
        .to_vec();
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "synthetic/c5d".into(),
            grants,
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
                batch_ms: 10,
                window_ms: 1_000,
            },
            &now,
        )
        .unwrap();
    }
    let life = db.snapshot().unwrap().birth().life_id;
    db.select_room_model(&room("first"), 0, Some(profile()), "owner", &now)
        .unwrap();
    let lease = db.acquire(3 * DAY, &now).unwrap();
    (db, life, lease)
}

fn enable(db: &mut Ledger, life: LifeId) {
    db.set_initiative(&owner(), life, 0, policy(), &Timestamp(1))
        .unwrap();
    db.authorize_initiative(&owner(), life, 1, &room("first"), true, &Timestamp(1))
        .unwrap();
}

struct Planner(Option<Choice>);
impl Model for Planner {
    fn token_quote(&self, _: &Context) -> std::result::Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: 4,
            max_output: 4,
        })
    }
    fn decide(&mut self, c: &Context) -> std::result::Result<Choice, String> {
        if let EventKind::Initiative { anchor, reason, .. } = &c.question.kind {
            assert!(c.question.text.is_empty());
            let chat = c.chat.as_ref().unwrap();
            assert!(chat.history.iter().all(|l| l.scope == c.question.scope));
            if *reason == InitiativeKind::FollowUp {
                assert_eq!(&chat.referenced.as_ref().unwrap().event, anchor);
            }
        }
        self.0
            .take()
            .ok_or_else(|| "simulated provider unavailable".into())
    }
    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
        Ok((
            self.decide(c)?,
            Some(ModelCall {
                profile: profile().name,
                provider: profile().provider,
                requested_model: profile().model,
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
impl ReceiptLookup for Adapter {
    fn lookup(&mut self, _: &str) -> Receipt {
        self.0.clone()
    }
}
struct Never;
impl Sender for Never {
    fn send(&mut self, _: &Action) -> Receipt {
        panic!("an invalidated turn reached the adapter")
    }
}
fn input(scope: &Scope, id: &str) -> chat::ChatInput {
    chat::ChatInput {
        platform_fingerprint: None,
        platform_media: None,
        scope: scope.clone(),
        id: id.into(),
        speaker: "guest".into(),
        display: "Mira".into(),
        addressed: true,
        platform_time: Some(i64::MAX),
        text: id.into(),
        attachment: None,
        reply_to: None,
    }
}
fn plan(db: &mut Ledger, scope: &Scope, id: &str, at: i64, choice: Choice) {
    assert!(db.receive_chat(input(scope, id), &Timestamp(at)).unwrap());
    let mut model = Planner(Some(choice));
    db.decide(id, &Timestamp(at), &mut model).unwrap();
    assert!(model.0.is_none());
}
fn claim(db: &mut Ledger, scope: &Scope, at: i64) -> Option<String> {
    db.claim_initiative(scope, &Timestamp(at)).unwrap()
}
fn view(db: &Ledger, scope: &Scope, at: i64) -> View {
    db.initiative_view(scope, &Timestamp(at)).unwrap()
}

#[test]
fn wait_is_bound_to_a_fresh_input_and_consumed_once_on_both_planning_paths() {
    for scheduled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let (mut db, life, lease) = open(&path, scheduled);
        let scope = room("first");
        assert_eq!(view(&db, &scope, 0).policy, Policy::default());
        plan(&mut db, &scope, "too-old", 0, Choice::Wait);
        enable(&mut db, life);
        assert!(claim(&mut db, &scope, 1).is_none());
        plan(&mut db, &scope, "watch", 1, Choice::Wait);
        let hint = view(&db, &scope, 1000);
        assert_eq!(hint.blocked.as_deref(), Some("not_due"));
        assert_eq!(
            hint.candidate,
            Some(Candidate {
                anchor: "watch".into(),
                reason: InitiativeKind::FollowUp,
                due_at: 1001,
                expires_at: 4001
            })
        );
        assert_eq!(
            db.initiative_candidates(&Timestamp(1000)).unwrap(),
            vec![(scope.clone(), hint)]
        );
        assert!(claim(&mut db, &scope, 1000).is_none());
        let id = claim(&mut db, &scope, 1001).unwrap();
        let mut peer = Ledger::open(&path).unwrap();
        assert!(claim(&mut peer, &scope, 1001).is_none());
        let snap = peer.snapshot().unwrap();
        assert!(snap.initiative_valid(&id, 1001));
        assert_eq!(snap.event(&id).unwrap().speaker, life.to_string());
        assert!(
            !serde_json::to_string(&snap.initiative)
                .unwrap()
                .contains("watch")
        );
        let observed = snap
            .trace()
            .iter()
            .find(|r| r.stage == Stage::Observed && r.event == id)
            .unwrap();
        assert_eq!(observed.evidence, [id.clone(), "watch".into()]);
        db.decide_with_binding(
            &id,
            Some(1),
            &Timestamp(1001),
            &mut Planner(Some(Choice::Reply("Ready?".into()))),
        )
        .unwrap();
        let status = db
            .dispatch(
                &id,
                &lease,
                &Timestamp(1002),
                &mut Adapter(Receipt::Delivered("ok".into())),
            )
            .unwrap();
        assert_eq!(status, Some(DeliveryStatus::Delivered("ok".into())));
        let snap = peer.snapshot().unwrap();
        assert_eq!(
            snap.participation_status(&scope, 1002)
                .unwrap()
                .today_unaddressed,
            1
        );
        assert_eq!(snap.dialogue(&scope).len(), 3);
        assert_eq!(view(&peer, &scope, 1002).used_today, 1);
        assert!(claim(&mut peer, &scope, 3000).is_none());
    }
}

#[test]
fn opening_waits_for_a_confirmed_receipt_and_does_not_repeat_after_failure_or_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, life, lease) = open(&path, false);
    let scope = room("first");
    enable(&mut db, life);
    plan(&mut db, &scope, "greeting", 1, Choice::Reply("Hi".into()));
    assert!(view(&db, &scope, 1).candidate.is_none());
    db.dispatch(
        "greeting",
        &lease,
        &Timestamp(5),
        &mut Adapter(Receipt::Unknown),
    )
    .unwrap();
    assert!(claim(&mut db, &scope, 2200).is_none());
    db.reconcile(
        "greeting",
        &Timestamp(2300),
        &mut Adapter(Receipt::Delivered("confirmed".into())),
    )
    .unwrap();
    let candidate = view(&db, &scope, 2300).candidate.unwrap();
    assert_eq!(candidate.reason, InitiativeKind::Opening);
    assert_eq!(candidate.due_at, 4300);
    let id = claim(&mut db, &scope, 4300).unwrap();
    assert!(
        db.decide(&id, &Timestamp(4300), &mut Planner(None))
            .is_err()
    );
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert!(claim(&mut db, &scope, 4400).is_none());
    assert_eq!(view(&db, &scope, 4400).used_today, 1);
    plan(&mut db, &scope, "other", 4500, Choice::Silence);
    assert_eq!(view(&db, &scope, 4500).candidate.unwrap().due_at, 6500);
    assert!(claim(&mut db, &scope, 9500).is_none());
    assert_eq!(view(&db, &scope, 9500).blocked.as_deref(), Some("expired"));
    plan(&mut db, &scope, "decline", 9501, Choice::Decline);
    assert!(claim(&mut db, &scope, 12000).is_none());
}

#[test]
fn the_utc_allowance_is_life_wide_and_erasure_cannot_refund_a_silent_call() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, _) = open(&dir.path().join("life"), false);
    let first = room("first");
    let second = room("second");
    enable(&mut db, life);
    db.authorize_initiative(&owner(), life, 2, &second, true, &Timestamp(1))
        .unwrap();
    db.set_initiative(
        &owner(),
        life,
        3,
        Policy {
            daily_limit: 1,
            ..policy()
        },
        &Timestamp(1),
    )
    .unwrap();
    plan(&mut db, &first, "first-note", DAY - 1500, Choice::Wait);
    plan(&mut db, &second, "second-note", DAY - 1500, Choice::Wait);
    let id = claim(&mut db, &first, DAY - 500).unwrap();
    db.decide(
        &id,
        &Timestamp(DAY - 500),
        &mut Planner(Some(Choice::Silence)),
    )
    .unwrap();
    assert!(claim(&mut db, &second, DAY - 500).is_none());
    db.erase_evidence(life, &first, "first-note", &Timestamp(DAY - 400))
        .unwrap();
    let snap = db.snapshot().unwrap();
    assert!(snap.event(&id).is_none());
    assert_eq!(
        view(&db, &second, DAY - 300).blocked.as_deref(),
        Some("daily_limit")
    );
    assert_eq!(view(&db, &second, DAY).used_today, 0);
    assert!(claim(&mut db, &second, DAY).is_some());
}

#[test]
fn settings_and_permissions_are_versioned_and_never_resurrect_a_source() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, _) = open(&dir.path().join("life"), false);
    let at = Timestamp(1);
    let scope = room("first");
    for invalid in [
        Policy {
            opening_seconds: 604801,
            ..policy()
        },
        Policy {
            follow_up_seconds: 604801,
            ..policy()
        },
        Policy {
            window_seconds: 0,
            ..policy()
        },
        Policy {
            window_seconds: 3601,
            ..policy()
        },
        Policy {
            daily_limit: 0,
            ..policy()
        },
        Policy {
            daily_limit: 101,
            ..policy()
        },
    ] {
        assert!(db.set_initiative(&owner(), life, 0, invalid, &at).is_err());
    }
    assert!(
        db.authorize_initiative(&owner(), life, 0, &room("read"), true, &at)
            .is_err()
    );
    let mut researcher = owner();
    researcher.expected_branch = Some("test".into());
    assert!(
        db.set_initiative(&researcher, life, 0, policy(), &at)
            .is_err()
    );
    enable(&mut db, life);
    assert!(matches!(
        db.authorize_initiative(&owner(), life, 1, &scope, false, &at),
        Err(StoreError::Stale)
    ));
    plan(&mut db, &scope, "now", 1, Choice::Wait);
    db.authorize_initiative(&owner(), life, 2, &scope, false, &at)
        .unwrap();
    db.authorize_initiative(&owner(), life, 3, &scope, true, &at)
        .unwrap();
    assert!(view(&db, &scope, 1001).candidate.is_none());
    plan(&mut db, &scope, "different", 1, Choice::Wait);
    db.set_initiative(&owner(), life, 4, Policy::default(), &at)
        .unwrap();
    db.set_initiative(&owner(), life, 5, policy(), &at).unwrap();
    assert!(view(&db, &scope, 1001).candidate.is_none());
    plan(&mut db, &scope, "another", 1, Choice::Wait);
    db.select_room_model(&scope, 1, None, "owner", &at).unwrap();
    assert_eq!(view(&db, &scope, 1001).blocked.as_deref(), Some("no_model"));
    let registry = binding::Registry::from([(profile().name, profile())]);
    db.rollback_room_model(&scope, 2, Some(1), &registry, "owner", &at)
        .unwrap();
    assert!(view(&db, &scope, 1001).candidate.is_none());
    plan(&mut db, &scope, "before-revoke", 1, Choice::Wait);
    for can_send in [false, true] {
        db.grant_chat_scope(
            Grant {
                scope: scope.clone(),
                can_send,
            },
            &at,
        )
        .unwrap();
    }
    assert!(claim(&mut db, &scope, 1001).is_none());
    db.transition(Lifecycle::Suspended, &Timestamp(1002))
        .unwrap();
    assert!(claim(&mut db, &scope, 1003).is_none());
}

#[test]
fn changed_inputs_and_revocations_fence_queued_actions_and_keep_usage() {
    for case in [
        "revoke", "withdraw", "answered", "new", "hold", "pause", "expired",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, life, lease) = open(&dir.path().join("life"), false);
        enable(&mut db, life);
        let scope = room("first");
        plan(&mut db, &scope, "old", 1, Choice::Wait);
        let id = claim(&mut db, &scope, 1001).unwrap();
        db.decide(
            &id,
            &Timestamp(1001),
            &mut Planner(Some(Choice::Reply("Ready?".into()))),
        )
        .unwrap();
        assert!(db.snapshot().unwrap().queued_reply(&id));
        let at = Timestamp(if case == "expired" { 4001 } else { 1002 });
        match case {
            "revoke" => db
                .authorize_initiative(&owner(), life, 2, &scope, false, &at)
                .unwrap(),
            "withdraw" | "answered" => {
                let mut e = db.snapshot().unwrap().event("old").unwrap().clone();
                e.id = "notice".into();
                e.kind = if case == "withdraw" {
                    EventKind::Withdraw {
                        question: "old".into(),
                    }
                } else {
                    EventKind::Answer {
                        question: "old".into(),
                    }
                };
                if case == "withdraw" {
                    db.recall_chat(e, &at).unwrap();
                } else {
                    db.observe(e, &at).unwrap();
                }
            }
            "new" => {
                db.receive_chat(input(&scope, "new"), &at).unwrap();
                db.erase_evidence(life, &scope, "new", &at).unwrap();
            }
            "hold" => {
                db.receive_chat(input(&scope, "/knowledge hold old"), &at)
                    .unwrap();
            }
            "pause" => {
                db.pause_replies(&owner(), life, &scope, 0, 5, &at).unwrap();
            }
            _ => {}
        }
        let snap = db.snapshot().unwrap();
        assert!(!snap.initiative_valid(&id, at.0), "{case}");
        assert_eq!(
            db.dispatch(&id, &lease, &at, &mut Never).unwrap(),
            Some(DeliveryStatus::Suppressed),
            "{case}"
        );
        assert_eq!(view(&db, &scope, at.0).used_today, 1);
        assert!(claim(&mut db, &scope, at.0).is_none());
    }
}

#[test]
fn group_mentions_do_not_bypass_initiative_pacing_and_paused_inputs_never_arm() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    enable(&mut db, life);
    let scope = room("first");
    db.set_participation(
        &owner(),
        life,
        0,
        participation::Policy {
            group_mode: participation::GroupMode::Addressed,
            ..Default::default()
        },
        &Timestamp(1),
    )
    .unwrap();
    plan(&mut db, &scope, "tag", 1, Choice::Wait);
    assert_eq!(
        view(&db, &scope, 1001).blocked.as_deref(),
        Some("mentions_only")
    );
    assert!(claim(&mut db, &scope, 1001).is_none());
    db.set_participation(
        &owner(),
        life,
        1,
        participation::Policy {
            group_interval_seconds: 3,
            group_daily_limit: 2,
            ..Default::default()
        },
        &Timestamp(1001),
    )
    .unwrap();
    db.pause_replies(&owner(), life, &scope, 0, 1, &Timestamp(1001))
        .unwrap();
    plan(&mut db, &scope, "paused", 61000, Choice::Wait);
    assert!(claim(&mut db, &scope, 62000).is_none());
    plan(&mut db, &scope, "first-open", 62000, Choice::Wait);
    let id = claim(&mut db, &scope, 63000).unwrap();
    db.decide(
        &id,
        &Timestamp(63000),
        &mut Planner(Some(Choice::Reply("Ready?".into()))),
    )
    .unwrap();
    assert_eq!(
        db.dispatch(
            &id,
            &lease,
            &Timestamp(63000),
            &mut Adapter(Receipt::Delivered("ok".into()))
        )
        .unwrap(),
        Some(DeliveryStatus::Delivered("ok".into()))
    );
    plan(&mut db, &scope, "second-open", 63001, Choice::Wait);
    let blocked = view(&db, &scope, 64001);
    assert_eq!(blocked.blocked.as_deref(), Some("cooldown"));
    assert_eq!(blocked.candidate.unwrap().expires_at, 67001);
    assert!(claim(&mut db, &scope, 64001).is_none());
    assert!(claim(&mut db, &scope, 66000).is_some());
}

#[test]
fn a_repair_lock_blocks_the_claim_and_keeps_only_an_unexpired_time_hint() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, _) = open(&dir.path().join("life"), false);
    enable(&mut db, life);
    let scope = room("first");
    plan(
        &mut db,
        &scope,
        "Moonbell means morning tide.",
        1,
        Choice::Wait,
    );
    let at = Timestamp(2);
    let row = db.snapshot().unwrap().catalog(&scope).pop().unwrap();
    let mut who = owner();
    let ticket = db
        .enable_editor(&who, &scope, "fixture", 100_000, &at)
        .unwrap();
    who.expected_branch = Some(ticket.branch);
    db.edit_catalog(
        &who,
        &scope,
        &row.id,
        editor::Edit {
            expected_version: row.version,
            label: row.label,
            detail: "night tide".into(),
            reason: "synthetic correction".into(),
            image: None,
        },
        &at,
    )
    .unwrap();
    let lock = db.prepare_repair(&who, &scope, &row.id, &at).unwrap();
    let waiting = db.initiative_candidates(&Timestamp(1001)).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1.blocked.as_deref(), Some("research_locked"));
    assert!(claim(&mut db, &scope, 1001).is_none());
    assert!(
        db.initiative_candidates(&Timestamp(4001))
            .unwrap()
            .is_empty()
    );
    db.cancel_repair(&who, &scope, &lock.token).unwrap();
    assert!(claim(&mut db, &scope, 4001).is_none());
}

#[test]
fn a_portable_archive_retains_history_and_usage_but_no_authorization_or_runnable_work() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    enable(&mut db, life);
    let scope = room("first");
    plan(&mut db, &scope, "input", 1, Choice::Wait);
    let id = claim(&mut db, &scope, 1001).unwrap();
    db.decide(
        &id,
        &Timestamp(1001),
        &mut Planner(Some(Choice::Reply("Ready?".into()))),
    )
    .unwrap();
    db.dispatch(
        &id,
        &lease,
        &Timestamp(1001),
        &mut Adapter(Receipt::Delivered("ok".into())),
    )
    .unwrap();
    db.checkpoint().unwrap();
    plan(&mut db, &scope, "other", 1002, Choice::Wait);
    let archive = db.export_life_archive().unwrap();
    let copy = dir.path().join("copy");
    Ledger::restore_life_archive(&copy, &archive).unwrap();
    let mut restored = Ledger::open(&copy).unwrap();
    let old = view(&restored, &scope, 2002);
    assert!(!old.authorized && old.candidate.is_none());
    assert_eq!(old.used_today, 1);
    assert_eq!(old.policy, policy());
    assert!(claim(&mut restored, &scope, 2002).is_none());
    assert!(restored.snapshot().unwrap().event(&id).is_some());
    let mut forged = serde_json::to_value(&archive).unwrap();
    forged["snapshot"]["initiative"]["permissions"] =
        serde_json::json!([{"scope":scope,"input":null}]);
    let invalid: life_archive::NativeArchive = serde_json::from_value(forged).unwrap();
    assert!(invalid.info().is_err());
}

#[test]
fn two_writer_connections_compete_for_one_call_and_an_incoming_message_fences_the_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, life, _) = open(&path, false);
    let scope = room("first");
    enable(&mut db, life);
    plan(&mut db, &scope, "note", 1, Choice::Wait);
    let mut peer = Ledger::open(&path).unwrap();
    let start = std::sync::Barrier::new(2);
    let results = std::thread::scope(|threads| {
        let first = threads.spawn(|| {
            start.wait();
            claim(&mut db, &scope, 1001)
        });
        start.wait();
        let other = claim(&mut peer, &scope, 1001);
        [first.join().unwrap(), other]
    });
    let winners = results.into_iter().flatten().collect::<Vec<_>>();
    assert_eq!(winners.len(), 1);
    let id = &winners[0];
    assert_eq!(view(&db, &scope, 1001).used_today, 1);
    peer.receive_chat(input(&scope, "interruption"), &Timestamp(1001))
        .unwrap();
    let mut planner = Planner(Some(Choice::Reply("stale".into())));
    assert!(matches!(
        db.decide(id, &Timestamp(1001), &mut planner),
        Err(StoreError::Stale)
    ));
    assert!(planner.0.is_some());
}

#[test]
fn a_direct_wake_pays_the_direct_interval_and_never_uses_a_mention_exemption() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    let scope = room("direct");
    enable(&mut db, life);
    let at = Timestamp(1);
    db.authorize_initiative(&owner(), life, 2, &scope, true, &at)
        .unwrap();
    db.set_participation(
        &owner(),
        life,
        0,
        participation::Policy {
            direct_interval_seconds: 2,
            quiet: Some(participation::Quiet {
                start_minute: 0,
                end_minute: 1,
                offset_minutes: 0,
                groups_only: false,
                allow_mentions: true,
            }),
            ..Default::default()
        },
        &at,
    )
    .unwrap();
    plan(&mut db, &scope, "quiet", 59999, Choice::Wait);
    assert!(claim(&mut db, &scope, 60999).is_none());
    plan(&mut db, &scope, "awake", 61000, Choice::Wait);
    let id = claim(&mut db, &scope, 62000).unwrap();
    db.decide(
        &id,
        &Timestamp(62000),
        &mut Planner(Some(Choice::Reply("Ready?".into()))),
    )
    .unwrap();
    assert_eq!(
        db.dispatch(
            &id,
            &lease,
            &Timestamp(62000),
            &mut Adapter(Receipt::Delivered("ok".into()))
        )
        .unwrap(),
        Some(DeliveryStatus::Delivered("ok".into()))
    );
    plan(&mut db, &scope, "another", 62000, Choice::Wait);
    assert_eq!(
        view(&db, &scope, 63000).blocked.as_deref(),
        Some("cooldown")
    );
    assert!(claim(&mut db, &scope, 63000).is_none());
    assert!(claim(&mut db, &scope, 64000).is_some());
}

#[test]
fn withdrawal_or_an_answer_from_another_member_cancels_the_unclaimed_timer() {
    for recalled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, life, _) = open(&dir.path().join("life"), false);
        enable(&mut db, life);
        let scope = room("first");
        plan(&mut db, &scope, "input", 1, Choice::Wait);
        assert!(view(&db, &scope, 2).candidate.is_some());
        let mut update = db.snapshot().unwrap().event("input").unwrap().clone();
        update.id = "update".into();
        if recalled {
            update.kind = EventKind::Withdraw {
                question: "input".into(),
            };
            db.recall_chat(update, &Timestamp(2)).unwrap();
        } else {
            update.speaker = "another-member".into();
            update.kind = EventKind::Answer {
                question: "input".into(),
            };
            db.observe(update, &Timestamp(2)).unwrap();
        }
        assert!(
            db.initiative_candidates(&Timestamp(1001))
                .unwrap()
                .is_empty()
        );
        assert!(claim(&mut db, &scope, 1001).is_none());
        assert_eq!(view(&db, &scope, 1001).used_today, 0);
    }
}

#[test]
fn midnight_resets_the_allowance_without_shortening_an_inflight_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    enable(&mut db, life);
    let scope = room("first");
    plan(&mut db, &scope, "evening", DAY - 1500, Choice::Wait);
    let id = claim(&mut db, &scope, DAY - 1).unwrap();
    db.decide(
        &id,
        &Timestamp(DAY - 1),
        &mut Planner(Some(Choice::Reply("Ready?".into()))),
    )
    .unwrap();
    assert_eq!(view(&db, &scope, DAY - 1).used_today, 1);
    assert_eq!(
        db.dispatch(
            &id,
            &lease,
            &Timestamp(DAY),
            &mut Adapter(Receipt::Delivered("ok".into()))
        )
        .unwrap(),
        Some(DeliveryStatus::Delivered("ok".into()))
    );
    assert_eq!(view(&db, &scope, DAY).used_today, 0);
    assert!(claim(&mut db, &scope, DAY).is_none());
}

#[test]
fn a_timer_releases_expired_topics_without_waiting_for_more_input() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, _) = open(&dir.path().join("life"), true);
    enable(&mut db, life);
    plan(&mut db, &room("first"), "later", 1, Choice::Wait);
    db.observe(
        Event {
            version: crate::EVENT_VERSION,
            id: "expired-elsewhere".into(),
            speaker: "member".into(),
            text: "Is the gate open?".into(),
            platform_time: None,
            scope: room("second"),
            kind: EventKind::Question {
                key: None,
                addressed: true,
                deadline: 45,
            },
        },
        &Timestamp(2),
    )
    .unwrap();
    assert_eq!(db.snapshot().unwrap().outstanding_topics(), 1);
    let id = claim(&mut db, &room("first"), 1001).unwrap();
    let state = db.snapshot().unwrap();
    assert!(state.needs_plan(&id));
    assert_eq!(state.outstanding_topics(), 1);
    assert!(
        state
            .trace()
            .iter()
            .any(|t| t.event == "expired-elsewhere" && t.stage == Stage::Expired)
    );
}

#[test]
fn a_deferred_topic_carries_only_the_selected_exchange_and_requires_all_original_permissions() {
    struct Choose;
    impl Model for Choose {
        fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
            unreachable!()
        }
        fn plan(&mut self, input: &Context) -> std::result::Result<crate::DecisionPlan, String> {
            let topic = input.chat.as_ref().unwrap().topic.as_ref().unwrap();
            assert_eq!(topic.resolution, crate::TopicResolution::Ambiguous);
            let chosen = topic
                .candidates
                .iter()
                .find(|c| c.anchor.event == "cat")
                .unwrap();
            let mut decision = Planner(Some(Choice::Wait)).plan(input)?;
            decision.topic = Some(crate::TopicView {
                resolution: crate::TopicResolution::Selected,
                candidates: vec![chosen.clone()],
            });
            Ok(decision)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, _) = open(&dir.path().join("life"), false);
    let sc = room("first");
    enable(&mut db, life);
    let now = Timestamp(2);
    for (id, speaker, text) in [
        ("cat", "a", "我家的猫叫小雨。"),
        ("band", "b", "乐队排练改到礼堂。"),
        ("later", "a", "它今天不吃饭了。"),
    ] {
        let mut item = input(&sc, id);
        item.text = text.into();
        item.speaker = speaker.into();
        db.receive_chat(item, &now).unwrap();
    }
    db.decide("later", &now, &mut Choose).unwrap();
    let wake = claim(&mut db, &sc, 1002).unwrap();
    let snap = db.snapshot().unwrap();
    let chat = snap.subject.context(&wake, 1002).chat.unwrap();
    let history = chat
        .history
        .iter()
        .map(|line| line.event.as_str())
        .collect::<Vec<_>>();
    assert_eq!(history, ["cat", "later"]);
    assert!(chat.topic.is_none() && chat.history.iter().all(|l| l.reply_to.is_none()));
    assert_eq!(chat.referenced.unwrap().event, "later");
    let mut withdrawn = snap.event("band").unwrap().clone();
    withdrawn.id = "withdraw".into();
    withdrawn.kind = EventKind::Withdraw {
        question: "band".into(),
    };
    db.recall_chat(withdrawn, &Timestamp(1003)).unwrap();
    let state = db.snapshot().unwrap();
    assert!(!state.initiative_valid(&wake, 1003));
    let later = state
        .dialogue(&sc)
        .into_iter()
        .find(|line| line.event == "later")
        .unwrap();
    assert!(later.topic.is_none() && later.reply_to.is_none());
}
