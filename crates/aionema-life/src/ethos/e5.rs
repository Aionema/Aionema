//! Frozen multilingual E5 text frontend for local, explicitly authorized experiments.
//! The training handoff stays separate from the original Ethos bundle. No code
//! from either directory is executed and loading never contacts a model hub.
mod encoder;
pub use encoder::{Encoder, Encoding};

use super::{
    Error, Result,
    assets::{self, LoadedCore, MemoryProjection, document, hash, open_asset, read_small},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

const E5_ID: &str = "intfloat/multilingual-e5-small";
const REVISION: &str = "614241f622f53c4eeff9890bdc4f31cfecc418b3";
const SNAPSHOT: &str = "e5-snapshot/models--intfloat--multilingual-e5-small";
const REFERENCE: &str = "reference/synthetic_reference.json";
const WEIGHTS: &str = "1a55775f53449dac10a2bcbc312469fac40b96d53198c407081a831f81c98477";
const TOKENIZER: &str = "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39";
const RETRIEVAL: &str = "causal-centered-top4-v1";
const FRONTEND: &str = "e5-small-bert-cpu-fp32-768-512-256-v1";

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct TextDescriptor {
    pub encoder_id: String,
    pub revision: String,
    pub frontend: String,
    pub retriever: String,
    pub inventory_sha256: String,
    pub weights_sha256: String,
    pub tokenizer_sha256: String,
    pub projection_sha256: String,
    pub binding_sha256: String,
}

pub struct Bundle {
    pub core: LoadedCore,
    pub projection: MemoryProjection,
    pub encoder: Encoder,
    pub descriptor: TextDescriptor,
    reference: Option<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    bytes: u64,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    model_id: String,
    revision: String,
    files: BTreeMap<String, Entry>,
}

impl Inventory {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let inv: Self = serde_json::from_value(document("inventory.json", bytes)?)
            .map_err(|_| Error::new("invalid E5 inventory"))?;
        if inv.model_id != E5_ID || inv.revision != REVISION {
            return Err(Error::new("unsupported E5 model or snapshot revision"));
        }
        let count = inv
            .files
            .values()
            .try_fold(0_u64, |total, file| total.checked_add(file.bytes));
        if inv.files.len() > 128
            || !matches!(count, Some(1..=536_870_912))
            || inv.files.values().any(|e| {
                e.bytes == 0
                    || e.sha256.len() != 64
                    || !e
                        .sha256
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            })
        {
            return Err(Error::new("invalid E5 file digest, count or size"));
        }
        Ok(inv)
    }
    fn pin(&self, path: &str) -> Result<&str> {
        self.files
            .get(path)
            .map(|p| p.sha256.as_str())
            .ok_or_else(|| Error::new(format!("missing E5 asset: {path}")))
    }
}

impl Entry {
    fn read(&self, root: &Path, path: &str, limit: u64) -> Result<Vec<u8>> {
        let file = open_asset(root, path)?;
        if self.bytes > limit
            || file
                .metadata()
                .map_err(|_| Error::new("cannot inspect E5 asset"))?
                .len()
                != self.bytes
        {
            return Err(Error::new(format!("unexpected E5 asset size: {path}")));
        }
        let mut bytes = Vec::with_capacity(self.bytes as usize + 1);
        file.take(self.bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::new("cannot read E5 asset"))?;
        if bytes.len() as u64 != self.bytes || hash(&bytes) != self.sha256 {
            return Err(Error::new(format!("E5 SHA-256 mismatch: {path}")));
        }
        Ok(bytes)
    }
}

impl Bundle {
    /// Verify the detached inventory, frozen snapshot and matching core. The
    /// model and tokenizer are decoded from the same bytes whose hashes passed.
    pub fn open(ethos_root: &Path, e5_root: &Path) -> Result<Self> {
        let root = e5_root
            .canonicalize()
            .map_err(|_| Error::new("E5 handoff directory unavailable"))?;
        let data = read_small(
            open_asset(&root, "inventory.json")?,
            "inventory.json",
            1024 * 1024,
        )?;
        let inv = Inventory::parse(&data)?;
        let snapshot = format!("{SNAPSHOT}/snapshots/{REVISION}");
        let weights_path = format!("{snapshot}/model.safetensors");
        let tokenizer_path = format!("{snapshot}/tokenizer.json");
        let config_path = format!("{snapshot}/config.json");
        let reference_path = format!("{SNAPSHOT}/refs/main");
        if inv.pin(&weights_path)? != WEIGHTS || inv.pin(&tokenizer_path)? != TOKENIZER {
            return Err(Error::new(
                "E5 weights or tokenizer do not match the supported revision",
            ));
        }
        inv.pin(&config_path)?;
        inv.pin(&reference_path)?;
        for name in [
            "special_tokens_map.json",
            "tokenizer_config.json",
            "sentencepiece.bpe.model",
        ] {
            inv.pin(&format!("{snapshot}/{name}"))?;
        }
        let mut paired = Vec::new();
        for key in [
            "TRAINING_CONFIG.yaml",
            "feature_schema.json",
            "memory_projection.safetensors",
        ] {
            paired.push((key, inv.pin(&format!("retriever/configs/{key}"))?));
        }
        let (core, projection) = assets::paired_core(ethos_root, E5_ID, REVISION, &paired)?;
        let mut config = vec![];
        let mut tokenizer = vec![];
        let mut reference = None;
        // Check all declared files, including ancillary source and reference
        // records, as inert data. Defer the large weight allocation until last.
        for (path, entry) in &inv.files {
            if path == &weights_path {
                continue;
            }
            let bytes = entry.read(&root, path, 32 << 20)?;
            if path == &config_path {
                config = bytes;
            } else if path == &tokenizer_path {
                tokenizer = bytes;
            } else if path == REFERENCE {
                reference = Some(bytes);
            } else if path == &reference_path && bytes != REVISION.as_bytes() {
                return Err(Error::new("E5 snapshot ref differs from the inventory"));
            }
        }
        let weights = inv.files[&weights_path].read(&root, &weights_path, 480 << 20)?;
        let encoder = Encoder::load(&config, &tokenizer, weights)?;
        let inventory_sha256 = hash(&data);
        let binding_sha256 = hash(
            &serde_json::to_vec(&(
                "aionema-ethos-text-v1",
                FRONTEND,
                RETRIEVAL,
                core.descriptor(),
                &inventory_sha256,
            ))
            .map_err(|_| Error::new("cannot bind E5 frontend"))?,
        );
        let descriptor = TextDescriptor {
            encoder_id: inv.model_id,
            revision: inv.revision,
            frontend: FRONTEND.into(),
            retriever: RETRIEVAL.into(),
            inventory_sha256,
            weights_sha256: WEIGHTS.into(),
            tokenizer_sha256: TOKENIZER.into(),
            projection_sha256: projection.sha256.clone(),
            binding_sha256,
        };
        Ok(Self {
            core,
            projection,
            encoder,
            descriptor,
            reference,
        })
    }

    /// The caller can validate the publisher's synthetic text fixtures offline.
    pub fn synthetic_reference(&self) -> Result<serde_json::Value> {
        let bytes = self
            .reference
            .as_deref()
            .ok_or_else(|| Error::new("missing synthetic E5 reference"))?;
        Ok(document(REFERENCE, bytes)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inventory_requires_a_fixed_revision_unique_keys_and_bounded_sizes() {
        let inv = json!({"revision":REVISION,"model_id":E5_ID,"files":{
            "x":{"bytes":1,"sha256":"a".repeat(64)}
        }});
        let parse = |v: &serde_json::Value| Inventory::parse(&serde_json::to_vec(v).unwrap());
        let inventory = parse(&inv).unwrap();
        assert_eq!(inventory.pin("x").unwrap(), "a".repeat(64));
        assert!(inventory.pin("absent").is_err());
        for (path, value) in [
            ("/model_id", json!("different")),
            ("/revision", json!("pinned-on-download")),
            ("/revision", json!("0".repeat(40))),
            ("/files/x/sha256", json!("Z".repeat(64))),
            ("/files/x/bytes", json!(0)),
            ("/files/x/bytes", json!(536870913_u64)),
        ] {
            let mut bad = inv.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(parse(&bad).is_err(), "{path}");
        }
        let duplicate = inv
            .to_string()
            .replace("\"bytes\":1", "\"bytes\":7,\"bytes\":1");
        assert!(Inventory::parse(duplicate.as_bytes()).is_err());
    }

    #[test]
    fn an_inventory_entry_cannot_read_other_files_or_silently_change_content() {
        let dir = std::env::temp_dir().join(format!("aionema-e5-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let file = root.join("sample.json");
        std::fs::write(&file, b"test").unwrap();
        let e = Entry {
            bytes: 4,
            sha256: hash(b"test"),
        };
        assert_eq!(e.read(&root, "sample.json", 4).unwrap(), b"test");
        assert!(e.read(&root, "sample.json", 3).is_err());
        for name in [
            "../sample.json",
            "/sample.json",
            "sub\\sample.json",
            "./sample.json",
        ] {
            assert!(e.read(&root, name, 4).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&file, root.join("link")).unwrap();
            assert!(e.read(&root, "link", 4).is_err());
        }
        std::fs::write(&file, b"edit").unwrap();
        assert!(e.read(&root, "sample.json", 4).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
