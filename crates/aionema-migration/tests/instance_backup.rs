//! Synthetic primary SQLite database created by the pinned MaiBot SQLModel definitions.
use aionema_life::Audience;
use aionema_memory::{archive::Status, learning::Kind};
use aionema_migration::{Intake, inspect_file, inspect_upload};
use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::Command,
};

const FIXTURE: &[u8] = include_bytes!("fixtures/instance-v149.zip");
fn members() -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(FIXTURE)).unwrap();
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).unwrap();
            let mut b = vec![];
            f.read_to_end(&mut b).unwrap();
            (f.name().to_owned(), b)
        })
        .collect()
}
fn directory() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (name, data) in members() {
        let p = d.path().join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
    d
}
fn row<'a>(src: &'a Intake, key: &str) -> &'a aionema_migration::Entry {
    src.entries.iter().find(|r| r.item.key == key).unwrap()
}
fn command(path: &Path) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_aionema-import"))
        .arg("inspect")
        .arg(path)
        .arg("--details")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
#[test]
fn directory_and_upload_preserve_identical_records_and_independent_audiences() {
    let d = directory();
    let db = d.path().join("data/MaiBot.db");
    let before = fs::read(&db).unwrap();
    let dir = inspect_file(d.path()).unwrap();
    let zip = inspect_upload("offline.zip", FIXTURE).unwrap();
    for e in &dir.entries {
        let other = row(&zip, &e.item.key);
        assert_eq!(e.item, other.item);
        assert_eq!(e.origins, other.origins);
        assert_eq!(e.unresolved, other.unresolved);
    }
    assert_eq!(dir.entries.len(), zip.entries.len());
    assert_eq!(dir.images, zip.images);
    assert_eq!(
        dir.source.manifest["database"],
        zip.source.manifest["database"]
    );
    let group = row(&dir, "instance/mai_messages/1");
    let pending = row(&dir, "instance/mai_messages/2");
    let direct = row(&dir, "instance/mai_messages/3");
    assert_eq!(group.item.status, Status::Active);
    assert_eq!(group.item.category, "legacy-message");
    assert_eq!(group.item.projection, Some(Kind::Memory));
    assert_eq!(
        group.item.metadata["received_at"],
        "2025-03-16 13:15:48.654321"
    );
    assert_eq!(
        group.item.metadata["timestamp"],
        "2025-03-16 13:15:48.123456"
    );
    assert_eq!(group.item.source_time_ms, None);
    assert_eq!(pending.item.status, Status::Active);
    assert_eq!(pending.item.projection, Some(Kind::Memory));
    assert!(pending.item.metadata["received_at"].is_null());
    assert!(pending.item.text.contains("quiet-orbit"));
    assert_eq!(group.origins, pending.origins);
    assert_eq!(group.origins[0].audience, Some(Audience::Group));
    assert_eq!(direct.origins[0].audience, Some(Audience::Direct));
    assert_ne!(group.origins, direct.origins);
    for (id, why) in [("4", "outbound"), ("5", "conflict")] {
        let msg = row(&dir, &format!("instance/mai_messages/{id}"));
        assert_eq!(msg.item.status, Status::Active);
        assert_eq!(msg.item.metadata["receipt_evidence"], why);
    }
    let jargon = row(&dir, "instance/jargons/1");
    assert_eq!(jargon.item.status, Status::Frozen);
    assert_eq!(jargon.item.parents, ["instance/mai_messages/2"]);
    assert_eq!(row(&dir, "instance/jargons/2").origins.len(), 2);
    let a = row(&dir, "instance/person_info/1");
    let b = row(&dir, "instance/person_info/2");
    assert_eq!(a.item.text, b.item.text);
    assert_ne!(a.item.actor, b.item.actor);
    assert_ne!(a.item.key, b.item.key);
    assert_eq!(a.origins.len(), 2);
    assert!(b.origins.is_empty());
    assert_eq!(dir.images.len(), 1);
    assert!(row(&dir, "instance/images/1").item.image.is_some());
    let missing = row(&dir, "instance/images/2");
    assert_eq!(
        missing.item.metadata["resource_status"],
        "missing_image_resource"
    );
    assert!(missing.item.image.is_none());
    assert_eq!(missing.item.projection, Some(Kind::Memory));
    assert!(!missing.item.text.trim().is_empty());
    assert!(
        dir.source
            .notes
            .iter()
            .any(|n| n.code == "inventory_only_table" && n.subject == "synthetic_unknown")
    );
    let report = command(d.path());
    let public = report.to_string();
    for forbidden in [
        "quiet-orbit",
        "granite-wing",
        "cobalt-fern",
        "skip-this-synthetic-credential",
        "do not run fixture plugins",
        "unknown-secret-should-not-be-read",
    ] {
        assert!(!public.contains(forbidden));
    }
    assert!(public.contains("amber-meridian"));
    assert_eq!(report["counts"]["legacy-message"], 5);
    assert_eq!(report["coverage"]["pending_review"], 0);
    assert!(report["coverage"]["missing_media"].as_u64().unwrap() >= 1);
    assert_eq!(fs::read(db).unwrap(), before);
    assert!(!d.path().join("data/MaiBot.db-shm").exists());
}

#[test]
fn old_and_conflicting_records_cannot_produce_received_evidence() {
    let d = directory();
    let file = d.path().join("data/MaiBot.db");
    let db = Connection::open(&file).unwrap();
    db.execute(
        "UPDATE mai_messages SET received_at='2025-02-29 12:00:00' WHERE id=1",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE mai_messages SET account_id='different' WHERE id=3",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE mai_messages SET raw_content=NULL,processed_plain_text='rendered text' WHERE id=2",
        [],
    )
    .unwrap();
    drop(db);
    let src = inspect_file(d.path()).unwrap();
    let bad_time = row(&src, "instance/mai_messages/1");
    assert_eq!(bad_time.item.status, Status::Active);
    assert_eq!(bad_time.item.metadata["receipt_evidence"], "invalid_time");
    let wrong = row(&src, "instance/mai_messages/3");
    assert_eq!(wrong.item.status, Status::Frozen);
    assert!(!wrong.unresolved.is_empty());
    assert!(src.source.notes.iter().any(|n|n.code=="unmapped_message_payload" && n.subject=="instance/mai_messages/2"));
    let db = Connection::open(&file).unwrap();
    db.execute_batch(
        "DROP INDEX ix_mai_messages_received_at; ALTER TABLE mai_messages DROP COLUMN received_at;",
    )
    .unwrap();
    drop(db);
    let old = inspect_file(d.path()).unwrap();
    assert!(
        old.entries
            .iter()
            .filter(|e| e.item.category == "legacy-message")
            .all(
                |e| (e.item.status == Status::Active || !e.unresolved.is_empty())
                    && e.item.metadata["received_at"].is_null()
            )
    );
}
#[test]
fn unsealed_directory_and_archive_are_rejected_without_writing_the_source() {
    let d = directory();
    let journal = d.path().join("data/MaiBot.db-wal");
    fs::write(&journal, b"unsealed synthetic fixture").unwrap();
    assert!(
        inspect_file(d.path())
            .unwrap_err()
            .to_string()
            .contains("checkpoint")
    );
    assert_eq!(fs::read(journal).unwrap(), b"unsealed synthetic fixture");
    let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, bytes) in members().into_iter().chain([(
        "data/MaiBot.db-journal".into(),
        b"synthetic rollback journal".to_vec(),
    )]) {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&bytes).unwrap();
    }
    assert!(
        inspect_upload("backup.zip", &zip.finish().unwrap().into_inner())
            .unwrap_err()
            .to_string()
            .contains("checkpoint")
    );
}
#[cfg(unix)]
#[test]
fn linked_media_and_data_paths_cannot_leave_the_instance() {
    let d = directory();
    let external = tempfile::tempdir().unwrap();
    let img = d.path().join("data/emoji/square.png");
    let outside = external.path().join("outside");
    fs::rename(&img, &outside).unwrap();
    std::os::unix::fs::symlink(outside, img).unwrap();
    assert!(inspect_file(d.path()).is_err());
    let empty = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(d.path().join("data"), empty.path().join("data")).unwrap();
    assert!(inspect_file(empty.path()).is_err());
}

#[test]
fn copied_and_ambiguous_evidence_stays_out_of_source_conversations() {
    let root = directory();
    let db = Connection::open(root.path().join("data/MaiBot.db")).unwrap();
    db.execute("INSERT INTO chat_migration_copies (table_name,origin,target,target_key,amounts) VALUES('mai_messages','another-room:42','s-direct','3','{}')",[]).unwrap();
    db.execute("UPDATE mai_messages SET message_id='m-1' WHERE id=2", [])
        .unwrap();
    drop(db);
    let src = inspect_file(root.path()).unwrap();
    for (id, why) in [
        (1, "duplicate_source_message"),
        (2, "duplicate_source_message"),
        (3, "upstream_chat_migration_copy"),
    ] {
        let e = row(&src, &format!("instance/mai_messages/{id}"));
        assert_eq!(e.item.status, Status::Frozen);
        assert_eq!(e.item.metadata["receipt_evidence"], "conflict");
        assert!(e.unresolved.contains(&why.into()));
    }
    assert_eq!(
        row(&src, "instance/mai_messages/3").item.metadata["upstream_copy"]["origin"],
        "another-room:42"
    );
    assert_eq!(row(&src, "instance/jargons/1").item.status, Status::Frozen);
}

#[test]
fn sqlite_writer_must_checkpoint_committed_wal_pages_before_reading() {
    let root = directory();
    let file = root.path().join("data/MaiBot.db");
    let writer = Connection::open(&file).unwrap();
    let mode: String = writer
        .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    writer
        .execute_batch(
            "PRAGMA wal_autocheckpoint=0; UPDATE mai_messages SET received_at=NULL WHERE id=1",
        )
        .unwrap();
    assert!(
        fs::metadata(root.path().join("data/MaiBot.db-wal"))
            .unwrap()
            .len()
            > 0
    );
    assert!(
        inspect_file(root.path())
            .unwrap_err()
            .to_string()
            .contains("checkpoint")
    );
    writer
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    drop(writer);
    let bytes = fs::read(&file).unwrap();
    let src = inspect_file(root.path()).unwrap();
    assert_eq!(
        row(&src, "instance/mai_messages/1").item.status,
        Status::Active
    );
    assert_eq!(fs::read(file).unwrap(), bytes);
    assert!(!root.path().join("data/MaiBot.db-wal").exists());
    assert!(!root.path().join("data/MaiBot.db-shm").exists());
}
