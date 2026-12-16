//! End-to-end file transfer through the installed importer's normal entry points.
use aionema_life::{Audience, BirthProfile, Grant, Scope};
use aionema_migration::{lifebundle, sha};
use aionema_runtime::{
    Clock, Gate,
    store::{Ledger, Lifecycle, chat::ChatInput},
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

// Synthetic 2x2 square, independent of any external backup or platform.
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0,
    0, 0, 253, 212, 154, 115, 0, 0, 0, 16, 73, 68, 65, 84, 120, 156, 99, 240, 88, 48, 27, 136, 24,
    32, 20, 0, 41, 22, 6, 13, 6, 118, 59, 33, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
const FIRST_TIME: i64 = 1_800_000_000_000;

struct At(i64);
impl Clock for At {
    fn now(&self) -> i64 {
        self.0
    }
}

struct Station {
    root: tempfile::TempDir,
    source: PathBuf,
    scope: Scope,
    outside: Scope,
}

fn private_dir(path: &Path) {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).unwrap();
}

impl Station {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("station");
        private_dir(&original);
        let source = original.join("life.db");
        let scope = Scope {
            platform: "console".into(),
            account: "local".into(),
            audience: Audience::Group,
            conversation: "Observatory".into(),
            topic: None,
        };
        let outside = Scope {
            platform: "telegram".into(),
            account: "synthetic-tokenless".into(),
            audience: Audience::Direct,
            conversation: "fixture-peer".into(),
            topic: None,
        };
        seed(&source, &[scope.clone(), outside.clone()]);
        let mut db = Ledger::open(&source).unwrap();
        db.receive_chat(
            message(
                &scope,
                "portable-image",
                "The blue diagram",
                Some(PNG.to_vec()),
            ),
            &At(FIRST_TIME + 1),
        )
        .unwrap();
        let mut private = message(&outside, "private-map", "The old map's private label", None);
        private.platform_fingerprint = Some("ab".repeat(32));
        db.receive_chat(private, &At(FIRST_TIME + 2)).unwrap();
        db.checkpoint().unwrap();
        let _instance = db
            .acquire(FIRST_TIME + 90_000, &At(FIRST_TIME + 3))
            .unwrap();
        fs::write(
            original.join("console.db"),
            b"machine-session-token-sentinel",
        )
        .unwrap();
        drop(db);
        Self {
            root,
            source,
            scope,
            outside,
        }
    }

    fn bundle(&self) -> PathBuf {
        self.root.path().join("observatory.lifebundle")
    }

    fn export(&self) -> Value {
        export(&self.source, &self.bundle())
    }
}

fn seed(path: &Path, scopes: &[Scope]) {
    let profile = BirthProfile {
        name: "Observer".into(),
        source: "synthetic native archive fixture".into(),
        grants: scopes
            .iter()
            .map(|scope| Grant {
                scope: scope.clone(),
                can_send: true,
            })
            .collect(),
    };
    let mut db = Ledger::create(path, profile, &At(FIRST_TIME), Gate::Relevant).unwrap();
    db.transition(Lifecycle::Active, &At(FIRST_TIME)).unwrap();
}

fn message(scope: &Scope, id: &str, text: &str, attachment: Option<Vec<u8>>) -> ChatInput {
    ChatInput {
        interaction: None,
        platform_fingerprint: None,
        reply_to: None,
        platform_media: None,
        id: id.into(),
        scope: scope.clone(),
        speaker: "synthetic-operator".into(),
        display: "Synthetic operator".into(),
        text: text.into(),
        addressed: true,
        platform_time: None,
        attachment,
    }
}

fn command(args: &[&OsStr]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aionema-import"));
    command.args(args);
    command
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn rejects(output: Output, reason: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains(reason),
        "expected {reason:?}: {stderr}"
    );
}

#[test]
fn one_file_restores_the_same_life_with_media_history_and_local_governance() {
    let station = Station::new();
    let manifest = station.export();
    assert_eq!(manifest["format"], "aionema-lifebundle");
    assert_eq!(manifest["version"], 1);
    let bundled = fs::read(station.bundle()).unwrap();
    let checked = success(
        command(&["life-inspect".as_ref(), station.bundle().as_os_str()])
            .output()
            .unwrap(),
    );
    assert_eq!(checked, manifest);
    let payload = member(&bundled, "life.json");
    assert!(!String::from_utf8_lossy(&payload).contains("machine-session-token-sentinel"));
    assert_eq!(manifest["members"]["life.json"]["sha256"], sha(&payload));
    rejects(
        command(&[
            "life-export".as_ref(),
            station.source.as_os_str(),
            station.bundle().as_os_str(),
        ])
        .output()
        .unwrap(),
        "exists",
    );
    assert_eq!(fs::read(station.bundle()).unwrap(), bundled);

    // The receiving computer has only the file. No preflight receipt, database or credentials.
    let receiver = tempfile::tempdir().unwrap();
    let received = receiver.path().join("portable.lifebundle");
    fs::copy(station.bundle(), &received).unwrap();
    let restore_by_name = || {
        command(&["life-restore".as_ref(), received.file_name().unwrap()])
            .current_dir(receiver.path())
            .output()
            .unwrap()
    };
    let restored = success(restore_by_name());
    assert_eq!(restored["restored"], true);
    assert_eq!(restored["disposition"], "restored");
    assert_eq!(restored["life"], manifest["archive"]["life"]);
    assert_eq!(restored["revision"], manifest["archive"]["revision"]);
    let expected_destination = receiver
        .path()
        .canonicalize()
        .unwrap()
        .join("aionema-restored")
        .join(restored["life"].as_str().unwrap());
    let installed = Path::new(restored["ledger"].as_str().unwrap());
    assert_eq!(installed, expected_destination.join("life.db"));
    assert!(!expected_destination.join("console.db").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(station.bundle()).unwrap().permissions().mode() & 0o077,
            0
        );
        assert_eq!(
            fs::metadata(installed).unwrap().permissions().mode() & 0o077,
            0
        );
        assert_eq!(
            fs::metadata(&expected_destination)
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
    }

    let mut ledger = Ledger::open(installed).unwrap();
    let snapshot = ledger.snapshot().unwrap();
    assert_eq!(snapshot.lifecycle(), Lifecycle::Active);
    assert_eq!(
        snapshot.event("portable-image").unwrap().text,
        "The blue diagram"
    );
    assert_eq!(
        snapshot.event("private-map").unwrap().scope,
        station.outside
    );
    let digest = sha(PNG);
    assert_eq!(
        ledger
            .chat_media(&station.scope, &digest)
            .unwrap()
            .unwrap()
            .1,
        PNG
    );
    assert!(
        ledger
            .chat_media(&station.outside, &digest)
            .unwrap()
            .is_none()
    );
    assert!(
        ledger
            .load_checkpoint(snapshot.revision() - 1)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        snapshot
            .grants()
            .iter()
            .find(|g| g.scope == station.outside)
            .map(|g| g.can_send),
        Some(false)
    );
    assert_eq!(
        snapshot
            .grants()
            .iter()
            .find(|g| g.scope == station.scope)
            .map(|g| g.can_send),
        Some(true)
    );
    assert!(
        ledger
            .seen_platform_message(&station.outside, "private-map", &"ab".repeat(32))
            .unwrap()
    );

    let latest = At(FIRST_TIME + 100_000);
    ledger.acquire(latest.0 + 5_000, &latest).unwrap();
    ledger
        .erase_evidence(
            snapshot.birth().life_id,
            &station.scope,
            "portable-image",
            &latest,
        )
        .unwrap();
    ledger
        .receive_chat(
            message(&station.scope, "after-restore", "A new local record", None),
            &latest,
        )
        .unwrap();
    let modified = ledger.snapshot().unwrap();
    drop(ledger);
    let retry = success(restore_by_name());
    assert_eq!(retry["restored"], false);
    assert_eq!(retry["disposition"], "preserved");
    assert_eq!(retry["life"], restored["life"]);
    assert_eq!(retry["revision"], modified.revision());
    assert_eq!(retry["committed_at"], modified.committed_at());
    let ledger = Ledger::open_read_only(installed).unwrap();
    assert!(ledger.snapshot().unwrap().event("portable-image").is_none());
    assert!(
        ledger
            .chat_media(&station.scope, &digest)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        ledger
            .snapshot()
            .unwrap()
            .event("after-restore")
            .unwrap()
            .text,
        "A new local record"
    );
}

#[test]
fn opting_in_without_eligible_observations_preserves_the_v1_file() {
    let station = Station::new();
    let ordinary = station.export();
    let requested = station.root.path().join("requested.lifebundle");
    let manifest = success(
        command(&[
            "life-export".as_ref(),
            station.source.as_os_str(),
            requested.as_os_str(),
            "--with-personality".as_ref(),
        ])
        .output()
        .unwrap(),
    );
    assert_eq!(manifest, ordinary);
    assert_eq!(manifest["version"], 1);
    assert!(
        manifest["archive"]["counts"]
            .get("personality_rooms")
            .is_none()
    );
    assert_eq!(
        fs::read(requested).unwrap(),
        fs::read(station.bundle()).unwrap()
    );
}

#[test]
fn malformed_zip_headers_and_unrecognized_data_fail_before_installation() {
    let station = Station::new();
    station.export();
    let source = fs::read(station.bundle()).unwrap();
    let destination = station.root.path().join("unoccupied");
    let invalid = |bytes: &[u8]| {
        assert!(lifebundle::inspect_bytes(bytes).is_err());
        assert!(lifebundle::restore_bytes(bytes, &destination).is_err());
        assert!(!destination.exists());
    };
    invalid(&source[..source.len() - 1]);
    let mut local = source.clone();
    local[30..33].copy_from_slice(b"../");
    invalid(&local);
    let mut encrypted = source.clone();
    encrypted[6] |= 1;
    invalid(&encrypted);
    let mut changed_size = source.clone();
    changed_size[22] ^= 1;
    invalid(&changed_size);

    let metadata = member(&source, "manifest.json");
    let data = member(&source, "life.json");
    // Both versions share one profile and the same two members. A v1 payload
    // cannot become v2 by relabeling its manifest or claiming an extra room.
    let mut renamed: lifebundle::Manifest = serde_json::from_slice(&metadata).unwrap();
    renamed.version = 2;
    invalid(&pack(&serde_json::to_vec(&renamed).unwrap(), &data, false));
    renamed.archive.counts.insert("personality_rooms".into(), 1);
    let mismatch = pack(&serde_json::to_vec(&renamed).unwrap(), &data, false);
    assert!(
        lifebundle::inspect_bytes(&mismatch)
            .unwrap_err()
            .to_string()
            .contains("payload version")
    );
    invalid(&mismatch);
    renamed.version = 1;
    invalid(&pack(&serde_json::to_vec(&renamed).unwrap(), &data, false));
    for name in [
        "hidden/",
        "../life.json",
        "sub/../../life.json",
        "sub\\life.json",
    ] {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(&metadata).unwrap();
        if name.ends_with('/') {
            zip.add_directory(name, opts).unwrap();
        } else {
            zip.start_file(name, opts).unwrap();
            zip.write_all(&data).unwrap();
        }
        invalid(&zip.finish().unwrap().into_inner());
    }

    // A rewritten checksum alone cannot authorize extra snapshot fields, duplicate
    // table keys or a native payload that disagrees with its journal.
    let text = String::from_utf8(data).unwrap();
    for (before, after) in [
        (r#""snapshot":{"#, r#""snapshot":{"unknown_field":1,"#),
        (r#""records":{"#, r#""records":{"journal":[],"#),
        (r#""wall_floor":18"#, r#""wall_floor":17"#),
    ] {
        let modified = text.replacen(before, after, 1);
        assert_ne!(modified, text);
        let mut manifest: lifebundle::Manifest = serde_json::from_slice(&metadata).unwrap();
        manifest.members.life.sha256 = sha(modified.as_bytes());
        manifest.members.life.size = modified.len() as u64;
        invalid(&pack(
            &serde_json::to_vec(&manifest).unwrap(),
            modified.as_bytes(),
            false,
        ));
    }
}

#[test]
fn retry_recovers_an_interrupted_transaction_and_keeps_the_installed_subject() {
    let station = Station::new();
    station.export();
    let work = station.root.path().join("work");
    let first = restore(&station.bundle(), &work);
    let interrupted = station.root.path().join("interrupted");
    private_dir(&interrupted);
    // Capture the database and rollback journal at a write interrupted before commit.
    let mut db = rusqlite::Connection::open(work.join("life.db")).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute("DELETE FROM life", []).unwrap();
    tx.cache_flush().unwrap();
    for name in ["life.db", "life.db-journal"] {
        fs::copy(work.join(name), interrupted.join(name)).unwrap();
    }
    tx.rollback().unwrap();
    let report = restore(&station.bundle(), &interrupted);
    assert_eq!(report["disposition"], "preserved");
    assert_eq!(report["life"], first["life"]);
    assert_eq!(report["revision"], first["revision"]);
    assert!(!interrupted.join("life.db-journal").exists());
    let restored = Ledger::open_read_only(interrupted.join("life.db")).unwrap();
    assert!(
        restored
            .snapshot()
            .unwrap()
            .event("portable-image")
            .is_some()
    );
}

fn member(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut data = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut data).unwrap();
    data
}

fn pack(manifest: &[u8], payload: &[u8], third_member: bool) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default();
    zip.start_file("manifest.json", opts).unwrap();
    zip.write_all(manifest).unwrap();
    zip.start_file("life.json", opts).unwrap();
    zip.write_all(payload).unwrap();
    if third_member {
        zip.start_file("unmanifested.json", opts).unwrap();
        zip.write_all(b"{}").unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn corruption_or_competing_life_never_installs_or_replaces_a_ledger() {
    let station = Station::new();
    let mut manifest = station.export();
    let source = fs::read(station.bundle()).unwrap();
    let mut payload = member(&source, "life.json");
    let metadata = member(&source, "manifest.json");
    let corrupted = station.root.path().join("corrupted.lifebundle");
    let destination = station.root.path().join("unoccupied");

    let index = payload.len() / 2;
    payload[index] ^= 1;
    fs::write(&corrupted, pack(&metadata, &payload, false)).unwrap();
    let attempt = || {
        command(&[
            "life-restore".as_ref(),
            corrupted.as_os_str(),
            destination.as_os_str(),
        ])
        .output()
        .unwrap()
    };
    rejects(attempt(), "payload checksum");
    assert!(!destination.exists());
    payload[index] ^= 1;

    fs::write(&corrupted, pack(&metadata, &payload, true)).unwrap();
    rejects(attempt(), "unexpected ZIP entries");
    manifest["version"] = json!(999);
    fs::write(
        &corrupted,
        pack(&serde_json::to_vec(&manifest).unwrap(), &payload, false),
    )
    .unwrap();
    rejects(attempt(), "format, version or profile");
    manifest["version"] = json!(1);
    manifest["archive"]["life"] = json!("0be95e31-a9da-4792-8d75-f40708475072");
    fs::write(
        &corrupted,
        pack(&serde_json::to_vec(&manifest).unwrap(), &payload, false),
    )
    .unwrap();
    rejects(attempt(), "identity or summary");
    assert!(!destination.exists());

    let expanded = (metadata.len() + payload.len()) as u64;
    assert!(lifebundle::inspect_bytes_bounded(&source, expanded - 1).is_err());
    assert!(lifebundle::restore_bytes_bounded(&source, &destination, expanded - 1).is_err());
    assert!(!destination.exists());
    let inspected = lifebundle::inspect_bytes_bounded(&source, expanded).unwrap();
    assert_eq!(inspected.expanded_size().unwrap(), expanded);

    private_dir(&destination);
    let occupied = destination.join("life.db");
    seed(&occupied, std::slice::from_ref(&station.scope));
    let previous = fs::read(&occupied).unwrap();
    rejects(
        command(&[
            "life-restore".as_ref(),
            station.bundle().as_os_str(),
            destination.as_os_str(),
        ])
        .output()
        .unwrap(),
        "different life",
    );
    assert_eq!(fs::read(&occupied).unwrap(), previous);
}

#[test]
fn repeated_import_preserves_native_and_previously_restored_files_byte_for_byte() {
    let station = Station::new();
    let (manifest, bytes) = lifebundle::encode(&station.source).unwrap();
    let expanded = manifest.expanded_size().unwrap();
    let open = || lifebundle::open_bounded(&bytes, expanded).unwrap();
    let fixture = open();
    assert_eq!(fixture.life(), manifest.archive.life);
    let target = station.root.path().join("receiving");
    let installed = fixture.install(&target).unwrap();
    assert_eq!(installed.disposition, lifebundle::Disposition::Restored);
    for path in [&station.source, &installed.ledger] {
        let before = fs::read(path).unwrap();
        let repeated = open().install(path.parent().unwrap()).unwrap();
        assert_eq!(repeated.disposition, lifebundle::Disposition::Preserved);
        assert_eq!(repeated.revision, manifest.archive.revision);
        assert_eq!(repeated.life, manifest.archive.life);
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn restore_leaves_orphaned_settings_and_sqlite_sidecars_untouched() {
    let station = Station::new();
    let bytes = lifebundle::export_bytes(&station.source).unwrap();
    for name in [
        "life.db-wal",
        "life.db-shm",
        "life.db-journal",
        "console.db",
        "console.db-wal",
    ] {
        let target = station.root.path().join(format!("case-{name}"));
        private_dir(&target);
        let occupied = target.join(name);
        fs::write(&occupied, b"local-only").unwrap();
        assert!(lifebundle::restore_bytes(&bytes, &target).is_err());
        assert!(!target.join("life.db").exists());
        assert_eq!(fs::read(occupied).unwrap(), b"local-only");
    }
}

#[cfg(unix)]
#[test]
fn restore_rejects_linked_destinations_and_shared_writable_directories() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let station = Station::new();
    let bytes = lifebundle::export_bytes(&station.source).unwrap();
    let root = station.root.path();
    let linked = root.join("linked");
    let destination = root.join("destination");
    private_dir(&destination);
    symlink(&destination, &linked).unwrap();
    assert!(lifebundle::restore_bytes(&bytes, &linked).is_err());
    assert!(!destination.join("life.db").exists());
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o770)).unwrap();
    assert!(lifebundle::restore_bytes(&bytes, &destination).is_err());
    assert!(!destination.join("life.db").exists());
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&station.source, destination.join("life.db")).unwrap();
    assert!(lifebundle::restore_bytes(&bytes, &destination).is_err());
    let target = root.join("valid");
    lifebundle::restore_bytes(&bytes, &target).unwrap();
    let original = fs::read(&station.source).unwrap();
    symlink(&station.source, target.join("life.db-journal")).unwrap();
    assert!(lifebundle::restore_bytes(&bytes, &target).is_err());
    assert_eq!(fs::read(&station.source).unwrap(), original);
}

fn race(archive: &Path, destination: &Path) -> [Value; 2] {
    let mut restore = command(&[
        "life-restore".as_ref(),
        archive.as_os_str(),
        destination.as_os_str(),
    ]);
    restore.stdout(Stdio::piped()).stderr(Stdio::piped());
    let one = restore.spawn().unwrap();
    let two = restore.spawn().unwrap();
    [
        success(one.wait_with_output().unwrap()),
        success(two.wait_with_output().unwrap()),
    ]
}

#[test]
fn concurrent_restores_to_one_target_publish_exactly_once() {
    let station = Station::new();
    station.export();
    let destination = station.root.path().join("restored");
    let [one, two] = race(&station.bundle(), &destination);
    assert_eq!(one["life"], two["life"]);
    assert_ne!(one["restored"], two["restored"]);
    assert_eq!(fs::read_dir(&destination).unwrap().count(), 1);
}

#[test]
fn concurrent_successors_apply_an_erasure_once_and_older_files_cannot_reverse_it() {
    let station = Station::new();
    station.export();
    let destination = station.root.path().join("restored");
    let original = restore(&station.bundle(), &destination);
    let mut source = Ledger::open(&station.source).unwrap();
    let life = source.snapshot().unwrap().birth().life_id;
    source
        .erase_evidence(life, &station.scope, "portable-image", &At(FIRST_TIME + 4))
        .unwrap();
    drop(source);
    let newer = station.root.path().join("after-erasure.lifebundle");
    let manifest = export(&station.source, &newer);
    let payload = member(&fs::read(&newer).unwrap(), "life.json");
    assert!(!String::from_utf8_lossy(&payload).contains("The blue diagram"));
    let reports = race(&newer, &destination);
    let mut states = reports
        .each_ref()
        .map(|report| report["disposition"].as_str().unwrap());
    states.sort_unstable();
    assert_eq!(states, ["advanced", "preserved"]);
    for report in reports {
        assert_eq!(report["life"], original["life"]);
        assert_eq!(report["revision"], manifest["archive"]["revision"]);
    }
    let older = restore(&station.bundle(), &destination);
    assert_eq!(older["disposition"], "preserved");
    assert_eq!(older["revision"], manifest["archive"]["revision"]);
    let db = Ledger::open_read_only(destination.join("life.db")).unwrap();
    let snapshot = db.snapshot().unwrap();
    assert!(snapshot.event("portable-image").is_none());
    assert!(snapshot.event("private-map").is_some());
    assert!(db.chat_media(&station.scope, &sha(PNG)).unwrap().is_none());
    assert!(
        db.load_checkpoint(original["revision"].as_i64().unwrap() - 1)
            .unwrap()
            .is_none()
    );
}

fn restore(archive: &Path, destination: &Path) -> Value {
    success(
        command(&[
            "life-restore".as_ref(),
            archive.as_os_str(),
            destination.as_os_str(),
        ])
        .output()
        .unwrap(),
    )
}

fn export(source: &Path, archive: &Path) -> Value {
    success(
        command(&[
            "life-export".as_ref(),
            source.as_os_str(),
            archive.as_os_str(),
        ])
        .output()
        .unwrap(),
    )
}

#[test]
fn a_pristine_copy_advances_in_place_and_diverged_copies_are_kept() {
    let station = Station::new();
    let earliest = station.export();
    let older = station.bundle();
    let pristine = station.root.path().join("pristine");
    let edited = station.root.path().join("edited");
    let sibling = station.root.path().join("sibling");
    let saved = station.root.path().join("saved");
    let pristine_start = restore(&older, &pristine);
    let patched_start = restore(&older, &edited);
    restore(&older, &sibling);
    let saved_start = restore(&older, &saved);
    // Saving a checkpoint changes a table without advancing the head revision.
    let mut saved_ledger = Ledger::open(saved.join("life.db")).unwrap();
    let checkpoint = saved_ledger.checkpoint().unwrap();
    assert_eq!(
        checkpoint.revision(),
        saved_start["revision"].as_i64().unwrap()
    );
    drop(saved_ledger);

    let source_next = station.root.path().join("newer.lifebundle");
    let patched_ledger = Path::new(patched_start["ledger"].as_str().unwrap());
    let mut local = Ledger::open(patched_ledger).unwrap();
    let patched_life = local.snapshot().unwrap().birth().life_id;
    local
        .erase_evidence(
            patched_life,
            &station.scope,
            "portable-image",
            &At(FIRST_TIME + 4),
        )
        .unwrap();
    local
        .receive_chat(
            message(&station.scope, "local-note", "A local edit", None),
            &At(FIRST_TIME + 5),
        )
        .unwrap();
    let patched_revision = local.snapshot().unwrap().revision();
    drop(local);

    // At the same timestamp and operation, the sibling writes different content.
    // The destination restored from that sibling is pristine but has a different ancestry anchor.
    let sibling_ledger = sibling.join("life.db");
    let mut side = Ledger::open(&sibling_ledger).unwrap();
    side.receive_chat(
        message(&station.scope, "first-update", "A divergent note", None),
        &At(FIRST_TIME + 4),
    )
    .unwrap();
    drop(side);
    let sibling_file = station.root.path().join("sibling.lifebundle");
    export(&sibling_ledger, &sibling_file);
    let pristine_sibling = station.root.path().join("pristine-sibling");
    let divergent = restore(&sibling_file, &pristine_sibling);

    let mut src = Ledger::open(&station.source).unwrap();
    for (offset, id) in ["first-update", "next-update", "third-update"]
        .into_iter()
        .enumerate()
    {
        src.receive_chat(
            message(&station.scope, id, "A source update", None),
            &At(FIRST_TIME + 4 + offset as i64),
        )
        .unwrap();
    }
    drop(src);
    let latest = export(&station.source, &source_next);
    assert!(latest["archive"]["revision"].as_i64() > Some(patched_revision));

    let installed = Path::new(pristine_start["ledger"].as_str().unwrap());
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(installed).unwrap().ino()
    };
    let advanced = restore(&source_next, &pristine);
    assert_eq!(advanced["disposition"], "advanced");
    assert_eq!(advanced["life"], earliest["archive"]["life"]);
    assert_eq!(advanced["revision"], latest["archive"]["revision"]);
    let ledger = Ledger::open_read_only(installed).unwrap();
    assert!(ledger.snapshot().unwrap().event("third-update").is_some());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(installed).unwrap().ino(), inode);
    }
    let stale = restore(&older, &pristine);
    assert_eq!(stale["disposition"], "preserved");
    assert_eq!(stale["revision"], advanced["revision"]);

    let kept = restore(&source_next, &saved);
    assert_eq!(kept["disposition"], "preserved");
    assert_eq!(kept["revision"], saved_start["revision"]);
    assert_eq!(
        Ledger::open_read_only(saved.join("life.db"))
            .unwrap()
            .load_checkpoint(checkpoint.revision())
            .unwrap(),
        Some(checkpoint)
    );

    let preserved = restore(&source_next, &edited);
    assert_eq!(preserved["disposition"], "preserved");
    assert_eq!(preserved["revision"], patched_revision);
    let local = Ledger::open_read_only(patched_ledger)
        .unwrap()
        .snapshot()
        .unwrap();
    assert!(local.event("portable-image").is_none());
    assert!(local.event("local-note").is_some());
    assert!(local.event("third-update").is_none());

    let conflict = restore(&source_next, &pristine_sibling);
    assert_eq!(conflict["disposition"], "preserved");
    assert_eq!(conflict["revision"], divergent["revision"]);
    let sibling_snapshot = Ledger::open_read_only(pristine_sibling.join("life.db"))
        .unwrap()
        .snapshot()
        .unwrap();
    assert_eq!(
        sibling_snapshot.event("first-update").unwrap().text,
        "A divergent note"
    );
}
