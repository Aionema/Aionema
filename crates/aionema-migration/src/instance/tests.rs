//! Synthetic SQLite and MessagePack fixtures only.
use super::*;
use rusqlite::{Connection, params};

fn message_component(label: &str, hash: &str) -> Vec<u8> {
    let mut bytes = b"\x83\xa4type".to_vec();
    bytes.push(0xa0 + label.len() as u8);
    bytes.extend(label.as_bytes());
    bytes.extend(b"\xa4data\xa0\xa4hash\xd9\x40");
    bytes.extend(hash.as_bytes());
    bytes
}

#[test]
fn messagepack_skips_nested_references_and_rejects_malformed_frames() {
    let hash = "a".repeat(64);
    let mut mixed = b"\x93\x82\xa4type\xa7forward\xa4data\x91".to_vec();
    mixed.extend(message_component("emoji", &hash));
    mixed.extend(b"\x82\xa4data\xa5hello\xa4type\xa4text");
    mixed.extend(message_component("image", &hash));
    let decoded = plain::decode(&mixed).unwrap();
    assert!(!decoded.plain);
    assert_eq!(decoded.text, "hello");
    assert_eq!(decoded.media, [json!({"type":"image","hash":hash})]);
    for end in 0..mixed.len() {
        assert!(plain::decode(&mixed[..end]).is_none());
    }
    mixed.push(0);
    assert!(plain::decode(&mixed).is_none());
    assert!(plain::decode(b"\xdd\xff\xff\xff\xff").is_none());
    assert!(plain::decode(b"\x91\x82\xa4type\xa4text\xa4data\xdf\xff\xff\xff\xff").is_none());
    assert!(plain::decode(b"\x91\x82\xa4type\xa4text\xa4type\xa4text").is_none());
}

#[test]
fn private_scan_keeps_media_only_messages_scoped_and_unverified() {
    let dir = crate::birth::private_dir().unwrap();
    let db = Connection::open(dir.path().join("snapshot.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE chat_migration_copies (id INTEGER PRIMARY KEY, table_name, target_key, origin, target);
         CREATE TABLE chat_sessions (id INTEGER PRIMARY KEY, session_id, platform, account_id, group_id, user_id, group_name, user_nickname);
         INSERT INTO chat_sessions VALUES (1,'s','test','a','room',NULL,' Study' || char(10) || ' group ',NULL);
         INSERT INTO chat_sessions VALUES (2,'p','test','a',NULL,'member',NULL,'Reader');
         CREATE TABLE mai_messages (id INTEGER PRIMARY KEY, message_id, platform, account_id, user_id, session_id, group_id, timestamp, received_at, raw_content, processed_plain_text);
         CREATE TABLE images (id INTEGER PRIMARY KEY, image_type, image_hash, full_path, description, no_file_flag, is_banned);",
    ).unwrap();
    let h = "a".repeat(64);
    let other = "b".repeat(64);
    db.execute(
        "INSERT INTO images VALUES
            (1, 'IMAGE', ?1, 'data/images/photo.jpeg', 'A photo', 0, 0),
            (2, 'EMOJI', ?1, 'data/emoji/smile.gif', 'A smile', 1, 0),
            (3, 'IMAGE', ?2, 'data/images/disabled.png', 'Disabled', 0, 1)",
        params![h, other],
    )
    .unwrap();
    let mut mixed = vec![0x93];
    mixed.extend(message_component("emoji", &h));
    mixed.extend(message_component("image", &h));
    mixed.extend(message_component("emoji", &other));
    let text = b"\x91\x82\xa4type\xa4text\xa4data\xa5hello";
    db.execute(
        "INSERT INTO mai_messages VALUES
            (11,'m','test','a','member','s','room','2026-01-03 04:00:00','2026-01-03 04:00:01',?1,''),
            (10,'m','test','a','member','p',NULL,'2026-01-03T03:00:00','2026-01-03 03:00:01',?2,'hello'),
            (2,'n','test','a','member','p',NULL,'2026-01-03 03:00:00.000000',NULL,?2,'hello'),
            (8,'u','test','a','member','s','room',NULL,NULL,NULL,NULL)",
        params![mixed, text.as_slice()],
    ).unwrap();
    drop(db);
    let mut progress = Vec::new();
    let (source, window) =
        scan_private_with_progress(dir, "1".repeat(64), true, usize::MAX, &mut |n, total| {
            progress.push((n, total))
        })
        .unwrap();
    assert_eq!(progress, [(0, 4), (4, 4)]);
    assert!(!window.truncated);
    assert!(source.images.is_empty());
    assert_eq!(source.entries.len(), 7);
    let ids: Vec<_> = source
        .entries
        .iter()
        .take(4)
        .map(|row| row.item.metadata["row_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [2, 10, 11, 8]);
    let row = |key: &str| source.entries.iter().find(|e| e.item.key == key).unwrap();
    let media = row("instance/mai_messages/11");
    let direct = row("instance/mai_messages/10");
    assert_eq!(
        source.source.manifest["rooms"][&media.origins[0].key],
        "Study group"
    );
    assert_eq!(
        source.source.manifest["rooms"][&direct.origins[0].key],
        "Reader"
    );
    assert_ne!(media.origins, direct.origins);
    assert_eq!(direct.item.status, Status::Active);
    assert_eq!(
        row("instance/mai_messages/2").item.status,
        Status::PendingReview
    );
    assert_eq!(
        row("instance/mai_messages/8").item.status,
        Status::PendingReview
    );
    assert_eq!(media.item.status, Status::PendingReview);
    assert_eq!(media.item.text, "[emoji]");
    assert!(media.item.image.is_none());
    assert!(media.unresolved.is_empty());
    assert_eq!(
        media.item.metadata["media_refs"],
        json!([
            {"type":"emoji","hash":h,"source_key":"instance/images/2","upstream_missing":true},
            {"type":"image","hash":h,"source_key":"instance/images/1","upstream_missing":false},
            {"type":"emoji","hash":other,"source_key":null,"upstream_missing":null},
        ])
    );
    let photo = row("instance/images/1");
    assert_eq!(photo.item.projection, Some(Kind::Memory));
    assert_eq!(photo.item.metadata["resource_status"], "unchecked");
    let emoji = row("instance/images/2");
    assert_eq!(emoji.item.projection, Some(Kind::Sticker));
    assert_eq!(emoji.item.text, "A smile");
    assert_eq!(
        emoji.item.metadata["resource_status"],
        "upstream_missing_image"
    );
    assert!(emoji.unresolved.is_empty());
    assert_eq!(row("instance/images/3").item.status, Status::Inactive);
}

#[test]
fn full_scan_has_no_aggregate_row_or_byte_cutoff() {
    let dir = crate::birth::private_dir().unwrap();
    let db = Connection::open(dir.path().join("snapshot.db")).unwrap();
    // SQLite supplies the default at read time. This exercises a projection
    // above 64 MiB from a small file without keeping all rows in memory.
    db.execute_batch(&format!(
        "CREATE TABLE chat_sessions (id INTEGER PRIMARY KEY);
         WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<50001)
         INSERT INTO chat_sessions SELECT n FROM seq;
         ALTER TABLE chat_sessions ADD COLUMN group_name TEXT DEFAULT '{}';",
        "x".repeat(1400)
    ))
    .unwrap();
    drop(db);
    let mut out = Intake::new("0".repeat(64), "maibot-instance-db", 1);
    let mut db = Snapshot::open_private(dir, &mut out, usize::MAX, None).unwrap();
    let mut read = 0usize;
    db.visit_rows(
        &mut out,
        "chat_sessions",
        &["id"],
        &["group_name"],
        &mut |_, _| {},
        |_, row, _| {
            read += string(&row, "group_name").len();
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(read, 50_001 * 1_400);
}
