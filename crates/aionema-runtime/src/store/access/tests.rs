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
