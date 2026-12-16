//! Pinned public model installation. Only verified local bundles reach the chat host.
//! Inputs are compiled into the binary. No environment token or caller URL is accepted.
mod disk;
mod network;
pub(super) mod ranker;
#[cfg(test)]
mod tests;

use aionema_life::ethos::e5::Bundle;
use reqwest::Url;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

const PINS: &str = include_str!("hub/pins.json");
const ETHOS: &str = "Kohaku2580/ethos-5m-open-v0.1.0";
const E5: &str = "intfloat/multilingual-e5-small";
// Frozen public inventory plus the paired core and inference operator binding.
// A room that used a different private export must not silently adopt this one.
pub(super) const BINDING: &str = "e66187a59604c767f733c50f320949e749607baf452118cdffe5b00ffed024bd";
const MAX_FILE: u64 = 512 << 20;
const MAX_TOTAL: u64 = 1 << 30;

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Manifest,
    UnsafePath,
    Conflict,
    Busy,
    Storage,
    Network,
    Status(u16),
    Redirect,
    Integrity,
    Incompatible,
}

impl Failure {
    // Neither provider response bodies nor URLs (including signed CDN queries)
    // nor local installation paths belong in console diagnostics.
    fn message(self) -> String {
        match self {
            Self::Manifest => "内置模型清单无效，请更新程序。".into(),
            Self::UnsafePath => "模型目录包含链接或非常规路径，已停止安装。".into(),
            Self::Conflict => "目标目录已有其他文件，已保留原件。请检查本机模型目录。".into(),
            Self::Busy => "另一进程正在安装模型，请稍后重试。".into(),
            Self::Storage => "无法读写本机模型目录，请检查权限和可用空间。".into(),
            Self::Network => "下载中断，请检查网络后重试。已校验的文件会保留。".into(),
            Self::Status(code) => format!("模型下载服务返回 HTTP {code}，请稍后重试。"),
            Self::Redirect => "模型服务返回了不受信任的下载地址。".into(),
            Self::Integrity => "模型文件大小或 SHA-256 校验失败，未启用。".into(),
            Self::Incompatible => "模型与本机推理程序不兼容，未启用。".into(),
        }
    }
}

type Checked<T> = Result<T, Failure>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pins {
    ethos_repo: String,
    ethos_revision: String,
    e5_repo: String,
    e5_revision: String,
    files: Vec<Asset>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Ethos,
    E5,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    source: Source,
    remote: String,
    path: String,
    bytes: u64,
    sha256: String,
}

fn hex(s: &str, width: usize) -> bool {
    s.len() == width
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn relative(path: &str) -> bool {
    path.len() <= 512
        && path.split('/').all(|part| {
            let name = part.split('.').next().unwrap_or("").to_ascii_uppercase();
            !part.is_empty()
                && !part.ends_with('.')
                && !matches!(name.as_str(), "AUX" | "NUL" | "CON" | "PRN")
                && !(name.len() == 4
                    && (name.starts_with("COM") || name.starts_with("LPT"))
                    && name.as_bytes()[3].is_ascii_digit())
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
}

impl Pins {
    fn embedded() -> Checked<Self> {
        let pins: Self = serde_json::from_str(PINS).map_err(|_| Failure::Manifest)?;
        pins.validate()?;
        Ok(pins)
    }

    fn validate(&self) -> Checked<u64> {
        if self.ethos_repo != ETHOS
            || self.e5_repo != E5
            || !hex(&self.ethos_revision, 40)
            || !hex(&self.e5_revision, 40)
            || !(1..=128).contains(&self.files.len())
        {
            return Err(Failure::Manifest);
        }
        let mut files = BTreeSet::new();
        let mut total = 0;
        for entry in &self.files {
            if !relative(&entry.path)
                || !relative(&entry.remote)
                || !(entry.path.starts_with("ethos/") || entry.path.starts_with("e5/"))
                || !files.insert(entry.path.to_ascii_lowercase())
                || !(1..=MAX_FILE).contains(&entry.bytes)
                || !hex(&entry.sha256, 64)
            {
                return Err(Failure::Manifest);
            }
            total += entry.bytes;
        }
        if total > MAX_TOTAL
            || files.iter().any(|file| {
                file.match_indices('/')
                    .any(|(i, _)| files.contains(&file[..i]))
            })
        {
            return Err(Failure::Manifest);
        }
        Ok(total)
    }

    fn directory(&self) -> String {
        format!("ethos-5m-open-v0.1.0-{}", self.ethos_revision)
    }

    fn url(&self, file: &Asset) -> Checked<Url> {
        let (repo, revision) = match file.source {
            Source::Ethos => (&self.ethos_repo, &self.ethos_revision),
            Source::E5 => (&self.e5_repo, &self.e5_revision),
        };
        Url::parse(&format!(
            "https://huggingface.co/{repo}/resolve/{revision}/{}",
            file.remote
        ))
        .map_err(|_| Failure::Manifest)
    }
}

fn open(root: &Path) -> Checked<Bundle> {
    let bundle =
        Bundle::open(&root.join("ethos"), &root.join("e5")).map_err(|_| Failure::Incompatible)?;
    if bundle.descriptor.binding_sha256 != BINDING {
        return Err(Failure::Incompatible);
    }
    Ok(bundle)
}

/// Check the exact release without creating a directory or a network client.
pub(super) fn cached(data: &Path) -> Result<Option<Bundle>, String> {
    Pins::embedded()
        .and_then(|pins| disk::lookup(data, &pins, open))
        .map_err(Failure::message)
}

pub(super) fn total_bytes() -> u64 {
    Pins::embedded().map_or(0, |pins| pins.files.iter().map(|file| file.bytes).sum())
}

pub(super) fn metadata() -> (String, String, String, String) {
    Pins::embedded()
        .map(|pins| {
            (
                pins.ethos_repo,
                pins.ethos_revision,
                pins.e5_repo,
                pins.e5_revision,
            )
        })
        .unwrap_or_default()
}

pub(super) fn install(data: &Path, progress: impl Fn(u64, u64)) -> Result<Bundle, String> {
    let pins = Pins::embedded().map_err(Failure::message)?;
    let mut source = network::Hub::default();
    install_from(data, &pins, &mut source, progress, open).map_err(Failure::message)
}

trait Fetch {
    fn get(&mut self, url: &Url, bytes: u64) -> Checked<Box<dyn Read>>;
    fn backoff(&self, attempt: u32);
}

fn install_from<T>(
    data: &Path,
    pins: &Pins,
    source: &mut impl Fetch,
    progress: impl Fn(u64, u64),
    load: impl Fn(&Path) -> Checked<T>,
) -> Checked<T> {
    let total = pins.validate()?;
    progress(0, total);
    if let Some(bundle) = disk::lookup(data, pins, &load)? {
        progress(total, total);
        return Ok(bundle);
    }
    let models = disk::models(data, true)?.ok_or(Failure::Storage)?;
    let _guard = disk::lock(&models)?;
    // The other process may have published between the initial check and our lock.
    if let Some(bundle) = disk::lookup(data, pins, &load)? {
        progress(total, total);
        return Ok(bundle);
    }
    let stage = disk::Stage::begin(models, pins)?;
    let mut done = 0;
    let mut verified = std::collections::BTreeMap::new();
    for file in &pins.files {
        let key = (&file.sha256, file.bytes);
        if !stage.reuse(file, verified.get(&key).copied())? {
            let url = pins.url(file)?;
            let mut reported = 0;
            let mut report = |received: u64| {
                if received >= reported + 256 * 1024 && received < file.bytes {
                    reported = received;
                    progress(done + received, total);
                }
            };
            for attempt in 0..3 {
                let result = source
                    .get(&url, file.bytes)
                    .and_then(|mut stream| stage.store(file, &mut stream, &mut report));
                match result {
                    Ok(()) => break,
                    Err(
                        Failure::Network
                        | Failure::Integrity
                        | Failure::Status(408 | 429 | 500..=599),
                    ) if attempt < 2 => source.backoff(attempt),
                    Err(error) => return Err(error),
                }
            }
        }
        verified.insert(key, file);
        done += file.bytes;
        if done < total {
            progress(done, total);
        }
    }
    // Do not publish even a correctly hashed pair unless the actual host can open it.
    let bundle = stage.publish(pins, load)?;
    progress(total, total);
    Ok(bundle)
}
