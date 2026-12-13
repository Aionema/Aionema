//! Single-use worker for explicitly trusted code. Process separation and a
//! clean environment limit accidental leakage. They do not sandbox Python.
use super::{package::*, *};
use serde::Serialize;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const SDK: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sdk/python/aionema_plugin/__init__.py"
));
const MAI: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sdk/maibot/runner.py"
));
const BRIDGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sdk/maibot/bridge.py"
));
const BOOT: &str = r#"import os,sys
with os.fdopen(os.dup(1),'wb') as pipe,open(os.devnull,'wb') as sink:
    os.dup2(sink.fileno(),1)
    sys.path.insert(0,sys.argv[1])
    import plugin
    plugin.plugin.serve(pipe)
"#;
const FAILURE: HostError =
    HostError::Bad("插件运行失败。请检查 Python 版本、插件入口、声明的能力与配置。");
const INVALID: HostError = HostError::Bad("插件返回的内容超出授权或格式不正确，已拒绝结果。");
pub(super) type Storage = std::collections::BTreeMap<String, String>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Outcome {
    protocol: u8,
    request_id: String,
    pub text: String,
    pub logs: Vec<String>,
    pub storage: Storage,
}

pub(super) fn detect() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = if let Some(path) = std::env::var_os("AIONEMA_PLUGIN_PYTHON") {
        vec![PathBuf::from(path)]
    } else {
        let names = if cfg!(windows) {
            ["python.exe", "python3.exe"]
        } else {
            ["python3", "python"]
        };
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.is_absolute())
            .flat_map(|dir| names.map(|name| dir.join(name)))
            .collect()
    };
    candidates.into_iter().find(|p| {
        p.is_absolute()
            && p.is_file()
            && process(p)
                .args(["-c", "import sys; sys.exit(sys.version_info < (3,10))"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
    })
}

fn process(path: &Path) -> Command {
    let mut command = Command::new(path);
    command
        .env_clear()
        .args(["-I", "-B", "-S", "-X", "utf8"])
        .stderr(Stdio::null());
    #[cfg(windows)]
    if let Some(system) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", system);
    }
    command
}

pub(super) struct Invocation<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub text: &'a str,
}

pub(super) fn run(
    python: &Path,
    package: &Package,
    config: &Config,
    storage: &Storage,
    call: Invocation<'_>,
) -> Result<Outcome, HostError> {
    package.validate()?;
    let manifest = &package.manifest;
    manifest.validate_config(config)?;
    if !manifest.component(call.kind, call.name) || call.text.len() > 4096 {
        return Err(HostError::Bad(
            "请选择已注册的组件，输入不得超过 4096 字节。",
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mut payload = serde_json::to_vec(&json!({"protocol":1,"request_id":id,"action":"invoke",
        "kind":call.kind,"name":call.name,"text":call.text,"config":config,"storage":storage}))?;
    payload.push(b'\n');
    let tmp = tempfile::Builder::new()
        .prefix("aionema-worker-")
        .tempdir()?;
    let root = tmp.path();
    std::fs::write(root.join("plugin.py"), &package.code)?;
    let mut command = process(python);
    if package.upstream.is_some() {
        super::compat::verify(package)?;
        std::fs::write(root.join("bridge.py"), BRIDGE)?;
        command.arg("bridge.py");
    } else if manifest.id == super::compat::BIRTHDAY {
        super::compat::verify(package)?;
        std::fs::write(root.join("runner.py"), MAI)?;
        command.arg("runner.py");
    } else {
        std::fs::write(root.join("aionema_plugin.py"), SDK)?;
        command.arg("-c").arg(BOOT).arg(root);
    }
    let bytes = worker(command, root, payload)?;
    let result: Outcome = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if result.protocol != 1
        || result.request_id != id
        || result.text.len() > 4096
        || result.storage.len() > 32
        || result
            .storage
            .iter()
            .any(|(k, v)| !valid_name(k) || v.len() > 1024)
        || serde_json::to_vec(&result.storage)?.len() > 16384
        || result.logs.len() > 8
        || result.logs.iter().any(|s| s.len() > 512)
        || (!result.text.is_empty() && !manifest.allows("reply"))
        || (!result.logs.is_empty() && !manifest.allows("log"))
        || (!result.storage.is_empty() && !manifest.allows("storage"))
    {
        return Err(INVALID);
    }
    Ok(result)
}

pub(super) fn inspect(python: &Path, code: &str) -> Result<Vec<u8>, HostError> {
    let dir = tempfile::Builder::new()
        .prefix("aionema-inspect-")
        .tempdir()?;
    std::fs::write(dir.path().join("plugin.py"), code)?;
    std::fs::write(dir.path().join("bridge.py"), BRIDGE)?;
    let mut cmd = process(python);
    cmd.args(["bridge.py", "inspect"]);
    worker(cmd, dir.path(), vec![])
        .map_err(|_| HostError::Bad("当前插件需要尚未支持的模块、配置或接口，未安装。"))
}

fn worker(mut command: Command, root: &Path, payload: Vec<u8>) -> Result<Vec<u8>, HostError> {
    let mut child = command
        .current_dir(root)
        .env("HOME", root)
        .env("TMPDIR", root)
        .env("TEMP", root)
        .env("TMP", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| FAILURE)?;
    let mut input = child.stdin.take().ok_or(FAILURE)?;
    let output = child.stdout.take().ok_or(FAILURE)?;
    let (writer, reader) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = input.write_all(&payload);
    });
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if output.take(65537).read_to_end(&mut bytes).is_ok() {
            let _ = writer.send(bytes);
        }
    });
    let started = Instant::now();
    let limit = Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(FAILURE),
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HostError::Bad("插件执行超时，结果未提交。"));
            }
        }
    }
    let bytes = reader
        .recv_timeout(limit.saturating_sub(started.elapsed()))
        .map_err(|_| FAILURE)?;
    if bytes.len() > 65536
        || bytes.last() != Some(&b'\n')
        || bytes.iter().filter(|b| **b == b'\n').count() != 1
    {
        return Err(INVALID);
    }
    Ok(bytes)
}
