//! No model payloads are generated here. These fixtures exercise admission
//! failures, private staging and atomic publication of ordinary text only.
use super::*;

fn synthetic_pins() -> Fingerprints {
    Fingerprints {
        schema: rank::SCHEMA.into(),
        synthetic_only: true,
        ethos_sha256: hash(b"core"),
        ethos_config_sha256: hash(b"config"),
        projection_sha256: hash(b"projection"),
        e5_sha256: hash(b"encoder"),
        tokenizer_sha256: hash(b"tokenizer"),
        extractor_sha256: extractor_hash().unwrap(),
        train_sha256: hash(b"synthetic a"),
        valid_sha256: hash(b"synthetic b"),
    }
}

#[test]
fn workstation_file_requires_true_synthetic_flag_and_matching_extractor() {
    let pins = synthetic_pins();
    let mut json = serde_json::to_value(&pins).unwrap();
    let original = serde_json::to_string(&json).unwrap();
    assert_eq!(features(original.as_bytes()).unwrap(), pins);
    let duplicate = original.replacen('{', r#"{"synthetic_only":true,"#, 1);
    assert!(features(duplicate.as_bytes()).is_err());
    assert!(features(b"[]").is_err());
    for (field, wrong) in [
        ("schema", json!(rank::MODEL_SCHEMA)),
        ("synthetic_only", json!(false)),
        ("tokenizer_sha256", json!("invalid")),
        ("valid_sha256", json!(pins.train_sha256)),
        ("extractor_sha256", json!(hash(b"earlier extractor"))),
        ("extra", json!(false)),
    ] {
        json[field] = wrong;
        assert!(features(&serde_json::to_vec(&json).unwrap()).is_err());
        json = serde_json::to_value(&pins).unwrap();
    }
}

#[test]
fn cli_authenticates_the_complete_zip_before_inspecting_it_or_installing() {
    let tmp = tempfile::tempdir().unwrap();
    let pins = tmp.path().join("features.json");
    fs::write(&pins, serde_json::to_vec(&synthetic_pins()).unwrap()).unwrap();
    let package = tmp.path().join("empty.zip");
    let payload = b"synthetic rejection";
    fs::write(&package, payload).unwrap();
    let output = tmp.path().join("never-installed");
    let check = |digest: &str| {
        let args: Vec<OsString> = vec![
            "verify-memory-ranker".into(),
            "missing-core".into(),
            "missing-e5".into(),
            pins.clone().into_os_string(),
            package.clone().into_os_string(),
            digest.into(),
            "--install".into(),
            output.clone().into_os_string(),
        ];
        let error = crate::run(&args).unwrap_err();
        assert!(!output.exists());
        error.to_string()
    };
    assert!(check("123").contains("64-digit"));
    assert!(check(&hash(b"wrong")).contains("SHA-256 mismatch"));
    assert!(check(&hash(payload).to_uppercase()).contains("ZIP envelope"));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
}

#[test]
fn input_and_target_types_are_checked_before_use() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("text");
    fs::write(&path, b"testing").unwrap();
    assert!(read_input(&path, 6).is_err());
    assert!(read_input(tmp.path(), 1024).is_err());
    assert_eq!(read_input(&path, 7).unwrap(), b"testing");
    let core = tmp.path().join("core");
    let encoder = tmp.path().join("encoder");
    fs::create_dir(&core).unwrap();
    fs::create_dir(&encoder).unwrap();
    assert!(staging::destination(&core.join("new"), &core, &encoder).is_err());
    assert!(staging::destination(&encoder.join("new"), &core, &encoder).is_err());
    assert!(staging::destination(&path, &core, &encoder).is_err());
    #[cfg(unix)]
    {
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_input(&link, 7).is_err());
        assert!(staging::destination(&link, &core, &encoder).is_err());
    }
}

#[test]
#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android"
))]
fn publish_private_directory_once_even_if_another_process_claims_the_name() {
    let root = staging::private(None).unwrap();
    let path = root.path().join("new");
    let first = staging::private(Some(&path)).unwrap();
    staging::write(first.path(), "note.txt", b"inert text").unwrap();
    assert!(staging::write(first.path(), "note.txt", b"replacement").is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in [first.path().to_path_buf(), first.path().join("note.txt")] {
            assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o077, 0);
        }
    }
    fs::create_dir(&path).unwrap();
    assert!(staging::publish(first, &path).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    let target = root.path().join("fresh");
    let second = staging::private(Some(&target)).unwrap();
    staging::write(second.path(), "note.txt", b"inert text").unwrap();
    staging::publish(second, &target).unwrap();
    assert_eq!(fs::read(target.join("note.txt")).unwrap(), b"inert text");
}
