use super::*;
use std::io::{Cursor, Read, Write};

const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/instance-v149.zip");
struct Now;
impl Clock for Now {
    fn now(&self) -> i64 {
        1_800_000_000_000
    }
}

fn studio() -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        audience: Audience::Group,
        conversation: "Studio".into(),
        topic: None,
    }
}

fn archive(files: &[(&str, &[u8])], version: &str) -> Vec<u8> {
    let mut parts = BTreeMap::<&str, Value>::new();
    let mut out = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, data) in files {
        let part = name.split_once('/').unwrap().0;
        let item = parts
            .entry(part)
            .or_insert(json!({"file_count":0,"total_bytes":0}));
        item["file_count"] = json!(item["file_count"].as_u64().unwrap() + 1);
        item["total_bytes"] = json!(item["total_bytes"].as_u64().unwrap() + data.len() as u64);
        out.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(data).unwrap();
    }
    out.start_file("manifest.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    out.write_all(
        &serde_json::to_vec(&json!({"format":"maibot-data-archive","format_version":1,
        "parts":parts,"included":parts.keys().collect::<Vec<_>>(),"maibot_version":version}))
        .unwrap(),
    )
    .unwrap();
    out.finish().unwrap().into_inner()
}

fn database() -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(Cursor::new(FIXTURE)).unwrap();
    let mut data = vec![];
    zip.by_name("data/MaiBot.db")
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    data
}

#[test]
fn birth_data_only_and_partial_configuration_preserve_source_boundaries() {
    let db = database();
    let zip = archive(&[("data/MaiBot.db", &db)], "1.4.9");
    let inspected = inspect(&zip, studio(), &Now).unwrap();
    let summary = inspected.summary();
    assert!(!summary.persona);
    assert_eq!(summary.suggested_name, None);
    assert_eq!(
        (summary.groups, summary.direct, summary.pending_review),
        (1, 1, 3)
    );
    let zip=archive(&[
        ("data/MaiBot.db",&db),
        ("config/bot_config.toml",b"[bot]\nnickname='Aster'\npassword='never-store'\n[personality]\nbehavior_style='quiet'"),
        ("plugins/private/plugin.py",b"never-run"),
        ("logs/trace.log",b"never-log"),
        ("data/other.amembundle",b"not a zip"),
    ],"1.4.9");
    let reviewed = inspect(&zip, studio(), &Now).unwrap();
    assert_eq!(reviewed.summary().suggested_name.as_deref(), Some("Aster"));
    assert!(!reviewed.summary().persona);
    let temp = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::create(
        temp.path().join("life"),
        reviewed.profile("Bright"),
        &Now,
        Gate::Relevant,
    )
    .unwrap();
    reviewed.install(&mut ledger, &Now).unwrap();
    assert!(reviewed.install(&mut ledger, &Now).is_err());
    ledger.transition(Lifecycle::Active, &Now).unwrap();
    let archive = serde_json::to_string(&ledger.export_life_archive().unwrap()).unwrap();
    for secret in [
        "never-store",
        "never-run",
        "never-log",
        "private/plugin.py",
        "other.amembundle",
    ] {
        assert!(!archive.contains(secret));
    }
}

#[test]
fn birth_older_receipts_remain_in_review_and_invalid_inputs_fail_closed() {
    let data = database();
    let old = archive(&[("data/MaiBot.db", &data)], "1.4.8");
    let source = inspect(&old, studio(), &Now).unwrap();
    assert_eq!(source.summary().pending_review, 5);
    assert!(inspect(b"PKnot-a-zip", studio(), &Now).is_err());
    assert!(
        inspect(
            include_bytes!("../../tests/fixtures/full.amembundle"),
            studio(),
            &Now
        )
        .is_err()
    );
    for path in [
        "data/../../outside",
        "logs/../config",
        "plugins/./test",
        "config/c:\\bad",
        "data/MaiBot.db-wal",
    ] {
        let zip = archive(&[("data/MaiBot.db", &data), (path, b"unsafe")], "1.4.9");
        assert!(inspect(&zip, studio(), &Now).is_err(), "{path}");
    }
    // A forged size in the central directory must fail before decompression.
    let mut zip = archive(
        &[
            ("data/MaiBot.db", &data),
            ("logs/a", b"x"),
            ("logs/b", b"y"),
        ],
        "1.4.9",
    );
    let headers: Vec<_> = zip
        .windows(4)
        .enumerate()
        .filter(|(_, part)| *part == b"PK\x01\x02")
        .map(|(i, _)| i)
        .collect();
    for i in headers.into_iter().take(3) {
        zip[i + 24..i + 28].copy_from_slice(&(180_u32 * 1024 * 1024).to_le_bytes());
    }
    assert!(inspect(&zip, studio(), &Now).is_err());
}

#[test]
fn birth_config_keeps_a_selected_persona_even_if_another_is_incomplete() {
    let config = br#"[personality]
selected_profile="Sol"
personality="Current observer"
behavior_style="quiet"
reply_style="brief"
[[personality.profiles]]
name="Not imported"
[chat.reply_style]
group_chat_prompt="group"
private_chat_prompts="direct"
[provider]
api_key="test-key-never-copy"
"#;
    let data = archive(&[("config/bot_config.toml", config)], "1.4.9");
    let reviewed = inspect(&data, studio(), &Now).unwrap();
    assert!(reviewed.summary().persona);
    assert_eq!(reviewed.summary().suggested_name.as_deref(), Some("Sol"));
    assert_eq!(reviewed.summary().rooms, 0);
    let rows = serde_json::to_string(&reviewed.source.entries).unwrap();
    assert!(rows.contains("Current observer"));
    assert!(!rows.contains("test-key-never-copy"));
    assert!(!rows.contains("Not imported"));
    let empty = archive(
        &[("config/bot_config.toml", b"[provider]\napi_key='secret'")],
        "1.4.9",
    );
    assert!(inspect(&empty, studio(), &Now).is_err());
}

fn stream(bytes: &[u8], limit: usize) -> Result<Reviewed> {
    let mut upload = Upload::new()?;
    for chunk in bytes.chunks(97) {
        upload.push(chunk)?;
    }
    upload.inspect_recent(studio(), &Now, limit)
}

#[test]
fn streamed_birth_samples_the_latest_ids_and_checks_collisions_outside_the_window() {
    let review = stream(FIXTURE, 3).unwrap();
    let stats = review.summary();
    assert!(stats.truncated);
    assert_eq!(
        (
            stats.messages_total,
            stats.messages_scanned,
            stats.message_limit
        ),
        (5, 3, 3)
    );
    assert_eq!(stats.sha256, sha(FIXTURE));
    assert_eq!(stats.stickers + stats.images, 0); // A test-only partial scan stops before dependent tables.
    assert!(review.source.images.is_empty());
    assert_eq!((stats.messages_imported, stats.pending_review), (1, 2));
    assert!(
        !review
            .source
            .entries
            .iter()
            .any(|e| e.item.key == "instance/mai_messages/1")
    );
    assert!(
        review
            .source
            .entries
            .iter()
            .any(|e| e.item.key == "instance/mai_messages/5")
    );

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture.db");
    std::fs::write(&path, database()).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE mai_messages SET message_id='m-1' WHERE id=2", [])
        .unwrap();
    drop(db);
    let bytes = archive(
        &[("data/MaiBot.db", &std::fs::read(path).unwrap())],
        "1.4.9",
    );
    let review = stream(&bytes, 4).unwrap();
    let duplicate = review
        .source
        .entries
        .iter()
        .find(|row| row.item.key == "instance/mai_messages/2")
        .unwrap();
    assert!(
        duplicate
            .unresolved
            .iter()
            .any(|r| r == "duplicate_source_message")
    );
    assert_eq!(duplicate.item.status, Status::PendingReview);
    assert!(review.summary().skipped > 0);
}

#[test]
fn streamed_birth_validates_skipped_members_and_rejects_malformed_directories() {
    let db = database();
    for path in [
        "data/../../outside",
        "logs/../config",
        "plugins/./test",
        "config/c:\\bad",
        "data/MaiBot.db-wal",
    ] {
        let zip = archive(&[("data/MaiBot.db", &db), (path, b"unsafe")], "1.4.9");
        assert!(stream(&zip, 5).is_err(), "{path}");
    }
    let offsets: Vec<_> = FIXTURE
        .windows(4)
        .enumerate()
        .filter(|(_, part)| *part == b"PK\x01\x02")
        .map(|(i, _)| i)
        .collect();
    let mut overlap = FIXTURE.to_vec();
    let second = offsets[1];
    let first = offsets[0];
    overlap[second + 42..second + 46].copy_from_slice(&FIXTURE[first + 42..first + 46]);
    assert!(stream(&overlap, 5).is_err());
    let mut oversized = FIXTURE.to_vec();
    oversized[second + 24..second + 28].copy_from_slice(&(2_147_483_649u32).to_le_bytes());
    assert!(stream(&oversized, 5).is_err());
    assert!(stream(&FIXTURE[..FIXTURE.len() - 1], 5).is_err());
    let mut fake = FIXTURE.to_vec();
    fake[first + 28..first + 30].copy_from_slice(&65535u16.to_le_bytes());
    assert!(stream(&fake, 5).is_err());
}

#[test]
fn streamed_birth_accepts_large_inventories_without_opening_media_or_loading_plugins() {
    let db = database();
    let names: Vec<_> = (0..4_100)
        .map(|id| format!("data/media/{id}.png"))
        .collect();
    let mut files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), b"unrelated".as_slice()))
        .collect();
    files.push(("data/MaiBot.db", &db));
    let bytes = archive(&files, "1.4.9");
    assert_eq!(
        inspect(&bytes, studio(), &Now)
            .unwrap()
            .summary()
            .messages_scanned,
        5
    );
    let result = stream(&bytes, 10_000).unwrap();
    assert_eq!(result.summary().media_skipped, 4100);
    assert!(!result.summary().truncated);
    assert_eq!(result.summary().messages_scanned, 5);
    assert!(result.source.images.is_empty());
}

#[test]
fn streamed_birth_checks_zip64_counts_before_reading_members() {
    let end = FIXTURE.len() - 22;
    assert_eq!(&FIXTURE[end..end + 4], b"PK\x05\x06");
    let mut bytes = FIXTURE[..end].to_vec();
    let count = u16::from_le_bytes(FIXTURE[end + 10..end + 12].try_into().unwrap()) as u64;
    let size = u32::from_le_bytes(FIXTURE[end + 12..end + 16].try_into().unwrap()) as u64;
    let offset = u32::from_le_bytes(FIXTURE[end + 16..end + 20].try_into().unwrap()) as u64;
    bytes.extend(b"PK\x06\x06");
    bytes.extend(44u64.to_le_bytes());
    bytes.extend([45, 0, 45, 0]);
    bytes.extend([0; 8]);
    for value in [count, count, size, offset] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(b"PK\x06\x07");
    bytes.extend([0; 4]);
    bytes.extend((end as u64).to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(&FIXTURE[end..end + 8]);
    bytes.extend([255; 4]);
    bytes.extend(&FIXTURE[end + 12..]);
    assert_eq!(stream(&bytes, 10).unwrap().summary().messages_scanned, 5);
    for pos in [24, 32] {
        bytes[end + pos..end + pos + 8].copy_from_slice(&100_001u64.to_le_bytes());
    }
    assert!(stream(&bytes, 10).is_err());
}

#[cfg(unix)]
#[test]
fn streamed_birth_uses_private_sqlite_staging() {
    use std::os::unix::fs::PermissionsExt;
    let dir = private_dir().unwrap();
    let path = dir.path().to_owned();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    drop(dir);
    assert!(!path.exists());
}
