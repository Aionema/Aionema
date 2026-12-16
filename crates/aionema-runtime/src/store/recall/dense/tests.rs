use super::*;
use crate::{EVENT_VERSION, Event, Gate, store::Timestamp};
use aionema_life::{Audience, BirthProfile};
use std::path::Path;

const NOW: Timestamp = Timestamp(100);

fn room(direct: bool) -> Scope {
    Scope {
        platform: "console".into(),
        account: "lab".into(),
        conversation: "same".into(),
        topic: None,
        audience: if direct {
            Audience::Direct
        } else {
            Audience::Group
        },
    }
}

fn start(path: &Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Vega".into(),
            source: "synthetic text embeddings".into(),
            grants: [true, false]
                .into_iter()
                .map(|direct| aionema_life::Grant {
                    scope: room(direct),
                    can_send: true,
                })
                .collect(),
        },
        &NOW,
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    crate::store::recall::tests::bind_planner(&mut db, &room(false), 100);
    db
}

fn observe(db: &mut Ledger, id: &str, text: &str, direct: bool) {
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: id.into(),
            scope: room(direct),
            speaker: "alice".into(),
            platform_time: Some(1),
            text: text.into(),
            kind: EventKind::Message {
                interaction: None,
                reply_to: None,
                display: "Alice".into(),
                addressed: true,
                deadline: 9999,
                media: None,
            },
        },
        &NOW,
    )
    .unwrap();
}

fn planned(db: &mut Ledger, id: &str, text: &str, direct: bool) {
    observe(db, id, text, direct);
    crate::store::recall::tests::assess(db, id, 100, vec![], Some(Default::default()));
}

fn binding() -> Binding {
    Binding {
        service: "fixture-service-1".into(),
        model: "synthetic-vectors".into(),
        dimensions: 2,
    }
}

fn status(db: &Ledger) -> Status {
    db.dense_status(&room(false), Some(&binding()), &NOW)
        .unwrap()
}

fn change(db: &mut Ledger, action: Action) -> Status {
    db.dense_control(
        &room(false),
        Some(&binding()),
        &status(db).token,
        action,
        &NOW,
    )
    .unwrap()
}

#[test]
fn historical_snapshot_is_explicit_staged_and_reverified_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    let scope = room(false);
    planned(&mut db, "old-a", "The amber arch", false);
    planned(&mut db, "old-b", "The blue arch", false);
    observe(&mut db, "other", "Private amber arch", true);
    observe(&mut db, "secret", "A third arch", false);
    crate::store::recall::tests::assess(
        &mut db,
        "secret",
        100,
        vec![],
        Some(crate::meaning::Meaning {
            privacy: crate::meaning::Privacy::Hold,
            ..Default::default()
        }),
    );
    assert!(!status(&db).enabled);
    assert!(
        db.claim_dense(&scope, &binding(), Work::Recent, &NOW)
            .unwrap()
            .is_none()
    );
    change(&mut db, Action::Enable { daily_limit: 10 });
    assert!(
        db.claim_dense(&scope, &binding(), Work::Recent, &NOW)
            .unwrap()
            .is_none()
    );
    assert!(
        db.claim_dense(&room(true), &binding(), Work::Question("other"), &NOW)
            .unwrap()
            .is_none()
    );
    let preview = change(&mut db, Action::Preview { limit: 10 })
        .preview
        .unwrap();
    assert_eq!(preview.count, 2);
    assert_eq!(status(&db).used, 0);
    let stale = Action::Start {
        limit: 10,
        receipt: "stale".into(),
    };
    assert!(
        db.dense_control(&scope, Some(&binding()), &status(&db).token, stale, &NOW)
            .is_err()
    );
    let active = change(
        &mut db,
        Action::Start {
            limit: 10,
            receipt: preview.receipt,
        },
    );
    let first = db
        .claim_dense(&scope, &binding(), Work::Manual(&active.token), &NOW)
        .unwrap()
        .unwrap();
    assert_eq!(first.text(), "The blue arch");
    db.finish_dense(first, &binding(), Some(vec![0., 1.]), &NOW)
        .unwrap();
    assert_eq!((status(&db).staged, status(&db).indexed), (1, 0));
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    let second = db
        .claim_dense(&scope, &binding(), Work::Manual(&active.token), &NOW)
        .unwrap()
        .unwrap();
    assert_eq!(second.text(), "The amber arch");
    db.finish_dense(second, &binding(), Some(vec![1., 0.]), &NOW)
        .unwrap();
    let live = status(&db);
    assert_eq!(
        (live.indexed, live.historical, live.epoch, live.used),
        (2, 0, 2, 2)
    );
    observe(&mut db, "question", "Where is that arch?", false);
    let input = db
        .claim_dense(&scope, &binding(), Work::Question("question"), &NOW)
        .unwrap()
        .unwrap();
    assert_eq!(input.text(), "Where is that arch?");
    let query = db
        .finish_dense(input, &binding(), Some(vec![1., 0.]), &NOW)
        .unwrap()
        .unwrap();
    let part = partition(&db.snapshot().unwrap(), &scope);
    let records = db.memory_records(&scope).unwrap();
    let visible = records
        .iter()
        .filter(|r| r.body == "The blue arch")
        .map(|r| r.key.clone())
        .collect();
    let results = search(&db.connection, &part, &query, &visible, 1).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].score, 0.);
    assert!(
        db.claim_dense(&scope, &binding(), Work::Question("question"), &NOW)
            .unwrap()
            .is_none()
    );
    let all = records.iter().map(|r| r.key.clone()).collect();
    db.connection
        .execute("UPDATE lm_dense_chunks SET data=x'00'", [])
        .unwrap();
    assert_eq!(
        search(&db.connection, &part, &query, &all, 1).unwrap()[0].score,
        1.
    );
    change(&mut db, Action::Repair);
    assert!(!current(&db.connection, &part, &query).unwrap());
    change(&mut db, Action::Revoke);
    assert_eq!(status(&db).indexed, 0);
    assert_eq!(status(&db).used, 3);
}

#[test]
fn incremental_jobs_are_metered_and_cannot_commit_after_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("test.db"));
    let scope = room(false);
    let off = status(&db);
    change(&mut db, Action::Enable { daily_limit: 2 });
    planned(&mut db, "input", "Receipt accepted", false);
    let claim = db
        .claim_dense(&scope, &binding(), Work::Recent, &NOW)
        .unwrap()
        .unwrap();
    assert_eq!(claim.text(), "Receipt accepted");
    db.finish_dense(claim, &binding(), Some(vec![f32::NAN, 0.]), &NOW)
        .unwrap();
    assert!(status(&db).failed);
    assert!(
        db.claim_dense(&scope, &binding(), Work::Recent, &NOW)
            .is_err()
    );
    change(&mut db, Action::Resume);
    let claim = db
        .claim_dense(&scope, &binding(), Work::Recent, &NOW)
        .unwrap()
        .unwrap();
    db.retain_dense_binding(None).unwrap();
    assert!(
        db.finish_dense(claim, &binding(), Some(vec![1., 0.]), &NOW)
            .is_err()
    );
    assert!(!status(&db).enabled);
    assert!(
        db.dense_control(
            &scope,
            Some(&binding()),
            &off.token,
            Action::Enable { daily_limit: 2 },
            &NOW
        )
        .is_err()
    );
    change(&mut db, Action::Enable { daily_limit: 2 });
    planned(&mut db, "late", "Another receipt", false);
    assert!(
        db.claim_dense(&scope, &binding(), Work::Recent, &NOW)
            .unwrap()
            .is_none()
    );
    assert_eq!(status(&db).used, 2);
}

#[test]
fn pauses_and_evidence_erasure_retire_pending_or_persisted_derivatives() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("test.db"));
    let scope = room(false);
    change(&mut db, Action::Enable { daily_limit: 10 });
    planned(&mut db, "input", "Amber note", false);
    let claim = db
        .claim_dense(&scope, &binding(), Work::Recent, &NOW)
        .unwrap()
        .unwrap();
    change(&mut db, Action::Pause);
    planned(&mut db, "not-included", "A message during the pause", false);
    assert!(
        db.finish_dense(claim, &binding(), Some(vec![1., 0.]), &NOW)
            .is_err()
    );
    change(&mut db, Action::Resume);
    let claim = db
        .claim_dense(&scope, &binding(), Work::Recent, &NOW)
        .unwrap()
        .unwrap();
    db.finish_dense(claim, &binding(), Some(vec![1., 0.]), &NOW)
        .unwrap();
    assert_eq!(status(&db).indexed, 1);
    assert!(
        db.claim_dense(&scope, &binding(), Work::Recent, &NOW)
            .unwrap()
            .is_none()
    );
    assert!(
        db.claim_dense(&scope, &binding(), Work::Question("not-included"), &NOW)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        change(&mut db, Action::Preview { limit: 5 })
            .preview
            .unwrap()
            .count,
        1
    );
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &scope, "input", &NOW).unwrap();
    assert_eq!(status(&db).indexed, 0);
    assert_eq!(
        db.connection
            .query_row("SELECT count(*) FROM lm_dense_chunks", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    clear(&db.connection).unwrap();
    assert!(!status(&db).enabled);
}

#[test]
fn losing_a_staged_source_cancels_the_batch_and_rejects_a_late_response() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("test.db"));
    let scope = room(false);
    planned(&mut db, "older", "Meeting under the south arch", false);
    planned(&mut db, "newer", "A different arch", false);
    change(&mut db, Action::Enable { daily_limit: 10 });
    let receipt = change(&mut db, Action::Preview { limit: 2 })
        .preview
        .unwrap()
        .receipt;
    let active = change(&mut db, Action::Start { limit: 2, receipt });
    let first = db
        .claim_dense(&scope, &binding(), Work::Manual(&active.token), &NOW)
        .unwrap()
        .unwrap();
    db.finish_dense(first, &binding(), Some(vec![0., 1.]), &NOW)
        .unwrap();
    let last = db
        .claim_dense(&scope, &binding(), Work::Manual(&active.token), &NOW)
        .unwrap()
        .unwrap();
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &scope, "newer", &NOW).unwrap();
    assert!(
        db.finish_dense(last, &binding(), Some(vec![1., 0.]), &NOW)
            .is_err()
    );
    let after = status(&db);
    assert_eq!((after.indexed, after.historical, after.used), (0, 0, 2));
}

#[test]
fn room_cleanup_removes_indexes_and_rejects_late_vectors_for_only_that_audience() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let scope = room(false);
    let other = room(true);
    let who = editor::EditorIdentity {
        operator: "synthetic".into(),
        login: "daily".into(),
        expected_branch: None,
    };
    change(&mut db, Action::Enable { daily_limit: 10 });
    planned(&mut db, "group", "A synthetic bluebell", false);
    let claim = db
        .claim_dense(&scope, &binding(), Work::Recent, &NOW)
        .unwrap()
        .unwrap();
    db.finish_dense(claim, &binding(), Some(vec![0., 1.]), &NOW)
        .unwrap();
    assert_eq!(status(&db).indexed, 1);
    planned(&mut db, "pending", "Another synthetic bluebell", false);
    let pending = db
        .claim_dense(&scope, &binding(), Work::Recent, &NOW)
        .unwrap()
        .unwrap();
    planned(&mut db, "direct", "A synthetic reed", true);
    for sc in [&scope, &other] {
        let q = crate::store::recall::Browse {
            q: "synthetic".into(),
            ..Default::default()
        };
        db.browse_memory(sc, &q, false, &NOW).unwrap();
    }
    let count = |db: &Ledger, scope: &Scope, table: &str| {
        let part = serde_json::to_string(&partition(&db.snapshot().unwrap(), scope)).unwrap();
        db.connection
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE partition=?1"),
                [part],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert!(count(&db, &scope, "lm_fts_records") > 0);
    assert!(count(&db, &other, "lm_fts_records") > 0);
    let preview = db.preview_room_cleanup(&who, &scope, &NOW).unwrap();
    db.clean_room(&who, &preview, false, &NOW).unwrap();
    assert!(!status(&db).enabled);
    assert!(
        db.finish_dense(pending, &binding(), Some(vec![1., 0.]), &NOW)
            .is_err()
    );
    for table in [
        "lm_records",
        "lm_edges",
        "lm_fts_records",
        "lm_index_jobs",
        "lm_reads",
        "lm_lifecycle",
    ] {
        assert_eq!(count(&db, &scope, table), 0, "leaked records in {table}");
    }
    // Erasing an earlier observation changes the remaining trace ordinals.
    // The operator query drains any reindex jobs for its own partition.
    let other_view = db
        .browse_memory(
            &other,
            &crate::store::recall::Browse {
                q: "synthetic".into(),
                ..Default::default()
            },
            false,
            &NOW,
        )
        .unwrap();
    let rendered = other_view.to_string();
    assert!(rendered.contains("reed"), "{rendered}");
    assert!(!rendered.contains("bluebell"));
    assert!(count(&db, &other, "lm_fts_records") > 0);
    assert!(count(&db, &other, "lm_records") > 0);
    assert_eq!(
        db.snapshot().unwrap().dialogue(&other)[0].text,
        "A synthetic reed"
    );
}
