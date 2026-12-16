//! Live-host contract exercised with a fixed clock, synthetic events and a simulated adapter.
use super::*;

fn configure(db: &mut Ledger, wait: u32, at: i64) {
    let old = db.snapshot().unwrap().participation().unwrap();
    db.set_participation(
        &owner(),
        old.life,
        old.version,
        Policy {
            burst_wait_ms: wait,
            ..old.policy
        },
        &Timestamp(at),
    )
    .unwrap();
}

fn wait(db: &Ledger, id: &str, at: i64) -> u64 {
    db.snapshot().unwrap().reply_wait_ms(id, at)
}

fn quoted(id: &str, anchor: &str, to_subject: bool) -> chat::ChatInput {
    let mut m = input(&room(), id, id, true);
    m.reply_to = Some(ReplyRef {
        event: Some(anchor.into()),
        platform_message: anchor.into(),
        to_subject,
    });
    m
}

#[test]
fn burst_timer_starts_at_decision_and_survives_early_dispatch_restart_and_retries() {
    let mut legacy = serde_json::to_value(Policy::default()).unwrap();
    assert_eq!(legacy["burst_wait_ms"], 0);
    legacy.as_object_mut().unwrap().remove("burst_wait_ms");
    assert_eq!(
        serde_json::from_value::<Policy>(legacy).unwrap(),
        Policy::default()
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, _, lease) = open(&path, false);
    configure(&mut db, 3000, 0);
    let incoming = || input(&room(), "first", "first", false);
    db.receive_chat(incoming(), &Timestamp(1)).unwrap();
    assert_eq!(wait(&db, "first", 1), 0);
    let mut model = Fixed::default();
    db.decide("first", &Timestamp(20), &mut model).unwrap();
    assert_eq!(wait(&db, "first", 20), 3000);
    assert_eq!(
        db.dispatch("first", &lease, &Timestamp(21), &mut Never)
            .unwrap(),
        None
    );
    assert!(db.snapshot().unwrap().queued_reply("first"));
    assert!(db.uncertain_deliveries().unwrap().is_empty());
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert!(!db.receive_chat(incoming(), &Timestamp(120)).unwrap());
    db.decide("first", &Timestamp(120), &mut model).unwrap();
    assert_eq!(model.calls, 1);
    assert_eq!(wait(&db, "first", 120), 2900);
    assert_eq!(wait(&db, "first", 3019), 1);
    plan(&mut db, &room(), "at-deadline", 3020);
    send(&mut db, &lease, "first", 3020);
    assert_eq!(wait(&db, "first", 3020), 0);
    assert_eq!(wait(&db, "at-deadline", 3020), 3000);
    configure(&mut db, 0, 3020);
    configure(&mut db, 3000, 3020);
    assert_eq!(wait(&db, "at-deadline", 3020), 0);
    held(
        &mut db,
        &lease,
        "at-deadline",
        &Timestamp(3020),
        Reason::SettingsChanged,
    );
}

#[test]
fn three_same_tick_messages_each_pay_for_one_plan_only_the_last_reaches_the_adapter() {
    for scheduled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, _, lease) = open(&dir.path().join("life"), scheduled);
        configure(&mut db, 100, 0);
        let mut model = Fixed::default();
        for id in ["one", "two", "three"] {
            model.continuing = id != "one";
            let at = Timestamp(1);
            let mut item = input(&room(), id, id, false);
            item.platform_time = Some(i64::MAX);
            db.receive_chat(item, &at).unwrap();
            db.decide(id, &at, &mut model).unwrap();
        }
        assert_eq!(model.calls, 3);
        for id in ["one", "two"] {
            assert_eq!(wait(&db, id, 1), 0);
            held(&mut db, &lease, id, &Timestamp(1), Reason::Continued);
        }
        assert_eq!(wait(&db, "three", 1), 100);
        send(&mut db, &lease, "three", 101);
        let snap = db.snapshot().unwrap();
        assert_eq!(
            snap.trace()
                .iter()
                .filter(|row| matches!(
                    row.stage,
                    Stage::Decision {
                        model_call: Some(_),
                        ..
                    }
                ))
                .count(),
            3
        );
        assert_eq!(snap.dialogue(&room()).len(), 4);
        assert_eq!(
            snap.participation_status(&room(), 101)
                .unwrap()
                .today_unaddressed,
            1
        );
    }
}

#[test]
fn failed_planning_preserves_a_draft_but_confirmed_continuation_retires_it() {
    for outcome in ["failure", "silence", "recall", "erase"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let (mut db, life, lease) = open(&path, false);
        configure(&mut db, 200, 0);
        plan(&mut db, &direct(), "old", 1);
        let at = Timestamp(2);
        db.receive_chat(input(&direct(), "new", "second", true), &at)
            .unwrap();
        let mut model = Fixed {
            continuing: true,
            next: Some(if outcome == "failure" {
                Err("offline".into())
            } else {
                Ok(Choice::Silence)
            }),
            ..Default::default()
        };
        assert_eq!(
            db.decide("new", &at, &mut model).is_err(),
            outcome == "failure"
        );
        assert_eq!(model.calls, 1);
        if outcome == "recall" {
            db.recall_chat(
                Event {
                    version: crate::EVENT_VERSION,
                    id: "notice".into(),
                    speaker: "visitor".into(),
                    scope: direct(),
                    platform_time: None,
                    text: "recalled".into(),
                    kind: EventKind::Withdraw {
                        question: "new".into(),
                    },
                },
                &at,
            )
            .unwrap();
        } else if outcome == "erase" {
            db.erase_evidence(life, &direct(), "new", &at).unwrap();
        }
        drop(db);
        let mut peer = Ledger::open(&path).unwrap();
        if outcome == "failure" {
            assert_eq!(wait(&peer, "old", 2), 199);
            send(&mut peer, &lease, "old", 500);
        } else {
            assert_eq!(wait(&peer, "old", 2), 0);
            held(&mut peer, &lease, "old", &Timestamp(500), Reason::Continued);
        }
    }
}

#[test]
fn a_visible_shared_target_survives_interruptions_while_direction_and_author_stay_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, _, lease) = open(&dir.path().join("life"), false);
    plan(&mut db, &room(), "anchor", 0);
    send(&mut db, &lease, "anchor", 0);
    configure(&mut db, 100, 1);
    let at = Timestamp(2);
    let mut other_member = quoted("other", "anchor", false);
    other_member.speaker = "same-display-different-id".into();
    for message in [
        quoted("member", "anchor", false),
        other_member,
        quoted("answer", "anchor", true),
    ] {
        let id = message.id.clone();
        db.receive_chat(message, &at).unwrap();
        db.decide(&id, &at, &mut Fixed::default()).unwrap();
    }
    assert_eq!(wait(&db, "member", 2), 100);
    let mut follow = quoted("follow", "anchor", false);
    follow.display = "Renamed".into();
    db.receive_chat(follow, &at).unwrap();
    assert_eq!(wait(&db, "member", 2), 100);
    db.decide(
        "follow",
        &at,
        &mut Fixed {
            continuing: true,
            ..Default::default()
        },
    )
    .unwrap();
    held(&mut db, &lease, "member", &at, Reason::Continued);
    for id in ["other", "answer"] {
        assert_eq!(wait(&db, id, 2), 100);
    }
    for id in ["other", "answer"] {
        send(&mut db, &lease, id, 102);
    }
}

#[test]
fn only_adjacent_unquoted_text_in_one_exact_scope_and_invitation_class_can_continue() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, _, lease) = open(&dir.path().join("life"), false);
    configure(&mut db, 100, 0);
    plan(&mut db, &room(), "a", 1);
    for (scope, id) in [
        (other(), "account"),
        (topic(), "topic"),
        (direct(), "direct"),
    ] {
        plan(&mut db, &scope, id, 1);
    }
    assert_eq!(wait(&db, "a", 1), 100);
    let at = Timestamp(2);
    let mut b = input(&room(), "b", "interruption", false);
    b.speaker = "visitor-2".into();
    db.receive_chat(b, &at).unwrap();
    plan(&mut db, &room(), "a2", 2);
    db.receive_chat(input(&room(), "addressed", "invitation", true), &at)
        .unwrap();
    db.decide("addressed", &at, &mut Fixed::default()).unwrap();
    let mut unknown = quoted("unknown", "a", true);
    unknown.reply_to.as_mut().unwrap().event = None;
    let mut picture = input(&room(), "picture", "caption", true);
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    picture.attachment = Some(bytes.into_inner());
    for message in [unknown, picture, input(&room(), "source", "/source", true)] {
        let id = message.id.clone();
        db.receive_chat(message, &at).unwrap();
        db.decide(&id, &at, &mut Fixed::default()).unwrap();
        assert_eq!(wait(&db, &id, 2), 0);
    }
    let independent = ["a", "a2", "addressed", "account", "topic", "direct"];
    for id in independent {
        assert!(wait(&db, id, 2) > 0, "{id}");
    }
    for id in independent {
        send(&mut db, &lease, id, 102);
    }
}

#[test]
fn an_unseen_previous_message_cannot_be_replaced_by_a_truncated_quote() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, _, lease) = open(&dir.path().join("life"), false);
    let at = Timestamp(1);
    db.receive_chat(input(&room(), "root", "root", true), &at)
        .unwrap();
    let mut parent = "root".to_string();
    for i in 0..12 {
        let id = format!("node-{i}");
        db.receive_chat(quoted(&id, &parent, false), &at).unwrap();
        parent = id;
    }
    configure(&mut db, 100, 1);
    for id in ["first", "second"] {
        db.receive_chat(quoted(id, &parent, false), &at).unwrap();
        db.decide(id, &at, &mut Fixed::default()).unwrap();
    }
    assert_eq!(wait(&db, "first", 1), 100);
    send(&mut db, &lease, "first", 101);
    send(&mut db, &lease, "second", 101);
}

#[test]
fn a_concurrent_policy_change_at_handoff_and_a_missing_receipt_keep_their_own_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, _, lease) = open(&path, false);
    configure(&mut db, 20, 0);
    plan(&mut db, &room(), "bridge", 1);
    assert_eq!(
        db.dispatch(
            "bridge",
            &lease,
            &Timestamp(21),
            &mut Adapter(Receipt::Unknown)
        )
        .unwrap(),
        Some(DeliveryStatus::Uncertain)
    );
    plan(&mut db, &room(), "new", 21);
    assert_eq!(wait(&db, "bridge", 21), 0);
    assert_eq!(
        db.dispatch("bridge", &lease, &Timestamp(21), &mut Never)
            .unwrap(),
        Some(DeliveryStatus::Uncertain)
    );
    let mut peer = Ledger::open(&path).unwrap();
    configure(&mut peer, 0, 22);
    held(
        &mut db,
        &lease,
        "new",
        &Timestamp(22),
        Reason::SettingsChanged,
    );
    assert_eq!(
        db.reconcile(
            "bridge",
            &Timestamp(22),
            &mut Adapter(Receipt::Delivered("ok".into()))
        )
        .unwrap(),
        Some(DeliveryStatus::Delivered("ok".into()))
    );
}

#[test]
fn an_existing_pause_never_turns_into_a_wait_for_more_text() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    configure(&mut db, 100, 0);
    db.pause_replies(&owner(), life, &room(), 0, 1, &Timestamp(1))
        .unwrap();
    plan(&mut db, &room(), "first", 1);
    plan(&mut db, &room(), "next", 2);
    for id in ["first", "next"] {
        assert_eq!(wait(&db, id, 2), 0);
        held(&mut db, &lease, id, &Timestamp(2), Reason::Paused);
    }
}

#[test]
fn a_recall_between_reservation_and_planning_cannot_forward_a_topic_clue() {
    struct Interleave {
        peer: Ledger,
        at_phase: u8,
        phase: u8,
        quoted: std::cell::Cell<bool>,
    }
    impl Model for Interleave {
        fn planning_revision(&mut self, _: i64) {
            self.phase += 1;
            if self.phase != self.at_phase {
                return;
            }
            self.peer
                .recall_chat(
                    Event {
                        version: crate::EVENT_VERSION,
                        id: "notice".into(),
                        scope: room(),
                        speaker: "visitor".into(),
                        platform_time: None,
                        text: "recalled".into(),
                        kind: EventKind::Withdraw {
                            question: "earlier".into(),
                        },
                    },
                    &Timestamp(10),
                )
                .unwrap();
        }
        fn token_quote(&self, ctx: &Context) -> std::result::Result<TokenQuote, String> {
            assert_eq!(self.at_phase, 2, "counter received withdrawn evidence");
            assert!(ctx.chat.as_ref().unwrap().topic.is_some());
            self.quoted.set(true);
            Ok(TokenQuote {
                input: 4,
                max_output: 4,
            })
        }
        fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
            panic!("a withdrawn conversation reached the model")
        }
    }

    for at_phase in [1, 2] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life");
        let (mut db, _, _) = open(&path, true);
        for (id, text) in [
            ("earlier", "The violet telescope is ready."),
            ("other", "Let's rehearse tomorrow."),
            ("later", "Where is the violet telescope?"),
        ] {
            db.receive_chat(input(&room(), id, text, true), &Timestamp(10))
                .unwrap();
        }
        let mut model = Interleave {
            peer: Ledger::open(path).unwrap(),
            at_phase,
            phase: 0,
            quoted: std::cell::Cell::new(false),
        };
        assert!(db.decide("later", &Timestamp(10), &mut model).is_err());
        assert_eq!(model.quoted.get(), at_phase == 2);
        let state = db.snapshot().unwrap();
        assert!(state.queued_action("later").is_none());
        assert!(
            state
                .budget()
                .unwrap()
                .unwrap()
                .days
                .values()
                .all(|day| day.tokens == 0 && day.calls == 0)
        );
    }
}

#[test]
fn changing_discussions_during_a_burst_keeps_the_unrelated_draft() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, _, lease) = open(&dir.path().join("life"), false);
    configure(&mut db, 100, 1);
    let at = Timestamp(2);
    let mut reference = input(&room(), "reference", "The polar telescope is blue.", false);
    reference.speaker = "interlocutor".into();
    db.receive_chat(reference, &at).unwrap();
    db.receive_chat(
        input(&room(), "pending", "I found the lost music score.", false),
        &at,
    )
    .unwrap();
    db.decide("pending", &at, &mut Fixed::default()).unwrap();
    db.receive_chat(
        input(&room(), "return", "Where is the polar telescope?", false),
        &at,
    )
    .unwrap();
    assert_eq!(wait(&db, "pending", 2), 100);
    send(&mut db, &lease, "pending", 102);
}
