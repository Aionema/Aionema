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
    assert!(matches!(
        inspect(&zip, studio(), &Now),
        Err(Error::Invalid("expanded backup exceeds 512 MiB"))
    ));
}

#[test]
fn birth_config_only_accepts_a_selected_persona_and_ignores_saved_profiles() {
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
