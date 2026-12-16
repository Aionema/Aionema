use super::*;
use crate::store::Timestamp;
use crate::{EVENT_VERSION, Event, EventKind};
use aionema_life::{Audience, BirthProfile, Grant};
use serde_json::Value;

const NOW: Timestamp = Timestamp(50);

fn room(direct: bool) -> Scope {
    Scope {
        platform: "console".into(),
        account: "lab".into(),
        conversation: "lab".into(),
        topic: None,
        audience: if direct {
            Audience::Direct
        } else {
            Audience::Group
        },
    }
}

fn start() -> (tempfile::TempDir, Ledger) {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Ledger::create(
        dir.path().join("life.db"),
        BirthProfile {
            name: "Vega".into(),
            source: "synthetic capacity fixtures".into(),
            grants: [true, false]
                .into_iter()
                .map(|direct| Grant {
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
    (dir, db)
}

fn observe(db: &mut Ledger, id: &str, text: &str, direct: bool) {
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: id.into(),
            scope: room(direct),
            speaker: "alice".into(),
            platform_time: None,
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

fn metrics(db: &Ledger) -> Value {
    db.browse_memory(&room(false), &Browse::default(), false, &NOW)
        .unwrap()["index"]["capacity"]
        .clone()
}

fn restore(db: &mut Ledger) {
    let state = db.snapshot().unwrap();
    let head = state.revision();
    db.rebuild_room_memory(&room(false), state.birth().life_id, head)
        .unwrap();
    assert_eq!(db.head_revision().unwrap(), head);
}

#[test]
fn scoped_counts_and_missing_shared_postings_recover_from_authorized_rows() {
    let (_dir, mut db) = start();
    observe(&mut db, "a", "Copper telescope", false);
    observe(&mut db, "b", "Glass window", false);
    observe(&mut db, "private", "Private telescope", true);
    let p = partition(&db.snapshot().unwrap(), &room(false));
    assert_eq!(storage::warm(&db.connection, &p, 1), 1);
    assert_eq!(metrics(&db)["fts"]["rows"], 1);
    fill(&db.connection, &p);
    let healthy = metrics(&db);
    assert_eq!(healthy["records"]["rows"], 2);
    assert_eq!(healthy["fts"]["rows"], 2);
    assert_eq!(healthy["issues"], serde_json::json!({}));
    assert!(healthy["fts"]["bytes"].as_i64().unwrap() > 0);
    db.connection.execute("DROP TABLE lm_fts", []).unwrap();
    observe(&mut db, "c", "Golden telescope", false);
    assert_eq!(storage::warm(&db.connection, &p, 128), 0);
    assert_eq!(metrics(&db)["issues"]["fts"], "missing");
    assert!(
        db.memory_catalog(&room(false), "telescope", false, 10)
            .unwrap()
            .is_empty()
    );
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &room(false), "a", &NOW).unwrap();
    restore(&mut db);
    assert_eq!(
        db.memory_catalog(&room(false), "telescope", false, 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db.memory_catalog(&room(true), "telescope", false, 10)
            .unwrap()
            .len(),
        1
    );
    assert!(db.snapshot().unwrap().event("a").is_none());
    assert_eq!(metrics(&db)["issues"], serde_json::json!({}));
}

#[test]
fn corrupt_terms_and_graph_metadata_do_not_displace_or_block_an_observation() {
    let (_dir, mut db) = start();
    observe(&mut db, "a", "Copper telescope", false);
    let p = partition(&db.snapshot().unwrap(), &room(false));
    fill(&db.connection, &p);
    db.connection
        .execute("UPDATE lm_fts SET terms='wforged'", [])
        .unwrap();
    assert!(
        db.memory_catalog(&room(false), "forged", false, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(metrics(&db)["issues"]["fts"], "corrupt");
    assert!(
        db.connection
            .execute("UPDATE lm_edges SET payload='{}'", [])
            .unwrap()
            > 0
    );
    assert_eq!(metrics(&db)["issues"]["graph"], "corrupt");
    let keys = db
        .memory_records(&room(false))
        .unwrap()
        .into_iter()
        .map(|d| d.key)
        .collect();
    assert!(graph(&db.connection, &p, &keys).is_none());
    observe(&mut db, "b", "Golden telescope", false);
    restore(&mut db);
    assert_eq!(
        db.memory_catalog(&room(false), "telescope", false, 10)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(metrics(&db)["issues"], serde_json::json!({}));
}

#[test]
fn malformed_projection_version_can_be_replaced_without_losing_source_or_later_events() {
    let (_dir, mut db) = start();
    observe(&mut db, "a", "Copper telescope", false);
    db.connection
        .execute_batch(
            "PRAGMA foreign_keys=OFF;
        UPDATE lm_records SET version='not-a-number'; PRAGMA foreign_keys=ON;",
        )
        .unwrap();
    observe(&mut db, "b", "Golden telescope", false);
    assert_eq!(metrics(&db)["issues"]["records"], "version");
    assert!(db.snapshot().unwrap().event("a").is_some());
    restore(&mut db);
    let rows = db
        .memory_catalog(&room(false), "telescope", false, 10)
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(metrics(&db)["issues"], serde_json::json!({}));
    assert_eq!(
        db.connection
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
        0
    );
}

#[test]
fn cold_repair_keeps_the_grant_and_meter_without_replaying_text() {
    let (_dir, mut db) = start();
    let scope = room(false);
    let b = dense::Binding {
        service: "synthetic".into(),
        model: "test".into(),
        dimensions: 2,
    };
    let status = |db: &Ledger| db.dense_status(&scope, Some(&b), &NOW).unwrap();
    db.dense_control(
        &scope,
        Some(&b),
        &status(&db).token,
        dense::Action::Enable { daily_limit: 7 },
        &NOW,
    )
    .unwrap();
    crate::store::fixture::bind(&mut db, &scope, &NOW);
    observe(&mut db, "v", "Copper telescope", false);
    crate::store::fixture::decide(
        &mut db,
        "v",
        &NOW,
        crate::store::fixture::plan(crate::Choice::Silence),
    );
    let job = db
        .claim_dense(&scope, &b, dense::Work::Recent, &NOW)
        .unwrap()
        .unwrap();
    db.finish_dense(job, &b, Some(vec![1., 0.]), &NOW).unwrap();
    assert_eq!(metrics(&db)["vectors"]["bytes"], 8);
    db.connection
        .execute("UPDATE lm_dense_chunks SET data=x'00'", [])
        .unwrap();
    assert!(metrics(&db)["issues"]["dense"].is_string());
    restore(&mut db);
    assert_eq!(metrics(&db)["issues"], serde_json::json!({}));
    assert_eq!((status(&db).indexed, status(&db).used), (1, 1));
    db.connection
        .execute("UPDATE lm_dense_rows SET vector=x'00'", [])
        .unwrap();
    assert!(metrics(&db)["issues"]["dense"].is_string());
    restore(&mut db);
    assert_eq!(status(&db).indexed, 0);
    assert!(
        db.claim_dense(&scope, &b, dense::Work::Recent, &NOW)
            .unwrap()
            .is_none()
    );
    let life = db.snapshot().unwrap().birth().life_id;
    db.rebuild_memory_index(life).unwrap();
    assert!(status(&db).enabled);
    assert_eq!((status(&db).daily_limit, status(&db).used), (7, 1));
}

#[test]
fn broken_dimensions_cannot_block_explicit_revoke_and_fresh_consent() {
    let (_dir, mut db) = start();
    let scope = room(false);
    let b = dense::Binding {
        service: "synthetic".into(),
        model: "test".into(),
        dimensions: 2,
    };
    let status = |db: &Ledger| db.dense_status(&scope, Some(&b), &NOW).unwrap();
    db.dense_control(
        &scope,
        Some(&b),
        &status(&db).token,
        dense::Action::Enable { daily_limit: 7 },
        &NOW,
    )
    .unwrap();
    db.connection
        .execute("UPDATE lm_dense_grants SET dimensions=-1", [])
        .unwrap();
    observe(&mut db, "v", "A new turn", false);
    assert!(status(&db).failed);
    assert!(
        db.claim_dense(&scope, &b, dense::Work::Recent, &NOW)
            .is_err()
    );
    db.dense_control(
        &scope,
        Some(&b),
        &status(&db).token,
        dense::Action::Revoke,
        &NOW,
    )
    .unwrap();
    assert!(!status(&db).enabled);
    db.dense_control(
        &scope,
        Some(&b),
        &status(&db).token,
        dense::Action::Enable { daily_limit: 7 },
        &NOW,
    )
    .unwrap();
    assert!(
        db.claim_dense(&scope, &b, dense::Work::Recent, &NOW)
            .unwrap()
            .is_none()
    );
}

#[test]
fn missing_graph_table_does_not_prevent_later_erasure() {
    let (_dir, mut db) = start();
    observe(&mut db, "event", "Starlight", false);
    db.connection.execute("DROP TABLE lm_edges", []).unwrap();
    observe(&mut db, "next", "Moonlight", false);
    assert!(metrics(&db)["issues"]["graph"].is_string());
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &room(false), "event", &NOW)
        .unwrap();
    restore(&mut db);
    assert!(db.snapshot().unwrap().event("event").is_none());
    assert_eq!(
        db.memory_catalog(&room(false), "Moonlight", false, 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(metrics(&db)["issues"], serde_json::json!({}));
}

#[test]
fn foreground_batch_obeys_the_parent_transaction() {
    let (_dir, mut db) = start();
    observe(&mut db, "source", "An amber lens", false);
    let p = partition(&db.snapshot().unwrap(), &room(false));
    let tx = db.connection.transaction().unwrap();
    assert_eq!(storage::warm(&tx, &p, 1), 1);
    tx.rollback().unwrap();
    assert_eq!(storage::warm(&db.connection, &p, 1), 1);
    assert_eq!(storage::warm(&db.connection, &p, 1), 0);
}
