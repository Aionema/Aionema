use super::*;
use crate::store::visual::tests::{
    IMAGE_KEY, KEY, NOW, assess, color_picture, correct, describe, image_embedding, input, picture,
    room, start,
};
use aionema_life::Grant;

const EVENT: &str = "native/image:1";

fn open(db: &mut Ledger, login: &str) -> EditorIdentity {
    let mut who = EditorIdentity {
        operator: format!("operator-{login}"),
        login: login.into(),
        expected_branch: None,
    };
    let grant = db
        .enable_editor(&who, &room("alpha"), "synthetic corrections", 100_000, &NOW)
        .unwrap();
    who.expected_branch = Some(grant.branch);
    who
}

fn corrected(ocr: &str) -> Picture {
    Picture {
        description: "An amber sign".into(),
        ocr: ocr.into(),
        category: "photo".into(),
        tags: vec!["station".into()],
        uncertain: vec!["illegible detail".into()],
    }
}

fn save(db: &mut Ledger, who: &EditorIdentity, version: u64, ocr: &str) -> Detail {
    db.edit_picture(
        who,
        &room("alpha"),
        EVENT,
        version,
        corrected(ocr),
        "local reason",
        &NOW,
    )
    .unwrap()
}

fn preview(db: &mut Ledger, who: &EditorIdentity, version: u64) -> Preview {
    db.prepare_picture_repair(who, &room("alpha"), EVENT, version, &NOW)
        .unwrap()
}

fn confirm(db: &mut Ledger, who: &EditorIdentity, ticket: &Preview) -> Result<VisualItem> {
    db.apply_picture_repair(
        who,
        &room("alpha"),
        EVENT,
        &ticket.token,
        ticket.life_id,
        &NOW,
    )
}

#[test]
fn picture_only_sessions_freeze_completed_sources_and_search_only_their_own_drafts() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    let operator = EditorIdentity {
        operator: "owner".into(),
        login: "daily".into(),
        expected_branch: None,
    };
    let mut settings = learning::LearningSettings::default();
    settings.sticker.learn = false;
    db.set_learning_settings(&operator, &sc, 0, settings, &NOW)
        .unwrap();
    describe(&mut db, &sc, EVENT, "club outing");
    describe(&mut db, &room("other"), "foreign", "other room");
    db.receive_chat(input(&sc, "pending", "same file", true, None), &NOW)
        .unwrap();
    assert!(db.snapshot().unwrap().catalog(&sc).is_empty());
    let a = open(&mut db, "a");
    assert!(db.reuse_picture(KEY, &sc, "pending", &NOW).unwrap());
    assert!(db.lookup_picture(KEY, &sc, "pending").unwrap().is_none());
    assess(&mut db, "pending", Default::default(), vec![]);
    color_picture(&mut db, &sc, "new", "after checkpoint", 7, None);
    let b = open(&mut db, "b");
    let base = db.snapshot().unwrap();
    assert_eq!(db.editor_pictures(&a, &sc, "", &NOW).unwrap().len(), 1);
    assert_eq!(db.editor_pictures(&b, &sc, "", &NOW).unwrap().len(), 3);
    for id in ["pending", "new", "foreign"] {
        assert!(db.editor_picture(&a, &sc, id, &NOW).is_err());
    }
    for forged in [
        EditorIdentity {
            expected_branch: None,
            ..a.clone()
        },
        EditorIdentity {
            expected_branch: b.expected_branch.clone(),
            ..a.clone()
        },
        EditorIdentity {
            operator: b.operator.clone(),
            ..a.clone()
        },
        EditorIdentity {
            login: b.login.clone(),
            ..a.clone()
        },
    ] {
        assert!(db.editor_picture(&forged, &sc, EVENT, &NOW).is_err());
    }
    assert!(db.editor_picture(&a, &room("other"), EVENT, &NOW).is_err());
    let calls = db.visual_stats(KEY, &NOW).unwrap().today;
    assert!(db.prepare_picture_repair(&a, &sc, EVENT, 1, &NOW).is_err());
    for (p, reason) in [
        (corrected("first"), "   "),
        (corrected("first"), &"字".repeat(171)),
        (
            Picture {
                category: "bad".into(),
                ..picture()
            },
            "wrong category",
        ),
        (picture(), "unchanged"),
    ] {
        assert!(db.edit_picture(&a, &sc, EVENT, 1, p, reason, &NOW).is_err());
    }
    let first = save(&mut db, &a, 1, "first");
    assert_eq!(first.item.version, 2);
    assert_eq!(first.main.version, 1);
    assert_eq!(first.item.caption, "club outing");
    assert_eq!(first.item.digest, first.main.digest);
    assert_eq!(first.item.source_revision, first.main.source_revision);
    assert!(
        db.edit_picture(&a, &sc, EVENT, 1, corrected("stale"), "stale", &NOW)
            .is_err()
    );
    let second = save(&mut db, &a, 2, "南站集合");
    assert_eq!(second.edits.len(), 2);
    assert_eq!(second.edits[1].operator.as_ref(), Some(&a.operator));
    assert_eq!(second.item.version, 3);
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    for query in ["南站", "STATION", "amber", "club outing"] {
        assert_eq!(
            db.editor_pictures(&a, &sc, query, &NOW).unwrap(),
            [second.item.clone()]
        );
    }
    for absent in ["violet", "北坡", "first", "illegible", "local reason"] {
        assert!(
            db.editor_pictures(&a, &sc, absent, &NOW)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        db.editor_picture(&b, &sc, EVENT, &NOW).unwrap().item,
        first.main
    );
    assert!(
        db.editor_pictures(&b, &sc, "南站", &NOW)
            .unwrap()
            .is_empty()
    );
    assert!(db.list_pictures(KEY, &sc, "南站").unwrap().is_empty());
    let (trial, _) = db
        .preview_editor_input(&a, &sc, "what changed?", &NOW)
        .unwrap();
    assert!(trial.memories.is_empty());
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, calls);
    assert_eq!(db.snapshot().unwrap(), base);
}

#[test]
fn confirmation_is_bound_to_login_life_source_draft_revision_and_deadline() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    describe(&mut db, &sc, EVENT, "original");
    let a = open(&mut db, "a");
    let b = open(&mut db, "b");
    save(&mut db, &a, 1, "first");
    save(&mut db, &b, 1, "alternative");
    assert!(db.prepare_picture_repair(&a, &sc, EVENT, 1, &NOW).is_err());
    let p = preview(&mut db, &a, 2);
    assert_eq!(p.expires_at, NOW.0 + 60_000);
    assert!(db.lookup_picture(KEY, &sc, EVENT).unwrap().is_none());
    assert!(db.prepare_picture_repair(&b, &sc, EVENT, 2, &NOW).is_err());
    assert!(confirm(&mut db, &b, &p).is_err());
    assert!(
        db.receive_chat(input(&sc, "locked", "blocked", false, None), &NOW)
            .is_err()
    );
    let wrong = serde_json::from_value(serde_json::json!(Uuid::new_v4())).unwrap();
    assert!(
        db.apply_picture_repair(&a, &sc, EVENT, &p.token, wrong, &NOW)
            .is_err()
    );
    assert!(
        db.apply_picture_repair(&a, &sc, "other", &p.token, p.life_id, &NOW)
            .is_err()
    );
    assert!(
        db.apply_picture_repair(&a, &sc, EVENT, "forged", p.life_id, &NOW)
            .is_err()
    );
    db.cancel_repair(&a, &sc, &p.token).unwrap();
    assert!(confirm(&mut db, &a, &p).is_err());
    let p = preview(&mut db, &a, 2);
    save(&mut db, &a, 2, "new draft");
    assert!(confirm(&mut db, &a, &p).is_err());
    let p = preview(&mut db, &a, 3);
    db.receive_chat(input(&room("other"), "changed", "next", false, None), &NOW)
        .unwrap();
    assert!(confirm(&mut db, &a, &p).is_err());
    let p = preview(&mut db, &a, 3);
    assert!(
        db.apply_picture_repair(
            &a,
            &sc,
            EVENT,
            &p.token,
            p.life_id,
            &Timestamp(p.expires_at)
        )
        .is_err()
    );
    assert!(confirm(&mut db, &a, &p).is_err());
    assert_eq!(
        db.lookup_picture(KEY, &sc, EVENT).unwrap().unwrap(),
        p.before
    );
    assert!(
        db.editor_picture(&a, &sc, EVENT, &Timestamp(100_000))
            .is_err()
    );
}

#[test]
fn repair_publishes_one_version_retires_stale_branches_and_preserves_independent_vectors() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    describe(&mut db, &sc, EVENT, "original");
    image_embedding(&mut db, &sc, EVENT, &[1., 0.]);
    assert!(db.claim_visual(KEY, &sc, EVENT, "embed", 20, &NOW).unwrap());
    db.record_embedding(KEY, &sc, EVENT, &[0., 1.], &NOW)
        .unwrap();
    color_picture(&mut db, &sc, "copy", "independent caption", 0, None);
    let a = open(&mut db, "a");
    let b = open(&mut db, "b");
    save(&mut db, &a, 1, "draft only");
    save(&mut db, &a, 2, "final OCR");
    save(&mut db, &b, 1, "alternative");
    let stats = db.visual_stats(KEY, &NOW).unwrap();
    let p = preview(&mut db, &a, 3);
    assert_eq!(p.after.version, 2);
    assert_eq!(p.before.picture, picture());
    let media = db.chat_media(&sc, &p.before.digest).unwrap().unwrap();
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(confirm(&mut db, &a, &p).unwrap(), p.after);
    assert!(confirm(&mut db, &a, &p).is_err());
    for who in [&a, &b] {
        assert!(db.editor_status(who, &sc, &NOW).unwrap().is_none());
    }
    assert_eq!(
        db.chat_media(&sc, &p.before.digest).unwrap().unwrap(),
        media
    );
    assert_eq!(
        db.lookup_picture(KEY, &sc, EVENT).unwrap().unwrap(),
        p.after
    );
    assert_eq!(
        db.lookup_picture(KEY, &sc, "copy")
            .unwrap()
            .unwrap()
            .picture,
        picture()
    );
    let after = db.visual_stats(KEY, &NOW).unwrap();
    assert_eq!(after.today, stats.today);
    assert_eq!(after.indexed + 1, stats.indexed);
    assert_eq!(after.image_indexed, stats.image_indexed);
    assert!(!db.claim_visual(KEY, &sc, EVENT, "embed", 20, &NOW).unwrap());
    assert_eq!(db.snapshot().unwrap().revision(), p.main_revision + 1);
    let c = open(&mut db, "c");
    let detail = db.editor_picture(&c, &sc, EVENT, &NOW).unwrap();
    assert!(detail.edits.is_empty());
    assert_eq!(detail.history.len(), 2);
    assert_eq!(detail.history[0].operator, None);
    assert_eq!(detail.history[0].picture, picture());
    assert_eq!(detail.history[1].operator.as_ref(), Some(&a.operator));
    assert_eq!(detail.history[1].reason.as_deref(), Some("local reason"));
    assert_eq!(detail.history[1].picture, p.after.picture);
    save(&mut db, &c, 2, "later correction");
    let next = preview(&mut db, &c, 3);
    assert_eq!(confirm(&mut db, &c, &next).unwrap().version, 3);
    let d = open(&mut db, "d");
    assert_eq!(
        db.editor_picture(&d, &sc, EVENT, &NOW)
            .unwrap()
            .history
            .len(),
        3
    );
    let archive = serde_json::to_string(&db.export_life_archive().unwrap()).unwrap();
    for private in [
        "draft only",
        "final OCR",
        "later correction",
        "local reason",
        "operator-a",
    ] {
        assert!(!archive.contains(private));
    }
}

#[test]
fn late_vectors_and_cached_descriptions_cannot_repopulate_the_corrected_observation() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    describe(&mut db, &sc, EVENT, "original");
    assert!(db.claim_visual(KEY, &sc, EVENT, "embed", 20, &NOW).unwrap());
    let a = open(&mut db, "a");
    save(&mut db, &a, 1, "reviewed");
    let p = preview(&mut db, &a, 2);
    confirm(&mut db, &a, &p).unwrap();
    assert!(
        db.record_embedding(KEY, &sc, EVENT, &[1., 0.], &NOW)
            .is_err()
    );
    db.receive_chat(input(&sc, "fresh", "original", true, None), &NOW)
        .unwrap();
    assert!(!db.reuse_picture(KEY, &sc, "fresh", &NOW).unwrap());
    assert!(db.lookup_picture(KEY, &sc, "fresh").unwrap().is_none());
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().indexed, 0);
}

#[test]
fn withdrawal_erasure_corrections_and_revocation_retire_drafts_and_tickets() {
    let sc = room("alpha");
    for action in [
        "recall", "erase", "hold", "correct", "grant", "reset", "logout", "operator", "suspend",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = start(&tmp.path().join("life.db"));
        describe(&mut db, &sc, EVENT, "original");
        let a = open(&mut db, "a");
        save(&mut db, &a, 1, "reviewed");
        let p = preview(&mut db, &a, 2);
        confirm(&mut db, &a, &p).unwrap();
        let b = open(&mut db, "b");
        save(&mut db, &b, 2, "another draft");
        let p = preview(&mut db, &b, 3);
        match action {
            "recall" => {
                db.recall_chat(
                    Event {
                        version: crate::EVENT_VERSION,
                        id: "recall".into(),
                        scope: sc.clone(),
                        speaker: "member".into(),
                        platform_time: None,
                        text: "recalled".into(),
                        kind: EventKind::Withdraw {
                            question: EVENT.into(),
                        },
                    },
                    &NOW,
                )
                .unwrap();
            }
            "erase" => {
                db.erase_evidence(p.life_id, &sc, EVENT, &NOW).unwrap();
            }
            "hold" | "correct" => {
                db.cancel_repair(&b, &sc, &p.token).unwrap();
                let message = if action == "hold" {
                    input(
                        &sc,
                        "hold",
                        &format!("/knowledge hold {EVENT}"),
                        false,
                        None,
                    )
                } else {
                    input(&sc, "correction", "更正：改去南门", false, Some(EVENT))
                };
                db.receive_chat(message, &NOW).unwrap();
                if action == "correct" {
                    correct(&mut db, "correction");
                }
            }
            "grant" => db
                .grant_chat_scope(
                    Grant {
                        scope: sc.clone(),
                        can_send: false,
                    },
                    &NOW,
                )
                .unwrap(),
            "reset" => db.reset_visual(Some("next-generation"), &NOW).unwrap(),
            "logout" => db.disable_editor(&b, None).unwrap(),
            "operator" => db.revoke_research_operator(&b.operator).unwrap(),
            "suspend" => db.transition(Lifecycle::Suspended, &NOW).unwrap(),
            _ => unreachable!(),
        }
        assert!(confirm(&mut db, &b, &p).is_err(), "{action}");
        assert!(db.editor_picture(&b, &sc, EVENT, &NOW).is_err(), "{action}");
        let remaining: (i64, i64, i64, i64) = db
            .connection
            .query_row(
                "SELECT (SELECT count(*) FROM visual_branch_sources),
                    (SELECT count(*) FROM visual_drafts),
                    (SELECT count(*) FROM scope_repairs),
                    (SELECT count(*) FROM visual_history)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        // Closing a login or suspending research only retires the private draft.
        let history = if matches!(action, "logout" | "operator" | "suspend") {
            2
        } else {
            0
        };
        assert_eq!(remaining, (0, 0, 0, history), "{action}");
    }
}

#[test]
fn catalog_and_picture_tickets_share_the_room_lock_and_cannot_be_interchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    crate::store::visual::tests::prepare_picture(&mut db, &sc, EVENT, "original");
    let digest = db
        .planning_picture(KEY, &sc, EVENT, &NOW)
        .unwrap()
        .unwrap()
        .digest;
    assess(
        &mut db,
        EVENT,
        Default::default(),
        vec![crate::Hint {
            kind: crate::LearnedKind::Sticker,
            label: "badge".into(),
            quote: digest,
            detail: "visual badge".into(),
            claim: None,
        }],
    );
    let a = open(&mut db, "a");
    let b = open(&mut db, "b");
    let item = db.editor_catalog(&a, &sc, &NOW).unwrap().pop().unwrap();
    db.edit_catalog(
        &a,
        &sc,
        &item.id,
        editor::Edit {
            expected_version: item.version,
            label: item.label,
            detail: "catalog detail".into(),
            reason: "catalog reason".into(),
            image: None,
        },
        &NOW,
    )
    .unwrap();
    save(&mut db, &a, 1, "operator a");
    save(&mut db, &b, 1, "operator b");
    let catalog = db.prepare_repair(&a, &sc, &item.id, &NOW).unwrap();
    assert!(db.prepare_picture_repair(&b, &sc, EVENT, 2, &NOW).is_err());
    assert!(
        db.apply_picture_repair(&a, &sc, EVENT, &catalog.token, catalog.life_id, &NOW)
            .is_err()
    );
    let p = preview(&mut db, &a, 2);
    assert!(
        db.apply_repair(&a, &sc, &item.id, &p.token, p.life_id, &NOW)
            .is_err()
    );
    assert!(
        db.apply_repair(&a, &sc, &item.id, &catalog.token, catalog.life_id, &NOW)
            .is_err()
    );
    db.cancel_repair(&a, &sc, &p.token).unwrap();
    let catalog = db.prepare_repair(&a, &sc, &item.id, &NOW).unwrap();
    let updated = db
        .apply_repair(&a, &sc, &item.id, &catalog.token, catalog.life_id, &NOW)
        .unwrap();
    assert_eq!(updated.detail, "catalog detail");
    assert_eq!(
        db.lookup_picture(KEY, &sc, EVENT).unwrap().unwrap(),
        p.before
    );
}

#[test]
fn maintenance_picture_writes_are_live_audited_and_retire_old_vectors_and_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    let mut live = EditorIdentity {
        operator: "owner".into(),
        login: "live".into(),
        expected_branch: None,
    };
    let status = db.enable_maintenance(&live, &sc, 5000, &NOW).unwrap();
    live.expected_branch = Some(status.branch);
    describe(&mut db, &sc, EVENT, "original");
    describe(&mut db, &room("other"), "outside", "independent");
    assert_eq!(db.editor_pictures(&live, &sc, "", &NOW).unwrap().len(), 1);
    assert!(db.editor_picture(&live, &sc, "outside", &NOW).is_err());
    assert!(db.claim_visual(KEY, &sc, EVENT, "embed", 20, &NOW).unwrap());
    let corrected = save(&mut db, &live, 1, "reviewed");
    assert_eq!(corrected.item, corrected.main);
    assert_eq!(corrected.history.len(), 2);
    assert_eq!(corrected.history[1].reason.as_deref(), Some("local reason"));
    assert_eq!(corrected.history[1].operator.as_deref(), Some("owner"));
    assert!(corrected.edits.is_empty());
    assert_eq!(
        db.lookup_picture(KEY, &sc, EVENT).unwrap(),
        Some(corrected.item.clone())
    );
    assert_eq!(
        db.editor_pictures(&live, &sc, "reviewed", &NOW)
            .unwrap()
            .len(),
        1
    );
    assert!(
        db.editor_pictures(&live, &sc, "violet", &NOW)
            .unwrap()
            .is_empty()
    );
    assert!(
        db.record_embedding(KEY, &sc, EVENT, &[1., 0.], &NOW)
            .is_err()
    );
    assert!(
        db.edit_picture(&live, &sc, EVENT, 1, picture(), "stale", &NOW)
            .is_err()
    );
    assert!(
        db.prepare_picture_repair(&live, &sc, EVENT, 2, &NOW)
            .is_err()
    );
    let copies:i64=db.connection.query_row(
        "SELECT (SELECT count(*) FROM visual_branch_sources)+(SELECT count(*) FROM visual_drafts)
        +(SELECT count(*) FROM research_branches)+(SELECT count(*) FROM checkpoints)",[],|r|r.get(0)).unwrap();
    assert_eq!(copies, 0);
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(
        db.lookup_picture(KEY, &sc, EVENT).unwrap(),
        Some(corrected.item)
    );
    let branch = open(&mut db, "experiment");
    save(&mut db, &branch, 2, "draft");
    let lock = preview(&mut db, &branch, 3);
    assert!(
        db.edit_picture(&live, &sc, EVENT, 2, picture(), "locked", &NOW)
            .is_err()
    );
    db.cancel_repair(&branch, &sc, &lock.token).unwrap();
    save(&mut db, &live, 2, "published");
    assert!(db.editor_status(&branch, &sc, &NOW).unwrap().is_none());
    db.erase_evidence(lock.life_id, &sc, EVENT, &NOW).unwrap();
    assert!(db.editor_picture(&live, &sc, EVENT, &NOW).is_err());
    assert!(
        db.lookup_picture(KEY, &room("other"), "outside")
            .unwrap()
            .is_some()
    );
    let remaining: i64 = db
        .connection
        .query_row(
            "SELECT count(*) FROM visual_history WHERE event=?1",
            [EVENT],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
}

#[test]
fn maintenance_picture_grants_do_not_cross_visual_resets() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let sc = room("alpha");
    let operator = EditorIdentity {
        operator: "owner".into(),
        login: "live".into(),
        expected_branch: None,
    };
    let mut live = operator.clone();
    live.expected_branch = Some(
        db.enable_maintenance(&operator, &sc, 5000, &NOW)
            .unwrap()
            .branch,
    );
    describe(&mut db, &sc, EVENT, "original");
    assert_eq!(
        db.editor_picture(&live, &sc, EVENT, &NOW)
            .unwrap()
            .item
            .version,
        1
    );
    db.reset_visual(Some("next-generation"), &NOW).unwrap();
    assert!(matches!(
        db.editor_pictures(&live, &sc, "", &NOW),
        Err(StoreError::Stale)
    ));
    assert!(matches!(
        db.edit_picture(&live, &sc, EVENT, 1, corrected("stale"), "stale", &NOW),
        Err(StoreError::Stale)
    ));
    assert!(db.editor_catalog(&live, &sc, &NOW).is_ok());
    db.disable_editor(&live, Some(&sc)).unwrap();
    live.expected_branch = Some(
        db.enable_maintenance(&operator, &sc, 5000, &NOW)
            .unwrap()
            .branch,
    );
    assert!(db.editor_pictures(&live, &sc, "", &NOW).unwrap().is_empty());
}
