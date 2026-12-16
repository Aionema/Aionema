//! Single-use worker for explicitly trusted code. Process separation and a
//! clean environment limit accidental leakage. They do not sandbox Python.
mod msgpack;
mod rpc;
use super::{package::*, *};
use aionema_runtime::{ToolParameter, provider::plugin::Generate};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const BRIDGE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/python/bridge.py"));
const BOOT: &str = r#"import os,sys
with os.fdopen(os.dup(1),'wb') as pipe,open(os.devnull,'wb') as sink:
    os.dup2(sink.fileno(),1)
    sys.path.insert(0,sys.argv[1])
    if len(sys.argv)==3:
        sys.path.append(sys.argv[2])
    import plugin
    plugin.plugin.serve(pipe)
"#;
pub(super) const TIMEOUT_MESSAGE: &str = "插件执行超时，结果未提交。";
const TIMEOUT: HostError = HostError::Bad(TIMEOUT_MESSAGE);
const FAILURE: HostError =
    HostError::Bad("插件运行失败。请检查 Python 版本、插件入口、声明的能力与配置。");
pub(super) const INVALID: HostError =
    HostError::Bad("插件返回的内容超出授权或格式不正确，已拒绝结果。");
pub(super) const INVALID_ARGUMENTS: HostError =
    HostError::Bad("工具参数必须是符合清单的 JSON 对象。");
pub(super) type Storage = std::collections::BTreeMap<String, String>;

const FRAME_LIMIT: usize = 65536;
const IMAGE_BASE64: usize = 4 * MAX_MEDIA.div_ceil(3);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageFrame {
    kind: String,
    data: String,
}

#[derive(Deserialize)]
#[serde(try_from = "ImageFrame")]
pub(super) struct Attachment {
    capability: String,
    pub payload: commands::Image,
}

impl TryFrom<ImageFrame> for Attachment {
    type Error = &'static str;
    fn try_from(frame: ImageFrame) -> Result<Self, Self::Error> {
        let capability = match frame.kind.as_str() {
            "image" => "send.image",
            "emoji" => "send.emoji",
            _ => return Err("unknown media kind"),
        };
        if frame.data.len() > IMAGE_BASE64 {
            return Err("image exceeds 2 MiB");
        }
        let bytes = STANDARD
            .decode(frame.data)
            .map_err(|_| "invalid media encoding")?;
        Ok(Self {
            capability: capability.into(),
            payload: commands::Image::from_bytes(bytes).map_err(|_| "invalid image")?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Outcome {
    #[serde(default)]
    pub image: Option<Attachment>,
    protocol: u8,
    request_id: String,
    pub text: String,
    pub logs: Vec<String>,
    pub storage: Storage,
    #[serde(default)]
    pub blocked: bool,
    #[serde(default)]
    pub omit: Vec<usize>,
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

pub(super) const INVALID_CANDIDATES: HostError =
    HostError::Bad("请按示例填写候选数组，检索最多 9 项，学习最多 4 项。");

pub(super) struct Services<'a> {
    pub model: Option<&'a str>,
    pub call: &'a mut dyn FnMut(Service) -> Result<ServiceResult, HostError>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Service {
    Generate(Generate),
    Recent(commands::Recent),
}

pub(super) enum ServiceResult {
    Text(String),
    History(Vec<commands::Message>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostCall {
    protocol: u8,
    request_id: String,
    action: String,
    method: String,
    params: Service,
}

struct Channel<'a> {
    id: &'a str,
    model: Option<&'a str>,
    history: bool,
    call: &'a mut dyn FnMut(Service) -> Result<ServiceResult, HostError>,
}

impl Channel<'_> {
    fn answer(&mut self, row: &[u8]) -> Result<Vec<u8>, HostError> {
        if row.len() > FRAME_LIMIT {
            return Err(INVALID);
        }
        let call: HostCall = serde_json::from_slice(row).map_err(|_| INVALID)?;
        if call.protocol != 1 || call.request_id != self.id || call.action != "host_call" {
            return Err(INVALID);
        }
        let result = self.dispatch(&call.method, call.params)?;
        let mut bytes = serde_json::to_vec(&json!({
            "protocol":1,"request_id":self.id,"action":"host_result","result":result
        }))?;
        if bytes.len() >= 65536 {
            return Err(INVALID);
        }
        bytes.push(b'\n');
        Ok(bytes)
    }
    fn dispatch(&mut self, method: &str, params: Service) -> Result<Value, HostError> {
        let result = match (method, params) {
            ("llm.generate", Service::Generate(params)) => {
                let model = self
                    .model
                    .take()
                    .filter(|model| params.valid_for(model))
                    .ok_or(INVALID)?;
                let ServiceResult::Text(text) = (self.call)(Service::Generate(params))? else {
                    return Err(INVALID);
                };
                json!({"success":true,"response":text,"reasoning":"","model":model,"model_name":model})
            }
            ("message.get_recent", Service::Recent(params)) if self.history && params.valid() => {
                self.history = false;
                let ServiceResult::History(history) = (self.call)(Service::Recent(params))? else {
                    return Err(INVALID);
                };
                json!({"messages":history})
            }
            _ => return Err(INVALID),
        };
        Ok(result)
    }
}

pub(super) struct Invocation<'a> {
    pub services: Option<Services<'a>>,
    pub candidates: Option<&'a [commands::Candidate]>,
    pub kind: &'a str,
    pub name: &'a str,
    pub text: &'a str,
    pub arguments: Option<&'a Value>,
    pub roles: &'a [&'a str],
    pub group_id: Option<&'a str>,
    pub event: Option<&'a events::Notice>,
}

pub(super) fn run(
    python: &Path,
    site: Option<&Path>,
    package: &Package,
    config: &Config,
    storage: &Storage,
    call: Invocation<'_>,
) -> Result<Outcome, HostError> {
    package.validate()?;
    let manifest = &package.manifest;
    manifest.validate_config(config)?;
    if site.is_some() == manifest.dependencies.is_empty() {
        return Err(dependencies::MISSING);
    }
    let observing = subscription(call.kind);
    let limit = if hook(call.kind) || call.kind == "message_observed" {
        16 * 1024
    } else {
        4096
    };
    let Some(component) = manifest
        .find_component(call.kind, call.name)
        .filter(|_| call.text.len() <= limit)
    else {
        return Err(HostError::Bad(
            "请选择已注册的组件。消息和钩子输入上限为 16 KiB，其他组件为 4 KiB。",
        ));
    };
    // Package validation limits schemas to native tools with the planner grant.
    let planner_tool = component.parameters.is_some();
    match (component.parameters.as_deref(), call.arguments) {
        (None, None) => {}
        (Some(schema), Some(arguments))
            if call.text.is_empty()
                && call.roles.is_empty()
                && call.group_id.is_none()
                && (storage.is_empty() || manifest.allows("storage"))
                && ToolParameter::valid_arguments(schema, arguments) => {}
        _ => return Err(INVALID_ARGUMENTS),
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mut request = json!({"protocol":1,"request_id":id,"action":"invoke",
        "kind":call.kind,"name":call.name,"text":call.text,"config":config,"storage":storage});
    let channel = match call.services {
        Some(services) if call.kind == "command" => {
            let list = manifest.allows("llm.get_available_models");
            let generate = manifest.allows("llm.generate");
            let history = manifest.allows("message.get_recent");
            let model = services.model.filter(|_| generate);
            if list || generate || history {
                request["services"] = json!({"generate": model.is_some(), "recent": history, "readable":manifest.allows("message.build_readable")});
                if list {
                    request["services"]["models"] =
                        json!(services.model.into_iter().collect::<Vec<_>>());
                }
            }
            (history || model.is_some()).then_some(Channel {
                id: &id,
                model,
                history,
                call: services.call,
            })
        }
        Some(_) => return Err(INVALID),
        None => None,
    };
    if let Some(arguments) = call.arguments {
        request["arguments"] = arguments.clone();
    }
    if observing != call.event.is_some() {
        return Err(INVALID);
    }
    if let Some(event) = call.event {
        if !manifest.allows(call.kind)
            || !storage.is_empty()
            || (event.status.is_some() != (call.kind == "delivery_recorded"))
            || (event.status.is_some() && !call.text.is_empty())
            || (event.status != Some("delivered")
                && manifest
                    .components
                    .iter()
                    .any(|c| c.delivered_only && c.name == call.name && c.kind == call.kind))
        {
            return Err(INVALID);
        }
        request["event"] = serde_json::to_value(event)?;
    }
    for field in &manifest.settings {
        if field.kind == "number" {
            request["config"][&field.key] = json!(config[&field.key].as_f64().ok_or(INVALID)?);
        }
    }
    if candidate_filter(call.kind) != call.candidates.is_some() {
        return Err(INVALID_CANDIDATES);
    }
    if let Some(items) = call.candidates {
        let learning = call.kind == "filter_learning";
        if !manifest.allows(call.kind)
            || !storage.is_empty()
            || !call.text.is_empty()
            || !call.roles.is_empty()
            || call.group_id.is_some()
            || items.len() > if learning { 4 } else { 9 }
            || !items.iter().all(|c| c.valid(learning))
        {
            return Err(INVALID_CANDIDATES);
        }
        request["hook"] = json!({"candidates":items});
    } else if hook(call.kind) {
        if !manifest.allows(call.kind)
            || !storage.is_empty()
            || call.roles.len() > 64
            || !call
                .roles
                .iter()
                .all(|role| matches!(*role, "user" | "assistant"))
            || (call.kind != "filter_history" && !call.roles.is_empty())
            || (call.kind == "filter_history" && !call.text.is_empty())
            || call
                .group_id
                .is_some_and(|id| call.kind != "before_send" || id.len() > 1024)
        {
            return Err(INVALID);
        }
        request["hook"] = json!({"roles":call.roles, "group_id":call.group_id});
    }
    let tmp = tempfile::Builder::new()
        .prefix("aionema-worker-")
        .tempdir()?;
    let root = tmp.path();
    std::fs::write(root.join("plugin.py"), &package.code)?;
    let mut command = process(python);
    let images =
        call.kind == "command" && (manifest.allows("send.image") || manifest.allows("send.emoji"));
    let bytes = if let Some(proof) = &package.upstream {
        super::compat::verify(package)?;
        write_modules(root, &proof.modules)?;
        std::fs::write(root.join("bridge.py"), BRIDGE)?;
        profile(&mut command, &proof.contract);
        command.arg("bridge.py").env(
            "AIONEMA_PYTHON_DISTRIBUTIONS",
            dependencies::imports(&manifest.dependencies),
        );
        if let Some(site) = site {
            command.env("AIONEMA_PYTHON_SITE", site);
        }
        rpc::worker(
            command,
            root,
            manifest,
            &proof.contract,
            request,
            channel,
            images,
        )?
    } else {
        let runtime = package.runtime.as_ref().ok_or(INVALID)?;
        std::fs::write(root.join("aionema_plugin.py"), &runtime.source)?;
        command.arg("-c").arg(BOOT).arg(root);
        if let Some(site) = site {
            command.arg(site);
        }
        let mut payload = serde_json::to_vec(&request)?;
        payload.push(b'\n');
        worker(command, root, payload, channel, images)?
    };
    let result: Outcome = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if result
        .image
        .as_ref()
        .is_some_and(|image| !images || !manifest.allows(&image.capability))
        || (bytes.len() > FRAME_LIMIT && result.image.is_none())
        || result.protocol != 1
        || result.request_id != id
        || result.text.len()
            > if matches!(call.kind, "after_reply" | "before_send") {
                16 * 1024
            } else {
                4096
            }
        || result.storage.len() > 32
        || result
            .storage
            .iter()
            .any(|(k, v)| !valid_name(k) || v.len() > 1024)
        || serde_json::to_vec(&result.storage)?.len() > 16384
        || result.logs.len() > 8
        || result.logs.iter().any(|s| s.len() > 512)
        || (!hook(call.kind)
            && !planner_tool
            // MaiBot tools are available only in the local simulator. A
            // returned value does not confer any chat delivery capability.
            && !(package.upstream.is_some() && call.kind == "tool")
            && !result.text.is_empty()
            && !manifest.allows("reply"))
        || (planner_tool && (!result.storage.is_empty() || !result.logs.is_empty()))
        || (!result.logs.is_empty() && !manifest.allows("log"))
        || (!result.storage.is_empty() && !manifest.allows("storage"))
        || ((hook(call.kind) || observing) && !result.storage.is_empty())
        || (observing && !result.text.is_empty())
        || (result.blocked
            && (!matches!(call.kind, "after_reply" | "before_send") || !result.text.is_empty()))
        || (matches!(call.kind, "after_reply" | "before_send")
            && !result.blocked
            && !call.text.is_empty()
            && result.text.trim().is_empty())
        || (call.kind == "filter_history" && !result.text.is_empty())
        || (call.candidates.is_some() && (!result.text.is_empty() || !result.logs.is_empty()))
        || result.omit.iter().any(|&i| match call.candidates {
            Some(items) => i >= items.len(),
            None => call.kind != "filter_history" || call.roles.get(i) != Some(&"assistant"),
        })
        || result.omit.windows(2).any(|p| p[0] >= p[1])
    {
        return Err(INVALID);
    }
    Ok(result)
}

fn write_modules(root: &Path, modules: &compat::Modules) -> Result<(), HostError> {
    for (name, module) in modules {
        let mut file = std::fs::File::create_new(root.join(format!("{name}.py")))?;
        file.write_all(module.code.as_bytes())?;
    }
    Ok(())
}

fn profile(command: &mut Command, contract: &profiles::Contract) {
    command
        .env("AIONEMA_MAIBOT_HOST", &contract.host)
        .env("AIONEMA_MAIBOT_SDK", &contract.sdk);
}

pub(super) fn inspect(
    python: &Path,
    code: &str,
    modules: &compat::Modules,
    requirements: &[dependencies::Dependency],
    contract: &profiles::Contract,
) -> Result<Vec<u8>, HostError> {
    compat::verify_files(code, modules)?;
    let dir = tempfile::Builder::new()
        .prefix("aionema-inspect-")
        .tempdir()?;
    std::fs::write(dir.path().join("plugin.py"), code)?;
    std::fs::write(dir.path().join("bridge.py"), BRIDGE)?;
    write_modules(dir.path(), modules)?;
    let mut cmd = process(python);
    profile(&mut cmd, contract);
    cmd.args(["bridge.py", "inspect"]).env(
        "AIONEMA_PYTHON_DISTRIBUTIONS",
        dependencies::imports(requirements),
    );
    worker(cmd, dir.path(), vec![], None, false)
        .map_err(|_| HostError::Bad("当前插件需要尚未支持的模块、配置或接口，未安装。"))
}

fn spawn(mut command: Command, root: &Path) -> Result<std::process::Child, HostError> {
    command
        .current_dir(root)
        .env("HOME", root)
        .env("TMPDIR", root)
        .env("TEMP", root)
        .env("TMP", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| FAILURE)
}

fn worker(
    command: Command,
    root: &Path,
    payload: Vec<u8>,
    channel: Option<Channel<'_>>,
    images: bool,
) -> Result<Vec<u8>, HostError> {
    let mut child = spawn(command, root)?;
    let mut input = child.stdin.take().ok_or(FAILURE)?;
    let output = child.stdout.take().ok_or(FAILURE)?;
    // One history read and one generation, each in a bounded frame. The
    // handler must then return its final outcome and close stdout.
    let interactive = channel.is_some();
    let (feed, replies) = mpsc::sync_channel::<Vec<u8>>(1);
    let (writer, reader) = mpsc::sync_channel(2);
    std::thread::spawn(move || {
        if input.write_all(&payload).is_ok() && interactive {
            for reply in replies.iter().take(2) {
                if input.write_all(&reply).is_err() {
                    break;
                }
            }
        }
    });
    std::thread::spawn(move || {
        let mut output = BufReader::new(output);
        let max = if images {
            FRAME_LIMIT + IMAGE_BASE64
        } else {
            FRAME_LIMIT
        };
        for _ in 0..4 {
            let mut row = Vec::new();
            match output
                .by_ref()
                .take((max + 1) as u64)
                .read_until(b'\n', &mut row)
            {
                Ok(0) => {
                    let _ = writer.send(None);
                    return;
                }
                Ok(_) if row.len() <= max && row.last() == Some(&b'\n') => {
                    if writer.send(Some(row)).is_err() {
                        return;
                    }
                }
                _ => return,
            }
        }
    });
    let started = Instant::now();
    let result = (|| {
        let mut limit = Duration::from_secs(5);
        let next = |limit: Duration| {
            reader
                .recv_timeout(limit.saturating_sub(started.elapsed()))
                .map_err(|e| match e {
                    mpsc::RecvTimeoutError::Timeout => TIMEOUT,
                    mpsc::RecvTimeoutError::Disconnected => FAILURE,
                })
        };
        let mut row = next(limit)?.ok_or(FAILURE)?;
        if let Some(mut channel) = channel {
            while serde_json::from_slice::<Value>(&row).is_ok_and(|v| v.get("action").is_some()) {
                let service_start = Instant::now();
                let reply = channel.answer(&row)?;
                // The provider enforces its own timeout. Only time spent in
                // the worker counts toward the five-second plugin deadline.
                limit += service_start.elapsed();
                feed.send(reply).map_err(|_| FAILURE)?;
                row = next(limit)?.ok_or(FAILURE)?;
            }
        }
        drop(feed);
        if next(limit)?.is_some() {
            return Err(INVALID);
        }
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(row),
                Ok(Some(_)) | Err(_) => return Err(FAILURE),
                Ok(None) if started.elapsed() < limit => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => return Err(TIMEOUT),
            }
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
