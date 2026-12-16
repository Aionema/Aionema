//! Exercise page persistence separately from FP32 validation in daily::checkpoint.
use super::*;
use crate::{EVENT_VERSION, EventKind, ethos::daily::checkpoint::PAGE_BYTES};
use aionema_life::{Audience, Grant};

fn room() -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        conversation: "garden".into(),
        audience: Audience::Group,
        topic: None,
    }
}

fn start(dir: &tempfile::TempDir) -> (Ledger, PersonalitySettings, Vec<PersonalityEvent>) {
    let path = dir.path().join("life");
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "synthetic/cache".into(),
            grants: vec![Grant {
                scope: room(),
                can_send: true,
            }],
        },
        &Timestamp(1),
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    let mut settings = db.snapshot().unwrap().personality(&room()).unwrap();
    settings.version = 2;
    settings.binding_sha256 = Some("a".repeat(64));
    settings.enabled = true;
    let events = (0..6)
        .map(|i| PersonalityEvent {
            scope: room(),
            id: format!("e{i}"),
            text: format!("plant {i}"),
            at: i + 3,
            reply_to_self: false,
        })
        .collect();
    (db, settings, events)
}

fn fixture(n: usize) -> Checkpoint {
    Checkpoint {
        state: vec![3; STATE_LEN],
        pages: (0..n)
            .map(|i| Page::new(i, &vec![i as u8 + 1; PAGE_BYTES]).unwrap())
            .collect(),
    }
}

fn save(
    db: &Ledger,
    settings: &PersonalitySettings,
    events: &[PersonalityEvent],
    cache: &Checkpoint,
) {
    let tx = db.connection.unchecked_transaction().unwrap();
    save_checkpoint(
        &tx,
        settings,
        &events.last().unwrap().id,
        events.len(),
        cache,
    )
    .unwrap();
    tx.commit().unwrap();
}

fn page_count(db: &Ledger) -> i64 {
    db.connection
        .query_row("SELECT count(*) FROM personality_cache_pages", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn append_updates_only_the_tail_and_missing_or_corrupt_pages_never_return_partial_state() {
    let dir = tempfile::tempdir().unwrap();
    let (db, settings, events) = start(&dir);
    let first = fixture(2);
    save(&db, &settings, &events[..4], &first);
    assert_eq!(
        load_prefix(&db.connection, &settings, &events[..5])
            .unwrap()
            .as_deref(),
        Some(&first)
    );
    assert!(
        load_checkpoint(&db.connection, &settings, &events[..5])
            .unwrap()
            .is_none()
    );
    db.connection
        .execute_batch(
            "CREATE TEMP TRIGGER immutable_prefix BEFORE UPDATE ON personality_cache_pages
        WHEN old.page<2 BEGIN SELECT RAISE(ABORT,'rewrote an old page'); END;",
        )
        .unwrap();
    let full = fixture(3);
    save(&db, &settings, &events, &full);
    assert_eq!(page_count(&db), 3);
    let read = || load_checkpoint(&db.connection, &settings, &events).unwrap();
    assert_eq!(read().as_deref(), Some(&full));
    db.connection
        .execute_batch("DROP TRIGGER immutable_prefix")
        .unwrap();
    for sql in [
        "DELETE FROM personality_cache_pages WHERE page=2",
        "DELETE FROM personality_cache_pages WHERE page=1",
        "UPDATE personality_cache_pages SET digest=zeroblob(32) WHERE page=0",
        "UPDATE personality_cache_pages SET payload=zeroblob(length(payload)) WHERE page=1",
        "UPDATE personality_cache_pages SET page=4 WHERE page=1",
        "UPDATE personality_cache SET generation=generation+1",
    ] {
        db.connection.execute(sql, []).unwrap();
        assert!(read().is_none(), "{sql}");
        save(&db, &settings, &events, &full);
        assert_eq!(read().as_deref(), Some(&full));
    }
    // A failed transaction keeps the old manifest and every page.
    let tx = db.connection.unchecked_transaction().unwrap();
    save_checkpoint(&tx, &settings, "e3", 4, &first).unwrap();
    tx.rollback().unwrap();
    assert_eq!(read().as_deref(), Some(&full));
    save(&db, &settings, &events[..4], &first);
    assert_eq!(page_count(&db), 2);
}

#[test]
fn downgrade_of_authority_erasure_and_native_transfer_retain_no_derived_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, settings, events) = start(&dir);
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: "e0".into(),
            scope: room(),
            speaker: "visitor".into(),
            platform_time: None,
            text: "A sample".into(),
            kind: EventKind::Message {
                display: "Synthetic".into(),
                addressed: false,
                deadline: 500,
                media: None,
                reply_to: None,
            },
        },
        &Timestamp(3),
    )
    .unwrap();
    let cold = db.export_life_archive_with_personality().unwrap();
    save(&db, &settings, &events, &fixture(3));
    let warm = db.export_life_archive_with_personality().unwrap();
    assert_eq!(cold, warm);
    let restored = dir.path().join("restored");
    Ledger::restore_life_archive(&restored, &warm).unwrap();
    assert_eq!(page_count(&Ledger::open(&restored).unwrap()), 0);
    db.erase_evidence(settings.life, &room(), "e0", &Timestamp(20))
        .unwrap();
    assert_eq!(page_count(&db), 0);
    save(&db, &settings, &events, &fixture(3));
    db.grant_chat_scope(
        Grant {
            scope: room(),
            can_send: false,
        },
        &Timestamp(21),
    )
    .unwrap();
    assert_eq!(page_count(&db), 0);
}

#[test]
fn opening_v33_creates_the_page_table_without_changing_or_exporting_old_inline_data() {
    let dir = tempfile::tempdir().unwrap();
    let (db, settings, events) = start(&dir);
    let path = dir.path().join("life");
    let baseline = db.snapshot().unwrap();
    let old = b"AE5DAY\0\x03synthetic";
    db.connection
        .execute_batch("DROP TABLE personality_cache_pages; PRAGMA user_version=33;")
        .unwrap();
    db.connection
        .execute(
            "INSERT INTO personality_cache VALUES(?1,?2,?3,'e5',6,?4)",
            params![
                settings.life.to_string(),
                settings.version,
                settings.binding_sha256,
                old.as_slice()
            ],
        )
        .unwrap();
    drop(db);
    let read = Ledger::open_read_only(&path).unwrap();
    assert_eq!(
        load_checkpoint(&read.connection, &settings, &events)
            .unwrap()
            .unwrap()
            .state,
        old
    );
    drop(read);
    let db = Ledger::open(&path).unwrap();
    assert_eq!(db.snapshot().unwrap(), baseline);
    assert_eq!(page_count(&db), 0);
    assert_eq!(
        load_checkpoint(&db.connection, &settings, &events)
            .unwrap()
            .unwrap()
            .state,
        old
    );
    save(&db, &settings, &events, &fixture(3));
    drop(db);
    assert_eq!(page_count(&Ledger::open(&path).unwrap()), 3);
}
