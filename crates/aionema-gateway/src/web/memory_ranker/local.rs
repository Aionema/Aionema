//! One verified model per running Life. Only an authenticated settings read,
//! upload, or startup may load a model. Turns only acquire an existing Arc.
use super::*;
use aionema_life::ethos::e5::Bundle;
use aionema_runtime::{
    ethos::memory_ranking::{Failure, MAX_ARCHIVE, MemoryRanking, Verified, read_package},
    store::personality::PersonalityBasis,
};
use rusqlite::OptionalExtension;
use std::{fs, io::Read, sync::Mutex, time::SystemTime};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub(in crate::web) struct Assets {
    data: PathBuf,
    manual: Option<PathBuf>,
    pin: Option<String>,
    slot: Arc<Semaphore>,
    pub(super) transfer: std::sync::atomic::AtomicU64,
    cache: Mutex<Option<Cached>>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Stamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

pub(super) fn metadata(path: &Path) -> Result<fs::Metadata, Failure> {
    let info = path.symlink_metadata().map_err(|_| Failure::Missing)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return Err(Failure::Invalid);
        }
    }
    if info.is_symlink() {
        return Err(Failure::Invalid);
    }
    Ok(info)
}

pub(super) fn stamp(path: &Path) -> Result<Stamp, Failure> {
    let meta = metadata(path)?;
    if !meta.is_file() || !(1..=MAX_ARCHIVE as u64).contains(&meta.len()) {
        return Err(Failure::Invalid);
    }
    Ok(Stamp {
        len: meta.len(),
        modified: meta.modified().map_err(|_| Failure::Invalid)?,
        #[cfg(unix)]
        identity: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
        },
    })
}

pub(super) fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|v| v.is_ascii_hexdigit())
}

fn directory_pin(path: &Path) -> Result<String, Failure> {
    let file = path.join("sha256");
    let info = metadata(&file)?;
    if !info.is_file() || !(64..=66).contains(&info.len()) {
        return Err(Failure::Invalid);
    }
    let mut value = String::new();
    fs::File::open(&file)
        .map_err(|_| Failure::Invalid)?
        .take(67)
        .read_to_string(&mut value)
        .map_err(|_| Failure::Invalid)?;
    let value = value.trim_end_matches(['\r', '\n']);
    if !digest(value) {
        return Err(Failure::Invalid);
    }
    Ok(value.to_ascii_lowercase())
}

#[derive(PartialEq, Eq)]
struct Source {
    life: LifeId,
    file: PathBuf,
    expected: String,
    stamp: Stamp,
}

struct Cached {
    source: Source,
    binding: String,
    result: Result<Arc<Verified>, Failure>,
}

pub(super) fn reason(error: Failure) -> &'static str {
    match error {
        Failure::Missing => "missing",
        Failure::Invalid => "invalid",
        Failure::Mismatch => "mismatch",
        Failure::Golden => "golden",
    }
}

impl Assets {
    pub(in crate::web) fn configured(shadow: bool, data: &Path, bundle: Option<&Bundle>) -> Self {
        let env = |name: &str| {
            (!shadow)
                .then(|| std::env::var_os(name))
                .flatten()
                .filter(|v| !v.is_empty())
        };
        let this = Self {
            data: data.to_owned(),
            manual: env("AIONEMA_RANKER4M_PACKAGE").map(PathBuf::from),
            pin: env("AIONEMA_RANKER4M_SHA256")
                .map(|v| v.into_string().unwrap_or_default().to_ascii_lowercase()),
            slot: Arc::new(Semaphore::new(1)),
            transfer: Default::default(),
            cache: Mutex::new(None),
        };
        if !shadow {
            if let Some(bundle) = bundle {
                let life = Ledger::open_read_only(life_path(data))
                    .and_then(|db| db.snapshot())
                    .map(|s| s.birth().life_id);
                if let Ok(life) = life {
                    this.refresh(life, bundle);
                }
            }
        }
        this
    }

    pub(super) fn manual(&self) -> bool {
        self.manual.is_some() || self.pin.is_some()
    }

    pub(super) fn acquire(&self) -> Result<OwnedSemaphorePermit, HostError> {
        self.slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| StoreError::Stale.into())
    }

    fn source(&self, life: LifeId) -> Result<Source, Failure> {
        let (file, expected) = if self.manual() {
            let path = self.manual.as_ref().ok_or(Failure::Missing)?;
            if metadata(path)?.is_dir() {
                let pin = directory_pin(path)?;
                if self.pin.as_ref().is_some_and(|expected| *expected != pin) {
                    return Err(Failure::Mismatch);
                }
                (path.join("ranker4m.zip"), pin)
            } else {
                (path.clone(), self.pin.clone().ok_or(Failure::Mismatch)?)
            }
        } else {
            let conn = Connection::open_with_flags(
                config::Settings::path(&self.data),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|_| Failure::Missing)?;
            conn.busy_timeout(std::time::Duration::from_millis(10))
                .map_err(|_| Failure::Missing)?;
            let sum: String = conn
                .query_row(
                    "SELECT digest FROM ranker4m_install WHERE life=?1",
                    [life.to_string()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|_| Failure::Missing)?
                .ok_or(Failure::Missing)?;
            if !digest(&sum) {
                return Err(Failure::Invalid);
            }
            let dir = self.data.join("ranker4m");
            if !metadata(&dir)?.is_dir() {
                return Err(Failure::Invalid);
            }
            (dir.join(format!("{sum}.zip")), sum)
        };
        if !digest(&expected) {
            return Err(Failure::Mismatch);
        }
        let stamp = stamp(&file)?;
        Ok(Source {
            life,
            file,
            expected,
            stamp,
        })
    }

    fn cached(&self, source: &Source, bundle: &Bundle) -> Option<Result<Arc<Verified>, Failure>> {
        let cache = self.cache.lock().ok()?;
        cache
            .as_ref()
            .filter(|item| {
                item.source == *source && item.binding == bundle.descriptor.binding_sha256
            })
            .map(|item| item.result.clone())
    }

    pub(super) fn refresh(&self, life: LifeId, bundle: &Bundle) {
        let Ok(source) = self.source(life) else {
            return;
        };
        if self.cached(&source, bundle).is_some() {
            return;
        }
        let result = read_package(&source.file)
            .and_then(|raw| Verified::from_zip(&raw, &source.expected, bundle))
            .map(Arc::new);
        if self.source(life).as_ref() == Ok(&source) {
            self.store(source, bundle, result);
        }
    }

    fn store(&self, source: Source, bundle: &Bundle, result: Result<Arc<Verified>, Failure>) {
        if let Ok(mut cache) = self.cache.lock() {
            *cache = Some(Cached {
                source,
                binding: bundle.descriptor.binding_sha256.clone(),
                result,
            });
        }
    }

    pub(super) fn installed(
        &self,
        life: LifeId,
        bundle: &Bundle,
        model: Arc<Verified>,
    ) -> Result<(), HostError> {
        let source = self.source(life).map_err(|_| StoreError::Stale)?;
        if source.expected != model.report().zip_sha256 {
            return Err(StoreError::Stale.into());
        }
        self.store(source, bundle, Ok(model));
        Ok(())
    }

    fn model(&self, life: LifeId, bundle: &Bundle) -> Result<Arc<Verified>, Failure> {
        let source = self.source(life)?;
        self.cached(&source, bundle).ok_or(Failure::Mismatch)?
    }

    pub(super) fn status(&self, life: LifeId, bundle: Option<&Bundle>) -> Package {
        let manual = self.manual();
        let Some(bundle) = bundle else {
            return Package::unavailable("assets_missing", manual);
        };
        match self.model(life, bundle) {
            Ok(model) => Package {
                status: "ready",
                manual,
                manifest: Some(model.manifest_sha256().into()),
                archive: Some(model.report().zip_sha256.clone()),
                revision: Some(model.report().revision.clone()),
            },
            Err(error) => Package::unavailable(reason(error), manual),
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

pub(in crate::web) fn prepare(
    app: &App,
    db: &Ledger,
    scope: &Scope,
    id: &str,
    basis: Option<&PersonalityBasis>,
) -> Option<MemoryRanking> {
    if app.is_shadow() {
        return None;
    }
    let state = db.snapshot().ok()?;
    let life = state.birth().life_id;
    let saved = db.read_rank_policy(life).ok()?;
    if saved.mode == Setting::Disabled || saved.version <= 0 {
        return None;
    }
    let bundle = app.ethos.shared_bundle()?;
    let personality = state.personality(scope).ok()?;
    let planner = state.model_binding(scope).ok()?;
    if saved.personality_version != personality.version
        || saved.model_version != planner.version
        || planner.target.is_none_or(|p| p.provider == "local")
        || saved.binding.as_ref() != Some(&bundle.descriptor.binding_sha256)
        || personality.enabled != basis.is_some()
        || basis.is_some_and(|b| {
            b.life != life
                || b.scope != *scope
                || b.event != id
                || b.version != saved.personality_version
                || Some(&b.binding_sha256) != saved.binding.as_ref()
        })
    {
        return None;
    }
    let model = match saved.mode {
        Setting::Rules if basis.is_some() => None,
        Setting::Observe | Setting::Apply => {
            let model = app.ranker.model(life, &bundle).ok()?;
            if saved.package.as_deref() != Some(model.manifest_sha256()) {
                return None;
            }
            Some(model)
        }
        _ => return None,
    };
    db.memory_ranking(bundle, scope, id, basis, &saved, model, config::now)
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::super::tests::life;
    use super::*;

    #[test]
    fn cli_directory_requires_matching_checksum_and_zip_pin() {
        let dir = tempfile::tempdir().unwrap();
        let mut assets = Assets::configured(true, dir.path(), None);
        assets.manual = Some(dir.path().to_owned());
        let zip = dir.path().join("ranker4m.zip");
        fs::write(&zip, b"test").unwrap();
        let sha = dir.path().join("sha256");
        assert!(assets.source(life()).is_err());
        fs::write(&sha, format!("{}\n", "a".repeat(64))).unwrap();
        assert_eq!(assets.source(life()).unwrap().expected, "a".repeat(64));
        assets.pin = Some("b".repeat(64));
        assert!(matches!(assets.source(life()), Err(Failure::Mismatch)));
        assets.manual = Some(zip.clone());
        let source = assets.source(life()).unwrap();
        fs::write(&zip, b"replacement").unwrap();
        assert!(source != assets.source(life()).unwrap());
        assets.pin = None;
        assert!(assets.source(life()).is_err());
        #[cfg(unix)]
        {
            fs::remove_file(&zip).unwrap();
            std::os::unix::fs::symlink(&sha, &zip).unwrap();
            assets.pin = Some("a".repeat(64));
            assert!(assets.source(life()).is_err());
        }
    }
}
