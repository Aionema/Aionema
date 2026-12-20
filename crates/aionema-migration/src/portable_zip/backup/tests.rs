use super::*;
use rusqlite::{Connection, OpenFlags};
use std::fs;
use zip::{ZipWriter, write::SimpleFileOptions};

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> Result<Backup> {
    let mut file = tempfile::tempfile()?;
    file.write_all(bytes)?;
    Backup::open(file)
}

fn live_copy() -> (Vec<u8>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA page_size=4096;
         PRAGMA journal_mode=WAL;
         PRAGMA wal_autocheckpoint=0;
         PRAGMA synchronous=NORMAL;
         CREATE TABLE mai_messages(id INTEGER PRIMARY KEY);
         INSERT INTO mai_messages DEFAULT VALUES;
         PRAGMA wal_checkpoint(RESTART);
         INSERT INTO mai_messages DEFAULT VALUES;
         INSERT INTO mai_messages DEFAULT VALUES;",
    )
    .unwrap();
    let main = fs::read(path).unwrap();
    let wal = fs::read(dir.path().join("db-wal")).unwrap();
    // Two new one-page transactions followed by a reused older generation.
    assert_ne!(&wal[16..24], &wal[32 + 2 * 4120 + 8..32 + 2 * 4120 + 16]);
    (main, wal)
}

#[test]
fn checkpoint_validates_reused_wal_and_ignores_archived_shm() {
    let (main, wal) = live_copy();
    let bytes = zip(&[
        (DATABASE, &main),
        (WAL, &wal),
        ("data/MaiBot.db-shm", b"untrusted"),
    ]);
    let mut backup = open(&bytes).unwrap();
    let manifest = serde_json::json!({"format_version":1,"included":["data"],
        "parts":{"data":{"file_count":3,"total_bytes":main.len()+wal.len()+9}}});
    crate::backup::inventory(&backup.members, &manifest).unwrap();
    let (dir, digest) = backup.database().unwrap();
    let path = dir.path().join("snapshot.db");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(digest, crate::sha(&fs::read(&path).unwrap()));
    assert_ne!(digest, crate::sha(&main));
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM mai_messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 3);

    // An adapter that only sees buffered bytes must refuse a live WAL.
    assert!(
        crate::backup::scan(
            Archive::open(&bytes).unwrap(),
            crate::sha(&bytes),
            &manifest,
            100
        )
        .is_err()
    );
}

#[test]
fn no_fallback_to_an_older_commit_on_bad_wal() {
    let (main, wal) = live_copy();
    let rejects = |bytes: &[u8]| {
        open(&zip(&[(DATABASE, &main), (WAL, bytes)]))
            .unwrap()
            .database()
            .is_err()
    };
    for length in [1, 32, 32 + 4120 + 100, wal.len() - 1] {
        assert!(rejects(&wal[..length]));
    }
    // A bad second frame still leaves SQLite a usable first commit. This
    // must not be mistaken for a valid checkpoint of the whole backup.
    for offset in [
        0,
        8,
        24,
        32 + 4120 + 8,
        32 + 4120 + 12,
        32 + 4120 + 16,
        32 + 4120 + 100,
    ] {
        let mut damaged = wal.clone();
        damaged[offset] ^= 1;
        assert!(rejects(&damaged), "offset {offset}");
    }
    let mut unfinished = wal;
    unfinished[32 + 4120 + 4..32 + 4120 + 8].fill(0);
    assert!(rejects(&unfinished));
    assert!(
        open(&zip(&[(DATABASE, &main), (ROLLBACK, b"hot")]))
            .unwrap()
            .database()
            .is_err()
    );
    let mut empty = open(&zip(&[(DATABASE, &main), (WAL, b""), (ROLLBACK, b"")])).unwrap();
    assert_eq!(empty.database().unwrap().1, crate::sha(&main));
    assert!(open(&zip(&[(DATABASE, b"")])).unwrap().database().is_err());
}

#[test]
fn verified_media_is_published_only_after_length_crc_and_digest_checks() {
    let payload = vec![0x42; 256 * 1024 + 19];
    let name = "data/emoji/picture.png";
    let digest = crate::sha(&payload);
    let bytes = zip(&[(name, &payload), ("config/bot_config.toml", &payload)]);
    let mut backup = open(&bytes).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("target");
    assert!(backup.read(name, 100).is_err());
    assert!(
        backup
            .copy_media("config/bot_config.toml", &dest, &digest)
            .is_err()
    );
    assert!(
        backup
            .copy_media(name, &dest, &crate::sha(b"wrong"))
            .is_err()
    );
    let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    for offset in [16, 24] {
        let mut damaged = bytes.clone();
        damaged[central + offset] ^= 1;
        let mut bad = open(&damaged).unwrap();
        assert!(bad.copy_media(name, &dest, &digest).is_err());
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    assert_eq!(
        backup.copy_media(name, &dest, &digest).unwrap(),
        payload.len() as u64
    );
    assert_eq!(fs::read(&dest).unwrap(), payload);
    assert!(backup.copy_media(name, &dest, &digest).is_err());
}

#[cfg(unix)]
#[test]
fn zip64_reads_members_beyond_four_gib_without_buffering_the_gap() {
    // A sparse file exercises real ZIP64 member and central directory
    // offsets without allocating or transferring a multi-gigabyte fixture.
    let mut file = tempfile::tempfile().unwrap();
    let mut zip = ZipWriter::new(file.try_clone().unwrap());
    zip.add_directory("data/", SimpleFileOptions::default())
        .unwrap();
    // Keep a valid local header at offset zero. The clone shares its cursor.
    file.seek(SeekFrom::Start(u32::MAX as u64 + 64)).unwrap();
    zip.start_file(
        "manifest.json",
        SimpleFileOptions::default().large_file(true),
    )
    .unwrap();
    zip.write_all(b"{}").unwrap();
    let file = zip.finish().unwrap();
    assert!(file.metadata().unwrap().len() > 1u64 << 32);
    let mut archive = Backup::open(file).unwrap();
    assert_eq!(archive.read("manifest.json", 32).unwrap(), b"{}");
}
