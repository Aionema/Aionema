use super::*;
use crate::{EventKind, SourceKind};
use aionema_life::{Audience, Grant, Scope};
mod planner_upgrade;

fn scope() -> Scope {
    Scope {
        platform: "console".into(),
        account: "fixture".into(),
        conversation: "one".into(),
        audience: Audience::Direct,
        topic: None,
    }
}

fn start(path: &Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "ledger-rows-v1".into(),
            grants: vec![Grant {
                scope: scope(),
                can_send: true,
            }],
        },
        &Timestamp(1),
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    db
}

fn assertion(id: &str, key: &str, replaces: Option<&str>) -> Event {
    Event {
        version: 1,
        id: id.into(),
        scope: scope(),
        speaker: "alice".into(),
        platform_time: Some(3),
        text: format!("synthetic {id} \"trace\":[]"),
        kind: EventKind::Statement {
            key: key.into(),
            replaces: replaces.map(String::from),
            source: SourceKind::SelfReport,
        },
    }
}

fn observe(db: &mut Ledger, event: Event) {
    assert!(db.observe(event, &Timestamp(5)).unwrap());
    let state = db.snapshot().unwrap();
    let anchor: String = db
        .connection
        .query_row(
            "SELECT state_hash FROM native_history WHERE revision=?1",
            [state.revision],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(anchor, archive::digest(&state).unwrap());
}

fn populate(db: &mut Ledger) {
    observe(db, assertion("z-old", "color", None));
    observe(db, assertion("kept", "other", None));
    observe(db, assertion("a-new", "color", Some("z-old")));
    observe(
        db,
        Event {
            kind: EventKind::Message {
                interaction: None,
                reply_to: None,
                display: "Alice".into(),
                addressed: false,
                deadline: 100,
                media: None,
            },
            text: "Skyglass means violet tide.".into(),
            ..assertion("word", "", None)
        },
    );
}

fn schema(path: &Path) -> i64 {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

// Build a v25 file with the exact native DDL, rather than relabelling a newer schema.
fn legacy_copy(source: &Ledger, path: &Path) {
    let snapshot = source.snapshot().unwrap();
    let mut db = Connection::open(path).unwrap();
    db.execute(
        "ATTACH DATABASE ?1 AS original",
        [source.connection.path().unwrap()],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    Ledger::initialize_legacy_schema(&tx).unwrap();
    tx.execute(
        "INSERT INTO main.life(singleton,snapshot,wall_floor) SELECT 1,?1,wall_floor FROM original.life",
        [serde_json::to_string(&snapshot).unwrap()],
    ).unwrap();
    tx.execute_batch(
        "INSERT INTO main.journal SELECT * FROM original.journal;
         INSERT INTO main.native_history SELECT * FROM original.native_history;
         INSERT INTO main.checkpoints SELECT * FROM original.checkpoints;
         INSERT INTO main.erased_sources SELECT * FROM original.erased_sources;
         INSERT INTO main.archive_restore_point SELECT * FROM original.archive_restore_point;",
    )
    .unwrap();
    tx.commit().unwrap();
}

#[test]
fn append_does_not_replace_old_history_and_preserves_receipt_order() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("life");
    let mut db = start(&path);
    crate::store::fixture::bind(&mut db, &scope(), &Timestamp(2));
    db.connection
        .execute_batch(
            "CREATE TEMP TRIGGER reject_update BEFORE UPDATE ON ledger_rows
             BEGIN SELECT RAISE(ABORT,'history rewritten'); END;
         CREATE TEMP TRIGGER reject_delete BEFORE DELETE ON ledger_rows
             BEGIN SELECT RAISE(ABORT,'history deleted'); END;",
        )
        .unwrap();
    populate(&mut db);
    observe(&mut db, assertion("☄\"\\", "escaped", None));
    assert!(
        db.snapshot()
            .unwrap()
            .subject
            .library
            .versions()
            .next()
            .is_none()
    );
    // Committing a planner assessment may update its own observation stamp
    // but never replace the original event, fact, or prior receipt.
    db.connection.execute_batch("DROP TRIGGER reject_update;
        CREATE TEMP TRIGGER protect_original BEFORE UPDATE ON ledger_rows
        WHEN OLD.kind<>'trace' OR OLD.source<>'word' BEGIN SELECT RAISE(ABORT,'history rewritten'); END;").unwrap();
    crate::store::fixture::learn(
        &mut db,
        "word",
        &Timestamp(5),
        crate::LearnedKind::Jargon,
        "Skyglass",
    );
    let state = db.checkpoint().unwrap();
    assert!(state.subject.library.versions().next().is_some());
    let header: String = db
        .connection
        .query_row("SELECT snapshot FROM life", [], |r| r.get(0))
        .unwrap();
    assert!(Ledger::decode(&header).is_err());
    let compact = serde_json::from_str::<Stored<Snapshot>>(&header)
        .unwrap()
        .snapshot;
    assert!(compact.subject.events.is_empty());
    assert!(compact.trace().is_empty());
    assert!(compact.subject.memory.versions().next().is_none());
    assert!(compact.subject.library.versions().next().is_none());
    assert_eq!(
        state.memory().current(&scope(), "color").unwrap().version,
        2
    );
    let order: String = db
        .connection
        .query_row(
            "SELECT group_concat(source,',') FROM
         (SELECT source FROM ledger_rows WHERE kind='event' ORDER BY position)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(order, "z-old,kept,a-new,word,☄\"\\");
    drop(db);
    let again = Ledger::open(&path).unwrap();
    assert_eq!(again.snapshot().unwrap(), state);
    assert_eq!(again.load_checkpoint(state.revision).unwrap(), Some(state));
}

#[test]
fn v25_preflight_is_read_only_and_an_upgrade_is_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    let mut db = start(&temp.path().join("source"));
    populate(&mut db);
    let state = db.checkpoint().unwrap();
    legacy_copy(&db, &old);
    let before = std::fs::read(&old).unwrap();
    let read = Ledger::open_read_only(&old).unwrap();
    assert_eq!(read.snapshot().unwrap(), state);
    let archive = read.export_life_archive().unwrap();
    drop(read);
    assert_eq!(schema(&old), LEGACY);
    assert_eq!(std::fs::read(&old).unwrap(), before);
    for _ in 0..2 {
        let upgraded = Ledger::open(&old).unwrap();
        assert_eq!(upgraded.snapshot().unwrap(), state);
        assert_eq!(upgraded.journal().unwrap(), db.journal().unwrap());
        assert_eq!(
            upgraded.load_checkpoint(state.revision).unwrap().as_ref(),
            Some(&state)
        );
        assert_eq!(upgraded.export_life_archive().unwrap(), archive);
        assert_eq!(schema(&old), SCHEMA_VERSION);
    }
    let copy = temp.path().join("copy");
    Ledger::restore_life_archive(&copy, &archive).unwrap();
    let restored = Ledger::open(&copy).unwrap();
    let portable = temp.path().join("portable-v25");
    legacy_copy(&restored, &portable);
    assert_eq!(
        Ledger::open(&portable).unwrap().snapshot().unwrap(),
        restored.snapshot().unwrap()
    );
}

#[test]
fn damaged_legacy_anchor_never_changes_the_original() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    let mut db = start(&temp.path().join("source"));
    populate(&mut db);
    legacy_copy(&db, &old);
    Connection::open(&old).unwrap().execute(
        "UPDATE native_history SET state_hash='damaged' WHERE revision=(SELECT max(revision) FROM journal)", [],
    ).unwrap();
    let before = std::fs::read(&old).unwrap();
    assert!(Ledger::open_read_only(&old).is_err());
    assert!(Ledger::open(&old).is_err());
    assert_eq!(schema(&old), LEGACY);
    assert_eq!(std::fs::read(&old).unwrap(), before);
}

#[test]
fn failed_erase_rolls_back_rows_and_checkpoints_then_retires_the_entire_lineage() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("life");
    let mut db = start(&path);
    populate(&mut db);
    let before = db.checkpoint().unwrap();
    let life = before.birth().life_id;
    let kept = |db: &Ledger| -> i64 {
        db.connection
            .query_row(
                "SELECT position FROM ledger_rows WHERE kind='fact' AND source='kept'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let slot = kept(&db);
    db.connection
        .execute_batch(
            "CREATE TEMP TRIGGER interrupt AFTER DELETE ON ledger_rows WHEN OLD.kind='fact'
             BEGIN SELECT RAISE(ABORT,'synthetic interruption'); END;",
        )
        .unwrap();
    assert!(
        db.erase_evidence(life, &scope(), "a-new", &Timestamp(6))
            .is_err()
    );
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(db.snapshot().unwrap(), before);
    assert_eq!(
        db.load_checkpoint(before.revision).unwrap().as_ref(),
        Some(&before)
    );
    let report = db
        .erase_evidence(life, &scope(), "a-new", &Timestamp(6))
        .unwrap();
    assert_eq!(report.removed_observations, 2);
    assert_eq!(report.removed_checkpoints, 1);
    assert_eq!(kept(&db), slot);
    let after = Ledger::open_read_only(&path).unwrap().snapshot().unwrap();
    assert!(after.memory().current(&scope(), "color").is_none());
    assert!(db.load_checkpoint(before.revision).unwrap().is_none());
    assert!(
        db.observe(assertion("z-old", "color", None), &Timestamp(7))
            .is_err()
    );
    let leaked: i64 = db.connection.query_row(
        "SELECT count(*) FROM ledger_rows WHERE payload LIKE '%z-old%' OR payload LIKE '%a-new%'", [], |r| r.get(0),
    ).unwrap();
    assert_eq!(leaked, 0);
}

#[test]
fn a_reader_sees_one_revision_and_missing_history_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("life");
    let mut db = start(&path);
    let reader = Ledger::open_read_only(&path).unwrap();
    let tx = reader.connection.unchecked_transaction().unwrap();
    let pinned = Ledger::read(&tx).unwrap();
    observe(&mut db, assertion("one", "color", None));
    assert_eq!(Ledger::read(&tx).unwrap(), pinned);
    tx.commit().unwrap();
    let current = reader.snapshot().unwrap();
    assert!(current.event("one").is_some());
    db.connection
        .execute("DELETE FROM ledger_rows WHERE kind='trace'", [])
        .unwrap();
    assert!(reader.snapshot().is_err());
    assert!(db.export_life_archive().is_err());
    assert!(
        db.observe(assertion("two", "other", None), &Timestamp(6))
            .is_err()
    );
    assert_eq!(db.head_revision().unwrap(), current.revision);
}

#[test]
fn legacy_restore_point_can_advance_without_leaving_obsolete_rows() {
    let temp = tempfile::tempdir().unwrap();
    let mut source = start(&temp.path().join("source"));
    populate(&mut source);
    let first = source.export_life_archive().unwrap();
    let work = temp.path().join("work");
    Ledger::restore_life_archive(&work, &first).unwrap();
    let old = temp.path().join("old");
    legacy_copy(&Ledger::open(&work).unwrap(), &old);
    let life = source.snapshot().unwrap().birth().life_id;
    source
        .erase_evidence(life, &scope(), "z-old", &Timestamp(6))
        .unwrap();
    let next = source.export_life_archive().unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&old, &next).unwrap(),
        life_archive::RestoreStatus::Advanced
    );
    let db = Ledger::open(&old).unwrap();
    let after = db.snapshot().unwrap();
    assert!(after.event("z-old").is_none());
    assert!(after.event("a-new").is_none());
    assert!(after.event("kept").is_some());
    assert_eq!(
        Ledger::restore_life_archive(&old, &first).unwrap(),
        life_archive::RestoreStatus::KeptLocal
    );
}

#[test]
fn refresh_of_semantic_projections_keeps_unplanned_sources_raw_and_preserves_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("projection");
    let mut db = start(&path);
    populate(&mut db);
    let at = Timestamp(5);
    let current = db.snapshot().unwrap();
    assert!(current.subject.meaning("word").is_none());
    let head = db.journal().unwrap().len();
    db.connection
        .execute_batch(
            "PRAGMA user_version=35;
        INSERT INTO lm_fts(terms) VALUES('obsolete_pseudo_intent');
        INSERT INTO lm_fts_records VALUES(987654321,'obsolete','orphan','1',x'01',1);",
        )
        .unwrap();
    drop(db);
    let db = Ledger::open(&path).unwrap();
    assert_eq!(schema(&path), SCHEMA_VERSION);
    assert_eq!(db.journal().unwrap().len(), head);
    assert_eq!(db.snapshot().unwrap(), current);
    assert_eq!(
        db.connection
            .query_row(
                "SELECT count(*) FROM lm_fts_records WHERE partition='obsolete'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert!(
        db.connection
            .query_row("SELECT count(*) FROM lm_records", [], |r| r
                .get::<_, i64>(0))
            .unwrap()
            > 0
    );
    assert!(
        db.snapshot()
            .unwrap()
            .subject
            .library
            .versions()
            .next()
            .is_none()
    );
    assert!(db.snapshot().unwrap().event("word").is_some());
    assert!(db.snapshot().unwrap().committed_at() <= at.0);
}
