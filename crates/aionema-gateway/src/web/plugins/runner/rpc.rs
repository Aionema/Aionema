//! Single-use MaiBot RPC session over inherited pipes. The worker must
//! register exactly the components accepted during static inspection.
use super::*;
use std::io;
use std::process::Child;

const CODEC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/python/aionema_msgpack.py"
));
const HANDSHAKE: HostError =
    HostError::Bad("MaiBot 兼容桥未能确认版本或注册组件，请核对插件详情中的适配版本。");
const CLOSE: HostError = HostError::Bad("MaiBot 兼容桥未完成关停，已丢弃本次结果。");
const INVOCATION_LIMIT: usize = 256 * 1024;
const HELLO: &str = "runner.hello";
const REGISTER: &str = "plugin.register_components";
const READY: &str = "runner.ready";
const HEALTH: &str = "plugin.health";
const SHUTDOWN: &str = "plugin.shutdown";

enum Io {
    Write(Vec<u8>),
    Read(usize),
    End,
}

struct Session {
    tx: mpsc::SyncSender<Io>,
    rx: mpsc::Receiver<io::Result<Value>>,
    deadline: Instant,
}

impl Session {
    // All blocking I/O stays on a separate thread. A stopped reader, a
    // partial header or a worker holding stdout open all share the deadline.
    fn attach(child: &mut Child) -> Result<Self, HostError> {
        let mut input = child.stdin.take().ok_or(FAILURE)?;
        let mut output = child.stdout.take().ok_or(FAILURE)?;
        let (tx, commands) = mpsc::sync_channel(1);
        let (results, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            for op in commands {
                let result = match op {
                    Io::Write(bytes) => input.write_all(&bytes).map(|_| Value::Null),
                    Io::Read(limit) => msgpack::read_frame(&mut output, limit),
                    Io::End => {
                        drop(input);
                        let result = output.read(&mut [0]).map(|n| json!(n == 0));
                        let _ = results.send(result);
                        break;
                    }
                };
                if results.send(result).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            tx,
            rx,
            deadline: Instant::now() + Duration::from_secs(5),
        })
    }

    fn perform(&self, task: Io) -> Result<Value, HostError> {
        let Some(left) = self.deadline.checked_duration_since(Instant::now()) else {
            return Err(TIMEOUT);
        };
        self.tx.try_send(task).map_err(|_| FAILURE)?;
        self.rx
            .recv_timeout(left)
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Disconnected => FAILURE,
                mpsc::RecvTimeoutError::Timeout => TIMEOUT,
            })?
            .map_err(|_| INVALID)
    }

    fn send(
        &self,
        kind: &str,
        id: u64,
        method: &str,
        plugin: &str,
        payload: Value,
        limit: usize,
    ) -> Result<(), HostError> {
        let packet = json!({"protocol_version":"1.0.0","request_id":id,"message_type":kind,
            "method":method,"plugin_id":plugin,"timestamp_ms":config::now(),"timeout_ms":if kind=="request"{5000}else{0},
            "payload":payload,"error":null});
        self.perform(Io::Write(
            msgpack::encode_frame(&packet, limit).map_err(|_| INVALID)?,
        ))?;
        Ok(())
    }

    fn respond(
        &self,
        id: u64,
        method: &str,
        plugin: &str,
        payload: Value,
    ) -> Result<(), HostError> {
        self.send("response", id, method, plugin, payload, FRAME_LIMIT)
    }
    fn receive(&self, kind: &str, id: u64, method: &str, plugin: &str) -> Result<Value, HostError> {
        Self::expect(
            self.perform(Io::Read(FRAME_LIMIT))?,
            kind,
            id,
            method,
            plugin,
        )
    }
    fn expect(
        mut packet: Value,
        kind: &str,
        id: u64,
        method: &str,
        plugin: &str,
    ) -> Result<Value, HostError> {
        if packet["message_type"] != kind
            || packet["method"] != method
            || packet["request_id"] != id
            || packet["plugin_id"] != plugin
            || !packet["error"].is_null()
        {
            return Err(INVALID);
        }
        Ok(packet["payload"].take())
    }

    fn start(
        &self,
        manifest: &Manifest,
        contract: &profiles::Contract,
        token: &str,
        runner: &str,
    ) -> Result<(), HostError> {
        if self.receive("request", 1, HELLO, "")?
            != json!({
                "runner_id":runner,"sdk_version":contract.sdk,"session_token":token
            })
        {
            return Err(INVALID);
        }
        self.respond(
            1,
            HELLO,
            "",
            json!({"accepted":true,"host_version":contract.host,"reason":""}),
        )?;
        let plugin = &manifest.id;
        let registration = self.receive("request", 2, REGISTER, plugin)?;
        let mut components = Vec::with_capacity(manifest.components.len());
        for component in &manifest.components {
            let kind = match component.kind.as_str() {
                "command" => "command",
                "tool" => "tool",
                kind if hook(kind) => "hook",
                _ => "event_handler",
            };
            let mut item = json!({
                "name":component.name, "component_type":kind, "plugin_id":plugin,
                "chat_scope":"all", "allowed_session":[], "metadata":component,
            });
            if contract.host.starts_with("1.4.") {
                item["platforms"] = json!([]);
            }
            components.push(item);
        }
        if registration
            != json!({"plugin_id":plugin,"plugin_version":manifest.version,
            "components":components,"capabilities_required":manifest.capabilities})
        {
            return Err(INVALID);
        }
        self.respond(2, REGISTER, plugin, json!({"accepted":true}))?;
        if self.receive("request", 3, READY, "")?
            != json!({"loaded_plugins":[plugin],"failed_plugins":[]})
        {
            return Err(INVALID);
        }
        self.respond(3, READY, "", json!({"accepted":true}))?;
        self.send("request", 101, HEALTH, "", json!({}), FRAME_LIMIT)?;
        let status = self.receive("response", 101, HEALTH, "")?;
        if status["healthy"] != true
            || status["loaded_plugins"] != json!([plugin])
            || status["uptime_ms"].as_u64().is_none()
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn invoke(
        &mut self,
        plugin: &str,
        request: Value,
        mut services: Option<Channel<'_>>,
        images: bool,
    ) -> Result<Vec<u8>, HostError> {
        let method = match request["kind"].as_str().ok_or(INVALID)? {
            "command" => "plugin.invoke_command",
            "tool" => "plugin.invoke_tool",
            k if hook(k) => "plugin.invoke_hook",
            "event" | "message_observed" | "delivery_recorded" => "plugin.emit_event",
            _ => return Err(INVALID),
        };
        let Value::Object(mut args) = request else {
            return Err(INVALID);
        };
        let name = args.remove("name").ok_or(INVALID)?;
        let id = args.remove("request_id").ok_or(INVALID)?;
        args.remove("action");
        args.remove("protocol");
        self.send(
            "request",
            102,
            method,
            plugin,
            json!({"component_name":name,"args":args}),
            INVOCATION_LIMIT,
        )?;
        let limit = if images {
            FRAME_LIMIT + IMAGE_BASE64
        } else {
            FRAME_LIMIT
        };
        let mut service_id = 4;
        let mut result = loop {
            let frame = self.perform(Io::Read(limit))?;
            if frame["message_type"] == "response" {
                let mut payload = Self::expect(frame, "response", 102, method, plugin)?;
                if payload["success"] != true || payload.as_object().is_none_or(|o| o.len() != 2) {
                    return Err(INVALID);
                }
                break payload["result"].take();
            }
            if service_id > 5 || msgpack::encode_frame(&frame, FRAME_LIMIT).is_err() {
                return Err(INVALID);
            }
            let mut payload = Self::expect(frame, "request", service_id, "cap.call", plugin)?;
            if payload.as_object().is_none_or(|o| o.len() != 2) {
                return Err(INVALID);
            }
            let args = serde_json::from_value(payload["args"].take()).map_err(|_| INVALID)?;
            let method = payload["capability"].as_str().ok_or(INVALID)?;
            let started = Instant::now();
            let response = services.as_mut().ok_or(INVALID)?.dispatch(method, args)?;
            self.deadline += started.elapsed();
            self.respond(
                service_id,
                "cap.call",
                plugin,
                json!({"success":true,"result":response}),
            )?;
            service_id += 1;
        };
        let obj = result.as_object_mut().ok_or(INVALID)?;
        if obj.contains_key("protocol") || obj.contains_key("request_id") {
            return Err(INVALID);
        }
        obj.insert("protocol".into(), json!(1));
        obj.insert("request_id".into(), id);
        let bytes = serde_json::to_vec(&result)?;
        if bytes.len() > limit {
            return Err(INVALID);
        }
        self.send(
            "request",
            103,
            SHUTDOWN,
            "",
            json!({"reason":"completed","drain_timeout_ms":0}),
            FRAME_LIMIT,
        )?;
        if self
            .receive("response", 103, SHUTDOWN, "")
            .map_err(|_| CLOSE)?
            != json!({"acknowledged":true})
            || self.perform(Io::End).map_err(|_| CLOSE)? != true
        {
            return Err(CLOSE);
        }
        Ok(bytes)
    }
}

pub(super) fn worker(
    mut command: Command,
    root: &Path,
    manifest: &Manifest,
    contract: &profiles::Contract,
    request: Value,
    channel: Option<Channel<'_>>,
    images: bool,
) -> Result<Vec<u8>, HostError> {
    std::fs::write(root.join("aionema_msgpack.py"), CODEC)?;
    let token = uuid::Uuid::new_v4().to_string();
    let runner = uuid::Uuid::new_v4().to_string();
    command
        .env("AIONEMA_RPC_TOKEN", &token)
        .env("AIONEMA_RPC_RUNNER", &runner)
        .env("AIONEMA_RPC_PLUGIN", &manifest.id)
        .env("AIONEMA_RPC_VERSION", &manifest.version);
    let mut child = spawn(command, root)?;
    let result = (|| {
        let mut session = Session::attach(&mut child)?;
        session
            .start(manifest, contract, &token, &runner)
            .map_err(|error| match error {
                HostError::Bad(TIMEOUT_MESSAGE) => TIMEOUT,
                _ => HANDSHAKE,
            })?;
        let outcome = session.invoke(&manifest.id, request, channel, images)?;
        loop {
            match child.try_wait() {
                Ok(Some(code)) if code.success() => return Ok(outcome),
                Ok(Some(_)) | Err(_) => return Err(FAILURE),
                Ok(None) if Instant::now() < session.deadline => {
                    std::thread::sleep(Duration::from_millis(8))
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
