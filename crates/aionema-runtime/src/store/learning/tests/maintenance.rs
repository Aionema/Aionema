use super::*;
use crate::{EventKind, Receipt, Sender};
use editor::Edit;

fn live(db: &mut Ledger, scope: &Scope) -> EditorIdentity {
    let mut who = operator();
    let status = db.enable_maintenance(&who, scope, 1_000, &NOW).unwrap();
    assert_eq!(status.mode, "maintenance");
    who.expected_branch = Some(status.branch);
    who
}

fn no_copy(db: &Ledger) {
    let copies: i64 = db
        .connection
        .query_row(
            "SELECT (SELECT count(*) FROM checkpoints)+(SELECT count(*) FROM research_sessions)
        +(SELECT count(*) FROM research_branches)+(SELECT count(*) FROM catalog_bindings)
        +(SELECT count(*) FROM research_edits)+(SELECT count(*) FROM research_media)
        +(SELECT count(*) FROM scope_repairs)+(SELECT count(*) FROM visual_branch_sources)
        +(SELECT count(*) FROM visual_drafts)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(copies, 0);
}

fn update_to(item: &crate::Learned, value: &str) -> Edit {
    Edit {
        expected_version: item.version,
        label: item.label.clone(),
        detail: value.to_owned(),
        reason: "verified correction".into(),
        image: None,
    }
}

#[test]
fn maintenance_edits_all_five_categories_without_creating_a_checkpoint_or_branch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let sc = room(Audience::Group);
    let private = room(Audience::Direct);
    let before = db.snapshot().unwrap();
    let who = live(&mut db, &sc);
    assert_eq!(before, db.snapshot().unwrap());
    assert!(db.editor_catalog(&who, &sc, &NOW).unwrap().is_empty());
    assert!(
        db.enable_editor(&operator(), &sc, "experiment", 500, &NOW)
            .is_err()
    );
    no_copy(&db);
    // New messages and daily controls stay available during live maintenance.
    for (id, text, proposal) in [
        (
            "j",
            "Skyglass means violet tide.",
            excerpt(Kind::Jargon, "Skyglass", "Skyglass means violet tide."),
        ),
        (
            "e",
            "My catchphrase is moonstep",
            hint(Kind::Expression, "moonstep"),
        ),
        ("p", "I like trails", attribute("trails")),
        ("m", "I will bring the map", hint(Kind::Memory, "the map")),
    ] {
        chat(&mut db, &sc, id, text, None);
        propose(&mut db, id, vec![proposal]);
    }
    chat(&mut db, &sc, "s", "comet", Some(picture()));
    let media = sticker(&db, "s");
    propose(&mut db, "s", vec![media]);
    chat(
        &mut db,
        &private,
        "elsewhere",
        "Skyglass means blue waves.",
        None,
    );
    propose(
        &mut db,
        "elsewhere",
        vec![Hint {
            detail: "blue waves".into(),
            ..hint(Kind::Jargon, "Skyglass")
        }],
    );
    let old = db.editor_catalog(&operator(), &sc, &NOW).unwrap();
    assert_eq!(old.len(), 5);
    let mut digest = String::new();
    let mut sticker_audit = String::new();
    for item in &old {
        let mut edit = update_to(item, "updated value");
        if item.kind == Kind::Sticker {
            let mut bytes = Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(2, 2)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            edit.image = Some(bytes.into_inner());
        }
        let rev = db
            .edit_catalog(&who, &sc, &item.id, edit.clone(), &NOW)
            .unwrap();
        assert_eq!(rev.item.version, item.version + 1);
        assert!(matches!(
            db.edit_catalog(&who, &sc, &item.id, edit, &NOW),
            Err(StoreError::Stale)
        ));
        let detail = db.editor_detail(&who, &sc, &item.id, &NOW).unwrap();
        assert_eq!(detail["edits"][0]["reason"], "verified correction");
        assert_eq!(detail["edits"][0]["operator"], "owner");
        assert_eq!(detail["versions"].as_array().unwrap().len(), 2);
        if let Some(media) = rev.item.media {
            sticker_audit = rev.item.evidence.last().unwrap().clone();
            digest = media.digest;
            assert_ne!(digest, item.media.as_ref().unwrap().digest);
            assert!(
                db.edit_media(&operator(), &sc, &digest, &NOW)
                    .unwrap()
                    .is_some()
            );
        }
    }
    no_copy(&db);
    let archive = db.export_life_archive().unwrap();
    archive.info().unwrap();
    assert!(
        !serde_json::to_string(&archive)
            .unwrap()
            .contains(who.expected_branch.as_ref().unwrap())
    );
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert!(
        db.snapshot()
            .unwrap()
            .catalog(&sc)
            .iter()
            .all(|v| v.detail == "updated value")
    );
    assert_eq!(
        db.snapshot().unwrap().catalog(&private)[0].detail,
        "blue waves"
    );
    assert!(db.chat_media(&sc, &digest).unwrap().is_some());
    db.disable_editor(&who, Some(&sc)).unwrap();
    db.recall_chat(
        Event {
            version: crate::EVENT_VERSION,
            id: "recall".into(),
            scope: sc.clone(),
            speaker: "guest".into(),
            text: "withdraw".into(),
            platform_time: None,
            kind: EventKind::Withdraw {
                question: "s".into(),
            },
        },
        &NOW,
    )
    .unwrap();
    assert!(db.chat_media(&sc, &digest).unwrap().is_none());
    assert_eq!(db.snapshot().unwrap().catalog(&sc).len(), 4);
    let life = before.birth().life_id;
    db.erase_evidence(life, &sc, "s", &NOW).unwrap();
    assert!(db.snapshot().unwrap().event(&sticker_audit).is_none());
    db.erase_evidence(life, &sc, "m", &NOW).unwrap();
    assert_eq!(db.snapshot().unwrap().catalog(&sc).len(), 3);
    no_copy(&db);
}

#[test]
fn maintenance_checks_the_exact_login_scope_source_grant_and_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let sc = room(Audience::Group);
    let private = room(Audience::Direct);
    chat(&mut db, &sc, "word", "Skyglass means violet tide.", None);
    propose(
        &mut db,
        "word",
        vec![excerpt(
            Kind::Jargon,
            "Skyglass",
            "Skyglass means violet tide.",
        )],
    );
    let who = live(&mut db, &sc);
    let item = db.editor_catalog(&who, &sc, &NOW).unwrap().remove(0);
    for forged in [
        operator(),
        EditorIdentity {
            login: "other".into(),
            ..who.clone()
        },
        EditorIdentity {
            operator: "other".into(),
            ..who.clone()
        },
        EditorIdentity {
            expected_branch: Some("maintenance/stale".into()),
            ..who.clone()
        },
    ] {
        assert!(
            db.edit_catalog(&forged, &sc, &item.id, update_to(&item, "wrong"), &NOW)
                .is_err()
        );
    }
    assert!(db.editor_catalog(&who, &private, &NOW).is_err());
    assert!(db.preview_editor_input(&who, &sc, "sample", &NOW).is_err());
    assert!(db.prepare_repair(&who, &sc, &item.id, &NOW).is_err());
    db.grant_chat_scope(
        Grant {
            scope: sc.clone(),
            can_send: false,
        },
        &NOW,
    )
    .unwrap();
    db.grant_chat_scope(
        Grant {
            scope: sc.clone(),
            can_send: true,
        },
        &NOW,
    )
    .unwrap();
    assert!(db.editor_catalog(&who, &sc, &NOW).is_err());
    let fresh = live(&mut db, &sc);
    assert_ne!(who.expected_branch, fresh.expected_branch);
    assert!(db.disable_editor(&who, Some(&sc)).is_err());
    assert_eq!(
        db.editor_catalog(&fresh, &sc, &NOW).unwrap(),
        [item.clone()]
    );
    assert!(
        db.edit_catalog(
            &fresh,
            &sc,
            &item.id,
            update_to(&item, "late"),
            &Timestamp(1_000)
        )
        .is_err()
    );
    assert!(db.editor_catalog(&fresh, &sc, &NOW).is_err());
    assert_eq!(db.snapshot().unwrap().catalog(&sc), [item]);
    no_copy(&db);
}

struct Local;
impl Sender for Local {
    fn send(&mut self, _: &crate::Action) -> Receipt {
        Receipt::Delivered("synthetic".into())
    }
}

#[test]
fn maintenance_replaces_daily_recall_and_retires_dependent_refs_and_stale_deliveries() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let sc = room(Audience::Group);
    chat(&mut db, &sc, "word", "Skyglass means violet tide.", None);
    propose(
        &mut db,
        "word",
        vec![excerpt(
            Kind::Jargon,
            "Skyglass",
            "Skyglass means violet tide.",
        )],
    );
    let item = db.snapshot().unwrap().catalog(&sc).remove(0);
    db.queue_reflection(
        &sc,
        reflection::Spec {
            id: "extract".into(),
            kind: reflection::Kind::Consolidation,
            objects: vec![item.id.clone()],
            topic: "Skyglass".into(),
            max_passages: 1,
            expires_at: 100,
        },
        &NOW,
    )
    .unwrap();
    db.run_reflection(
        &sc,
        "extract",
        &NOW,
        &mut reflection_rules::RuleReflector::Prioritized,
    )
    .unwrap();
    assert!(
        !db.snapshot()
            .unwrap()
            .consolidated(&sc, "Skyglass")
            .is_empty()
    );
    let lease = db.acquire(500, &NOW).unwrap();
    for id in ["previous", "pending"] {
        chat(&mut db, &sc, id, "What does Skyglass mean?", None);
        plan(&mut db, id, |ctx| {
            assert!(
                ctx.chat
                    .as_ref()
                    .unwrap()
                    .learned
                    .iter()
                    .any(|v| v.id == item.id)
            );
            decision(Choice::Reply("old answer".into()), vec![])
        })
        .unwrap();
        if id == "previous" {
            assert!(matches!(
                db.dispatch(id, &lease, &NOW, &mut Local).unwrap(),
                Some(DeliveryStatus::Delivered(_))
            ));
        }
    }
    let old = crate::LineRef {
        event: "previous".into(),
        from_subject: true,
    };
    assert!(db.snapshot().unwrap().can_receive_quote(&sc, &old));
    let who = live(&mut db, &sc);
    let new = db
        .edit_catalog(&who, &sc, &item.id, update_to(&item, "silver light"), &NOW)
        .unwrap();
    let after = db.snapshot().unwrap();
    assert!(after.consolidated(&sc, "Skyglass").is_empty());
    assert!(!after.can_receive_quote(&sc, &old));
    assert_eq!(
        db.dispatch("pending", &lease, &NOW, &mut Local).unwrap(),
        Some(DeliveryStatus::Suppressed)
    );
    chat(&mut db, &sc, "fresh", "What does Skyglass mean?", None);
    plan(&mut db, "fresh", |ctx| {
        let chat = ctx.chat.as_ref().unwrap();
        assert!(chat.learned.contains(&new.item));
        assert!(!chat.history.iter().any(|line| line.text == "old answer"));
        decision(Choice::Silence, vec![])
    })
    .unwrap();
    db.revoke_research_operator(&who.operator).unwrap();
    assert!(db.editor_catalog(&who, &sc, &NOW).is_err());
    let next = live(&mut db, &sc);
    db.disable_editor(&next, None).unwrap();
    assert!(db.editor_detail(&next, &sc, &item.id, &NOW).is_err());
}

#[test]
fn maintenance_native_fact_keeps_auditable_versions_and_invalidates_frozen_experiments() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let sc = room(Audience::Group);
    db.observe(
        Event {
            version: crate::EVENT_VERSION,
            id: "fact-original".into(),
            scope: sc.clone(),
            speaker: "guest".into(),
            text: "red".into(),
            platform_time: Some(10),
            kind: EventKind::Statement {
                key: "chart".into(),
                replaces: None,
                source: crate::SourceKind::SelfReport,
            },
        },
        &NOW,
    )
    .unwrap();
    let who = live(&mut db, &sc);
    let other = EditorIdentity {
        login: "other".into(),
        ..operator()
    };
    db.enable_editor(&other, &sc, "explicit", 800, &NOW)
        .unwrap();
    let item = db.editor_catalog(&who, &sc, &NOW).unwrap().remove(0);
    assert_eq!(item.id, "fact:chart");
    let mut wrong = update_to(&item, "blue");
    wrong.label = "new key".into();
    assert!(db.edit_catalog(&who, &sc, &item.id, wrong, &NOW).is_err());
    db.edit_catalog(&who, &sc, &item.id, update_to(&item, "blue"), &NOW)
        .unwrap();
    assert!(db.editor_status(&other, &sc, &NOW).unwrap().is_none());
    let snap = db.snapshot().unwrap();
    let fact = snap.memory().current(&sc, "chart").unwrap();
    assert_eq!(fact.value, "blue");
    assert_eq!(fact.speaker, "guest");
    assert_eq!(fact.version, 2);
    assert_eq!(
        db.editor_detail(&who, &sc, &item.id, &NOW).unwrap()["edits"][0]["reason"],
        "verified correction"
    );
    db.erase_evidence(snap.birth().life_id, &sc, "fact-original", &NOW)
        .unwrap();
    assert!(db.snapshot().unwrap().catalog(&sc).is_empty());
    assert!(db.editor_detail(&who, &sc, &item.id, &NOW).is_err());
}
