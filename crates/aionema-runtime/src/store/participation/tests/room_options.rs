//! Synthetic requests, authenticated controls and simulated handoff only.
use super::*;
use crate::store::options::{Options, QuietMode, Update, View};

fn update(db: &mut Ledger, scope: &Scope, at: i64, options: Options) -> View {
    let now = Timestamp(at);
    let old = db.room_options(&owner(), scope, &now).unwrap();
    db.set_room_options(
        &owner(),
        scope,
        Update {
            life: old.life,
            version: old.version,
            source_version: old.source_version,
            options,
        },
        &now,
    )
    .unwrap()
}

#[test]
fn room_options_are_local_to_a_topic_and_absent_from_history_checkpoints_and_archives() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, life, _) = open(&path, false);
    let sc = room();
    let now = Timestamp(2);
    let mut options = Options {
        alias: "Display-only label".into(),
        pinned: true,
        prompt: "Answer in haiku".into(),
        history_limit: Some(1),
        ..Options::default()
    };
    let view = update(&mut db, &sc, 1, options.clone());
    assert_eq!((view.life, view.version, view.source_version), (life, 1, 0));
    assert_eq!(view.effective.history_limit, 1);
    assert_eq!(
        db.snapshot().unwrap().room_label(&sc),
        ("Display-only label", true)
    );
    for id in ["first", "second", "third"] {
        db.receive_chat(input(&sc, id, id, true), &now).unwrap();
    }
    for (id, scope) in [
        ("other-topic", topic()),
        ("other-account", other()),
        ("private", direct()),
    ] {
        db.receive_chat(input(&scope, id, id, true), &now).unwrap();
        let state = db.snapshot().unwrap();
        assert_eq!(state.room_label(&scope), ("", false));
        assert!(
            state
                .subject
                .context(id, 2)
                .chat
                .unwrap()
                .room_prompt
                .is_empty()
        );
    }
    let snapshot = db.snapshot().unwrap();
    let ctx = snapshot.subject.context("third", 2);
    let model = serde_json::to_string(&ctx).unwrap();
    assert!(model.contains("Answer in haiku") && !model.contains("Display-only label"));
    let chat = ctx.chat.unwrap();
    assert_eq!(chat.history.len(), 1);
    assert_eq!(chat.history[0].event, "second");
    let frozen = db.checkpoint().unwrap();
    let archive = db.export_life_archive().unwrap();
    archive.info().unwrap();
    for value in [
        serde_json::to_string(&frozen).unwrap(),
        serde_json::to_string(&archive).unwrap(),
        serde_json::to_string(snapshot.trace()).unwrap(),
    ] {
        assert!(!value.contains("Answer in haiku") && !value.contains("Display-only label"));
    }
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(
        db.room_options(&owner(), &sc, &now).unwrap().options,
        options
    );
    options.history_limit = Some(0);
    update(&mut db, &sc, 3, options);
    let mut quote = input(&sc, "quoted", "quoted", true);
    quote.reply_to = Some(ReplyRef {
        event: Some("first".into()),
        to_subject: false,
        platform_message: "first".into(),
    });
    db.receive_chat(quote, &Timestamp(3)).unwrap();
    let state = db.snapshot().unwrap();
    let chat = state.subject.context("quoted", 3).chat.unwrap();
    assert!(chat.history.is_empty() && chat.referenced.is_none() && chat.topic.is_none());
    assert!(!state.dialogue(&sc).is_empty());
    let fresh = update(&mut db, &sc, 4, Options::default());
    assert_eq!(fresh.effective, fresh.defaults);
    let current = serde_json::to_string(&db.snapshot().unwrap()).unwrap();
    assert!(!current.contains("Answer in haiku") && !current.contains("Display-only label"));
}

#[test]
fn room_policy_overrides_still_plan_and_hold_only_the_selected_scope() {
    for scheduled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, _, lease) = open(&dir.path().join("life"), scheduled);
        update(
            &mut db,
            &room(),
            1,
            Options {
                mode: Some(GroupMode::Addressed),
                ..Options::default()
            },
        );
        plan(&mut db, &room(), "unaddressed", 2);
        held(
            &mut db,
            &lease,
            "unaddressed",
            &Timestamp(2),
            Reason::MentionsOnly,
        );
        plan(&mut db, &topic(), "different", 3);
        send(&mut db, &lease, "different", 3);
        db.receive_chat(input(&room(), "invitation", "hello", true), &Timestamp(4))
            .unwrap();
        let mut model = Fixed::default();
        db.decide("invitation", &Timestamp(4), &mut model).unwrap();
        assert_eq!(model.calls, 1);
        send(&mut db, &lease, "invitation", 4);
        update(
            &mut db,
            &direct(),
            5,
            Options {
                mode: Some(GroupMode::Silent),
                ..Options::default()
            },
        );
        plan(&mut db, &direct(), "private", 6);
        held(
            &mut db,
            &lease,
            "private",
            &Timestamp(6),
            Reason::GroupSilent,
        );
    }
}

#[test]
fn room_pacing_inherits_unset_fields_and_drops_stale_work_only_for_behavior_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, lease) = open(&dir.path().join("life"), false);
    let scope = room();
    let mut options = Options {
        interval_seconds: Some(0),
        burst_wait_ms: Some(800),
        ..Options::default()
    };
    update(&mut db, &scope, 1, options.clone());
    plan(&mut db, &scope, "first", 2);
    assert_eq!(db.snapshot().unwrap().reply_wait_ms("first", 2), 800);
    options.alias = "Only a label".into();
    options.pinned = true;
    update(&mut db, &scope, 3, options.clone());
    assert_eq!(db.snapshot().unwrap().reply_wait_ms("first", 3), 799);
    plan(&mut db, &topic(), "unrelated", 4);
    options.prompt = "Brief".into();
    update(&mut db, &scope, 5, options.clone());
    let state = db.snapshot().unwrap();
    assert!(!state.queued_reply("first"));
    assert!(state.queued_reply("unrelated"));
    send(&mut db, &lease, "unrelated", 5);
    let quiet = Quiet {
        start_minute: 0,
        end_minute: 20,
        offset_minutes: 0,
        groups_only: false,
        allow_mentions: true,
    };
    db.set_participation(
        &owner(),
        life,
        0,
        Policy {
            quiet: Some(quiet),
            group_interval_seconds: 20,
            group_daily_limit: 7,
            ..Policy::default()
        },
        &Timestamp(6),
    )
    .unwrap();
    let view = db.room_options(&owner(), &scope, &Timestamp(6)).unwrap();
    assert_eq!(view.defaults.interval_seconds, 20);
    assert_eq!(view.effective.interval_seconds, 0);
    assert_eq!(view.effective.group_daily_limit, 7);
    assert_eq!(view.effective.quiet, Some(quiet));
    options.quiet_mode = QuietMode::Off;
    options.burst_wait_ms = Some(0);
    update(&mut db, &scope, 7, options.clone());
    plan(&mut db, &scope, "allowed", 8);
    send(&mut db, &lease, "allowed", 8);
    options.quiet_mode = QuietMode::Custom;
    options.quiet = Some(quiet);
    update(&mut db, &scope, 9, options);
    plan(&mut db, &scope, "quiet", 10);
    held(&mut db, &lease, "quiet", &Timestamp(10), Reason::QuietHours);
}

#[test]
fn room_options_reject_stale_grants_invalid_values_and_experiment_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life, _) = open(&dir.path().join("life"), false);
    let scope = room();
    let now = Timestamp(1);
    let request = |options| Update {
        life,
        source_version: 0,
        version: 0,
        options,
    };
    for wrong in [
        Options {
            alias: "x".repeat(65),
            ..Options::default()
        },
        Options {
            prompt: "x".repeat(2001),
            ..Options::default()
        },
        Options {
            history_limit: Some(129),
            ..Options::default()
        },
        Options {
            interval_seconds: Some(3601),
            ..Options::default()
        },
        Options {
            burst_wait_ms: Some(3001),
            ..Options::default()
        },
        Options {
            quiet_mode: QuietMode::Custom,
            ..Options::default()
        },
    ] {
        assert!(
            db.set_room_options(&owner(), &scope, request(wrong), &now)
                .is_err()
        );
    }
    let change = Options {
        prompt: "private scratch".into(),
        pause_learning: true,
        ..Options::default()
    };
    let as_branch = editor::EditorIdentity {
        expected_branch: Some("stale".into()),
        ..owner()
    };
    assert!(
        db.set_room_options(&as_branch, &scope, request(change.clone()), &now)
            .is_err()
    );
    update(&mut db, &scope, 1, change);
    assert!(matches!(
        db.set_room_options(&owner(), &scope, request(Options::default()), &now),
        Err(StoreError::Stale)
    ));
    for (i, text) in [
        "Cloud means a place.",
        "I like stars",
        "I will bring a chart",
    ]
    .iter()
    .enumerate()
    {
        db.receive_chat(input(&scope, &format!("paused-{i}"), text, false), &now)
            .unwrap();
    }
    assert!(db.snapshot().unwrap().catalog(&scope).is_empty());
    db.receive_chat(
        input(&other(), "active", "Cloud means a place.", false),
        &now,
    )
    .unwrap();
    crate::store::fixture::learn(
        &mut db,
        "paused-0",
        &now,
        crate::LearnedKind::Jargon,
        "Cloud",
    );
    crate::store::fixture::learn(&mut db, "active", &now, crate::LearnedKind::Jargon, "Cloud");
    assert!(db.snapshot().unwrap().catalog(&scope).is_empty());
    assert!(!db.snapshot().unwrap().catalog(&other()).is_empty());
    db.set_source_access(&owner(), life, 0, &scope, access::Mode::Disabled, &now)
        .unwrap();
    assert!(db.room_options(&owner(), &scope, &now).is_err());
    assert!(
        !serde_json::to_string(&db.snapshot().unwrap())
            .unwrap()
            .contains("private scratch")
    );
    db.set_source_access(&owner(), life, 1, &scope, access::Mode::Active, &now)
        .unwrap();
    assert!(matches!(
        db.set_room_options(&owner(), &scope, request(Options::default()), &now),
        Err(StoreError::Stale)
    ));
    assert_eq!(
        db.room_options(&owner(), &scope, &now).unwrap().options,
        Options::default()
    );
}
