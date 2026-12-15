//! Restricted loader for an already unpacked, private Memory Ranker v1 handoff.
//! The caller authenticates the enclosing ZIP and supplies trusted feature pins.
mod forward;
#[cfg(test)]
mod tests;

use super::{Fingerprints, HEADS, MODEL_SCHEMA, PARAMETERS, STATE, X};
use crate::ethos::{assets, math::Linear};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const MANIFEST: &str = "manifest.json";
const CONFIG: &str = "ranker.json";
const GOLDEN: &str = "golden.json";
const MODEL: &str = "ranker.safetensors";
const MEMBERS: [&str; 4] = [MANIFEST, CONFIG, GOLDEN, MODEL];
const SEED: u64 = 20261215;
const TENSORS: &[(&str, &[usize])] = &[
    ("body.0.weight", &[256, X]),
    ("body.0.bias", &[256]),
    ("body.2.weight", &[128, 256]),
    ("body.2.bias", &[128]),
    ("base.weight", &[3, 128]),
    ("base.bias", &[3]),
    ("personal.0.weight", &[128, 128 + STATE]),
    ("personal.0.bias", &[128]),
    ("personal.2.weight", &[1, 128]),
    ("personal.2.bias", &[1]),
];

/// Diagnostic metadata only. No inputs, weights or model state are serialized.
#[derive(Clone, Debug, Serialize)]
pub struct RankerReport {
    pub manifest_sha256: String,
    pub model_sha256: String,
    pub config_sha256: String,
    pub golden_sha256: String,
    pub features: Fingerprints,
    pub selected_epoch: u64,
    pub validation_loss: f64,
    pub torch: String,
    pub seed: u64,
    pub calibrated: bool,
    pub compared: usize,
    pub max_abs_error: f32,
}

pub struct Ranker {
    report: RankerReport,
    body0: Linear,
    body2: Linear,
    base: Linear,
    personal0: Linear,
    personal2: Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RankerError(&'static str);

impl std::fmt::Display for RankerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for RankerError {}
type Result<T> = std::result::Result<T, RankerError>;

const DIRECTORY: RankerError = RankerError("expected exactly four regular ranker files");
const INTEGRITY: RankerError = RankerError("invalid ranker manifest, length or SHA-256");
const ABI: RankerError = RankerError("unsupported ranker configuration or tensor layout");
const PINS: RankerError = RankerError("ranker feature fingerprints do not match");
const WEIGHTS: RankerError = RankerError("invalid ranker FP32 safetensors");
const PARITY: RankerError = RankerError("ranker golden vectors failed verification");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    bytes: usize,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    schema: String,
    features: Fingerprints,
    shapes: BTreeMap<String, Vec<usize>>,
    dtype: String,
    activation: String,
    heads: [String; 4],
    current_mask_column: usize,
    past_mask_column: usize,
    seed: u64,
    selected_epoch: u64,
    validation_loss: f64,
    torch: String,
    calibrated: bool,
}

impl Config {
    fn check(&self, expected: &Fingerprints) -> Result<()> {
        if !expected.valid() || self.features != *expected {
            return Err(PINS);
        }
        if self.schema != MODEL_SCHEMA
            || self.dtype != "float32"
            || self.activation != "silu"
            || self.heads != HEADS
            || (self.current_mask_column, self.past_mask_column) != (408, 409)
            || self.shapes.len() != TENSORS.len()
            || TENSORS
                .iter()
                .any(|(name, shape)| self.shapes.get(*name).map(Vec::as_slice) != Some(*shape))
            || self.seed != SEED
            || self.selected_epoch == 0
            || !self.validation_loss.is_finite()
            || self.validation_loss < 0.
            || self.torch.trim().is_empty()
            || self.torch.chars().any(char::is_control)
            || self.calibrated
        {
            return Err(ABI);
        }
        Ok(())
    }
}

fn check_directory(root: &Path) -> Result<()> {
    if !root.symlink_metadata().map_err(|_| DIRECTORY)?.is_dir() {
        return Err(DIRECTORY);
    }
    let mut count = 0;
    for entry in fs::read_dir(root).map_err(|_| DIRECTORY)? {
        let entry = entry.map_err(|_| DIRECTORY)?;
        if !entry.file_type().map_err(|_| DIRECTORY)?.is_file()
            || !entry
                .file_name()
                .to_str()
                .is_some_and(|s| MEMBERS.contains(&s))
        {
            return Err(DIRECTORY);
        }
        count += 1;
    }
    if count != MEMBERS.len() {
        return Err(DIRECTORY);
    }
    Ok(())
}

fn read(root: &Path, name: &str, limit: usize, pin: Option<&Member>) -> Result<Vec<u8>> {
    let file = assets::open_asset(root, name).map_err(|_| DIRECTORY)?;
    let metadata = file.metadata().map_err(|_| DIRECTORY)?;
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&metadata) != 1 {
        return Err(DIRECTORY);
    }
    if metadata.len() > limit as u64 || pin.is_some_and(|p| metadata.len() != p.bytes as u64) {
        return Err(INTEGRITY);
    }
    let len = metadata.len() as usize;
    let bytes = assets::read_small(file, name, len).map_err(|_| INTEGRITY)?;
    if bytes.len() != len || pin.is_some_and(|p| assets::hash(&bytes) != p.sha256) {
        return Err(INTEGRITY);
    }
    Ok(bytes)
}

// Reject duplicate keys at every level and positional arrays posing as objects.
fn json<T: DeserializeOwned>(name: &str, bytes: &[u8], error: RankerError) -> Result<T> {
    let value = assets::document(name, bytes).map_err(|_| error)?;
    let fields = value.as_object().ok_or(error)?;
    if (name == MANIFEST && fields.values().any(|field| !field.is_object()))
        || (name == CONFIG && !value["features"].is_object())
    {
        return Err(error);
    }
    serde_json::from_value(value).map_err(|_| error)
}

fn manifest(bytes: &[u8]) -> Result<BTreeMap<String, Member>> {
    let pins: BTreeMap<String, Member> = json(MANIFEST, bytes, INTEGRITY)?;
    if pins.len() != 3
        || !MEMBERS[1..].iter().all(|name| pins.contains_key(*name))
        || pins.values().any(|pin| {
            pin.bytes == 0
                || pin.sha256.len() != 64
                || !pin
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return Err(INTEGRITY);
    }
    Ok(pins)
}

fn tensors(bytes: &[u8]) -> Result<BTreeMap<String, crate::ethos::Tensor>> {
    // v1 is a bare state_dict. Bound the exact payload before interpreting the
    // directory and disallow arbitrary metadata in the handoff.
    let start = bytes.len().checked_sub(PARAMETERS * 4).ok_or(WEIGHTS)?;
    let header = bytes.get(8..start).ok_or(WEIGHTS)?;
    if bytes[..8] != (header.len() as u64).to_le_bytes() {
        return Err(WEIGHTS);
    }
    let entries = assets::document(MODEL, header).map_err(|_| WEIGHTS)?;
    let entries = entries.as_object().ok_or(WEIGHTS)?;
    if entries.len() != TENSORS.len() || entries.values().any(|entry| !entry.is_object()) {
        return Err(WEIGHTS);
    }
    assets::decode(bytes, TENSORS, false).map_err(|_| WEIGHTS)
}

impl Ranker {
    /// Load only the reference v1 handoff. A failed check exposes no model.
    pub fn load(root: &Path, expected: &Fingerprints) -> Result<Self> {
        if !expected.valid() {
            return Err(PINS);
        }
        check_directory(root)?;
        let root = root.canonicalize().map_err(|_| DIRECTORY)?;
        let manifest_bytes = read(&root, MANIFEST, 4 << 10, None)?;
        let pins = manifest(&manifest_bytes)?;
        let config_bytes = read(&root, CONFIG, 64 << 10, Some(&pins[CONFIG]))?;
        let config: Config = json(CONFIG, &config_bytes, ABI)?;
        config.check(expected)?;
        let golden_bytes = read(&root, GOLDEN, 512 << 10, Some(&pins[GOLDEN]))?;
        let golden: forward::Golden = json(GOLDEN, &golden_bytes, PARITY)?;
        let bytes = read(
            &root,
            MODEL,
            8 + PARAMETERS * 4 + (64 << 10),
            Some(&pins[MODEL]),
        )?;
        let mut weights = tensors(&bytes)?;
        let mut ranker = Self {
            body0: Linear::load(&mut weights, "body.0"),
            body2: Linear::load(&mut weights, "body.2"),
            base: Linear::load(&mut weights, "base"),
            personal0: Linear::load(&mut weights, "personal.0"),
            personal2: Linear::load(&mut weights, "personal.2"),
            report: RankerReport {
                manifest_sha256: assets::hash(&manifest_bytes),
                model_sha256: pins[MODEL].sha256.clone(),
                config_sha256: pins[CONFIG].sha256.clone(),
                golden_sha256: pins[GOLDEN].sha256.clone(),
                features: config.features,
                selected_epoch: config.selected_epoch,
                validation_loss: config.validation_loss,
                torch: config.torch,
                seed: config.seed,
                calibrated: config.calibrated,
                compared: 0,
                max_abs_error: 0.,
            },
        };
        golden.verify(&mut ranker)?;
        Ok(ranker)
    }

    pub fn report(&self) -> &RankerReport {
        &self.report
    }
}
