//! Only a four-file directory checked against the trusted export and the
//! active local text bundle can supply uncalibrated observation scores.
use aionema_life::{
    ethos::e5::Bundle,
    memory_rank::{Fingerprints, Ranker},
};
use std::{fs, io::Read, path::Path};

/// Digest of the audited synthetic-prefix-v1 extraction contract. A new
/// exporter requires another reviewed input contract before observation.
const EXTRACTOR_V1: &str = "dd6cf7081f0764ded56b185cdcb9d74a5dc7c49618124bf66f5863b1e3fbd777";

/// Coarse local status only. No path, feature or weight is returned to the UI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Missing,
    Invalid,
    Mismatch,
}

pub struct Verified {
    pub(super) ranker: Ranker,
    binding: String,
}

fn trusted(path: &Path) -> Result<Fingerprints, Failure> {
    let metadata = fs::symlink_metadata(path).map_err(|_| Failure::Missing)?;
    if !metadata.is_file() || !(1..=8192).contains(&metadata.len()) {
        return Err(Failure::Invalid);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(Failure::Invalid);
        }
    }
    let file = fs::File::open(path).map_err(|_| Failure::Missing)?;
    let mut bytes = vec![];
    file.take(8193)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Invalid)?;
    if bytes.len() as u64 != metadata.len()
        || bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{')
    {
        return Err(Failure::Invalid);
    }
    let pins: Fingerprints = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?;
    if !pins.valid() || pins.train_sha256 == pins.valid_sha256 {
        return Err(Failure::Invalid);
    }
    if pins.extractor_sha256 != EXTRACTOR_V1 {
        return Err(Failure::Mismatch);
    }
    Ok(pins)
}

impl Verified {
    pub fn load(
        root: &Path,
        features: &Path,
        manifest: Option<&str>,
        bundle: &Bundle,
    ) -> Result<Self, Failure> {
        let pins = trusted(features)?;
        let meta = fs::symlink_metadata(root).map_err(|_| Failure::Missing)?;
        if !meta.is_dir() {
            return Err(Failure::Invalid);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(Failure::Invalid);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(Failure::Invalid);
            }
        }
        if bundle.core.descriptor().model_sha256 != pins.ethos_sha256
            || bundle.core.config_sha256() != Some(&pins.ethos_config_sha256)
            || bundle.projection.sha256 != pins.projection_sha256
            || bundle.descriptor.weights_sha256 != pins.e5_sha256
            || bundle.descriptor.tokenizer_sha256 != pins.tokenizer_sha256
        {
            return Err(Failure::Mismatch);
        }
        let ranker = Ranker::load(root, &pins).map_err(|_| Failure::Invalid)?;
        if manifest.is_some_and(|pin| !pin.eq_ignore_ascii_case(&ranker.report().manifest_sha256)) {
            return Err(Failure::Mismatch);
        }
        Ok(Self {
            ranker,
            binding: bundle.descriptor.binding_sha256.clone(),
        })
    }

    pub(crate) fn matches(&self, bundle: &Bundle) -> bool {
        self.binding == bundle.descriptor.binding_sha256
    }
}

impl Verified {
    /// Local consent binds to this exact verified package across restarts.
    pub fn manifest_sha256(&self) -> &str {
        &self.ranker.report().manifest_sha256
    }
}

#[test]
fn memory_ranker_rejects_missing_invalid_and_wrong_extractor_pins() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("pins");
    assert_eq!(trusted(&path), Err(Failure::Missing));
    fs::write(&path, b"[]").unwrap();
    assert_eq!(trusted(&path), Err(Failure::Invalid));
    let mut pins = Fingerprints {
        schema: aionema_life::memory_rank::SCHEMA.into(),
        synthetic_only: true,
        ethos_sha256: "1".repeat(64),
        ethos_config_sha256: "2".repeat(64),
        projection_sha256: "3".repeat(64),
        e5_sha256: "4".repeat(64),
        tokenizer_sha256: "5".repeat(64),
        extractor_sha256: "6".repeat(64),
        train_sha256: "7".repeat(64),
        valid_sha256: "8".repeat(64),
    };
    fs::write(&path, serde_json::to_vec(&pins).unwrap()).unwrap();
    assert_eq!(trusted(&path), Err(Failure::Mismatch));
    pins.extractor_sha256 = EXTRACTOR_V1.into();
    fs::write(&path, serde_json::to_vec(&pins).unwrap()).unwrap();
    assert_eq!(trusted(&path).unwrap(), pins);
}
