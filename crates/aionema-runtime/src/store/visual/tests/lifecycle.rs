use super::super::rebuild::GrantSpec;
use super::*;
use crate::{Choice, Context, store::fixture};

fn grant() -> GrantSpec {
    GrantSpec {
        generation: KEY.into(),
        image_generation: Some(IMAGE_KEY.into()),
        semantic: true,
        daily_limit: 20,
    }
}

fn unavailable(db: &Ledger, scope: &Scope, id: &str) {
    assert!(db.lookup_picture(KEY, scope, id).unwrap().is_none());
    assert!(db.list_pictures(KEY, scope, "").unwrap().is_empty());
    assert!(db.similar_pictures(KEY, scope, id).unwrap().is_empty());
    assert!(!db.has_visual_index(KEY, scope).unwrap());
    assert_eq!(
        db.rebuild_preview(&grant(), scope, 10, &NOW)
            .unwrap()
            .eligible,
        0
    );
}

#[test]
fn own_preparation_is_hidden_from_other_turns_until_the_decision_commits() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let scope = room("alpha");
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    prepare_picture(&mut db, &scope, "draft", "summit");
    let draft = db
        .planning_picture(KEY, &scope, "draft", &NOW)
        .unwrap()
        .unwrap();
    assert_eq!(
        db.recall_pictures(KEY, &scope, "draft", None)
            .unwrap()
            .len(),
        1
    );
    let basis = crate::VisualBasis {
        generation: KEY.into(),
        image_generation: None,
        sources: vec![draft.evidence()],
    };
    assert!(
        db.claim_visual(KEY, &scope, "draft", "embed", 20, &NOW)
            .unwrap()
    );
    db.record_embedding(KEY, &scope, "draft", &[1., 0.], &NOW)
        .unwrap();
    unavailable(&db, &scope, "draft");
    db.receive_chat(input(&scope, "other", "summit", false, Some("draft")), &NOW)
        .unwrap();
    let state = db.snapshot().unwrap();
    assert!(turn_basis_valid(&db.connection, &state, &scope, &basis, "draft").unwrap());
    assert!(!turn_basis_valid(&db.connection, &state, &scope, &basis, "other").unwrap());
    assert!(!basis_valid(&db.connection, &state, &scope, &basis).unwrap());
    assert!(
        db.recall_pictures(KEY, &scope, "other", Some(&[1., 0.]))
            .unwrap()
            .is_empty()
    );
    assert!(
        !db.claim_visual(KEY, &scope, "other", "query", 20, &NOW)
            .unwrap()
    );
    db.decide("draft", &NOW, &mut Planner(basis.clone()))
        .unwrap();
    let state = db.snapshot().unwrap();
    assert!(state.queued_reply("draft"));
    assert!(basis_valid(&db.connection, &state, &scope, &basis).unwrap());
    assert_eq!(
        db.recall_pictures(KEY, &scope, "other", None)
            .unwrap()
            .len(),
        1
    );
    db.transition(Lifecycle::Suspended, &NOW).unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    assert!(db.lookup_picture(KEY, &scope, "draft").unwrap().is_some());
}

struct Broken;
impl Model for Broken {
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Err("fixture stopped".into())
    }
}

fn check_retired(db: &Ledger, scope: &Scope, id: &str, at: &Timestamp) {
    let state = db.snapshot().unwrap();
    let source = state.event(id).unwrap();
    assert_eq!(source.text, "original");
    let EventKind::Message {
        media: Some(media), ..
    } = &source.kind
    else {
        panic!()
    };
    assert!(db.chat_media(scope, &media.digest).unwrap().is_some());
    for table in [
        "visual_origins",
        "visual_sources",
        "visual_calls",
        "image_embeddings",
        "visual_queue",
    ] {
        let n: i64 = db
            .connection
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE event=?1"),
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    assert_eq!(db.visual_stats(KEY, at).unwrap().today, 3);
    assert_eq!(
        db.rebuild_preview(&grant(), scope, 10, at)
            .unwrap()
            .eligible,
        0
    );
    assert!(db.lookup_picture(KEY, scope, id).unwrap().is_none());
    assert!(!db.eligible_visual(KEY, scope, id, at).unwrap());
}

#[test]
fn terminal_nondecisions_drop_every_derivative_and_keep_raw_media_and_usage() {
    for reason in ["skip", "provider", "cancel", "expired", "budget", "tool"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life.db");
        let mut db = start(&path);
        let scope = room("alpha");
        if reason == "budget" {
            db.configure_attention(
                attention::Policy::EveryBatch,
                attention::Limits {
                    retained_bytes: 100_000,
                    conversation_bytes: 80_000,
                    checkpoint_bytes: 200_000,
                    hot_bytes: 8192,
                    turn_tokens: 1,
                    online_tokens_per_day: 100,
                    calls_per_group_per_day: 5,
                    unaddressed_replies_per_group_per_day: 5,
                    background_jobs_per_day: 2,
                    background_tokens_per_day: 100,
                    batch_ms: 0,
                    window_ms: 1_000,
                },
                &NOW,
            )
            .unwrap();
        }
        db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
        prepare_picture(&mut db, &scope, reason, "original");
        image_embedding(&mut db, &scope, reason, &[1., 0.]);
        assert!(
            db.claim_visual(KEY, &scope, reason, "embed", 20, &NOW)
                .unwrap()
        );
        let at = if reason == "expired" {
            Timestamp(180_051)
        } else {
            NOW
        };
        match reason {
            "skip" => db.skip_chat_decision(&scope, reason, &at).unwrap(),
            "provider" => assert!(db.decide(reason, &at, &mut Broken).is_err()),
            "cancel" => {
                db.transition(Lifecycle::Suspended, &at).unwrap();
                db.transition(Lifecycle::Active, &at).unwrap();
            }
            "expired" => {
                assert!(!db.eligible_visual(KEY, &scope, reason, &at).unwrap());
                db.decide(reason, &at, &mut Broken).unwrap();
            }
            "tool" => {
                let mut invalid = fixture::plan(Choice::Silence);
                invalid.model = Some(meter());
                invalid.tool = Some(crate::ToolRequest::invalid());
                db.decide(reason, &at, &mut fixture::Planner(invalid, None))
                    .unwrap();
                assert!(
                    db.snapshot()
                        .unwrap()
                        .trace()
                        .iter()
                        .any(|r| r.event == reason
                            && matches!(
                                r.stage,
                                Stage::ToolCall {
                                    status: crate::ToolStatus::Invalid,
                                    ..
                                }
                            ))
                );
            }
            "budget" => {
                let mut m = fixture::Planner(fixture::plan(Choice::Silence), None);
                db.decide(reason, &at, &mut m).unwrap();
                assert!(
                    db.snapshot()
                        .unwrap()
                        .trace()
                        .iter()
                        .any(|r| r.event == reason && matches!(r.stage, Stage::Budget(_)))
                );
            }
            _ => unreachable!(),
        }
        assert!(
            db.record_embedding(KEY, &scope, reason, &[1., 0.], &at)
                .is_err()
        );
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        check_retired(&db, &scope, reason, &at);
        db.receive_chat(input(&scope, "next", "same bytes", true, None), &at)
            .unwrap();
        assert!(!db.reuse_picture(KEY, &scope, "next", &at).unwrap());
        assert_eq!(
            db.recall_pictures(KEY, &scope, "next", None).unwrap().len(),
            0
        );
    }
}

#[test]
fn startup_sweep_preserves_live_preparation_and_accepted_native_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    color_picture(&mut db, &sc, "accepted", "confirmed", 7, None);
    prepare_picture(&mut db, &sc, "temporary", "original");
    assert!(
        db.claim_visual(KEY, &sc, "temporary", "embed", 20, &NOW)
            .unwrap()
    );
    let mut peer = Ledger::open(&path).unwrap();
    peer.retire_expired_visual(&NOW).unwrap();
    assert!(
        db.planning_picture(KEY, &sc, "temporary", &NOW)
            .unwrap()
            .is_some()
    );
    let after = Timestamp(180_051);
    peer.retire_expired_visual(&after).unwrap();
    assert!(
        db.record_embedding(KEY, &sc, "temporary", &[1., 0.], &after)
            .is_err()
    );
    assert_eq!(db.visual_stats(KEY, &after).unwrap().today, 3);
    assert_eq!(
        db.rebuild_preview(&grant(), &sc, 10, &after)
            .unwrap()
            .eligible,
        1
    );
    let visible = db.list_pictures(KEY, &sc, "").unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].event, "accepted");
    // A native ledger predating the review flag must still have the actual decision.
    let mut snapshot = db.snapshot().unwrap();
    for row in &mut snapshot.subject.trace {
        row.reviewed = false;
        row.observation_offset_minutes = None;
    }
    let old = Sources::new(&snapshot.subject);
    assert!(old.valid(snapshot.event("accepted").unwrap()));
    assert!(!old.valid(snapshot.event("temporary").unwrap()));
}

#[test]
fn receive_only_never_arms_visual_processing_after_regrant() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let scope = room("alpha");
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    db.grant_chat_scope(
        Grant {
            scope: scope.clone(),
            can_send: false,
        },
        &NOW,
    )
    .unwrap();
    db.receive_chat(input(&scope, "readonly", "raw", true, None), &NOW)
        .unwrap();
    db.grant_chat_scope(
        Grant {
            scope: scope.clone(),
            can_send: true,
        },
        &NOW,
    )
    .unwrap();
    unavailable(&db, &scope, "readonly");
    assert!(db.snapshot().unwrap().event("readonly").is_some());
    assert!(
        !db.claim_visual(KEY, &scope, "readonly", "describe", 20, &NOW)
            .unwrap()
    );
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, 0);
}
