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
        (1, 1, 0)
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
fn birth_older_messages_are_imported_and_invalid_inputs_fail_closed() {
    let data = database();
    let old = archive(&[("data/MaiBot.db", &data)], "1.4.8");
    let source = inspect(&old, studio(), &Now).unwrap();
    assert_eq!(source.summary().pending_review, 0);
    assert_eq!(source.summary().messages_imported, 5);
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
    assert_eq!((stats.messages_imported, stats.pending_review), (3, 0));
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
    assert_eq!(duplicate.item.status, Status::Frozen);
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

fn with_tables(sql: &str) -> Reviewed {
    let dir = private_dir().unwrap();
    let path = dir.path().join("source.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(sql).unwrap();
    drop(db);
    let bytes = archive(
        &[("data/MaiBot.db", &std::fs::read(path).unwrap())],
        "1.4.9",
    );
    inspect(&bytes, studio(), &Now).unwrap()
}

fn installed(reviewed: &Reviewed) -> (tempfile::TempDir, Ledger) {
    let tmp = private_dir().unwrap();
    let mut db = Ledger::create(
        tmp.path().join("life.db"),
        reviewed.profile("Observer"),
        &Now,
        Gate::Relevant,
    )
    .unwrap();
    reviewed.install(&mut db, &Now).unwrap();
    db.transition(Lifecycle::Active, &Now).unwrap();
    (tmp, db)
}

#[test]
fn same_name_chats_have_independent_timelines_and_unresolved_messages_stay_out() {
    let reviewed = with_tables(
        "CREATE TABLE chat_sessions (id INTEGER PRIMARY KEY, session_id, platform, account_id, group_id, user_id, group_name, user_nickname, user_cardname);
         INSERT INTO chat_sessions VALUES
            (1,'g','test','bot','g-1',NULL,'Lighthouse',NULL,NULL),
            (2,'g2','test','bot','g-2',NULL,NULL,NULL,NULL),
            (3,'d','test','bot',NULL,'u-1',NULL,'Nick','Sailor'),
            (4,'d2','test','bot',NULL,'u-2',NULL,NULL,NULL),
            (5,'g3','test','bot',310,NULL,NULL,NULL,NULL),
            (6,'d3','test','bot',NULL,'u-3',NULL,NULL,NULL),
            (7,'bad','test','bot','g-4',NULL,'Ambiguous',NULL,NULL),
            (8,'bad','test','bot','g-5',NULL,'Ambiguous',NULL,NULL);
         CREATE TABLE mai_messages (id INTEGER PRIMARY KEY, message_id, platform, account_id, user_id, session_id, group_id, timestamp, processed_plain_text, group_name, user_nickname, user_cardname);
         INSERT INTO mai_messages VALUES
            (1,'shared','test','bot','u-1','g','g-1',NULL,'first group','Old title',NULL,NULL),
            (2,'shared','test','bot','u-1','g2','g-2',NULL,'second group','Lighthouse',NULL,NULL),
            (3,'shared','test','bot','u-1','d',NULL,NULL,'first direct',NULL,'Nick',NULL),
            (4,'shared','test','bot','u-2','d2',NULL,NULL,'second direct',NULL,'Guest','Sailor'),
            (5,'other','test','bot','bot','d2',NULL,NULL,'sent',NULL,'Bot name','Bot card'),
            (6,'shared','test','bot','bot','d3',NULL,NULL,'sent only',NULL,'Bot name',NULL),
            (7,'','test','bot','u-1','g3',310,NULL,'no message ID',NULL,NULL,NULL),
            (8,'','test','bot','u-1','g3',310,NULL,'another missing ID',NULL,NULL,NULL),
            (9,'copy','test','bot','u-1','bad','g-4',NULL,'ambiguous route',NULL,NULL,NULL),
            (10,'conflict','test','bot','u-3','d2',NULL,NULL,'wrong sender',NULL,'Wrong name',NULL),
            (11,'orphan','test','bot','u-3','gone',NULL,NULL,'missing route',NULL,'Wrong name',NULL),
            (12,'clash','test','bot','u-1','g','g-1',NULL,'duplicate 1',NULL,NULL,NULL),
            (13,'clash','test','bot','u-1','g','g-1',NULL,'duplicate 2',NULL,NULL,NULL);"
    );
    let summary = reviewed.summary();
    assert_eq!((summary.groups, summary.direct, summary.rooms), (3, 3, 6));
    assert_eq!(
        (
            summary.messages_imported,
            summary.skipped,
            summary.pending_review
        ),
        (8, 5, 0)
    );
    assert_eq!(summary.skipped_by_reason["duplicate_source_message"], 2);
    assert_eq!(summary.skipped_by_reason["missing_or_ambiguous_session"], 2);
    assert_eq!(summary.skipped_by_reason["conflicting_session_route"], 1);
    let (_temp, db) = installed(&reviewed);
    let mut timelines = BTreeMap::<_, Vec<_>>::new();
    for grant in reviewed.profile("Observer").grants {
        let scope = grant.scope;
        if scope == studio() {
            continue;
        }
        let history = db.archive_history(&scope, 0, 100).unwrap();
        assert!(db.archive_reviews(&scope).unwrap().is_empty());
        assert_eq!(history.len(), db.snapshot().unwrap().catalog(&scope).len());
        timelines.entry(scope.conversation).or_default().push(
            history
                .into_iter()
                .map(|row| row.item.text)
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        timelines["Lighthouse"],
        [vec!["first group"], vec!["second group"]]
    );
    assert_eq!(
        timelines["Sailor"],
        [vec!["first direct"], vec!["sent", "second direct"]]
    );
    assert_eq!(timelines["u-3"], [vec!["sent only"]]);
    assert_eq!(
        timelines["310"],
        [vec!["another missing ID", "no message ID"]]
    );
}

#[test]
fn shared_knowledge_is_available_once_without_promoting_copies_or_archived_terms() {
    let reviewed = with_tables(
        r#"CREATE TABLE chat_sessions (id INTEGER PRIMARY KEY, session_id, platform, account_id, group_id, user_id);
         INSERT INTO chat_sessions VALUES
            (1,'g','test','bot','g-1',NULL),
            (2,'d','test','bot',NULL,'u-1');
         CREATE TABLE mai_messages (id INTEGER PRIMARY KEY, message_id, platform, account_id, user_id, session_id, group_id, timestamp, processed_plain_text);
         INSERT INTO mai_messages VALUES
            (1,'m1','test','bot','u-1','g','g-1',NULL,'group original'),
            (2,'m2','test','bot','u-1','d',NULL,NULL,'direct original');
         CREATE TABLE chat_migration_copies (id INTEGER PRIMARY KEY,table_name,target_key,origin,target);
         INSERT INTO chat_migration_copies VALUES
            (1,'expressions','5','g','d'), (2,'jargons','9','g','d');
         CREATE TABLE expressions (id INTEGER PRIMARY KEY,session_id,situation,style,checked);
         INSERT INTO expressions VALUES
            (1,'g','Greeting','Local expression',1),
            (2,NULL,'Greeting','Shared expression',0),
            (3,NULL,'Greeting','Shared expression',0),
            (4,'unknown','Departure','Another expression',1),
            (5,'d','Copied greeting','Copied expression',1);
         CREATE TABLE jargons (id INTEGER PRIMARY KEY,scope_kind,scope_id,content,meaning,is_jargon,archived,contributing_chats,evidence_messages);
         INSERT INTO jargons VALUES
            (1,'group','any','group word','shared meaning',1,0,'["g","d"]','[[{"platform":"test","message_id":"m1"}]]'),
            (2,'global','all','global word','global meaning',1,0,NULL,NULL),
            (3,'group','any','unknown word','   ',NULL,0,'["g"]',NULL),
            (4,'chat','g','retired','old definition',1,1,NULL,NULL),
            (5,'baseline','any','old baseline','baseline definition',1,1,NULL,NULL),
            (6,'group','any','ordinary word','obsolete definition',0,0,'["g"]',NULL),
            (7,'chat','g','local term','local meaning',1,0,NULL,'[[{"platform":"test","message_id":"m1"}]]'),
            (8,'chat','g','mixed term','mixed meaning',1,0,NULL,'[[{"platform":"test","message_id":"m2"}]]'),
            (9,'chat','d','copied word','copied meaning',1,0,NULL,NULL),
            (10,'global','all','global word','global meaning',1,0,NULL,NULL),
            (11,'chat','gone','lost route','unscoped definition',1,0,NULL,NULL);
         CREATE TABLE person_info (id INTEGER PRIMARY KEY,platform,user_id,person_id,individual_id,user_nickname,person_name,group_cardname);
         INSERT INTO person_info VALUES
            (1,'test','u-1','p1','i1','Same name','North','{"g-1":"Navigator"}'),
            (2,'test','u-2','p2','i2','Same name',NULL,NULL);
         CREATE TABLE individuals (individual_id TEXT PRIMARY KEY,display_name,profile_sources_json,is_known);
         INSERT INTO individuals VALUES
            ('i1','Same name','[{"platform":"test","user_id":"u-1","display_name":"Old name","excerpt":"hidden"}, {"platform":"test","user_id":"u-2","display_name":"mismatched"}]',0),
            ('i2','Same name','[]',1);"#,
    );
    let summary = reviewed.summary();
    assert_eq!(summary.life_knowledge, 11);
    assert_eq!(summary.imported_by_category["legacy-expression"], 3);
    assert_eq!(summary.imported_by_category["legacy-jargon"], 5);
    assert_eq!(summary.imported_by_category["legacy-jargon-candidate"], 1);
    assert_eq!(summary.imported_by_category["legacy-person"], 2);
    assert_eq!(summary.imported_by_category["legacy-individual"], 2);
    assert_eq!(summary.skipped_by_reason["upstream_chat_migration_copy"], 2);
    assert_eq!(
        (summary.archived, summary.skipped, summary.pending_review),
        (5, 2, 0)
    );
    assert_eq!(
        summary.imported,
        summary.imported_by_category.values().sum::<usize>()
    );
    let row = |key: &str| {
        &reviewed
            .source
            .entries
            .iter()
            .find(|r| r.item.key == key)
            .unwrap()
            .item
    };
    let group = row("instance/jargons/1");
    assert!(group.parents.is_empty());
    assert_eq!(
        group.metadata["source_keys"],
        json!(["instance/mai_messages/1"])
    );
    assert_eq!(
        group.metadata["source_origins"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        row("instance/jargons/7").parents,
        ["instance/mai_messages/1"]
    );
    assert_eq!(
        row("instance/jargons/10").metadata["duplicate_of"],
        "instance/jargons/2"
    );
    assert_eq!(
        row("instance/person_info/1").actor,
        row("instance/individuals/i1").actor
    );
    assert_ne!(
        row("instance/person_info/1").actor,
        row("instance/person_info/2").actor
    );
    assert_eq!(row("instance/individuals/i1").text, "Same name · Old name");
    assert!(
        !serde_json::to_string(row("instance/individuals/i1"))
            .unwrap()
            .contains("hidden")
    );
    let reapplied = reviewed.source.clone().for_chat_import();
    assert_eq!(
        serde_json::to_value(&reapplied.entries).unwrap(),
        serde_json::to_value(&reviewed.source.entries).unwrap()
    );
    let (_temp, db) = installed(&reviewed);
    let snapshot = db.snapshot().unwrap();
    let library = snapshot.catalog(&studio());
    assert_eq!(library.len(), summary.life_knowledge);
    assert!(library.iter().any(|entry| entry.kind == Kind::Memory
        && entry.label == "unknown word"
        && entry.detail == "unknown word"));
    assert!(
        library
            .iter()
            .any(|entry| entry.kind == Kind::Person && entry.detail.contains("Navigator"))
    );
    assert!(
        !library
            .iter()
            .any(|entry| entry.detail.contains("original") || entry.detail.contains("obsolete"))
    );
    let scope = Scope {
        conversation: "g-1".into(),
        ..studio()
    };
    let local = snapshot.catalog(&scope);
    assert!(
        local
            .iter()
            .any(|entry| entry.kind == Kind::Expression && entry.detail == "Local expression")
    );
    assert!(local.iter().any(|entry| entry.kind == Kind::Jargon
        && entry.detail == "local meaning"
        && entry.evidence.len() == 2));
}

#[test]
fn previous_room_titles_leave_original_scope_and_history_intact() {
    let source = crate::inspect_upload("snapshot.zip", FIXTURE).unwrap();
    let group = Scope {
        conversation: "MaiBot · Group 1".into(),
        ..studio()
    };
    let direct = Scope {
        conversation: "MaiBot · Direct 1".into(),
        audience: Audience::Direct,
        ..studio()
    };
    let profile = BirthProfile {
        name: "Observer".into(),
        source: "maibot/webui-v1".into(),
        grants: [group.clone(), direct.clone()]
            .map(|scope| Grant {
                scope,
                can_send: true,
            })
            .to_vec(),
    };
    let tmp = private_dir().unwrap();
    let mut db =
        Ledger::create(tmp.path().join("legacy.db"), profile, &Now, Gate::Relevant).unwrap();
    let snapshot = db.snapshot().unwrap();
    let routes = source
        .entries
        .iter()
        .filter(|row| row.item.category == "legacy-message")
        .map(|row| {
            let origin = &row.origins[0];
            let to = if origin.audience == Some(Audience::Group) {
                group.clone()
            } else {
                direct.clone()
            };
            (
                origin.key.clone(),
                Route {
                    source_audience: to.audience.clone(),
                    to,
                    actors: BTreeMap::new(),
                },
            )
        })
        .collect();
    let map = Mapping {
        life: snapshot.birth().life_id,
        namespace: "previous".into(),
        routes,
        only: Some(BTreeSet::from([
            "instance/mai_messages/1".into(),
            "instance/mai_messages/3".into(),
        ])),
        exclude: BTreeSet::new(),
        birth_persona: None,
    };
    let mut prepared = transfer::prepare(&source, &map).unwrap();
    let peer = prepared
        .batch
        .items
        .iter_mut()
        .find(|item| item.scope == direct)
        .unwrap();
    peer.item.metadata["user_cardname"] = json!("Card");
    let plan = db.preview_import(&prepared.batch).unwrap();
    db.apply_import(&prepared.batch, &prepared.images, &plan.receipt, &Now)
        .unwrap();
    let revision = db.snapshot().unwrap().revision();
    assert_eq!(
        previous_room_title(&group, &db).unwrap().as_deref(),
        Some("room-a")
    );
    assert_eq!(
        previous_room_title(&direct, &db).unwrap().as_deref(),
        Some("Card")
    );
    assert_eq!(
        previous_room_title(
            &Scope {
                conversation: "MaiBot · Group 7 · Existing name".into(),
                ..studio()
            },
            &db
        )
        .unwrap()
        .as_deref(),
        Some("Existing name")
    );
    assert!(previous_room_title(&studio(), &db).unwrap().is_none());
    assert_eq!(db.snapshot().unwrap().revision(), revision);
    assert_eq!(db.archive_history(&group, 0, 10).unwrap().len(), 1);
    assert_eq!(db.archive_history(&direct, 0, 10).unwrap().len(), 1);
}

#[test]
fn language_counts_round_trip_without_inventing_definitions_or_usage() {
    use aionema_memory::learning::LanguageUse;
    use aionema_runtime::store::life_archive::NativeArchive;
    let reviewed = with_tables(
        "CREATE TABLE chat_sessions (id INTEGER PRIMARY KEY, session_id, platform, group_id);
         INSERT INTO chat_sessions VALUES (1,'g','test','g-1');
         CREATE TABLE mai_messages (id INTEGER PRIMARY KEY, message_id, platform, user_id, session_id, group_id, timestamp, processed_plain_text);
         INSERT INTO mai_messages VALUES (1,'m1','test','u-1','g','g-1',NULL,'A message');
         CREATE TABLE expressions (id INTEGER PRIMARY KEY, situation, style, count);
         INSERT INTO expressions VALUES (1,'Welcome','Hello there',15),(2,'Leave','Goodbye',0);
         CREATE TABLE jargons (id INTEGER PRIMARY KEY, scope_kind, content, meaning, is_jargon, archived, count);
         INSERT INTO jargons VALUES
            (1,'group','Port','Left side',1,0,42),
            (2,'group','Drift','',NULL,0,17),
            (3,'global','Helm','Steering wheel',1,0,NULL),
            (4,'group','Anchor','',NULL,0,0),
            (5,'group','Unused','Old meaning',1,1,400),
            (6,'group','Rejected','',0,0,500);",
    );
    let (temp, db) = installed(&reviewed);
    let verify = |db: &Ledger| {
        let snapshot = db.snapshot().unwrap();
        let catalog = snapshot.catalog(&studio());
        assert_eq!(catalog.len(), 6);
        for (label, kind, detail, count) in [
            ("Welcome", Kind::Expression, "Hello there", 15),
            ("Leave", Kind::Expression, "Goodbye", 1),
            ("Port", Kind::Jargon, "Left side", 42),
            ("Drift", Kind::Memory, "Drift", 17),
            ("Helm", Kind::Jargon, "Steering wheel", 1),
            ("Anchor", Kind::Memory, "Anchor", 1),
        ] {
            let item = catalog.iter().find(|row| row.label == label).unwrap();
            assert_eq!(item.kind, kind);
            assert_eq!(item.detail, detail);
            assert_eq!(
                item.language,
                Some(LanguageUse {
                    count,
                    interpreted_at: None
                })
            );
        }
        let chat = snapshot.catalog(&Scope {
            conversation: "g-1".into(),
            ..studio()
        });
        assert_eq!(chat.len(), 1);
        assert!(chat[0].language.is_none());
    };
    verify(&db);
    let archive = db.export_life_archive().unwrap();
    let path = temp.path().join("restored.db");
    Ledger::restore_life_archive(&path, &archive).unwrap();
    verify(&Ledger::open_read_only(&path).unwrap());

    let mut previous = serde_json::to_value(&archive).unwrap();
    for (label, count, interpreted_at) in [
        ("Port", 99, None),
        ("Drift", 17, Some(17)),
        ("Welcome", 0, None),
        ("Imported chat message", 1, None),
    ] {
        let mut modified = previous.clone();
        let versions = modified["snapshot"]["subject"]["library"]["versions"]
            .as_array_mut()
            .unwrap();
        let row = versions
            .iter_mut()
            .find(|row| row["label"] == label)
            .unwrap();
        row["language"] = json!({"count":count,"interpreted_at":interpreted_at});
        let forged: NativeArchive = serde_json::from_value(modified).unwrap();
        assert!(forged.info().is_err(), "{label}");
    }
    for row in previous["snapshot"]["subject"]["library"]["versions"]
        .as_array_mut()
        .unwrap()
    {
        row.as_object_mut().unwrap().remove("language");
    }
    let previous: NativeArchive = serde_json::from_value(previous).unwrap();
    let path = temp.path().join("old-version.db");
    Ledger::restore_life_archive(&path, &previous).unwrap();
    let db = Ledger::open_read_only(&path).unwrap();
    let state = db.snapshot().unwrap();
    let catalog = state.catalog(&studio());
    assert_eq!(catalog.len(), 6);
    assert!(catalog.iter().all(|row| row.language.is_none()));
    db.export_life_archive().unwrap();
}

#[test]
fn editing_an_imported_definition_preserves_its_source_count() {
    use aionema_runtime::store::{
        editor::{Edit, EditorIdentity},
        life_archive::NativeArchive,
    };
    let reviewed = with_tables(
        "CREATE TABLE chat_sessions (id INTEGER PRIMARY KEY, session_id, platform);
         CREATE TABLE jargons (id INTEGER PRIMARY KEY, scope_kind, content, meaning, count);
         INSERT INTO jargons VALUES (1,'global','Harbor','Shelter',12);",
    );
    let (_temp, mut db) = installed(&reviewed);
    let entry = db.snapshot().unwrap().catalog(&studio()).pop().unwrap();
    let mut operator = EditorIdentity {
        operator: "owner".into(),
        login: "test-session".into(),
        expected_branch: None,
    };
    operator.expected_branch = Some(
        db.enable_maintenance(&operator, &studio(), Now.now() + 1_000, &Now)
            .unwrap()
            .branch,
    );
    let edit = Edit {
        expected_version: entry.version,
        label: entry.label.clone(),
        detail: "Sheltered anchorage".into(),
        reason: "Synthetic correction".into(),
        image: None,
    };
    let edited = db
        .edit_catalog(&operator, &studio(), &entry.id, edit, &Now)
        .unwrap();
    assert_eq!(edited.item.language, entry.language);
    assert_eq!(edited.item.language.unwrap().count, 12);
    let archive = db.export_life_archive().unwrap();
    archive.info().unwrap();
    let mut payload = serde_json::to_value(&archive).unwrap();
    payload["snapshot"]["subject"]["library"]["versions"][1]["language"]["count"] = json!(13);
    let forged: NativeArchive = serde_json::from_value(payload).unwrap();
    assert!(forged.info().is_err());
}
