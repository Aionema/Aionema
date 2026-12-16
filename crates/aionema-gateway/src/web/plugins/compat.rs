//! Support is pinned per component and release, never inferred from discovery.
use super::{package::*, *};
use std::io::Read;
use std::time::Duration;

use std::collections::BTreeMap;

const CHANGED: HostError =
    HostError::Bad("上游插件版本或文件校验值不匹配。未安装，请先重新同步目录。");

pub(super) struct Tested {
    pub id: &'static str,
    version: &'static str,
    repository: &'static str,
    commit: &'static str,
    entry: &'static str,
    manifest: &'static str,
    modules: &'static [(&'static str, &'static str)],
    pub hook: Option<&'static str>,
    pub description: &'static str,
}

const TESTED: &[Tested] = &[
    Tested {
        id: "github.cateye.filter-assistant",
        version: "1.0.4",
        repository: "https://github.com/cateyemizuki/cateye_filter_assistant",
        commit: "0b119fba7b00eb3cea8947cc4df239110a421a2d",
        entry: "bc212e95e8190db933f8ef2aa50c20b6ff3f1c4759d0d2f7ad0736827d736942",
        manifest: "f896627dcda538539be44e82df84c2a996d8e926585d67128726f84fff9aa3ad",
        modules: &[(
            "filter_core",
            "42f403a137f4779c4ec91bb7f744b7ed3d7c5e5692d96ff3270daf41e1b96e54",
        )],
        hook: Some("filter_history"),
        description: "规划时隐藏助手之前的回复，保留用户消息和原始记录。",
    },
    Tested {
        id: "github.morphieendless.shuyushi-slayer",
        version: "1.0.1",
        repository: "https://github.com/MorphieEndless/maibot-shuyushi-slayer",
        commit: "3547ba6093206f26da53d219064efa470825f085",
        entry: "e25d067e00304f8fed2aa31a2bc0199700c404f38d2aa19306c77db2a1611dc5",
        manifest: "2af457b6f61c291a317cffedf7c5575e73732e157e22e0c0c0a3eb6a519041e6",
        modules: &[],
        hook: Some("before_send"),
        description: "发送前按设定概率去掉「属于是」等口头禅。",
    },
    Tested {
        id: "github.sodacodesave.birthday-plugin",
        version: "1.1.0",
        repository: "https://github.com/SodaCodeSave/MaiBot-Birthday-Plugin",
        commit: "f6a9cb489595a29ad10ea3827923cf94b4d4d06f",
        entry: "78e6ab4a5fdfbedc5849f81621d4d2049c8075b03261a3ffc1ba66c91801cd0a",
        manifest: "555a4a3d5c20d6ed21adc2c6fdfe7ef5aff0c68b12b8a871f09f36c0c1a76e67",
        modules: &[],
        hook: Some("before_plan"),
        description: "用 /birthday 查询生日。生日当天，模型会收到一条生日提示。",
    },
    Tested {
        id: "com.0-hz.side-reply-channel",
        version: "0.2.0",
        repository: "https://github.com/yufei-pan/maibot-side-reply-channel",
        commit: "068cb989a7eb0ac5ef71ac956b52cc9e536f2346",
        entry: "717a41e9334d5c0d8021f53c15037f1aedaf8b691f81cc171e8d685c51b9c8eb",
        manifest: "800feaa16321135f8b3b4ec13cc0836beec5c493cc32e32bc861f0594a716541",
        modules: &[],
        hook: None,
        description: "在调试面板中预览 side_reply 生成的旁白。",
    },
];

pub(super) fn reserved(id: &str) -> bool {
    TESTED.iter().any(|pin| pin.id == id)
}

pub(super) fn identity(item: &catalog::Entry) -> String {
    sha(
        serde_json::to_vec(&(&item.id, &item.repository, &item.manifest, item.development))
            .expect("catalog values are JSON"),
    )
}

impl Proof {
    // The catalog contains parsed JSON. Its digest is distinct from the raw
    // upstream bytes and the host manifest derived by static inspection.
    fn binding(&self, identity: &str) -> String {
        let modules: Vec<_> = self
            .modules
            .iter()
            .map(|(name, m)| (name, &m.sha256))
            .collect();
        sha(serde_json::to_vec(&(
            identity,
            &self.repository,
            &self.commit,
            &self.development,
            &self.contract,
            &self.original_sha256,
            &self.code_sha256,
            &self.manifest_sha256,
            modules,
        ))
        .expect("inspection metadata is JSON"))
    }

    pub(super) fn bind(&mut self, item: &catalog::Entry) {
        self.catalog_sha256 = self.binding(&identity(item));
    }

    pub(super) fn bound_to(&self, identity: &str) -> bool {
        self.catalog_sha256 == self.binding(identity)
    }

    pub fn available(&self, item: &catalog::Entry) -> bool {
        // A new branch preview does not rewrite an installed pin. It must
        // still describe the same unblocked repository and entire manifest.
        let key = identity(item);
        let allowed = match &self.development {
            Some(pin) => pin == &key && can_pin(item),
            None => !item.development && self.commit == item.commit && eligible(item),
        };
        allowed
            && catalog::is_sha(&self.commit)
            && self.repository == item.repository
            && item.manifest["version"] == item.version
            && profiles::Contract::select(&item.manifest).as_ref() == Ok(&self.contract)
            && self.bound_to(&key)
    }

    pub fn matches(&self, item: &catalog::Entry) -> bool {
        self.commit == item.commit && self.available(item)
    }
}

pub(super) fn tested(item: &catalog::Entry) -> Option<&'static Tested> {
    TESTED.iter().find(|pin| {
        !item.development
            && pin.id == item.id
            && pin.version == item.version
            && pin.repository == item.repository
            && pin.commit == item.commit
            && eligible(item)
    })
}

pub(super) fn validate_config(id: &str, values: &Config) -> Result<(), HostError> {
    if id == "github.morphieendless.shuyushi-slayer"
        && values
            .get("slayer_kill_ratio")
            .and_then(Value::as_f64)
            .is_some_and(|v| !(0.0..=1.0).contains(&v))
    {
        return Err(HostError::Bad("清除概率须在 0 和 1 之间。"));
    }
    if id != "github.sodacodesave.birthday-plugin" {
        return Ok(());
    }
    let month = values
        .get("birthday_month")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let day = values
        .get("birthday_day")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let last = match month {
        2 => 29,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    if day == 0 || day > last {
        return Err(HostError::Bad("请核对生日的月份和日期。"));
    }
    Ok(())
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Module {
    pub code: String,
    pub sha256: String,
}

pub(super) type Modules = BTreeMap<String, Module>;

// A module is always a sibling of plugin.py. Names are checked before
// constructing either a network URL or a path, including on re-open.
fn valid_module(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (1..=64).contains(&name.len())
        && (name.starts_with('_') || name.as_bytes()[0].is_ascii_alphabetic())
        && !name.starts_with("__")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(
            lower.as_str(),
            "plugin"
                | "bridge"
                | "aionema_plugin"
                | "aionema_msgpack"
                | "aionema_rpc"
                | "con"
                | "prn"
                | "aux"
                | "nul"
        )
        && !(lower.len() == 4
            && (lower.starts_with("com") || lower.starts_with("lpt"))
            && lower.as_bytes()[3].is_ascii_digit())
}

pub(super) fn verify_files(code: &str, modules: &Modules) -> Result<(), HostError> {
    let mut names = std::collections::BTreeSet::new();
    if modules.len() > 8
        || modules.iter().any(|(name, m)| {
            !valid_module(name)
                || !names.insert(name.to_ascii_lowercase())
                || m.code.len() > 128 * 1024
                || m.code.contains('\0')
                || sha(&m.code) != m.sha256
        })
        || code.len() + modules.values().map(|m| m.code.len()).sum::<usize>() > 512 * 1024
    {
        return Err(CHANGED);
    }
    Ok(())
}

pub(super) fn verify(p: &Package) -> Result<(), HostError> {
    let proof = p.upstream.as_ref().ok_or(CHANGED)?;
    verify_files(&p.code, &proof.modules)?;
    if p.manifest.format != "maibot.plugin.v2"
        || !proof.contract.valid()
        || proof.catalog_sha256.len() != 64
        || !proof.catalog_sha256.bytes().all(|c| c.is_ascii_hexdigit())
        || proof.code_sha256 != sha(&p.code)
        || proof.commit.len() != 40
        || !proof.commit.bytes().all(|ch| ch.is_ascii_hexdigit())
        || proof.manifest_sha256 != sha(serde_json::to_vec(&p.manifest)?)
    {
        return Err(CHANGED);
    }
    if let Some(pin) = TESTED
        .iter()
        .find(|pin| pin.id == p.manifest.id && pin.commit == proof.commit)
    {
        if pin.version != p.manifest.version
            || pin.repository != proof.repository
            || pin.entry != proof.code_sha256
            || pin.manifest != proof.original_sha256
            || pin.modules.len() != proof.modules.len()
            || pin
                .modules
                .iter()
                .any(|(name, digest)| proof.modules.get(*name).is_none_or(|m| m.sha256 != *digest))
            || pin.hook.is_some_and(|kind| !p.manifest.allows(kind))
        {
            return Err(CHANGED);
        }
    }
    Ok(())
}
#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proof {
    pub contract: profiles::Contract,
    pub development: Option<String>,
    pub repository: String,
    #[serde(default)]
    pub catalog_sha256: String,
    pub original_sha256: String,
    pub modules: Modules,
    pub commit: String,
    pub code_sha256: String,
    pub manifest_sha256: String,
    pub limitations: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Analysis {
    components: Vec<Component>,
    settings: Vec<Setting>,
    capabilities: Vec<String>,
    limitations: Vec<String>,
}

/// Eligibility for a static, local source check, not a promise of compatibility.
pub(super) fn eligible(item: &catalog::Entry) -> bool {
    catalog::is_sha(&item.commit) && supported(item)
}
pub(super) fn can_pin(item: &catalog::Entry) -> bool {
    item.development && supported(item)
}
/// These are declarations the isolated bridge can expose. A manifest is a
/// request, never a grant. Installation checks every actual capability use.
pub(super) fn bridged(name: &str) -> bool {
    matches!(
        name,
        "send.text"
            | "send.image"
            | "send.emoji"
            | "config.get"
            | "config.get_all"
            | "llm.generate"
            | "llm.get_available_models"
            | "message.get_recent"
            | "message.build_readable"
            | "message.get_by_id"
            | "message.get_by_time_in_chat"
            | "message.count_new"
    )
}

fn declaration(value: &Value) -> bool {
    value.as_str().is_some_and(|name| {
        (1..=128).contains(&name.len())
            && name.split('.').all(|segment| {
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            })
    })
}

fn supported(item: &catalog::Entry) -> bool {
    let m = &item.manifest;
    item.status == "unverified"
        && item.id != EXAMPLE
        && (3..=80).contains(&item.id.len())
        && item
            .id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && m["manifest_version"] == 2
        && profiles::Contract::select(m).is_ok()
        && dependencies::upstream(m).is_ok()
        // A plugin can declare host APIs used only by optional components.
        // Permit static inspection of those declarations. Unmapped calls
        // remain fatal to inspection and are never added to the runner.
        && m.get("capabilities").is_none_or(|v| {
            v.as_array().is_some_and(|a| a.len() <= 128 && a.iter().all(declaration))
        })
        && !matches!(
            m["plugin_type"].as_str(),
            Some("adapter" | "provider" | "theme")
        )
        && !item.license.trim().is_empty()
}

pub(super) fn checked_release(
    item: &catalog::Entry,
    python: Option<&std::path::Path>,
) -> Result<Package, HostError> {
    if !eligible(item) {
        return Err(CHANGED);
    }
    let python = python.ok_or(HostError::Bad(
        "本机需要 Python 3.10 或更新版本才能分析此插件。",
    ))?;
    let path = item
        .repository
        .strip_prefix("https://github.com/")
        .ok_or(CHANGED)?;
    if path.split('/').count() != 2
        || !path.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return Err(CHANGED);
    }
    const OFFLINE: HostError =
        HostError::Bad("无法读取发布版本的清单与入口文件。请检查网络或插件结构。");
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .timeout(Duration::from_secs(22))
        .connect_timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| OFFLINE)?;
    let get = |name: &str, limit: usize| -> Result<Vec<u8>, HostError> {
        let url = format!(
            "https://raw.githubusercontent.com/{path}/{}/{name}",
            item.commit
        );
        let response = client
            .get(url)
            .header("Accept-Encoding", "identity")
            .send()
            .map_err(|_| OFFLINE)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(OFFLINE);
        }
        let mut bytes = Vec::new();
        response
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| OFFLINE)?;
        if bytes.is_empty() || bytes.len() > limit {
            return Err(CHANGED);
        }
        Ok(bytes)
    };
    inspect_release(item, python, get)
}

// The same checks apply to pinned transport bytes and offline fixture files.
pub(super) fn inspect_release(
    item: &catalog::Entry,
    python: &std::path::Path,
    get: impl Fn(&str, usize) -> Result<Vec<u8>, HostError>,
) -> Result<Package, HostError> {
    if !eligible(item) {
        return Err(CHANGED);
    }
    let raw = get("_manifest.json", 65536)?;
    let original_sha256 = sha(&raw);
    let original: Value = serde_json::from_slice(&raw).map_err(|_| CHANGED)?;
    if item.development && original != item.manifest {
        return Err(HostError::Bad(
            "开发提交的清单已变化。请重新同步目录并固定提交。",
        ));
    }
    for field in [
        "manifest_version",
        "version",
        "id",
        "capabilities",
        "dependencies",
        "sdk",
        "host_application",
        "plugin_type",
    ] {
        if original[field] != item.manifest[field] {
            return Err(CHANGED);
        }
    }
    let code = String::from_utf8(get("plugin.py", 128 * 1024)?).map_err(|_| CHANGED)?;
    if tested(item).is_some_and(|pin| pin.entry != sha(&code) || pin.manifest != original_sha256) {
        return Err(CHANGED);
    }
    let contract = profiles::Contract::select(&original).map_err(HostError::Bad)?;
    let dependencies = dependencies::upstream(&original)?;
    let (mut analysis, modules) = resolve(python, &code, &dependencies, &contract, |module| {
        let bytes = get(&format!("{module}.py"), 128 * 1024)?;
        String::from_utf8(bytes).map_err(|_| CHANGED)
    })?;
    if analysis.capabilities.iter().any(|cap| {
        (cap.starts_with("llm.") || cap.starts_with("message.") || cap.starts_with("send."))
            && !original["capabilities"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == cap))
    }) {
        return Err(HostError::Bad(
            "插件清单缺少所需的模型、历史消息或图片权限，未安装。",
        ));
    }
    if analysis.capabilities.iter().any(|cap| cap == "reply")
        && !original["capabilities"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == "send.text"))
    {
        return Err(HostError::Bad("插件未声明发送文本的权限，未安装。"));
    }
    if contract.sdk_only() {
        analysis
            .limitations
            .push("SDK-only bridge. Original MaiBot host services are unavailable.".into());
    }
    let omitted: Vec<_> = original["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| !bridged(name))
        .collect();
    if !omitted.is_empty() {
        analysis
            .limitations
            .push(format!("Unavailable declarations: {}", omitted.join(", ")));
    }
    let manifest = Manifest {
        format: "maibot.plugin.v2".into(),
        id: item.id.clone(),
        name: item.name.clone(),
        author: item.author.clone(),
        description: if item.description.trim().is_empty() {
            item.name.clone()
        } else {
            item.description.chars().take(1000).collect()
        },
        version: item.version.clone(),
        license: item.license.clone(),
        tags: item
            .tags
            .iter()
            .filter(|s| s.chars().count() <= 40)
            .take(8)
            .cloned()
            .collect(),
        components: analysis.components,
        dependencies,
        settings: analysis.settings,
        capabilities: analysis.capabilities,
    };
    let mut proof = Proof {
        catalog_sha256: String::new(),
        development: item.development.then(|| identity(item)),
        contract,
        original_sha256,
        modules,
        repository: item.repository.clone(),
        commit: item.commit.clone(),
        code_sha256: sha(&code),
        manifest_sha256: sha(serde_json::to_vec(&manifest)?),
        limitations: analysis.limitations,
    };
    proof.bind(item);
    let p = Package {
        runtime: None,
        manifest,
        code,
        upstream: Some(proof),
    };
    p.validate()?;
    verify(&p)?;
    Ok(p)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Missing {
    missing: Vec<String>,
}

fn resolve(
    python: &std::path::Path,
    code: &str,
    requirements: &[dependencies::Dependency],
    contract: &profiles::Contract,
    mut get: impl FnMut(&str) -> Result<String, HostError>,
) -> Result<(Analysis, Modules), HostError> {
    let mut modules = Modules::new();
    loop {
        let report = runner::inspect(python, code, &modules, requirements, contract)?;
        if let Ok(analysis) = serde_json::from_slice::<Analysis>(&report) {
            return Ok((analysis, modules));
        }
        let needed: Missing = serde_json::from_slice(&report).map_err(|_| CHANGED)?;
        if needed.missing.is_empty() || needed.missing.len() + modules.len() > 8 {
            return Err(HostError::Bad(
                "无法解析模块，单个插件最多加载 8 个同目录 Python 文件。",
            ));
        }
        for name in needed.missing {
            if !valid_module(&name) || modules.keys().any(|n| n.eq_ignore_ascii_case(&name)) {
                return Err(CHANGED);
            }
            let source = get(&name)?;
            modules.insert(
                name,
                Module {
                    sha256: sha(&source),
                    code: source,
                },
            );
            verify_files(code, &modules)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_intact_sibling_modules_can_be_staged() {
        let source = "VALUE = 1".to_owned();
        let module = Module {
            sha256: sha(&source),
            code: source,
        };
        let mut files = Modules::from([("filter_core".into(), module.clone())]);
        verify_files("import", &files).unwrap();
        for name in [
            "../secret",
            "a/b",
            "C:\\file",
            "plugin",
            "bRiDgE",
            "aionema_msgpack",
            "aionema_rpc",
            "Con",
            "__init__",
            "Filter_Core",
        ] {
            files.insert(name.to_owned(), module.clone());
            assert!(verify_files("import", &files).is_err());
            files.remove(name);
        }
        files.get_mut("filter_core").unwrap().code.push('2');
        assert!(verify_files("import", &files).is_err());
    }
}
