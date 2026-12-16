//! Synthetic scopes with the same conversation id. No network or model assets.
use super::*;
use crate::{Choice, Context, EventKind, LineRef, Stage};
use Mode::*;
use aionema_life::Audience;

const NOW: Timestamp = Timestamp(50);

fn room(topic: &str) -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "test".into(),
        audience: Audience::Group,
        conversation: "one".into(),
        topic: Some(topic.into()),
    }
}

fn owner() -> editor::EditorIdentity {
    editor::EditorIdentity {
        operator: "owner".into(),
        login: "daily".into(),
        expected_branch: None,
    }
}

fn start(path: &Path) -> (Ledger, LifeId) {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "synthetic/c5e".into(),
            grants: vec![Grant {
                scope: room("a"),
                can_send: true,
            }],
        },
        &NOW,
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    crate::store::fixture::bind(&mut db, &room("a"), &NOW);
    let life = db.snapshot().unwrap().birth().life_id;
    (db, life)
}

fn input(scope: &Scope, id: &str, text: &str) -> chat::ChatInput {
    chat::ChatInput {
        interaction: None,
        scope: scope.clone(),
        id: id.into(),
        text: text.into(),
        platform_fingerprint: None,
        platform_media: None,
        speaker: "visitor".into(),
        display: "Mira".into(),
        addressed: true,
        platform_time: None,
        attachment: None,
        reply_to: None,
    }
}

#[test]
fn receive_only_keeps_raw_observations_and_portable_denials() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life) = start(&dir.path().join("life"));
    let who = owner();
    let sc = room("b");
    let registered = db
        .register_source(&who, life, &sc, ReceiveOnly, &NOW)
        .unwrap();
    assert_eq!(
        registered,
        Access {
            mode: ReceiveOnly,
            version: 1
        }
    );
    let head = db.head_revision().unwrap();
    assert_eq!(
        db.register_source(&who, life, &sc, ReceiveOnly, &NOW)
            .unwrap(),
        registered
    );
    assert!(matches!(
        db.register_source(&who, life, &sc, Active, &NOW),
        Err(StoreError::Stale)
    ));
    assert_eq!(db.head_revision().unwrap(), head);
    db.reset_visual(Some("fixture"), &NOW).unwrap();
    db.receive_chat_at_version(input(&sc, "local", "Skyglass means violet tide."), 1, &NOW)
        .unwrap();
    let snap = db.snapshot().unwrap();
    let anchor = LineRef {
        event: "local".into(),
        from_subject: false,
    };
    assert!(snap.can_receive_quote(&sc, &anchor) && !snap.can_quote(&sc, &anchor));
    assert!(!snap.needs_plan("local") && !snap.allows_chat_hooks("local"));
    assert_eq!(snap.trace().last().unwrap().stage, Stage::SendDenied);
    assert!(snap.catalog(&sc).is_empty());
    assert_eq!(
        snap.event("local").unwrap().text,
        "Skyglass means violet tide."
    );
    assert!(!db.eligible_visual("fixture", &sc, "local", &NOW).unwrap());
    // A receive-only observation has no inferred catalog entries to edit.
    assert!(db.enable_editor(&who, &sc, "fixture", 100, &NOW).is_err());
    db.receive_chat(input(&room("a"), "active", "Orion"), &NOW)
        .unwrap();
    crate::store::fixture::learn(&mut db, "active", &NOW, crate::LearnedKind::Jargon, "Orion");
    db.enable_editor(&who, &room("a"), "fixture", 100, &NOW)
        .unwrap();
    let editable = db.editable_sources(&who, &snap, &NOW).unwrap();
    assert!(editable.contains(&sc) && !editable.contains(&room("a")));
    assert!(
        db.set_source_access(&who, life, 0, &room("a"), Disabled, &NOW)
            .is_err()
    );
    db.disable_editor(&who, Some(&room("a"))).unwrap();
    db.checkpoint().unwrap();
    let disabled = db
        .set_source_access(&who, life, 1, &sc, Disabled, &NOW)
        .unwrap();
    assert!(matches!(
        db.receive_chat(input(&sc, "blocked", "private"), &NOW),
        Err(StoreError::Core(Error::Scope))
    ));
    assert!(
        db.grant_chat_scope(
            Grant {
                scope: sc.clone(),
                can_send: true
            },
            &NOW
        )
        .is_err()
    );
    assert!(matches!(
        db.set_source_access(&who, life, 1, &sc, Active, &NOW),
        Err(StoreError::Stale)
    ));
    let copy = dir.path().join("restored");
    Ledger::restore_life_archive(&copy, &db.export_life_archive().unwrap()).unwrap();
    let mut restored = Ledger::open(&copy).unwrap();
    let saved = restored.snapshot().unwrap();
    assert_eq!(saved.source_access(&sc).unwrap(), disabled);
    assert_eq!(saved.source_access(&room("a")).unwrap().mode, ReceiveOnly);
    assert_eq!(saved.catalog(&sc), snap.catalog(&sc));
    assert!(!saved.can_receive_quote(&sc, &anchor));
    let mut recalled = saved.event("local").unwrap().clone();
    recalled.id = "removed".into();
    recalled.kind = EventKind::Withdraw {
        question: "local".into(),
    };
    assert!(restored.recall_chat(recalled, &NOW).unwrap());
    assert!(restored.snapshot().unwrap().catalog(&sc).is_empty());
    db.set_source_access(&who, life, 2, &sc, ReceiveOnly, &NOW)
        .unwrap();
    assert!(matches!(
        db.receive_chat_at_version(input(&sc, "late", "download"), 1, &NOW),
        Err(StoreError::Stale)
    ));
    db.set_source_access(&who, life, 3, &sc, Active, &NOW)
        .unwrap();
    assert!(
        db.plugin_observation(life, "local", snap.revision(), true, &NOW)
            .unwrap()
            .is_none()
    );
    assert!(!db.snapshot().unwrap().needs_plan("local"));
}

struct Shared(bool);
impl Model for Shared {
    fn plan(&mut self, c: &Context) -> std::result::Result<crate::DecisionPlan, String> {
        let mut p = crate::store::fixture::plan(Choice::Silence);
        if c.chat.as_ref().unwrap().tool_result.is_none() {
            p.tool = crate::store::tools::shared::decode(serde_json::json!({"purpose":"explain"}));
        } else {
            p.choice = self.decide(c)?;
        }
        Ok(p)
    }
    fn decide(&mut self, input: &Context) -> std::result::Result<Choice, String> {
        assert_eq!(!input.knowledge.is_empty(), self.0);
        Ok(Choice::Reply("synthetic".into()))
    }
}

#[test]
fn revocation_fences_shared_drafts_commands_and_timers_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life) = start(&dir.path().join("life"));
    let (a, b) = (room("a"), room("b"));
    let who = owner();
    db.register_source(&who, life, &b, Active, &NOW).unwrap();
    db.authorize_initiative(&who, life, 0, &a, true, &NOW)
        .unwrap();
    db.receive_chat(
        input(&a, "source", "Moonbell means invented-cobalt-tide."),
        &NOW,
    )
    .unwrap();
    crate::store::fixture::claim(
        &mut db,
        "source",
        &NOW,
        "Moonbell",
        "invented-cobalt-tide",
        crate::meaning::Link::Independent,
    );
    db.receive_chat(input(&a, "command", "/help"), &NOW)
        .unwrap();
    let command = db
        .claim_plugin_command(&a, "command", "test", "one", None, &NOW)
        .unwrap()
        .unwrap();
    for (id, mode) in [
        ("before", Active),
        ("blocked", ReceiveOnly),
        ("new", Active),
    ] {
        if id != "before" {
            db.grant_chat_scope(
                Grant {
                    scope: a.clone(),
                    can_send: mode == Active,
                },
                &NOW,
            )
            .unwrap();
        }
        db.receive_chat(input(&b, id, "What does Moonbell mean?"), &NOW)
            .unwrap();
        db.decide(id, &NOW, &mut Shared(mode == Active)).unwrap();
    }
    let snap = db.snapshot().unwrap();
    assert_eq!(snap.source_access(&a).unwrap().version, 2);
    assert_eq!(snap.source_access(&b).unwrap().version, 1);
    assert!(snap.queued_reply("new") && !snap.queued_reply("before") && !snap.needs_plan("source"));
    assert!(!snap.initiative_authorized(&a));
    assert!(matches!(
        db.authorize_initiative(&who, life, 1, &a, true, &NOW),
        Err(StoreError::Stale)
    ));
    assert!(matches!(
        db.commit_plugin_command(command, "late".into(), Default::default(), &NOW),
        Err(StoreError::Stale)
    ));
    db.export_life_archive().unwrap().info().unwrap();
}

#[test]
fn a_second_connection_can_revoke_and_restore_during_planning() {
    struct Interleaved(Ledger, LifeId);
    impl Model for Interleaved {
        fn plan(&mut self, c: &Context) -> std::result::Result<crate::DecisionPlan, String> {
            Ok(crate::store::fixture::plan(self.decide(c)?))
        }
        fn hook_generation(&self) -> Option<&str> {
            Some("synthetic")
        }
        fn decide(&mut self, input: &Context) -> std::result::Result<Choice, String> {
            for (version, mode) in [(0, Disabled), (1, Active)] {
                self.0
                    .set_source_access(&owner(), self.1, version, &input.question.scope, mode, &NOW)
                    .unwrap();
            }
            Ok(Choice::Reply("stale".into()))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, life) = start(&path);
    db.receive_chat(input(&room("a"), "question", "Hello"), &NOW)
        .unwrap();
    let mut model = Interleaved(Ledger::open(&path).unwrap(), life);
    assert!(matches!(
        db.decide("question", &NOW, &mut model),
        Err(StoreError::Stale)
    ));
    let snap = db.snapshot().unwrap();
    assert_eq!(snap.source_access(&room("a")).unwrap().version, 2);
    assert!(!snap.needs_plan("question") && !snap.queued_reply("question"));
}

#[test]
fn room_cleanup_fences_old_sources_and_keeps_other_topics_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let (mut db, life) = start(&path);
    let (who, scope, other) = (owner(), room("a"), room("b"));
    db.register_source(&who, life, &other, ReceiveOnly, &NOW)
        .unwrap();
    db.set_room_options(
        &who,
        &scope,
        options::Update {
            life,
            source_version: 0,
            version: 0,
            options: options::Options {
                alias: "Retained label".into(),
                pinned: true,
                prompt: "Retained prompt".into(),
                ..Default::default()
            },
        },
        &NOW,
    )
    .unwrap();
    db.authorize_initiative(&who, life, 0, &scope, true, &NOW)
        .unwrap();
    db.receive_chat(input(&scope, "first", "erased-violet-orbit"), &NOW)
        .unwrap();
    fixture::learn(&mut db, "first", &NOW, crate::LearnedKind::Jargon, "violet");
    let mut image = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(1, 1)
        .write_to(&mut image, image::ImageFormat::Png)
        .unwrap();
    let mut picture = input(&scope, "second", "erased-attachment");
    picture.attachment = Some(image.into_inner());
    picture.platform_fingerprint = Some("a".repeat(64));
    let event = picture.id.clone();
    db.receive_chat(picture, &NOW).unwrap();
    db.receive_chat(input(&scope, "recalled", "erased-recall"), &NOW)
        .unwrap();
    db.recall_chat(
        Event {
            id: "recall".into(),
            version: 1,
            scope: scope.clone(),
            speaker: "visitor".into(),
            platform_time: None,
            text: "Synthetic recall".into(),
            kind: EventKind::Withdraw {
                question: "recalled".into(),
            },
        },
        &NOW,
    )
    .unwrap();
    let cp = db.checkpoint().unwrap();
    let preview = db.preview_room_cleanup(&who, &scope, &NOW).unwrap();
    assert_eq!(
        (
            preview.messages,
            preview.observations,
            preview.learned,
            preview.media
        ),
        (2, 4, 1, 1)
    );
    assert!(!serde_json::to_string(&preview).unwrap().contains("erased-"));
    let mut mismatch = preview.clone();
    mismatch.scope = other.clone();
    assert!(db.clean_room(&who, &mismatch, false, &NOW).is_err());
    let mut changed_login = owner();
    changed_login.login = "another-session".into();
    assert!(
        db.clean_room(&changed_login, &preview, false, &NOW)
            .is_err()
    );
    db.receive_chat(input(&scope, "later", "erased-after-preview"), &NOW)
        .unwrap();
    assert!(matches!(
        db.clean_room(&who, &preview, false, &NOW),
        Err(StoreError::Stale)
    ));
    let preview = db.preview_room_cleanup(&who, &scope, &NOW).unwrap();
    db.receive_chat(input(&other, "retained", "unrelated item"), &NOW)
        .unwrap();
    let head = db.head_revision().unwrap();
    let report = db.clean_room(&who, &preview, false, &NOW).unwrap();
    assert_eq!(report.source_version, 1);
    assert_eq!(report.erasure.removed_media, 1);
    assert_eq!(report.erasure.removed_observations, 5);
    assert_eq!(report.erasure.removed_checkpoints, 1);
    assert!(!report.deleted);
    assert_eq!(db.head_revision().unwrap(), head + 1);
    assert!(
        db.seen_platform_message(&scope, &event, &"a".repeat(64))
            .unwrap()
    );
    assert!(db.load_checkpoint(cp.revision()).unwrap().is_none());
    assert!(
        db.receive_chat_at_version(input(&scope, "old", "stale"), 0, &NOW)
            .is_err()
    );
    assert!(
        db.receive_chat(input(&scope, "first", "redelivery"), &NOW)
            .is_err()
    );
    let state = db.snapshot().unwrap();
    assert!(state.initiative_authorized(&scope));
    assert_eq!(state.room_label(&scope), ("Retained label", true));
    assert_eq!(state.source_access(&scope).unwrap().mode, Active);
    assert!(state.catalog(&scope).is_empty() && state.dialogue(&scope).is_empty());
    assert_eq!(state.dialogue(&other)[0].text, "unrelated item");
    assert!(!serde_json::to_string(&state).unwrap().contains("erased-"));
    assert!(
        !db.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM lm_records WHERE document LIKE '%erased-%')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
    );
    db.receive_chat_at_version(input(&scope, "replacement", "fresh"), 1, &NOW)
        .unwrap();
    let delete = db.preview_room_cleanup(&who, &scope, &NOW).unwrap();
    assert!(db.clean_room(&who, &delete, true, &NOW).unwrap().deleted);
    drop(db);
    let db = Ledger::open(&path).unwrap();
    let state = db.snapshot().unwrap();
    assert!(state.room_deleted(&scope));
    assert_eq!(
        state.source_access(&scope).unwrap(),
        Access {
            mode: Disabled,
            version: 2
        }
    );
    assert_eq!(state.room_label(&scope), ("", false));
    assert!(!state.initiative_authorized(&scope));
    assert!(state.dialogue(&scope).is_empty());
    assert_eq!(state.dialogue(&other).len(), 1);
    let restored = dir.path().join("restored");
    Ledger::restore_life_archive(&restored, &db.export_life_archive().unwrap()).unwrap();
    let mut copy = Ledger::open(&restored).unwrap();
    assert!(copy.snapshot().unwrap().room_deleted(&scope));
    assert!(
        copy.register_source(&who, life, &scope, Active, &NOW)
            .is_err()
    );
    assert!(
        copy.set_source_access(&who, life, 1, &scope, Active, &NOW)
            .is_err()
    );
    copy.set_source_access(&who, life, 2, &scope, ReceiveOnly, &NOW)
        .unwrap();
    assert!(!copy.snapshot().unwrap().room_deleted(&scope));
    assert!(!copy.snapshot().unwrap().initiative_authorized(&scope));
    assert!(
        copy.receive_chat(input(&scope, "first", "redelivery"), &NOW)
            .is_err()
    );
}

#[test]
fn room_cleanup_works_when_disabled_and_never_rediscovered_by_qq() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life) = start(&dir.path().join("life"));
    let who = owner();
    let scope = Scope {
        platform: "onebot".into(),
        account: "42".into(),
        conversation: "77".into(),
        audience: Audience::Group,
        topic: None,
    };
    let grant = db.register_qq_inbox(life, &scope, &NOW).unwrap();
    db.receive_chat_at_version(input(&scope, "quiet", "local only"), grant.version, &NOW)
        .unwrap();
    let view = db.preview_room_cleanup(&who, &scope, &NOW).unwrap();
    let first = db.clean_room(&who, &view, false, &NOW).unwrap();
    assert_eq!(first.source_version, 2);
    assert_eq!(
        db.snapshot().unwrap().source_access(&scope).unwrap().mode,
        ReceiveOnly
    );
    db.receive_chat(input(&scope, "later", "second"), &NOW)
        .unwrap();
    db.set_source_access(&who, life, 2, &scope, Disabled, &NOW)
        .unwrap();
    let view = db.preview_room_cleanup(&who, &scope, &NOW).unwrap();
    db.clean_room(&who, &view, true, &NOW).unwrap();
    assert_eq!(
        db.register_qq_inbox(life, &scope, &NOW).unwrap().mode,
        Disabled
    );
    let state = db.snapshot().unwrap();
    assert!(state.room_deleted(&scope));
    assert_eq!(state.source_access(&scope).unwrap().version, 4);
    assert!(state.dialogue(&scope).is_empty());
}

#[test]
fn room_cleanup_rolls_back_whole_batch_and_keeps_same_key_in_another_scope() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, life) = start(&dir.path().join("life"));
    let who = owner();
    let first = room("a");
    let other = room("b");
    db.register_source(&who, life, &other, Active, &NOW)
        .unwrap();
    for (scope, id, replaces) in [
        (&first, "first", None),
        (&other, "independent", None),
        (&first, "corrected", Some("first")),
    ] {
        db.observe(
            Event {
                id: id.into(),
                version: 1,
                scope: scope.clone(),
                speaker: "member".into(),
                platform_time: Some(50),
                text: id.into(),
                kind: EventKind::Statement {
                    key: "color".into(),
                    replaces: replaces.map(String::from),
                    source: crate::SourceKind::SelfReport,
                },
            },
            &NOW,
        )
        .unwrap();
    }
    let before = db.checkpoint().unwrap();
    let preview = db.preview_room_cleanup(&who, &first, &NOW).unwrap();
    db.connection
        .execute_batch(
            "CREATE TEMP TRIGGER interrupt AFTER DELETE ON ledger_rows WHEN OLD.kind='fact'
       BEGIN SELECT RAISE(ABORT,'synthetic interruption'); END;",
        )
        .unwrap();
    assert!(db.clean_room(&who, &preview, true, &NOW).is_err());
    assert_eq!(db.snapshot().unwrap(), before);
    assert_eq!(db.load_checkpoint(before.revision).unwrap(), Some(before));
    db.connection
        .execute_batch("DROP TRIGGER interrupt")
        .unwrap();
    db.clean_room(&who, &preview, true, &NOW).unwrap();
    let state = db.snapshot().unwrap();
    assert!(state.memory().current(&first, "color").is_none());
    assert_eq!(
        state.memory().current(&other, "color").unwrap().event,
        "independent"
    );
}
