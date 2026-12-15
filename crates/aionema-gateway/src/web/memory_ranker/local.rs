use super::*;
use aionema_life::ethos::e5::Bundle;
use aionema_runtime::{
    ethos::memory_ranking::{Failure, MemoryRanking, Verified},
    store::personality::PersonalityBasis,
};
use std::sync::OnceLock;

pub(in crate::web) struct Assets {
    directory: Option<PathBuf>,
    features: Option<PathBuf>,
    manifest: Option<String>,
    verified: OnceLock<Result<Arc<Verified>, Failure>>,
}

impl Assets {
    pub(in crate::web) fn configured(shadow: bool, bundle: Option<&Bundle>) -> Self {
        let env = |name: &str| {
            (!shadow)
                .then(|| std::env::var_os(name))
                .flatten()
                .filter(|v| !v.is_empty())
        };
        let this = Self {
            directory: env("AIONEMA_MEMORY_RANKER_DIR").map(PathBuf::from),
            features: env("AIONEMA_MEMORY_RANKER_FEATURES").map(PathBuf::from),
            manifest: env("AIONEMA_MEMORY_RANKER_MANIFEST_SHA256")
                .map(|v| v.into_string().unwrap_or_default()),
            verified: OnceLock::new(),
        };
        // A managed Ethos bundle may become available only after startup.
        if let Some(bundle) = bundle {
            let _ = this.model(bundle);
        }
        this
    }

    fn model(&self, bundle: &Bundle) -> Result<Arc<Verified>, Failure> {
        let dir = self.directory.as_deref().ok_or(Failure::Missing)?;
        let pins = self.features.as_deref().ok_or(Failure::Missing)?;
        self.verified
            .get_or_init(|| {
                Verified::load(dir, pins, self.manifest.as_deref(), bundle).map(Arc::new)
            })
            .clone()
    }

    pub(super) fn status(&self, bundle: Option<&Bundle>) -> (&'static str, Option<String>) {
        if self.directory.is_none() || self.features.is_none() {
            return ("missing", None);
        }
        let Some(bundle) = bundle else {
            return ("assets_missing", None);
        };
        match self.model(bundle) {
            Ok(model) => ("uncalibrated", Some(model.manifest_sha256().into())),
            Err(Failure::Missing) => ("missing", None),
            Err(Failure::Mismatch) => ("mismatch", None),
            Err(Failure::Invalid) => ("invalid", None),
        }
    }
}

// Expose cache availability, never the existing operator readout itself.
pub(super) fn check_cache(
    mut caps: Capabilities,
    app: &App,
    db: &Ledger,
    who: &EditorIdentity,
    state: &Snapshot,
) -> Result<Capabilities, HostError> {
    if caps.availability == "ready" {
        let scope = &state.grants().first().ok_or(HostError::Forbidden)?.scope;
        let bundle = app.ethos.bundle().ok_or(HostError::Forbidden)?;
        let view = db.personality_view(who, scope, bundle, &WallClock)?;
        if view.life != state.birth().life_id
            || view.version != caps.version
            || view.model_version != caps.model_version
        {
            return Err(StoreError::Stale.into());
        }
        if view.readout.is_none() {
            caps.availability = "cache_missing";
        }
    }
    Ok(caps)
}

fn read(path: &Path, life: LifeId) -> Option<Saved> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    db.busy_timeout(std::time::Duration::from_millis(5)).ok()?;
    Saved::read(&db, life).ok()
}

// Call immediately after personality_readout, before the existing host
// planning and recipient checks. Any read or binding failure keeps base rank.
pub(in crate::web) fn prepare(
    app: &App,
    db: &Ledger,
    scope: &Scope,
    id: &str,
    basis: &PersonalityBasis,
) -> Option<MemoryRanking> {
    if app.is_shadow() || basis.scope != *scope || basis.event != id {
        return None;
    }
    let path = config::Settings::path(&app.data);
    let life = basis.life;
    let saved = read(&path, life)?;
    if saved.mode == Setting::Disabled
        || saved.version <= 0
        || saved.personality_version != basis.version
        || saved.binding.as_ref() != Some(&basis.binding_sha256)
    {
        return None;
    }
    let bundle = app.ethos.bundle()?;
    let observer = match saved.mode {
        Setting::Disabled => return None,
        Setting::Rules => None,
        Setting::Observe => {
            let model = app.ranker.model(bundle).ok()?;
            if saved.package.as_deref() != Some(model.manifest_sha256()) {
                return None;
            }
            Some(model)
        }
    };
    let state = db.snapshot().ok()?;
    if state.birth().life_id != life
        || state.model_binding(scope).ok()?.version != saved.model_version
    {
        return None;
    }
    db.memory_ranking(
        bundle,
        basis,
        observer,
        move || read(&path, life).as_ref() == Some(&saved),
        config::now,
    )
    .ok()
    .flatten()
}
