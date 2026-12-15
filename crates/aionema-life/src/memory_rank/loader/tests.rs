use super::*;
use serde_json::{Value, json};

fn fingerprints() -> Fingerprints {
    Fingerprints {
        schema: crate::memory_rank::SCHEMA.into(),
        synthetic_only: true,
        ethos_sha256: "1".repeat(64),
        ethos_config_sha256: "2".repeat(64),
        projection_sha256: "3".repeat(64),
        e5_sha256: "4".repeat(64),
        tokenizer_sha256: "5".repeat(64),
        extractor_sha256: "6".repeat(64),
        train_sha256: "7".repeat(64),
        valid_sha256: "8".repeat(64),
    }
}

fn metadata() -> Value {
    let shapes: BTreeMap<_, _> = TENSORS.iter().copied().collect();
    json!({
        "schema": MODEL_SCHEMA, "features": fingerprints(), "shapes": shapes,
        "dtype":"float32", "activation":"silu", "heads":HEADS,
        "current_mask_column":408, "past_mask_column":409, "seed":SEED,
        "selected_epoch":1, "validation_loss":1.0, "torch":"synthetic", "calibrated":false
    })
}

#[test]
fn config_binds_every_fingerprint_and_operator() {
    assert_eq!(
        TENSORS
            .iter()
            .map(|(_, dims)| dims.iter().product::<usize>())
            .sum::<usize>(),
        PARAMETERS
    );
    let check = |doc: Value| {
        let config: Config = json(CONFIG, &serde_json::to_vec(&doc).unwrap(), ABI)?;
        config.check(&fingerprints())
    };
    check(metadata()).unwrap();
    for field in serde_json::to_value(fingerprints())
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
    {
        let mut changed = metadata();
        changed["features"][field] = if field == "synthetic_only" {
            json!(false)
        } else {
            json!("b".repeat(64))
        };
        assert_eq!(check(changed), Err(PINS));
    }
    for (field, value) in [
        ("calibrated", json!(true)),
        ("activation", json!("relu")),
        ("dtype", json!("float16")),
        ("current_mask_column", json!(409)),
        ("heads", json!(["use", "relevance", "mention", "personal"])),
        ("selected_epoch", json!(0)),
        ("checkpoint", json!("last.pt")),
    ] {
        let mut changed = metadata();
        changed[field] = value;
        assert_eq!(check(changed), Err(ABI));
    }
    let mut changed = metadata();
    changed["shapes"]["body.0.weight"] = json!([X, 256]);
    assert_eq!(check(changed), Err(ABI));
    assert!(tensors(b"not a safetensors payload").is_err());
}

#[test]
fn manifest_is_an_exact_map_with_unique_keys() {
    for data in [
        r#"{}"#,
        r#"{"ranker.json":{},"ranker.json":{}}"#,
        r#"{"ranker.json":{"bytes":2,"bytes":3,"sha256":"a"}}"#,
        r#"{"ranker.json":[2,"a"]}"#,
    ] {
        assert!(manifest(data.as_bytes()).is_err());
    }
    let record = json!({"bytes":1, "sha256":"a".repeat(64)});
    let mut doc = json!({
        "ranker.json": record,
        "golden.json": record,
        "ranker.safetensors": record,
    });
    let checked = |value: &Value| manifest(&serde_json::to_vec(value).unwrap());
    assert!(checked(&doc).is_ok());
    doc["ranker.json"]["sha256"] = json!("A".repeat(64));
    assert!(checked(&doc).is_err());
    doc["ranker.json"] = record.clone();
    doc.as_object_mut().unwrap().remove(MODEL);
    doc["../ranker.safetensors"] = record;
    assert!(checked(&doc).is_err());
}

struct Directory(std::path::PathBuf);

impl Directory {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("ranker-rejection-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let mut records = serde_json::Map::new();
        // Deliberately malformed artifacts. No weights or training data.
        for name in &MEMBERS[1..] {
            fs::write(root.join(name), b"{}").unwrap();
            records.insert(
                (*name).to_string(),
                json!({"bytes":2,"sha256":assets::hash(b"{}")}),
            );
        }
        fs::write(root.join(MANIFEST), serde_json::to_vec(&records).unwrap()).unwrap();
        Self(root)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn refuse_extra_files_and_verify_exact_length_and_digest_before_parsing() {
    let dir = Directory::new();
    let load_error = || Ranker::load(&dir.0, &fingerprints()).err();
    assert_eq!(load_error(), Some(ABI));
    fs::write(dir.0.join(CONFIG), b"[]").unwrap();
    assert_eq!(load_error(), Some(INTEGRITY));
    fs::write(dir.0.join(CONFIG), b"{} ").unwrap();
    assert_eq!(load_error(), Some(INTEGRITY));
    fs::write(dir.0.join("last.pt"), b"excluded").unwrap();
    assert_eq!(load_error(), Some(DIRECTORY));
}

#[cfg(unix)]
#[test]
fn reject_links_even_if_the_target_has_the_expected_bytes() {
    let dir = Directory::new();
    fs::remove_file(dir.0.join(CONFIG)).unwrap();
    std::os::unix::fs::symlink(dir.0.join(GOLDEN), dir.0.join(CONFIG)).unwrap();
    assert_eq!(Ranker::load(&dir.0, &fingerprints()).err(), Some(DIRECTORY));
    fs::remove_file(dir.0.join(CONFIG)).unwrap();
    fs::hard_link(dir.0.join(GOLDEN), dir.0.join(CONFIG)).unwrap();
    assert_eq!(Ranker::load(&dir.0, &fingerprints()).err(), Some(DIRECTORY));
}
