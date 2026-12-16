//! Verify a complete 4M workstation bundle, then optionally install it
//! atomically. Installation never grants permission to use a model.
use super::*;
use aionema_life::ethos::e5::Bundle;
use aionema_runtime::ethos::memory_ranking::{Verified, read_package};
use std::fs;

#[path = "set_package/staging.rs"]
mod staging;

pub(super) fn verify(
    core: &Path,
    e5: &Path,
    archive: &Path,
    expected: &str,
    install: Option<&Path>,
) -> Result<Value> {
    let bundle = Bundle::open(core, e5)?;
    let raw = read_package(archive)?;
    let model = Verified::from_zip(&raw, expected, &bundle)?;
    let report = model.report();
    if let Some(target) = install {
        let target = staging::destination(target, core, e5)?;
        let stage = staging::private(Some(&target))?;
        staging::write(stage.path(), "ranker4m.zip", &raw)?;
        staging::write(stage.path(), "sha256", report.zip_sha256.as_bytes())?;
        staging::publish(stage, &target)?;
    }
    Ok(json!({"verified":true,"installed":install.is_some(),"activated":false,"report":report}))
}
