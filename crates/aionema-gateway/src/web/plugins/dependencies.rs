//! Per-install Python import roots. Installation and execution are separate
//! owner operations. Only the host chooses a package source or filesystem path.
use super::{package::*, *};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const INSTALL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/python/dependencies.py"
));
pub(super) const MISSING: HostError = HostError::Bad("请先在插件详情中准备独立依赖。");
pub(super) const INVALID: HostError =
    HostError::Bad("插件依赖环境缺失或校验失败。请停用后重新准备。");
pub(super) const LIMIT: HostError = HostError::Bad("依赖环境超过 256 MiB 或 30000 个文件。");
pub(super) const FAILURE: HostError =
    HostError::Bad("无法准备插件依赖。请核对 Python 版本、包名和可用的 wheel。");
pub(super) const BAD_SPEC: HostError =
    HostError::Bad("请使用不重复的 Python 包名和版本范围，最多 16 个依赖。");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Dependency {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub version_spec: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_only: bool,
}

pub(super) fn canonical(s: &str) -> String {
    s.split(['.', '-', '_'])
        .filter(|p| !p.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

fn safe_name(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.as_bytes()[s.len() - 1].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn comparison(s: &str) -> bool {
    let Some(s) = ["==", "!=", ">=", "<=", "~=", ">", "<"]
        .iter()
        .find_map(|op| s.trim_matches(' ').strip_prefix(op))
    else {
        return false;
    };
    let v = s.trim_start_matches(' ');
    let v = v.strip_prefix(['v', 'V']).unwrap_or(v);
    v.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".*!+_-".contains(&c))
}

pub(super) fn valid(requirements: &[Dependency]) -> bool {
    let mut names = BTreeSet::new();
    requirements.len() <= 16
        && requirements.iter().all(|item| {
            let key = canonical(&item.name);
            item.kind == "python_package"
                && safe_name(&item.name)
                && !matches!(key.as_str(), "pip" | "aionema-plugin" | "maibot-plugin-sdk")
                && names.insert(key)
                && item.version_spec.len() <= 128
                && (item.version_spec.is_empty()
                    || item.version_spec.split(',').count() <= 8
                        && item.version_spec.split(',').all(comparison))
        })
}

/// MaiBot's plugin-to-plugin declarations require a different host service.
pub(super) fn upstream(manifest: &Value) -> Result<Vec<Dependency>, HostError> {
    let Some(items) = manifest.get("dependencies") else {
        return Ok(vec![]);
    };
    let dependencies: Vec<Dependency> =
        serde_json::from_value(items.clone()).map_err(|_| BAD_SPEC)?;
    valid(&dependencies).then_some(dependencies).ok_or(BAD_SPEC)
}

pub(super) fn imports(requirements: &[Dependency]) -> String {
    let names = requirements
        .iter()
        .map(|d| canonical(&d.name))
        .collect::<Vec<_>>();
    names.join(",")
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Source {
    Local,
    Pypi,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolved {
    name: String,
    version: String,
    sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Environment {
    directory: String,
    package: String,
    interpreter: String,
    digest: String,
    bytes: u64,
    source: Source,
    packages: Vec<Resolved>,
}

fn valid_digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Environment {
    fn directory(&self, root: &Path) -> Result<PathBuf, HostError> {
        if self.directory.len() != 28
            || !self.directory.starts_with("set-")
            || !self.directory[4..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric())
        {
            return Err(INVALID);
        }
        Ok(root.join(&self.directory))
    }

    pub(super) fn summary(&self) -> Value {
        json!({"source":self.source,"packages":self.packages,"digest":self.digest,"bytes":self.bytes})
    }
}

pub(super) struct Manager {
    root: PathBuf,
    wheels: Option<PathBuf>,
    slot: Mutex<()>,
}

pub(super) struct Staged {
    folder: tempfile::TempDir,
    pub record: Environment,
}

impl Staged {
    pub fn commit(self) {
        let _ = self.folder.keep();
    }
}

// Include names, sizes and content in the digest. Neither symbolic links nor
// untracked additions should change what a worker imports after approval.
fn inspect_tree(root: &Path) -> Result<(String, u64), HostError> {
    fn walk(
        path: &Path,
        depth: u32,
        hash: &mut Sha256,
        files: &mut usize,
        total: &mut u64,
    ) -> Result<(), HostError> {
        if depth > 40 || path.is_symlink() || !path.is_dir() {
            return Err(INVALID);
        }
        let mut children = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        children.sort_by_key(|e| e.file_name());
        for entry in children {
            *files += 1;
            if *files > 30_000 {
                return Err(LIMIT);
            }
            let name = entry.file_name();
            let name = name.to_str().ok_or(INVALID)?;
            hash.update(name.as_bytes());
            hash.update([0]);
            let kind = entry.file_type()?;
            if kind.is_dir() {
                hash.update([1]);
                walk(&entry.path(), depth + 1, hash, files, total)?;
                hash.update([2]);
            } else if kind.is_file() {
                let mut file = fs::File::open(entry.path())?;
                let size = file.metadata()?.len();
                *total = total.checked_add(size).ok_or(LIMIT)?;
                if *total > 256 * 1024 * 1024 {
                    return Err(LIMIT);
                }
                hash.update([3]);
                hash.update(size.to_be_bytes());
                let mut block = [0u8; 8 * 1024];
                let mut remaining = size;
                while remaining > 0 {
                    let n = remaining.min(block.len() as u64) as usize;
                    file.read_exact(&mut block[..n])?;
                    hash.update(&block[..n]);
                    remaining -= n as u64;
                }
            } else {
                return Err(INVALID);
            }
        }
        Ok(())
    }
    let mut hash = Sha256::new();
    let mut total = 0;
    let mut files = 0;
    walk(root, 0, &mut hash, &mut files, &mut total)?;
    if files == 0 || total == 0 {
        return Err(INVALID);
    }
    Ok((format!("{:x}", hash.finalize()), total))
}

fn interpreter(python: &Path) -> Result<String, HostError> {
    let path = python.canonicalize()?;
    let metadata = path.metadata()?;
    Ok(sha(format!(
        "{:?}:{}:{:?}",
        path,
        metadata.len(),
        metadata.modified()?
    )))
}

impl Manager {
    pub(super) fn new(data: &Path) -> Self {
        Self {
            root: data.join("plugin-environments"),
            wheels: std::env::var_os("AIONEMA_PLUGIN_WHEELHOUSE").map(PathBuf::from),
            slot: Mutex::new(()),
        }
    }

    pub fn source(&self) -> Source {
        if self.wheels.is_some() {
            Source::Local
        } else {
            Source::Pypi
        }
    }

    pub fn verify(
        &self,
        item: &market::Install,
        python: &Path,
    ) -> Result<Option<PathBuf>, HostError> {
        let requirements = &item.package().manifest.dependencies;
        if requirements.is_empty() {
            return Ok(None);
        }
        let env = item.environment().ok_or(MISSING)?;
        let folder = env.directory(&self.root)?;
        let packages = folder.join("site");
        if self.root.is_symlink()
            || folder.is_symlink()
            || env.package != item.package().digest()?
            || interpreter(python)? != env.interpreter
            || env.source == Source::Pypi && requirements.iter().any(|d| d.local_only)
            || inspect_tree(&packages).map_err(|_| INVALID)? != (env.digest.clone(), env.bytes)
        {
            return Err(INVALID);
        }
        Ok(Some(packages.canonicalize()?))
    }

    pub fn cleanup(&self, entries: Vec<Environment>) {
        if self.root.is_symlink() {
            return;
        }
        for env in entries {
            if let Ok(path) = env.directory(&self.root) {
                if !path.is_symlink() && path.is_dir() {
                    let _ = fs::remove_dir_all(path);
                }
            }
        }
    }

    pub fn stage(
        &self,
        package: &Package,
        python: &Path,
        source: Source,
    ) -> Result<Staged, HostError> {
        let _slot = self
            .slot
            .try_lock()
            .map_err(|_| HostError::Bad("正在准备其他插件的依赖，请稍后再试。"))?;
        let deps = &package.manifest.dependencies;
        if source != self.source() || deps.is_empty() || !valid(deps) {
            return Err(HostError::Forbidden);
        }
        if source == Source::Pypi && deps.iter().any(|d| d.local_only) {
            return Err(HostError::Bad("此插件需要设置本机 wheel 目录。"));
        }
        fs::create_dir_all(&self.root)?;
        if self.root.is_symlink() {
            return Err(INVALID);
        }
        let folder = tempfile::Builder::new()
            .prefix("set-")
            .rand_bytes(24)
            .tempdir_in(&self.root)?;
        let directory = folder
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(INVALID)?
            .to_string();
        let working = folder.path().canonicalize()?;
        let specs = deps
            .iter()
            .map(|d| format!("{}{}", d.name, d.version_spec.replace(' ', "")))
            .collect::<Vec<_>>();
        let request = json!({"source":source,"specs":specs,"directory":self.wheels});
        fs::write(
            working.join("requirements.json"),
            serde_json::to_vec(&request)?,
        )?;
        let python_stamp = interpreter(python)?;
        let mut command = Command::new(python);
        command
            .env_clear()
            .current_dir(&working)
            .args(["-I", "-B", "-X", "utf8", "-c", INSTALL])
            .env("HOME", &working)
            .env("TEMP", &working)
            .env("TMP", &working)
            .env("TMPDIR", &working)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        if let Some(system) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system);
        }
        let mut child = command.spawn().map_err(|_| FAILURE)?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => match status.code() {
                    Some(0) => break,
                    Some(2) => {
                        return Err(HostError::Bad(
                            "当前插件解释器缺少 pip。请安装 pip 22.2 或更新版本。",
                        ));
                    }
                    Some(3) => {
                        return Err(HostError::Bad(
                            "本机 wheel 目录不可用，或包含无效的 wheel。",
                        ));
                    }
                    Some(4) => return Err(FAILURE),
                    _ => return Err(INVALID),
                },
                Ok(None) if started.elapsed() < Duration::from_secs(120) => {
                    std::thread::sleep(Duration::from_millis(40))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(HostError::Bad("准备依赖超过 120 秒，已停止。"));
                }
            }
        }
        let report = working.join("resolved.json");
        if report.metadata()?.len() > 65536 {
            return Err(INVALID);
        }
        let packages: Vec<Resolved> =
            serde_json::from_slice(&fs::read(&report)?).map_err(|_| INVALID)?;
        let mut names = BTreeSet::new();
        if packages.len() > 128
            || !packages.iter().all(|p| {
                safe_name(&p.name)
                    && names.insert(canonical(&p.name))
                    && valid_digest(&p.sha256)
                    && (1..=128).contains(&p.version.len())
                    && p.version
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.!+-".contains(&c))
            })
            || !deps.iter().all(|d| names.contains(&canonical(&d.name)))
            || interpreter(python)? != python_stamp
        {
            return Err(INVALID);
        }
        fs::remove_file(report)?;
        let (digest, bytes) = inspect_tree(&working.join("site"))?;
        Ok(Staged {
            folder,
            record: Environment {
                directory,
                package: package.digest()?,
                interpreter: python_stamp,
                digest,
                bytes,
                source,
                packages,
            },
        })
    }
}
