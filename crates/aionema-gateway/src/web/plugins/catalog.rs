//! Read-only snapshots of the public MaiBot catalog. This module has no installer or runner.
use super::{compat, package::sha, profiles::Contract};
use reqwest::{
    StatusCode,
    blocking::Client,
    header::{ACCEPT, ACCEPT_ENCODING},
    redirect, retry,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::{ORBIT, orbit_catalog};

const HEAD: &str = "https://api.github.com/repos/Mai-with-u/plugin-repo/commits/main";
const RAW: &str = "https://raw.githubusercontent.com/Mai-with-u/plugin-repo";
const MIB: usize = 1024 * 1024;
const MAX_PLUGINS: usize = 4096;
const BAD_INDEX: &str = "MaiBot 目录格式异常，请保留上次同步结果。";
const TIMEOUT: &str = "同步 MaiBot 目录超时，请稍后重试。";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub revision: String,
    pub items: Vec<Entry>,
    // Older snapshots discarded the commit whenever host version selection
    // failed. A fresh catalog lookup can now select an SDK-only profile.
    #[serde(default)]
    pub sdk_profiles: bool,
    // Eligible older releases only. Keep the lookup and manifest digests,
    // never a second listing or an installable copy of a historical release.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    earlier: BTreeMap<String, String>,
}

fn release_key(
    id: &str,
    version: &str,
    repository: &str,
    commit: &str,
    contract: &Contract,
) -> String {
    sha(
        serde_json::to_vec(&(id, version, repository, commit, contract))
            .expect("fixed version fields"),
    )
}

impl Snapshot {
    /// Check only a locally inspected revision. The host still verifies the
    /// package bytes, Life ownership, dependencies and fresh execution grant.
    pub(super) fn permits(&self, id: &str, version: &str, proof: &compat::Proof) -> bool {
        let Some(item) = self.items.iter().find(|e| e.id == id) else {
            return false;
        };
        if !is_sha(&self.revision)
            || item.status != "unverified"
            || item.repository != proof.repository
            || !is_sha(&proof.commit)
            || !proof.contract.valid()
        {
            return false;
        }
        if item.version == version {
            return proof.available(item);
        }
        if item.development || proof.development.is_some() {
            return false;
        }
        let key = release_key(
            id,
            version,
            &proof.repository,
            &proof.commit,
            &proof.contract,
        );
        self.earlier
            .get(&key)
            .is_some_and(|identity| proof.bound_to(identity))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub tags: Vec<String>,
    pub repository: String,
    pub license: String,
    pub commit: String,
    pub manifest: Value,
    pub status: String,
    pub reason: String,
    pub aliases: Vec<String>,
    #[serde(default)]
    pub development: bool,
}

struct Reader {
    client: Client,
    deadline: Instant,
}

impl Reader {
    fn get(&self, url: &str, accept: &str, limit: usize) -> Result<Vec<u8>, String> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(TIMEOUT.into());
        }
        let mut response = self
            .client
            .get(url)
            .header(ACCEPT, accept)
            .header(ACCEPT_ENCODING, "identity")
            .timeout(left.min(Duration::from_secs(25)))
            .send()
            .map_err(|_| "无法连接 MaiBot 官方目录，请检查网络。")?;
        if response.status() != StatusCode::OK {
            return Err(format!(
                "MaiBot 目录返回 HTTP {}，请稍后再试。",
                response.status().as_u16()
            ));
        }
        if response.content_length().is_some_and(|n| n > limit as u64) {
            return Err(BAD_INDEX.into());
        }
        let mut bytes = Vec::new();
        let mut block = [0; 32768];
        loop {
            if Instant::now() >= self.deadline {
                return Err(TIMEOUT.into());
            }
            let n = response
                .read(&mut block)
                .map_err(|_| "读取 MaiBot 目录时网络中断。")?;
            if n == 0 {
                return Ok(bytes);
            }
            if bytes.len() + n > limit {
                return Err(BAD_INDEX.into());
            }
            bytes.extend_from_slice(&block[..n]);
        }
    }

    fn index<T: DeserializeOwned>(&self, sha: &str, name: &str, limit: usize) -> Result<T, String> {
        let bytes = self.get(
            &format!("{RAW}/{sha}/{name}.json"),
            "application/json",
            limit,
        )?;
        serde_json::from_slice(&bytes).map_err(|_| BAD_INDEX.into())
    }
}

fn reader(seconds: u64) -> Result<Reader, String> {
    Ok(Reader {
        client: Client::builder()
            .https_only(true)
            .no_proxy()
            .referer(false)
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .connect_timeout(Duration::from_secs(8))
            .user_agent(concat!("Aionema/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "无法初始化目录连接。")?,
        deadline: Instant::now() + Duration::from_secs(seconds),
    })
}

/// Resolve only when the owner opens a branch preview. The installer will
/// fetch source by the exact commit, never by a mutable branch name.
pub(super) fn pin_head(item: &Entry) -> Result<String, String> {
    if !super::compat::can_pin(item) || repository(&item.repository)? != item.repository {
        return Err(BAD_INDEX.into());
    }
    let path = item
        .repository
        .strip_prefix("https://github.com/")
        .ok_or(BAD_INDEX)?;
    let bytes = reader(22)?.get(
        &format!("https://api.github.com/repos/{path}/commits/HEAD"),
        "application/vnd.github.sha",
        256 * 1024,
    )?;
    parse_head(&bytes)
}

pub(super) fn refresh() -> Result<Snapshot, String> {
    let reader = reader(90)?;
    // Request just the public commit ID. All five lookups use that same immutable revision.
    let head = reader.get(HEAD, "application/vnd.github.sha", 256 * 1024)?;
    let revision = parse_head(&head)?;
    assemble(
        &revision,
        reader.index(&revision, "plugins", MIB)?,
        reader.index(&revision, "plugin_details", 4 * MIB)?,
        reader.index(&revision, "plugin_versions", 12 * MIB)?,
        reader.index(&revision, "archived_plugins", 4 * MIB)?,
        reader.index(&revision, "blocked_release_versions", MIB)?,
    )
}

pub(super) fn is_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|c| c.is_ascii_hexdigit())
}

fn parse_head(data: &[u8]) -> Result<String, String> {
    let text = std::str::from_utf8(data).map_err(|_| BAD_INDEX)?.trim();
    #[derive(Deserialize)]
    struct Commit {
        sha: String,
    }
    let sha = if text.starts_with('{') {
        serde_json::from_str::<Commit>(text)
            .map_err(|_| BAD_INDEX)?
            .sha
    } else {
        text.to_owned()
    };
    if !is_sha(&sha) {
        return Err(BAD_INDEX.into());
    }
    Ok(sha.to_ascii_lowercase())
}

#[derive(Clone, Deserialize)]
struct Listing {
    id: String,
    #[serde(rename = "repositoryUrl")]
    repository: String,
    #[serde(default)]
    aliases: Vec<String>,
}

#[derive(Deserialize)]
struct Detail {
    id: String,
    manifest: Value,
}

#[derive(Deserialize)]
struct Releases {
    schema_version: u32,
    plugins: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    manifest_id: String,
    #[serde(rename = "repositoryUrl")]
    repository: String,
    mode: String,
    versions: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
    commit: String,
    prerelease: bool,
    yanked: bool,
    manifest: Value,
}

#[derive(Deserialize)]
struct Archived {
    #[serde(flatten)]
    listing: Listing,
    detail_snapshot: Option<Detail>,
}

#[derive(Deserialize)]
struct Blocked {
    id: String,
    #[serde(rename = "repositoryUrl")]
    repository: String,
    version: String,
}

fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub(super) fn repository(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim_end_matches('/');
    let url = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let (owner, project) = url
        .strip_prefix("https://github.com/")
        .and_then(|path| path.split_once('/'))
        .ok_or(BAD_INDEX)?;
    if !identifier(owner) || !identifier(project) {
        return Err(BAD_INDEX.into());
    }
    Ok(url.to_owned())
}

type Version = [u32; 3];

fn version(text: &str) -> Option<Version> {
    let mut parts = text.split('.');
    let mut out = [0; 3];
    for n in &mut out {
        let part = parts.next()?;
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn label(value: &Value, max: usize) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

impl Listing {
    fn validate(&mut self) -> Result<(), String> {
        if !identifier(&self.id)
            || self.aliases.len() > 32
            || self.aliases.iter().any(|s| !identifier(s))
        {
            return Err(BAD_INDEX.into());
        }
        self.repository = repository(&self.repository)?;
        Ok(())
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.id).chain(&self.aliases)
    }

    fn entry(self, manifest: &Value, status: &str, reason: &str) -> Result<Entry, String> {
        if !manifest.is_null()
            && (!manifest.is_object()
                || serde_json::to_vec(manifest).map_err(|_| BAD_INDEX)?.len() > 32 * 1024)
        {
            return Err(BAD_INDEX.into());
        }
        let mut tags = Vec::new();
        for field in [
            "plugin_type",
            "keywords",
            "categories",
            "tags",
            "capabilities",
        ] {
            let value = &manifest[field];
            for tag in value
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(value))
            {
                let tag = label(tag, 96);
                if !tag.is_empty() && tags.len() < 48 && !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
        }
        let author = &manifest["author"];
        let name = label(&manifest["name"], 128);
        Ok(Entry {
            name: if name.is_empty() {
                self.id.clone()
            } else {
                name
            },
            version: label(&manifest["version"], 48),
            author: label(
                if author.is_string() {
                    author
                } else {
                    &author["name"]
                },
                128,
            ),
            license: label(&manifest["license"], 128),
            description: label(&manifest["description"], 4096),
            tags,
            id: self.id,
            aliases: self.aliases,
            repository: self.repository,
            commit: String::new(),
            development: false,
            manifest: manifest.clone(),
            status: status.into(),
            reason: reason.into(),
        })
    }
}

// Blocked versions can still appear in the releases list with yanked=false.
// Check the catalog ID, its aliases, the manifest ID, and the repository identity.
type Denials = BTreeMap<String, BTreeSet<Version>>;

fn availability(release: &Release, manifest_id: &str) -> Result<Contract, &'static str> {
    let m = &release.manifest;
    if m["manifest_version"] != 2 {
        return Err("发布包未使用受支持的第 2 版插件清单。");
    }
    if !is_sha(&release.commit)
        || m["version"] != release.version
        || m["id"]
            .as_str()
            .is_none_or(|id| !id.eq_ignore_ascii_case(manifest_id))
    {
        return Err("发布包的提交、插件标识或版本与清单不符。");
    }
    Contract::select(m)
}

fn select(
    listing: Listing,
    package: Option<&Package>,
    fallback: &Value,
    denied: &Denials,
    earlier: &mut BTreeMap<String, String>,
) -> Result<Entry, String> {
    let Some(package) = package else {
        return listing.entry(fallback, "incompatible", "上游缺少可核验的发布索引。");
    };
    if !package.repository.eq_ignore_ascii_case(&listing.repository) {
        return listing.entry(fallback, "incompatible", "目录与版本索引中的仓库不一致。");
    }
    let mut releases = BTreeMap::new();
    for candidate in &package.versions {
        let Some(v) = version(&candidate.version) else {
            if candidate.prerelease {
                continue;
            }
            return listing.entry(fallback, "incompatible", "无法识别上游的发布版本号。");
        };
        if releases.insert(v, candidate).is_some() {
            return listing.entry(fallback, "incompatible", "上游的同一版本有多条记录。");
        }
    }
    let mut blocked = BTreeSet::new();
    for name in listing
        .names()
        .chain([&listing.repository, &package.manifest_id])
    {
        if let Some(versions) = denied.get(&name.to_ascii_lowercase()) {
            blocked.extend(versions.iter().copied());
        }
    }
    if package.mode == "branch" {
        let Some(number) = fallback["version"].as_str().and_then(version) else {
            return listing.entry(fallback, "incompatible", "无法识别上游的发布版本号。");
        };
        if blocked.contains(&number) || releases.get(&number).is_some_and(|r| r.yanked) {
            return listing.entry(fallback, "withdrawn", "上游已封禁此版本。");
        }
        if fallback["manifest_version"] != 2 {
            return listing.entry(
                fallback,
                "incompatible",
                "发布包未使用受支持的第 2 版插件清单。",
            );
        }
        if fallback["id"]
            .as_str()
            .is_none_or(|id| !id.eq_ignore_ascii_case(&package.manifest_id))
        {
            return listing.entry(
                fallback,
                "incompatible",
                "发布包的提交、插件标识或版本与清单不符。",
            );
        }
        if let Err(reason) = super::profiles::Contract::select(fallback) {
            return listing.entry(fallback, "incompatible", reason);
        }
        let mut entry = listing.entry(fallback, "unverified", "此开发版本暂不支持安装。")?;
        entry.development = true;
        return Ok(entry);
    }
    if package.mode != "releases" {
        return listing.entry(fallback, "incompatible", "上游缺少可核验的发布索引。");
    }
    let mut withdrawn = None;
    let mut unsupported = None;
    let mut selected = None;
    for (number, release) in releases.into_iter().rev() {
        if release.yanked || blocked.contains(&number) {
            withdrawn.get_or_insert(release);
            continue;
        }
        if release.prerelease {
            continue;
        }
        let contract = match availability(release, &package.manifest_id) {
            Ok(contract) => contract,
            Err(reason) => {
                unsupported.get_or_insert((release, reason));
                continue;
            }
        };
        if selected.is_some() {
            // Reuse the install-time checks on each older release, including
            // manifest bounds, declared capabilities and supported dependencies.
            let Ok(mut entry) = listing.clone().entry(&release.manifest, "unverified", "") else {
                continue;
            };
            entry.commit = release.commit.to_ascii_lowercase();
            if compat::eligible(&entry) {
                let key = release_key(
                    &entry.id,
                    &entry.version,
                    &entry.repository,
                    &entry.commit,
                    &contract,
                );
                earlier.insert(key, compat::identity(&entry));
            }
            continue;
        }
        // Details describe the current branch and can differ from this immutable release.
        let reason = if withdrawn.is_some() {
            "已跳过上游撤回或封禁的版本。此版本尚未在恒宇中验证。"
        } else {
            "此版本的 SDK、依赖与运行能力尚未在恒宇中验证。"
        };
        let mut entry = listing
            .clone()
            .entry(&release.manifest, "unverified", reason)?;
        entry.commit = release.commit.to_ascii_lowercase();
        selected = Some(entry);
    }
    if let Some(entry) = selected {
        return Ok(entry);
    }
    if let Some((release, reason)) = unsupported {
        return listing.entry(&release.manifest, "incompatible", reason);
    }
    if let Some(release) = withdrawn {
        return listing.entry(&release.manifest, "withdrawn", "上游已撤回或封禁可选版本。");
    }
    let blocked_detail = fallback["version"]
        .as_str()
        .and_then(version)
        .is_some_and(|number| blocked.contains(&number));
    if blocked_detail {
        return listing.entry(fallback, "withdrawn", "上游已封禁此版本。");
    }
    listing.entry(fallback, "incompatible", "上游没有可用的稳定发布包。")
}

fn assemble(
    revision: &str,
    listings: Vec<Listing>,
    details: Vec<Detail>,
    releases: Releases,
    archives: Vec<Archived>,
    blocks: Vec<Blocked>,
) -> Result<Snapshot, String> {
    if releases.schema_version != 1
        || listings.is_empty()
        || listings.len() + archives.len() > MAX_PLUGINS
        || releases.plugins.len() > MAX_PLUGINS
        || details.len() > MAX_PLUGINS
        || blocks.len() > 16384
    {
        return Err(BAD_INDEX.into());
    }
    let mut denied = Denials::new();
    for row in blocks {
        if !identifier(&row.id) {
            return Err(BAD_INDEX.into());
        }
        let number = version(&row.version).ok_or(BAD_INDEX)?;
        for key in [row.id, repository(&row.repository)?] {
            denied
                .entry(key.to_ascii_lowercase())
                .or_default()
                .insert(number);
        }
    }
    let mut descriptions = BTreeMap::new();
    for row in details {
        if !identifier(&row.id)
            || descriptions
                .insert(row.id.to_ascii_lowercase(), row.manifest)
                .is_some()
        {
            return Err(BAD_INDEX.into());
        }
    }
    let mut packages = BTreeMap::new();
    for mut row in releases.plugins {
        row.repository = repository(&row.repository)?;
        if !identifier(&row.id)
            || !identifier(&row.manifest_id)
            || row.versions.len() > 256
            || packages.insert(row.id.to_ascii_lowercase(), row).is_some()
        {
            return Err(BAD_INDEX.into());
        }
    }
    let mut retired = BTreeSet::new();
    let mut archives = archives;
    for record in &mut archives {
        record.listing.validate()?;
        retired.insert(record.listing.repository.to_ascii_lowercase());
    }
    let mut items = Vec::new();
    let mut earlier = BTreeMap::new();
    let mut claimed = BTreeMap::new();
    for mut listing in listings {
        listing.validate()?;
        let key = listing.id.to_ascii_lowercase();
        if claimed.contains_key(&key) {
            return Err(BAD_INDEX.into());
        }
        let package = listing
            .names()
            .find_map(|s| packages.get(&s.to_ascii_lowercase()));
        if let Some(p) = package {
            if listing.repository.eq_ignore_ascii_case(&p.repository)
                && !listing
                    .names()
                    .any(|id| id.eq_ignore_ascii_case(&p.manifest_id))
            {
                listing.aliases.push(p.manifest_id.clone());
            }
        }
        for alias in listing.names() {
            if claimed
                .insert(alias.to_ascii_lowercase(), key.clone())
                .is_some_and(|old| old != key)
            {
                return Err(BAD_INDEX.into());
            }
        }
        let detail = listing
            .names()
            .find_map(|s| descriptions.get(&s.to_ascii_lowercase()))
            .unwrap_or(&Value::Null);
        if retired.contains(&listing.repository.to_ascii_lowercase()) {
            items.push(listing.entry(detail, "withdrawn", "上游已归档此插件。")?);
        } else {
            items.push(select(listing, package, detail, &denied, &mut earlier)?);
        }
    }
    // An ID can be reused by an active entry at a new repository. Never replace
    // the active entry with that older archive or emit duplicate marketplace IDs.
    for record in archives.into_iter().rev() {
        let listing = record.listing;
        let key = listing.id.to_ascii_lowercase();
        if claimed.insert(key.clone(), key).is_none() {
            let detail = record
                .detail_snapshot
                .as_ref()
                .map(|d| &d.manifest)
                .unwrap_or(&Value::Null);
            items.push(listing.entry(detail, "withdrawn", "上游已归档此插件。")?);
        }
    }
    Ok(Snapshot {
        revision: revision.to_owned(),
        items,
        sdk_profiles: true,
        earlier,
    })
}
