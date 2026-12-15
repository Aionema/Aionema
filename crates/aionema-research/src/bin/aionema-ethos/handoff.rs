//! Offline validation of a Memory Ranker v1 handoff. The workstation's
//! features file and the independently supplied ZIP digest are trust inputs.
//! Installation publishes a new, inactive directory and never changes a model.

#[path = "handoff/archive.rs"]
mod archive;
#[path = "handoff/staging.rs"]
mod staging;
#[cfg(test)]
#[path = "handoff/tests.rs"]
mod tests;

use super::*;
use aionema_life::{
    ethos::e5::Bundle,
    memory_rank::{self as rank, Fingerprints, Ranker},
};
use sha2::{Digest, Sha256};
use std::fs;

const MAX_ZIP: usize = 3 << 20;
const MAX_FEATURES: usize = 8 << 10;
const INVALID_PINS: &str = "invalid trusted synthetic workstation features file";

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// Mirror export::extraction_contract without modifying the exporter: its own
// bytes are one of the six pins of the already-distributed v1 dataset.
fn extractor_hash() -> Result<String> {
    let mut contract = json!({
        "schema":rank::SCHEMA,"extractor":"synthetic-prefix-v1",
        "signals":rank::SIGNALS,"features":rank::X,"state":rank::STATE,
        "bm25":{"k1":1.2,"b":0.75,"terms":"cjk_bigrams_ascii_words"},
        "candidates":"prior_same_room_only",
        "sources":{
            "export":hash(include_bytes!("export.rs")),
            "scenarios":hash(include_bytes!("export/scenes.rs")),
            "timeline":hash(include_bytes!("export/timeline.rs")),
            "retrieve":hash(include_bytes!("export/retrieve.rs")),
            "signals":hash(include_bytes!("../../../../aionema-life/src/memory_rank/features.rs")),
            "trajectory":hash(include_bytes!("../../../../aionema-runtime/src/ethos/daily/ranking.rs")),
        }
    });
    contract.sort_all_objects();
    Ok(hash(&serde_json::to_vec_pretty(&contract)?))
}

fn read_input(path: &Path, limit: usize) -> Result<Vec<u8>> {
    const INVALID: &str = "expected a bounded regular handoff input file";
    let regular = |m: &fs::Metadata| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        m.is_file() && m.len() > 0 && m.len() <= limit as u64
    };
    if !regular(&fs::symlink_metadata(path)?) {
        return Err(INVALID.into());
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(std::io::Error::from)?,
        )
    };
    #[cfg(not(unix))]
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !regular(&metadata) {
        return Err(INVALID.into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(metadata.len() + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(INVALID.into());
    }
    Ok(bytes)
}

fn features(bytes: &[u8]) -> Result<Fingerprints> {
    // A flat deny_unknown_fields struct rejects missing and duplicate pins.
    // Require a JSON object explicitly: serde also accepts positional arrays.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(INVALID_PINS.into());
    }
    let pins: Fingerprints = serde_json::from_slice(bytes).map_err(|_| INVALID_PINS)?;
    if !pins.valid() || pins.train_sha256 == pins.valid_sha256 {
        return Err(INVALID_PINS.into());
    }
    if pins.extractor_sha256 != extractor_hash()? {
        return Err("workstation extractor does not match the compiled feature contract".into());
    }
    Ok(pins)
}

fn frozen_assets(core: &Path, e5: &Path, pins: &Fingerprints) -> Result<()> {
    // Bundle::open validates and decodes the frozen files locally. Do not
    // embed text, advance model state, read a ledger, or run the exporter.
    let bundle = Bundle::open(core, e5)?;
    if bundle.core.descriptor().model_sha256 != pins.ethos_sha256
        || bundle.core.config_sha256() != Some(pins.ethos_config_sha256.as_str())
        || bundle.projection.sha256 != pins.projection_sha256
        || bundle.descriptor.weights_sha256 != pins.e5_sha256
        || bundle.descriptor.tokenizer_sha256 != pins.tokenizer_sha256
    {
        return Err("frozen Ethos or E5 assets do not match workstation features".into());
    }
    Ok(())
}

pub(super) fn verify(
    core: &Path,
    e5: &Path,
    feature_path: &Path,
    archive_path: &Path,
    expected: &str,
    install: Option<&Path>,
) -> Result<Value> {
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected the complete 64-digit ZIP SHA-256".into());
    }
    let feature_bytes = read_input(feature_path, MAX_FEATURES)?;
    let pins = features(&feature_bytes)?;
    let bytes = read_input(archive_path, MAX_ZIP)?;
    let digest = hash(&bytes);
    if !expected.eq_ignore_ascii_case(&digest) {
        return Err("ranker ZIP SHA-256 mismatch".into());
    }
    let members = archive::unpack(&bytes)?;
    let target = install
        .map(|path| staging::destination(path, core, e5))
        .transpose()?;
    frozen_assets(core, e5, &pins)?;
    let stage = staging::private(target.as_deref())?;
    for (name, data) in members {
        staging::write(stage.path(), name, &data)?;
    }
    let ranker = Ranker::load(stage.path(), &pins)?;
    let result = json!({
        "schema":rank::MODEL_SCHEMA,"zip_sha256":digest,"features_sha256":hash(&feature_bytes),
        "verified":true,"installed":target.is_some(),"activated":false,
        "report":ranker.report()
    });
    if let Some(path) = target {
        staging::publish(stage, &path)?;
    }
    Ok(result)
}
