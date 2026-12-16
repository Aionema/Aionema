//! Data-only 4M handoff. Bind the encoder, model, input contract and v4
//! selection policy before accepting a single result. ONNX is an interchange
//! member only. The native engine never executes a graph supplied by a ZIP.
use super::envelope;
use aionema_life::{
    compute,
    ethos::{assets, e5::Bundle},
    memory_set,
    recall_features::SIGNALS,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

pub const MAX_ARCHIVE: usize = 64 << 20;
use super::input::{self, RELATIONS, STATES};

// The independent workstation's frozen v4 producer. These are protocol
// fingerprints, not an authorization to use an unverified model or source.
const PRODUCER: (&str, &str) = (
    "1b491a026350ff91520b40ae57811dbe83159fd573c63df659e469099c85f662",
    "272c0ab0326f0a169fc763039338b295107ca0d206af238baef171903cdcc7f3",
);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Failure {
    #[error("4M package unavailable")]
    Missing,
    #[error("invalid 4M package")]
    Invalid,
    #[error("4M package or frozen feature fingerprints differ")]
    Mismatch,
    #[error("4M numerical verification failed")]
    Golden,
}

type Result<T> = std::result::Result<T, Failure>;
#[derive(Serialize)]
pub struct PackageReport {
    pub schema: &'static str,
    pub revision: String,
    pub parameters: usize,
    pub tensors: usize,
    pub manifest_sha256: String,
    pub zip_sha256: String,
    pub onnx_sha256: String,
    pub golden: memory_set::Report,
    pub engine: &'static str,
}

pub struct Verified {
    pub(crate) ranker: memory_set::Model,
    binding: String,
    report: PackageReport,
}

fn checksum(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_hash(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Read only one bounded regular input. Encrypted members, links, trailing
/// payload, extra files and unbounded DEFLATE streams are rejected separately.
pub fn read_package(path: &Path) -> Result<Vec<u8>> {
    let f = std::fs::symlink_metadata(path).map_err(|_| Failure::Missing)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if f.file_attributes() & 0x400 != 0 {
            return Err(Failure::Invalid);
        }
    }
    if !f.is_file() || !(1..=MAX_ARCHIVE as u64).contains(&f.len()) {
        return Err(Failure::Invalid);
    }
    let mut bytes = Vec::with_capacity(f.len() as usize);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| Failure::Missing)?;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == f.len())
    {
        return Err(Failure::Invalid);
    }
    file.take(f.len() + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Invalid)?;
    if bytes.len() != f.len() as usize {
        return Err(Failure::Invalid);
    }
    Ok(bytes)
}

impl Verified {
    pub fn from_zip(bytes: &[u8], expected_sha256: &str, bundle: &Bundle) -> Result<Self> {
        let (report, ranker) = Self::check(bytes, expected_sha256, bundle, false)?;
        Ok(Self {
            ranker: ranker.ok_or(Failure::Invalid)?,
            binding: bundle.descriptor.binding_sha256.clone(),
            report,
        })
    }

    /// Check an explicitly observation-only package without producing any
    /// value that could be installed or invoked on a user's memories.
    pub fn inspect_observation(
        bytes: &[u8],
        expected_sha256: &str,
        bundle: &Bundle,
    ) -> Result<PackageReport> {
        Self::check(bytes, expected_sha256, bundle, true).map(|(report, _)| report)
    }

    fn check(
        bytes: &[u8],
        expected_sha256: &str,
        bundle: &Bundle,
        observation: bool,
    ) -> Result<(PackageReport, Option<memory_set::Model>)> {
        if bytes.is_empty() || bytes.len() > MAX_ARCHIVE {
            return Err(Failure::Invalid);
        }
        let digest = checksum(bytes);
        if !digest.eq_ignore_ascii_case(expected_sha256) {
            return Err(Failure::Mismatch);
        }
        let parts = envelope::unpack(bytes).map_err(|_| Failure::Invalid)?;
        let value = |name: &str| assets::document(name, &parts[name]).map_err(|_| Failure::Invalid);
        let manifest = value("manifest.json")?;
        if manifest.as_object().map(|m| m.len()) != Some(parts.len() - 1) {
            return Err(Failure::Invalid);
        }
        for (&name, raw) in &parts {
            if name != "manifest.json"
                && manifest[name] != json!({"bytes":raw.len(),"sha256":checksum(raw)})
            {
                return Err(Failure::Mismatch);
            }
        }
        let m = value("model.json")?;
        let f = value("features.json")?;
        let train = value("training_config.json")?;
        let hashes = &f["hashes"];
        let required = [
            "e5",
            "ethos",
            "ethos_config",
            "extractor",
            "labels",
            "projection",
            "relation_dictionary",
            "sources",
            "split",
            "tokenizer",
        ];
        if f["schema"] != memory_set::FEATURE_SCHEMA
            || f["features"] != json!(SIGNALS)
            || f["relations"] != json!(RELATIONS)
            || f["states"] != json!(STATES)
            || hashes.as_object().map(|x| x.len()) != Some(required.len())
            || !required
                .iter()
                .all(|name| hashes[*name].as_str().is_some_and(valid_hash))
            || !f["manifest_sha256"].as_str().is_some_and(valid_hash)
            || train["feature_hashes"] != *hashes
            || train["data_manifest_sha256"] != f["manifest_sha256"]
            || train["local_use"]["scope"]
                != if observation {
                    "local_observation_only"
                } else {
                    "local_opt_in"
                }
            || !(train["executed_stages"] == "ABCD"
                || !observation
                    && train["executed_stages"] == "CD"
                    && train["parent"]["executed_stages"] == "ABCD")
            || train["exported_precision"] != "float32"
            || train["parameter_count"] != memory_set::PARAMETERS
            || train["weights_sha256"] != manifest["ranker.safetensors"]["sha256"]
            || m["weights_sha256"] != train["weights_sha256"]
        {
            return Err(Failure::Invalid);
        }
        let pair = (
            hashes["extractor"].as_str().unwrap(),
            hashes["relation_dictionary"].as_str().unwrap(),
        );
        if (pair != PRODUCER
            && pair
                != (
                    input::extractor_sha256().as_str(),
                    input::relation_dictionary_sha256().as_str(),
                ))
            || hashes["ethos"] != bundle.core.descriptor().model_sha256
            || hashes["ethos_config"].as_str() != bundle.core.config_sha256()
            || hashes["projection"] != bundle.projection.sha256
            || hashes["e5"] != bundle.descriptor.weights_sha256
            || hashes["tokenizer"] != bundle.descriptor.tokenizer_sha256
        {
            return Err(Failure::Mismatch);
        }
        let onnx = &m["onnx"];
        if onnx["precision"] != "FP32"
            || onnx["file"] != "ranker.onnx"
            || onnx["external_data"] != false
            || onnx["opset"] != 18
            || onnx["sha256"] != manifest["ranker.onnx"]["sha256"]
            || onnx["calibration_sha256"] != manifest["calibration.json"]["sha256"]
            || onnx["features_sha256"] != manifest["features.json"]["sha256"]
            || !io_contract(onnx)
        {
            return Err(Failure::Invalid);
        }
        let revision = m["revision"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 96
                    && s.bytes()
                        .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
            })
            .ok_or(Failure::Invalid)?
            .to_owned();
        let weights = &parts["ranker.safetensors"];
        let model = &parts["model.json"];
        let calibration = &parts["calibration.json"];
        // Verification always uses CPU. The observation wrapper has no
        // inference API and cannot be returned as an active selector.
        let (ranker, golden) = compute::with_device(false, || -> Result<_> {
            if observation {
                let inactive = memory_set::Model::load_observation(weights, model, calibration)
                    .map_err(|_| Failure::Invalid)?;
                let checked = inactive
                    .verify(&parts["golden.json"])
                    .map_err(|_| Failure::Golden)?;
                Ok((None, checked))
            } else {
                let active = memory_set::Model::load(weights, model, calibration)
                    .map_err(|_| Failure::Invalid)?;
                let checked = active
                    .verify(&parts["golden.json"])
                    .map_err(|_| Failure::Golden)?;
                Ok((Some(active), checked))
            }
        })
        .0?;
        Ok((
            PackageReport {
                schema: memory_set::MODEL_SCHEMA,
                parameters: memory_set::PARAMETERS,
                tensors: memory_set::TENSORS,
                revision,
                manifest_sha256: checksum(&parts["manifest.json"]),
                zip_sha256: digest,
                onnx_sha256: checksum(&parts["ranker.onnx"]),
                golden,
                engine: "rust-fp32",
            },
            ranker,
        ))
    }

    pub(crate) fn matches(&self, bundle: &Bundle) -> bool {
        self.binding == bundle.descriptor.binding_sha256
    }
    pub fn manifest_sha256(&self) -> &str {
        &self.report.manifest_sha256
    }
    pub fn report(&self) -> &PackageReport {
        &self.report
    }
}

fn io_contract(onnx: &Value) -> bool {
    onnx["inputs"]
        == json!([
        {"dtype":"float","name":"q","shape":["B",384]},
        {"dtype":"float","name":"v","shape":["B","K",384]},
        {"dtype":"float","name":"f","shape":["B","K",24]},
        {"dtype":"bool","name":"known","shape":["B","K",24]},
        {"dtype":"bool","name":"valid","shape":["B","K"]},
        {"dtype":"float","name":"rel","shape":["B","K","K",32]},
        {"dtype":"bool","name":"visible","shape":["B","K","K"]},
        {"dtype":"float","name":"state","shape":["B",1424]},
        {"dtype":"bool","name":"state_mask","shape":["B",6]},
        {"dtype":"float","name":"past","shape":["B","K",9]},
        {"dtype":"bool","name":"person_ok","shape":["B"]},
        {"dtype":"int64","name":"cost","shape":["B","K"]},
        {"dtype":"int64","name":"budget","shape":["B",2]},
        {"dtype":"float","name":"cap","shape":["B","K"]},
        {"dtype":"int64","name":"tie","shape":["B","K"]},
        {"dtype":"bool","name":"entities","shape":["B","K",64]},
        {"dtype":"bool","name":"exclude","shape":["B","K","K"]},
        ])
        && onnx["outputs"]
            == json!([
            {"dtype":"int64","name":"order","shape":["B",16]},
            {"dtype":"bool","name":"selected","shape":["B","K"]},
            {"dtype":"float","name":"logits","shape":["B","K",4]},
            {"dtype":"float","name":"probabilities","shape":["B","K",4]},
            {"dtype":"float","name":"step_scores","shape":["S","B","K"]},
            {"dtype":"float","name":"step_stop","shape":["S","B"]},
            {"dtype":"float","name":"step_delta","shape":["S","B","K"]},
            {"dtype":"bool","name":"step_legal","shape":["S","B","K"]},
            {"dtype":"bool","name":"step_decision_mask","shape":["S","B","K"]},
            ])
}
