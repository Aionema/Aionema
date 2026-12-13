//! Support is pinned per component and release, never inferred from discovery.
use super::{package::*, *};
use std::io::Read;
use std::time::Duration;

pub(super) const BIRTHDAY: &str = "github.sodacodesave.birthday-plugin";
pub(super) const REPO: &str = "https://github.com/SodaCodeSave/MaiBot-Birthday-Plugin";
pub(super) const COMMIT: &str = "f6a9cb489595a29ad10ea3827923cf94b4d4d06f";
const CODE: &str = "78e6ab4a5fdfbedc5849f81621d4d2049c8075b03261a3ffc1ba66c91801cd0a";
const MANIFEST: &str = "555a4a3d5c20d6ed21adc2c6fdfe7ef5aff0c68b12b8a871f09f36c0c1a76e67";
pub(super) const NOTICE: &str =
    "仅兼容生日查询命令。不会向规划或回复模型注入生日提示，不支持其他 Hook。";
const CHANGED: HostError =
    HostError::Bad("上游插件版本或文件校验值不匹配。未安装，请先重新同步目录。");

pub(super) fn matched(entry: &catalog::Entry) -> bool {
    entry.status == "unverified"
        && entry.id == BIRTHDAY
        && entry.repository == REPO
        && entry.commit == COMMIT
        && entry.version == "1.1.0"
        && entry.manifest["manifest_version"] == 2
        && entry.manifest["id"] == BIRTHDAY
        && entry.manifest["capabilities"] == json!(["send.text"])
        && entry.manifest["dependencies"] == json!([])
}

pub(super) fn manifest() -> Manifest {
    Manifest {
        format: "aionema.plugin.v1".into(),
        id: BIRTHDAY.into(),
        version: "1.1.0".into(),
        name: "生日快乐，麦麦".into(),
        author: "Soda".into(),
        license: "MIT".into(),
        description: "查询配置的生日、启用状态和今天的日期匹配情况。兼容范围仅限命令。".into(),
        tags: vec!["生日".into(), "birthday".into(), "命令".into()],
        components: vec![Component {
            kind: "command".into(),
            name: "birthday".into(),
            description: "查询当前人格的生日设置".into(),
        }],
        settings: vec![
            Setting {
                key: "month".into(),
                label: "月份（1–12）".into(),
                kind: "integer".into(),
                default: json!(1),
            },
            Setting {
                key: "day".into(),
                label: "日期（1–31）".into(),
                kind: "integer".into(),
                default: json!(1),
            },
            Setting {
                key: "enabled".into(),
                label: "生日提醒状态（仅供查询）".into(),
                kind: "boolean".into(),
                default: json!(true),
            },
        ],
        capabilities: vec!["reply".into()],
    }
}

pub(super) fn validate_config(values: &Config) -> Result<(), HostError> {
    let month = values
        .get("month")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let day = values
        .get("day")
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

pub(super) fn verify(p: &Package) -> Result<(), HostError> {
    if let Some(proof) = &p.upstream {
        if p.manifest.format != "maibot.plugin.v2"
            || p.manifest.id == BIRTHDAY
            || proof.code_sha256 != sha(&p.code)
            || proof.commit.len() != 40
            || proof.manifest_sha256 != sha(serde_json::to_vec(&p.manifest)?)
        {
            return Err(CHANGED);
        }
        return Ok(());
    }

    if sha(&p.code) != CODE
        || serde_json::to_value(&p.manifest)? != serde_json::to_value(manifest())?
    {
        return Err(CHANGED);
    }
    Ok(())
}

/// Fetch the exact upstream files only after matching an active catalog release.
pub(super) fn download() -> Result<Package, HostError> {
    const OFFLINE: HostError = HostError::Bad("无法下载上游插件，请检查网络后重试。");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(22))
        .connect_timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| OFFLINE)?;
    let get = |name: &str, n: usize, hash: &str| -> Result<String, HostError> {
        let url = format!(
            "https://raw.githubusercontent.com/SodaCodeSave/MaiBot-Birthday-Plugin/{COMMIT}/{name}"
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
            .take((n + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| OFFLINE)?;
        if bytes.len() != n || sha(&bytes) != hash {
            return Err(CHANGED);
        }
        String::from_utf8(bytes).map_err(|_| CHANGED)
    };
    get("_manifest.json", 1102, MANIFEST)?;
    let package = Package {
        upstream: None,
        manifest: manifest(),
        code: get("plugin.py", 7741, CODE)?,
    };
    verify(&package)?;
    Ok(package)
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proof {
    pub repository: String,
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

const SIDE_HASH: &str = "717a41e9334d5c0d8021f53c15037f1aedaf8b691f81cc171e8d685c51b9c8eb";
pub(super) fn tested_tool(item: &catalog::Entry) -> bool {
    eligible(item)
        && item.id == "com.0-hz.side-reply-channel"
        && item.version == "0.2.0"
        && item.repository == "https://github.com/yufei-pan/maibot-side-reply-channel"
        && item.commit == "068cb989a7eb0ac5ef71ac956b52cc9e536f2346"
}

/// Eligibility for a static, local source check, not a promise of compatibility.
pub(super) fn eligible(item: &catalog::Entry) -> bool {
    let m = &item.manifest;
    item.status == "unverified"
        && item.id != BIRTHDAY
        && item.id != EXAMPLE
        && (3..=80).contains(&item.id.len())
        && item
            .id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && item.commit.len() == 40
        && item.commit.bytes().all(|c| c.is_ascii_hexdigit())
        && m["manifest_version"] == 2
        && m.get("dependencies")
            .is_none_or(|v| v.as_array().is_some_and(|a| a.is_empty()))
        && m.get("capabilities").is_none_or(|v| {
            v.as_array().is_some_and(|a| {
                a.iter()
                    .all(|v| matches!(v.as_str(), Some("send.text" | "config.get")))
            })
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
    if matched(item) {
        return download();
    }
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
    let original: Value =
        serde_json::from_slice(&get("_manifest.json", 65536)?).map_err(|_| CHANGED)?;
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
    if tested_tool(item) && sha(&code) != SIDE_HASH {
        return Err(CHANGED);
    }
    let analysis: Analysis =
        serde_json::from_slice(&runner::inspect(python, &code)?).map_err(|_| CHANGED)?;
    if analysis.capabilities.iter().any(|cap| cap == "reply")
        && !original["capabilities"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == "send.text"))
    {
        return Err(HostError::Bad("插件未声明发送文本的权限，未安装。"));
    }
    let manifest = Manifest {
        format: "maibot.plugin.v2".into(),
        id: item.id.clone(),
        name: item.name.clone(),
        author: item.author.clone(),
        description: item.description.chars().take(1000).collect(),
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
        settings: analysis.settings,
        capabilities: analysis.capabilities,
    };
    let proof = Proof {
        repository: item.repository.clone(),
        commit: item.commit.clone(),
        code_sha256: sha(&code),
        manifest_sha256: sha(serde_json::to_vec(&manifest)?),
        limitations: analysis.limitations,
    };
    let p = Package {
        manifest,
        code,
        upstream: Some(proof),
    };
    p.validate()?;
    verify(&p)?;
    Ok(p)
}
