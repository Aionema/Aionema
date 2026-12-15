//! Native catalog metadata and immutable package bytes. Browsing and syncing
//! never import a Python module. Only the owner can request a particular file.
use super::{package::*, *};
use reqwest::{blocking::Client, redirect, retry};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    time::Duration,
};

const INDEX: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../plugins/index.json"
));
const MAX_INDEX: usize = 8 * 1024 * 1024;
const MAX_PACKAGE: usize = 512 * 1024;
const INVALID: HostError = HostError::Bad("恒宇目录的发布记录无效，已保留本机版本。");
const MODIFIED: HostError = HostError::Bad("同一版本的发布文件或发布者已变化，已保留本机版本。");
const MISMATCH: HostError = HostError::Bad("原生插件包与发布记录不一致，已取消安装。");
const OFFLINE: HostError = HostError::Bad("恒宇目录同步失败，已保留本机版本。");
const UNAVAILABLE: HostError = HostError::Bad("此版本已撤下或不支持当前系统。");

macro_rules! example {
    ($id:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/packages/",
            $id,
            "/0.1.0-alpha.1.aionema-plugin"
        ))
    };
}

fn included(id: &str) -> Option<&'static [u8]> {
    Some(match id {
        "demo.units" => example!("demo.units"),
        "demo.filters" => example!("demo.filters"),
        "demo.observer" => example!("demo.observer"),
        "demo.fieldnote" => example!("demo.fieldnote"),
        "demo.sparkline" => example!("demo.sparkline"),
        "demo.catchup" => example!("demo.catchup"),
        "demo.hooks" => example!("demo.hooks"),
        _ => return None,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RuntimeInfo {
    protocol: u8,
    version: String,
    sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Release {
    pub manifest: Manifest,
    pub publisher: String,
    pub repository: String,
    pub source_revision: String,
    released: String,
    pub notes: BTreeMap<String, String>,
    pub sha256: String,
    bytes: usize,
    pub runtime: RuntimeInfo,
    pub withdrawn: bool,
    platforms: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Index {
    format: String,
    pub releases: Vec<Release>,
}

pub(super) struct Snapshot {
    pub revision: String,
    pub refreshed_at: Option<i64>,
    pub index: Index,
}

fn sha_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

fn github(s: &str) -> bool {
    let Some((owner, project)) = s
        .strip_prefix("https://github.com/")
        .and_then(|v| v.split_once('/'))
    else {
        return false;
    };
    (1..=39).contains(&owner.len())
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && !owner.contains("--")
        && owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        && (1..=100).contains(&project.len())
        && !matches!(project, "." | "..")
        && !project.to_ascii_lowercase().ends_with(".git")
        && project
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn date(s: &str) -> bool {
    if s.len() != 10
        || !s.is_ascii()
        || s.as_bytes()[4] != b'-'
        || s.as_bytes()[7] != b'-'
        || !s
            .bytes()
            .enumerate()
            .all(|(i, c)| matches!(i, 4 | 7) || c.is_ascii_digit())
    {
        return false;
    }
    let year = s[..4].parse::<u32>().unwrap_or(0);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match &s[5..7] {
        "02" => {
            if leap {
                29
            } else {
                28
            }
        }
        "04" | "06" | "09" | "11" => 30,
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return false,
    };
    year > 0 && s[8..].parse::<u32>().is_ok_and(|d| (1..=days).contains(&d))
}

impl Release {
    fn validate(&self) -> Result<(), HostError> {
        let m = &self.manifest;
        if m.validate_declaration(false).is_err()
            || serde_json::to_vec(m)?.len() > 65536
            || m.id == EXAMPLE
            || compat::reserved(&m.id)
            || !label(&self.publisher, 100)
            || !github(&self.repository)
            || !sha_id(&self.source_revision)
            || !date(&self.released)
            || self.notes.len() != 2
            || !["zh-CN", "en"]
                .iter()
                .all(|k| self.notes.get(*k).is_some_and(|s| label(s, 1000)))
            || self.sha256.len() != 64
            || !sha_id(&self.sha256)
            || !(1..=MAX_PACKAGE).contains(&self.bytes)
            || self.runtime.protocol != 1
            || !version(&self.runtime.version)
                .is_some_and(|(core, rank)| core[0] == 0 && rank != u64::MAX)
            || self.runtime.sha256.len() != 64
            || !sha_id(&self.runtime.sha256)
            || self.platforms.is_empty()
            || self.platforms.len() > 3
            || !self
                .platforms
                .iter()
                .all(|s| matches!(s.as_str(), "macos" | "windows" | "linux"))
            || self.platforms.iter().collect::<BTreeSet<_>>().len() != self.platforms.len()
        {
            return Err(INVALID);
        }
        Ok(())
    }
    pub fn available(&self) -> bool {
        !self.withdrawn && self.platforms.iter().any(|os| os == std::env::consts::OS)
    }
    fn path(&self) -> String {
        format!(
            "packages/{}/{}.aionema-plugin",
            self.manifest.id, self.manifest.version
        )
    }
    fn bundled(&self) -> Option<&'static [u8]> {
        included(&self.manifest.id).filter(|b| b.len() == self.bytes && sha(b) == self.sha256)
    }
    pub fn summary(&self) -> Value {
        json!({"version":self.manifest.version,"publisher":self.publisher,"repository":self.repository,
            "source_revision":self.source_revision,"released":self.released,"notes":self.notes,"sha256":self.sha256,
            "bytes":self.bytes,"runtime":self.runtime,"withdrawn":self.withdrawn,"platforms":self.platforms,
            "bundled":self.bundled().is_some(),"available":self.available()})
    }
    pub fn matches(&self, package: &Package) -> bool {
        package.upstream.is_none()
            && package.runtime.as_ref().is_some_and(|rt| {
                rt.version == self.runtime.version
                    && rt.protocol == self.runtime.protocol
                    && rt.sha256 == self.runtime.sha256
            })
            && serde_json::to_value(&package.manifest).ok()
                == serde_json::to_value(&self.manifest).ok()
    }
    fn check_bytes(&self, bytes: &[u8]) -> Result<Package, HostError> {
        if bytes.len() != self.bytes || sha(bytes) != self.sha256 {
            return Err(MISMATCH);
        }
        let package: Package = serde_json::from_slice(bytes).map_err(|_| MISMATCH)?;
        package.validate().map_err(|_| MISMATCH)?;
        if !self.matches(&package) {
            return Err(MISMATCH);
        }
        Ok(package)
    }
    pub fn load(&self, revision: &str) -> Result<Package, HostError> {
        self.validate()?;
        if !self.available() {
            return Err(UNAVAILABLE);
        }
        if let Some(bytes) = self.bundled() {
            return self.check_bytes(bytes);
        }
        if !sha_id(revision) {
            return Err(INVALID);
        }
        let url = format!(
            "https://raw.githubusercontent.com/Aionema/Aionema/{revision}/plugins/{}",
            self.path()
        );
        let bytes = get(&url, "application/octet-stream", self.bytes)
            .map_err(|_| HostError::Bad("无法取得选中的原生插件包，请稍后重试。"))?;
        self.check_bytes(&bytes)
    }
}

impl Index {
    pub fn parse(bytes: &[u8]) -> Result<Self, HostError> {
        if bytes.len() > MAX_INDEX {
            return Err(INVALID);
        }
        let index: Index = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if index.format != "aionema.catalog.v1" || index.releases.len() > 2048 {
            return Err(INVALID);
        }
        let mut keys = BTreeSet::new();
        let mut owners = BTreeMap::new();
        for r in &index.releases {
            r.validate()?;
            let id = &r.manifest.id;
            let owner = (&r.publisher, &r.repository);
            if !keys.insert((id, &r.manifest.version))
                || owners.insert(id, owner).is_some_and(|old| old != owner)
            {
                return Err(INVALID);
            }
        }
        Ok(index)
    }

    /// The publish ledger is append-only. A withdrawal changes one flag and
    /// leaves an auditable record of the package that is no longer available.
    pub fn follows(&self, old: &Index) -> Result<(), HostError> {
        let releases: BTreeMap<_, _> = self
            .releases
            .iter()
            .map(|r| ((&r.manifest.id, &r.manifest.version), r))
            .collect();
        for prior in &old.releases {
            let Some(&next) = releases.get(&(&prior.manifest.id, &prior.manifest.version)) else {
                return Err(MODIFIED);
            };
            let mut expected = prior.clone();
            expected.withdrawn |= next.withdrawn;
            if serde_json::to_value(expected)? != serde_json::to_value(next)? {
                return Err(MODIFIED);
            }
        }
        Ok(())
    }
    pub fn grouped(self) -> BTreeMap<String, Vec<Release>> {
        let mut groups = BTreeMap::<String, Vec<Release>>::new();
        for r in self.releases {
            groups.entry(r.manifest.id.clone()).or_default().push(r);
        }
        for rows in groups.values_mut() {
            rows.sort_by_cached_key(|r| std::cmp::Reverse(version(&r.manifest.version)));
        }
        groups
    }
}

fn get(url: &str, accept: &str, limit: usize) -> Result<Vec<u8>, HostError> {
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .referer(false)
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(24))
        .user_agent(concat!("Aionema/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| OFFLINE)?;
    let response = client
        .get(url)
        .header("Accept", accept)
        .header("Accept-Encoding", "identity")
        .send()
        .map_err(|_| OFFLINE)?;
    if response.status() != reqwest::StatusCode::OK
        || response.content_length().is_some_and(|n| n > limit as u64)
    {
        return Err(OFFLINE);
    }
    let mut bytes = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OFFLINE)?;
    if bytes.is_empty() || bytes.len() > limit {
        return Err(OFFLINE);
    }
    Ok(bytes)
}

impl Snapshot {
    pub fn read(c: &Connection) -> Result<Self, HostError> {
        let row: Option<(String, i64, String)> = c
            .query_row(
                "SELECT revision,refreshed,snapshot FROM native_catalog WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((revision, at, json)) = row {
            if !sha_id(&revision) {
                return Err(INVALID);
            }
            Ok(Self {
                revision,
                refreshed_at: Some(at),
                index: Index::parse(json.as_bytes())?,
            })
        } else {
            Ok(Self {
                revision: env!("AIONEMA_REVISION").to_owned(),
                refreshed_at: None,
                index: Index::parse(INDEX)?,
            })
        }
    }

    pub fn fetch() -> Result<Self, HostError> {
        let head = get(
            "https://api.github.com/repos/Aionema/Aionema/commits/main",
            "application/vnd.github.sha",
            256 * 1024,
        )?;
        let text = std::str::from_utf8(&head).map_err(|_| INVALID)?.trim();
        let revision = if text.starts_with('{') {
            #[derive(Deserialize)]
            struct Commit {
                sha: String,
            }
            serde_json::from_slice::<Commit>(&head)
                .map_err(|_| INVALID)?
                .sha
        } else {
            text.to_owned()
        };
        if !sha_id(&revision) {
            return Err(INVALID);
        }
        let raw = get(
            &format!(
                "https://raw.githubusercontent.com/Aionema/Aionema/{revision}/plugins/index.json"
            ),
            "application/json",
            MAX_INDEX,
        )?;
        Ok(Self {
            revision,
            refreshed_at: Some(config::now()),
            index: Index::parse(&raw)?,
        })
    }

    pub fn summary(&self) -> Value {
        json!({"revision":self.revision,"refreshed_at":self.refreshed_at,"bundled":self.refreshed_at.is_none()})
    }

    pub fn store(&self, c: &Connection) -> Result<(), HostError> {
        if !sha_id(&self.revision) {
            return Err(INVALID);
        }
        self.index.follows(&Self::read(c)?.index)?;
        c.execute(
            "INSERT OR REPLACE INTO native_catalog VALUES(1,?1,?2,?3)",
            params![
                self.revision,
                self.refreshed_at.ok_or(INVALID)?,
                serde_json::to_string(&self.index)?
            ],
        )?;
        Ok(())
    }
}

/// A publication remains identified by both its original file digest and
/// the normalized object persisted in the local operator database.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Origin {
    pub release: Release,
    pub revision: String,
    digest: String,
}
impl Origin {
    pub fn check(&self, p: &Package) -> Result<(), HostError> {
        if self.digest != p.digest()? || !self.release.matches(p) {
            return Err(MISMATCH);
        }
        self.release.validate()
    }
    pub fn still_listed(&self, index: &Index) -> bool {
        index.releases.iter().any(|r| {
            r.manifest.id == self.release.manifest.id
                && r.manifest.version == self.release.manifest.version
                && r.sha256 == self.release.sha256
                && r.available()
        })
    }
}

pub(super) struct Offers {
    pub revision: String,
    pub releases: Vec<Release>,
}

impl Offers {
    pub fn selected(&self) -> Option<&Release> {
        self.releases.iter().find(|r| r.available())
    }
    pub fn lookup(&self, current: &Origin) -> Option<&Release> {
        self.releases.iter().find(|r| {
            r.manifest.version == current.release.manifest.version
                && r.sha256 == current.release.sha256
        })
    }
    pub fn origin(&self, package: &Package) -> Result<Origin, HostError> {
        let release = self.selected().ok_or(UNAVAILABLE)?;
        if !release.matches(package) {
            return Err(MISMATCH);
        }
        Ok(Origin {
            release: release.clone(),
            revision: self.revision.clone(),
            digest: package.digest()?,
        })
    }
}

pub(super) fn group(revision: &str, releases: Vec<Release>) -> Offers {
    Offers {
        revision: revision.to_owned(),
        releases,
    }
}

/// Validate a proposed tree without importing plugins or starting a Life.
/// An optional previous index enforces immutable, append-only publishing.
pub(crate) fn verify_tree(root: &Path, previous: Option<&Path>) -> Result<usize, HostError> {
    fn bytes(path: &Path, limit: usize) -> Result<Vec<u8>, HostError> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.len() > limit as u64 {
            return Err(INVALID);
        }
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(limit as u64 + 1)
            .read_to_end(&mut data)?;
        if data.len() > limit {
            return Err(INVALID);
        }
        Ok(data)
    }
    let current = Index::parse(&bytes(&root.join("index.json"), MAX_INDEX)?)?;
    if let Some(old) = previous {
        current.follows(&Index::parse(&bytes(old, MAX_INDEX)?)?)?;
    }
    let mut expected = BTreeSet::new();
    if !std::fs::symlink_metadata(root.join("packages"))?.is_dir() {
        return Err(INVALID);
    }
    for release in &current.releases {
        let dir = root.join("packages").join(&release.manifest.id);
        if !std::fs::symlink_metadata(&dir)?.is_dir() {
            return Err(INVALID);
        }
        let path = root.join(release.path());
        release.check_bytes(&bytes(&path, MAX_PACKAGE)?)?;
        expected.insert(path);
    }
    for entry in std::fs::read_dir(root.join("packages"))? {
        let dir = entry?;
        if !dir.file_type()?.is_dir() {
            return Err(INVALID);
        }
        for entry in std::fs::read_dir(dir.path())? {
            if !expected.remove(&entry?.path()) {
                return Err(INVALID);
            }
        }
    }
    if !expected.is_empty() {
        return Err(INVALID);
    }
    Ok(current.releases.len())
}

#[cfg(test)]
pub(super) fn starlight_catalog(update: bool) -> Snapshot {
    let mut index = Index::parse(INDEX).unwrap();
    for new in [false, true] {
        if new && !update {
            break;
        }
        let (p, bytes) = starlight_bytes(new);
        let rt = p.runtime.as_ref().unwrap();
        index.releases.push(Release {
            manifest: p.manifest,
            publisher: "Aionema".into(),
            repository: "https://github.com/Aionema/Aionema-SDK".into(),
            source_revision: if new { "e" } else { "a" }.repeat(40),
            released: "2026-12-15".into(),
            notes: BTreeMap::from([
                ("zh-CN".into(), "本地验收".into()),
                ("en".into(), "Local verification".into()),
            ]),
            sha256: sha(&bytes),
            bytes: bytes.len(),
            runtime: RuntimeInfo {
                protocol: rt.protocol,
                version: rt.version.clone(),
                sha256: rt.sha256.clone(),
            },
            withdrawn: false,
            platforms: vec!["macos".into(), "linux".into(), "windows".into()],
        });
    }
    Snapshot {
        revision: if update { "b" } else { "a" }.repeat(40),
        refreshed_at: Some(config::now()),
        index: Index::parse(&serde_json::to_vec(&index).unwrap()).unwrap(),
    }
}

#[cfg(test)]
fn starlight_bytes(update: bool) -> (Package, Vec<u8>) {
    let mut p = Package::example().unwrap();
    p.manifest.id = "demo.starlight".into();
    if update {
        p.manifest.version = "0.2.0-alpha.1".into();
        p.manifest
            .settings
            .iter_mut()
            .find(|s| s.key == "step")
            .unwrap()
            .default = json!(2);
    }
    let bytes = serde_json::to_vec(&p).unwrap();
    (p, bytes)
}

#[cfg(test)]
pub(super) fn read_starlight(release: &Release, update: bool) -> Result<Package, HostError> {
    assert_eq!(release.manifest.id, "demo.starlight");
    release.check_bytes(&starlight_bytes(update).1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn published_examples_check_without_an_interpreter() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let index = Index::parse(INDEX).unwrap();
        assert_eq!(verify_tree(&root, None).unwrap(), index.releases.len());
        assert!(
            index
                .releases
                .iter()
                .filter(|x| x.bundled().is_some())
                .count()
                >= 7
        );
        let mut row = index.releases[0].clone();
        let data = row.bundled().unwrap();
        assert!(row.check_bytes(&data[1..]).is_err());
        row.manifest.description = "different".into();
        assert!(row.check_bytes(data).is_err());
        assert!(date("2024-02-29") && !date("2025-02-29") && !date("2026-2-4"));
    }

    #[test]
    fn only_listed_prior_releases_can_replace_a_withdrawn_current_installation() {
        let dir = tempfile::tempdir().unwrap();
        let path = config::Settings::path(dir.path());
        config::Settings::open(&path).unwrap();
        let c = Connection::open(&path).unwrap();
        let host = Host::new(dir.path());
        let mut snapshot = Snapshot::read(&c).unwrap();
        let first = snapshot
            .index
            .releases
            .iter()
            .position(|r| r.manifest.id == "demo.sparkline")
            .unwrap();
        let mut release = snapshot.index.releases[first].clone();
        let original = release.check_bytes(release.bundled().unwrap()).unwrap();
        let installed = |life: &str| {
            let q =
                serde_json::from_value(json!({"source":"registry","q":"demo.sparkline"})).unwrap();
            market::search(
                &c,
                life,
                q,
                false,
                &host.observers,
                host.environments.source(),
                &Default::default(),
            )
            .unwrap()["items"][0]
                .clone()
        };
        let request = |life: &str, action: &str| {
            let row = installed(life);
            market::Manage {
                action: action.into(),
                key: row["key"].as_str().unwrap().into(),
                version_token: row["version_token"].as_str().unwrap().into(),
                confirm: true,
                ..Default::default()
            }
        };
        for life in ["one", "two"] {
            market::manage(
                &c,
                life,
                request(life, "install"),
                Some(original.clone()),
                &host,
                None,
                &Default::default(),
            )
            .unwrap();
        }
        let mut next = original.clone();
        next.manifest.version = "0.5.0-alpha.1".into();
        release.manifest = next.manifest.clone();
        release.source_revision = "b".repeat(40);
        let bytes = serde_json::to_vec(&next).unwrap();
        release.sha256 = sha(&bytes);
        release.bytes = bytes.len();
        let checked = release.check_bytes(&bytes).unwrap();
        snapshot.revision = "c".repeat(40);
        snapshot.refreshed_at = Some(1000);
        snapshot.index.releases.push(release);
        market::refresh_registry(&c, &snapshot).unwrap();
        for life in ["one", "two"] {
            let update = request(life, "update");
            let (package, report) = market::checked_change(
                &c,
                life,
                &update,
                Some(checked.clone()),
                &Default::default(),
            )
            .unwrap();
            assert_eq!(report["to"]["publisher"], "Aionema");
            assert_eq!(report["to"]["commit"], "b".repeat(40));
            market::manage(
                &c,
                life,
                update,
                Some(package),
                &host,
                None,
                &Default::default(),
            )
            .unwrap();
            assert_eq!(
                installed(life)["rollback_version"],
                original.manifest.version
            );
        }
        snapshot.index.releases.last_mut().unwrap().withdrawn = true;
        snapshot.revision = "d".repeat(40);
        market::refresh_registry(&c, &snapshot).unwrap();
        assert_eq!(installed("one")["status"], "withdrawn");
        let rollback = request("one", "rollback");
        let (package, _) =
            market::checked_change(&c, "one", &rollback, None, &Default::default()).unwrap();
        market::manage(
            &c,
            "one",
            rollback,
            Some(package),
            &host,
            None,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(
            installed("one")["installed_version"],
            original.manifest.version
        );
        assert_eq!(installed("one")["enabled"], false);
        let pending = request("two", "rollback");
        let (prior, _) =
            market::checked_change(&c, "two", &pending, None, &Default::default()).unwrap();
        snapshot.index.releases[first].withdrawn = true;
        snapshot.revision = "e".repeat(40);
        market::refresh_registry(&c, &snapshot).unwrap();
        assert!(
            market::manage(
                &c,
                "two",
                pending,
                Some(prior),
                &host,
                None,
                &Default::default()
            )
            .is_err()
        );
        let blocked = installed("two");
        assert_eq!(blocked["rollback_blocked"], true);
        assert!(blocked["rollback_version"].is_null());
        assert!(
            market::checked_change(
                &c,
                "two",
                &request("two", "rollback"),
                None,
                &Default::default()
            )
            .is_err()
        );
    }

    #[test]
    fn catalog_withdrawal_survives_restart_and_a_replaced_version_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = config::Settings::path(dir.path());
        config::Settings::open(&path).unwrap();
        let c = Connection::open(&path).unwrap();
        let mut snapshot = Snapshot::read(&c).unwrap();
        let original = snapshot.index.clone();
        snapshot.revision = "a".repeat(40);
        snapshot.refreshed_at = Some(1000);
        snapshot.index.releases[0].sha256 = "b".repeat(64);
        assert!(snapshot.store(&c).is_err());
        assert!(Snapshot::read(&c).unwrap().refreshed_at.is_none());
        snapshot.index = original.clone();
        snapshot.index.releases[0].withdrawn = true;
        snapshot.store(&c).unwrap();
        drop(c);
        let c = Connection::open(&path).unwrap();
        assert!(Snapshot::read(&c).unwrap().index.releases[0].withdrawn);
        snapshot.index = original;
        assert!(snapshot.store(&c).is_err());
        assert!(Snapshot::read(&c).unwrap().index.releases[0].withdrawn);
    }
}
