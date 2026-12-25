//! Exercise identity, admin-only catalog access, learning and two-phase adapter receipts through HTTP.
use reqwest::blocking::{Client, Response};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const ADMIN: &str = "console-fixture-administrator-token";
const WEB_PASSWORD: &str = "Orbit-Test-09!";
const BRIDGE: &str = "console-fixture-platform-adapter-token";
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGPwWDAbiBggFAApFgYNBnY7IQAAAABJRU5ErkJggg==";

struct Host {
    child: Child,
    url: String,
    client: Client,
    cookie: String,
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Host {
    fn start(dir: &Path) -> Self {
        Self::with_env(dir, &[])
    }
    fn with_env(dir: &Path, envs: &[(&str, String)]) -> Self {
        let mut host = Self::signed_out(dir, envs);
        let response = host.sign_in(json!({"token":ADMIN,"new_password":WEB_PASSWORD}));
        host.cookie = if response.status() == 401 {
            host.login(ADMIN)
        } else {
            Self::auth_cookie(response)
        };
        host
    }
    fn signed_out(dir: &Path, envs: &[(&str, String)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_aionema"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("AIONEMA_") {
                command.env_remove(name);
            }
        }
        let mut child = command
            .arg("serve")
            .env("AIONEMA_DATA", dir)
            .env("AIONEMA_LISTEN", "127.0.0.1:0")
            .env("AIONEMA_ADMIN_TOKEN", ADMIN)
            .env("AIONEMA_GATEWAY_TOKEN", BRIDGE)
            // These fixtures exercise platform protocols against local simulators.
            .env("AIONEMA_LOCAL_SIMULATION", "1")
            .env("AIONEMA_LIFE_NAME", "Iris")
            .envs(envs.iter().map(|(k, v)| (*k, v)))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let url = line
            .trim()
            .strip_prefix("Aionema console: ")
            .unwrap()
            .to_owned();
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap();
        Self {
            child,
            url,
            client,
            cookie: String::new(),
        }
    }
    fn sign_in(&self, body: Value) -> Response {
        self.client
            .post(format!("{}/api/login", self.url))
            .header("x-aionema-request", "console")
            .json(&body)
            .send()
            .unwrap()
    }
    fn login(&self, key: &str) -> String {
        let body = if key == ADMIN {
            json!({"name":"deployer","password":WEB_PASSWORD})
        } else {
            json!({"token":key,"new_password":WEB_PASSWORD})
        };
        Self::auth_cookie(self.sign_in(body))
    }
    fn auth_cookie(r: Response) -> String {
        assert_eq!(r.status(), 200);
        let cookie = r.headers()["set-cookie"].to_str().unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        cookie.split(';').next().unwrap().into()
    }
    fn get(&self, path: &str) -> Response {
        self.client
            .get(format!("{}{path}", self.url))
            .header("cookie", &self.cookie)
            .send()
            .unwrap()
    }
    fn post(&self, path: &str, body: Value) -> Response {
        let mut req = self
            .client
            .post(format!("{}{path}", self.url))
            .header("cookie", &self.cookie)
            .header("x-aionema-request", "console");
        if let Some((prefix, op)) = path.split_once("/research/") {
            if op != "start" {
                let status = self
                    .get(&format!("{prefix}/research"))
                    .json::<Value>()
                    .unwrap();
                if let Some(branch) = status["session"]["branch"].as_str() {
                    req = req.header("x-aionema-branch", branch);
                }
            }
        }
        req.json(&body).send().unwrap()
    }
    fn bridge(&self, path: &str, body: Value) -> Value {
        let r = self
            .client
            .post(format!("{}{path}", self.url))
            .bearer_auth(BRIDGE)
            .json(&body)
            .send()
            .unwrap();
        assert_eq!(r.status(), 200);
        r.json().unwrap()
    }
    fn info(&self) -> Value {
        self.get("/api/state").json().unwrap()
    }
    fn send(&self, room: &str, id: &str, text: &str, media: Option<&str>) -> Value {
        let r = self.post(
            &format!("/api/rooms/{room}/messages"),
            json!({"id":id,"text":text,"attachment":media}),
        );
        assert_eq!(r.status(), 200);
        r.json().unwrap()
    }
    // Only opt in for a scripted transcript that needs every ordinary
    // group message or a particular review width. Real defaults stay
    // visible to the settings, sampling, and mention contracts.
    #[track_caller]
    fn fixed_group_planning(&self, messages: u8) {
        let path = "/api/learning-settings";
        let before: Value = self.get(path).error_for_status().unwrap().json().unwrap();
        let mut settings = before["settings"].clone();
        let policy = &mut settings["group_planning"];
        policy["min_messages"] = json!(messages);
        policy["max_messages"] = json!(messages);
        policy["min_probability"] = json!(100);
        policy["max_probability"] = json!(100);
        policy["wait_ms"] = json!(0);
        let saved: Value = self
            .post(
                path,
                json!({"version":before["version"],"settings":settings}),
            )
            .error_for_status()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(saved["settings"], settings);
    }
    fn catalog(&self, room: &str) -> Vec<Value> {
        self.get(&format!("/api/rooms/{room}/catalog"))
            .json::<Value>()
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

// Every response is assigned to a specific call. No test planner chooses
// whether to act, learn or share by inspecting the wording of a message.
fn console_planner(host: &Host, room: &str, steps: Vec<Value>) -> bindings::Endpoint {
    let model = bindings::Endpoint::scripted("console-fixture", vec![], steps);
    model.install(host, "console-fixture");
    bindings::activate_initial(host, room, "console-fixture");
    model
}

fn input_at(model: &bindings::Endpoint, index: usize) -> Value {
    serde_json::from_str(
        model.request(index)["messages"][1]["content"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}

fn preference(value: &str) -> Value {
    json!({"kind":"person","label":value,"quote":value,"detail":value,
        "claim":{"predicate":"preference","positive":true,"value":value}})
}

fn png_digest() -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(STANDARD.decode(PNG).unwrap()))
}

fn media_step(label: &str) -> Value {
    json!({"choice":"silence","learn":[{"kind":"sticker","label":label,"detail":label,"quote":png_digest()}]})
}

fn five_categories(
    expression: &str,
    jargon: &str,
    person: &str,
    memory: &str,
    sticker: &str,
) -> Vec<Value> {
    vec![
        json!({"choice":"silence","learn":[{"kind":"expression","label":expression,"detail":expression,"quote":expression}]}),
        json!({"choice":"silence","learn":[{"kind":"jargon","label":"星门","detail":"集合地点","quote":jargon}]}),
        json!({"choice":"silence","learn":[preference(person)]}),
        json!({"choice":"silence","learn":[{"kind":"memory","label":memory,"quote":memory,"detail":memory}]}),
        media_step(sticker),
    ]
}

#[test]
fn first_run_owner_creates_one_life_and_restart_preserves_the_name() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::with_env(dir.path(), &[("AIONEMA_LIFE_NAME", String::new())]);
    let path = "/api/setup/life";
    let pending = host.info();
    assert_eq!(pending["setup_required"], true);
    assert_eq!(pending["operator"]["owner"], true);
    assert!(pending.get("life").is_none());
    assert_eq!(host.get("/api/personality").status(), 409);
    assert_eq!(
        host.client
            .post(format!("{}/gateway/messages", host.url))
            .bearer_auth(BRIDGE)
            .json(&json!({}))
            .send()
            .unwrap()
            .status(),
        409
    );
    let issued = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .args(["admin", "add", "reviewer"])
        .env("AIONEMA_DATA", dir.path())
        .output()
        .unwrap();
    assert!(issued.status.success());
    let line = String::from_utf8(issued.stdout).unwrap();
    let cookie = host.login(line.split_whitespace().last().unwrap());
    assert_eq!(
        host.client
            .post(format!("{}{path}", host.url))
            .header("cookie", cookie)
            .header("x-aionema-request", "console")
            .json(&json!({"name":"Other"}))
            .send()
            .unwrap()
            .status(),
        403
    );
    for bad in ["  ", "line\nbreak", "control\u{7f}", &"月".repeat(65)] {
        assert_eq!(host.post(path, json!({"name":bad})).status(), 400);
    }
    assert!(!dir.path().join("life.db").exists());
    let name = std::thread::scope(|s| {
        let first = s.spawn(|| {
            host.post(path, json!({"name":"  月白 Lyra  "}))
                .status()
                .as_u16()
        });
        let second = host
            .post(path, json!({"name":"  织星  "}))
            .status()
            .as_u16();
        match (first.join().unwrap(), second) {
            (204, 409) => "月白 Lyra",
            (409, 204) => "织星",
            pair => panic!("unexpected setup results {pair:?}"),
        }
    });
    let started = host.info();
    assert_eq!(started["name"], name);
    let room = started["rooms"][0]["id"].as_str().unwrap();
    let model = console_planner(
        &host,
        room,
        vec![json!({"choice":"reply","text":format!("你好，我是 {name}。")})],
    );
    let hello = host.send(room, "hello", "你好", None);
    assert_eq!(model.last_chat_context()["chat"]["subject_name"], name);
    assert_eq!(hello["decision"]["reply"], format!("你好，我是 {name}。"));
    assert!(hello["delivery"]["delivered"].is_string());
    assert_eq!(model.count(), 1);
    let life = started["life"].clone();
    assert!(life.is_string());
    drop(host);
    let restarted = Host::start(dir.path());
    assert_eq!(restarted.info()["life"], life);
    assert_eq!(restarted.info()["name"], name);
    assert_eq!(
        restarted.post(path, json!({"name":"Replacement"})).status(),
        409
    );
}

#[test]
fn first_run_deployment_name_is_part_of_the_external_chat_context() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::with_env(dir.path(), &[("AIONEMA_LIFE_NAME", "  黎明 Dawn  ".into())]);
    let state = host.info();
    assert_eq!(state["name"], "黎明 Dawn");
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let service = bindings::Endpoint::scripted("planner", vec![], vec![]);
    service.install(&host, "planner");
    bindings::activate_initial(&host, room, "planner");
    host.send(room, "hello", "Hello", None);
    assert_eq!(
        service.last_chat_context()["chat"]["subject_name"],
        "黎明 Dawn"
    );
}

#[test]
fn operator_chat_learns_all_five_types_recalls_media_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let mut steps = five_categories(
        "到点收星",
        "我们群里“星门”就是集合地点",
        "画星图",
        "蓝色星图",
        "晚安",
    );
    steps.extend([
        json!({"choice":"reply","text":"星门就是集合地点。"}),
        json!({"choice":"memory","operation":"memory.search","arguments":{"person":"self","query":"星图","kind":"semantic"}}),
        json!({"choice":"reply","text":"你答应带蓝色星图。","memory_citations":[1]}),
        json!({"choice":"sticker","digest":png_digest(),"text":""}),
    ]);
    let model = console_planner(&host, room, steps);
    for (n, text) in [
        "我的口头禅是到点收星",
        "我们群里“星门”就是集合地点",
        "我喜欢画星图",
        "我会把蓝色星图带到集合点",
    ]
    .iter()
    .enumerate()
    {
        host.send(room, &n.to_string(), text, None);
    }
    host.send(room, "sticker", "晚安", Some(PNG));
    let rows = host.catalog(room);
    for kind in ["expression", "jargon", "sticker", "person", "memory"] {
        assert!(rows.iter().any(|e| e["kind"] == kind), "{kind}");
    }
    assert_eq!(model.count(), 5);
    assert_eq!(
        model.last_chat_context()["question"]["kind"]["media"]["digest"],
        png_digest()
    );
    let glossary = host.send(room, "ask", "星门是什么意思？", None);
    assert!(
        glossary["decision"]["reply"]
            .as_str()
            .unwrap()
            .contains("集合地点")
    );
    assert!(
        model.last_chat_context()["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["label"] == "星门" && entry["detail"] == "集合地点")
    );
    let promise = host.send(room, "ask-memory", "你记得我答应过什么？", None);
    assert!(
        promise["decision"]["reply"]
            .as_str()
            .unwrap()
            .contains("蓝色星图")
    );
    let requested = model.last_chat_context();
    assert_eq!(
        requested["chat"]["tool_result"]["operation"],
        "memory.search"
    );
    assert!(
        requested["chat"]["recollections"][0]["summary"]
            .as_str()
            .unwrap()
            .contains("蓝色星图")
    );
    let sticker = host.send(room, "ask-sticker", "发个晚安表情", None);
    let digest = sticker["decision"]["sticker"]["digest"].as_str().unwrap();
    assert_eq!(
        sticker["messages"].as_array().unwrap().last().unwrap()["media"]["digest"],
        digest
    );
    assert_eq!(digest, png_digest());
    assert!(
        model.last_chat_context()["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "sticker" && v["media"]["digest"] == digest)
    );
    let uri = format!("/api/rooms/{room}/media/{digest}");
    let img = host.get(&uri);
    assert_eq!(img.status(), 200);
    assert_eq!(img.headers()["content-type"], "image/png");
    assert!(img.bytes().unwrap().starts_with(b"\x89PNG"));
    let private = host
        .post("/api/rooms", json!({"conversation":"Mira","direct":true}))
        .json::<Value>()
        .unwrap();
    let private = private["id"].as_str().unwrap();
    assert!(host.catalog(private).is_empty());
    assert_eq!(
        host.get(&format!("/api/rooms/{private}/media/{digest}"))
            .status(),
        404
    );
    let previous = host.send(room, "ask", "星门是什么意思？", None);
    assert_eq!(previous["messages"], sticker["messages"]);
    let bad = host.post(
        &format!("/api/rooms/{room}/messages"),
        json!({"id":"invalid","text":"malformed","attachment":"aGVsbG8="}),
    );
    assert_eq!(bad.status(), 400);
    assert_eq!(model.count(), 9);
    drop(host);
    let reopened = Host::start(dir.path());
    assert_eq!(reopened.info()["life"], state["life"]);
    assert_eq!(reopened.catalog(room), rows);
    assert_eq!(reopened.get(&uri).status(), 200);
}

#[test]
fn web_password_local_reset_keeps_the_life_and_never_reactivates_the_old_token() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    let life = h.info()["life"].clone();
    let output = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .args(["admin", "reset-password", "deployer"])
        .env("AIONEMA_DATA", dir.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let line = String::from_utf8(output.stdout).unwrap();
    let reset = line.split_whitespace().last().unwrap();
    assert_ne!(reset, ADMIN);
    assert_eq!(h.get("/api/state").status(), 401);
    assert_eq!(h.sign_in(json!({"token":ADMIN})).status(), 401);
    assert_eq!(h.sign_in(json!({"password":WEB_PASSWORD})).status(), 401);
    let response = h.sign_in(json!({"token":reset}));
    assert!(!response.headers().contains_key("set-cookie"));
    assert_eq!(
        response.json::<Value>().unwrap()["password_change_required"],
        true
    );
    h.cookie = Host::auth_cookie(h.sign_in(json!({"token":reset,"new_password":"Second-Pass#29"})));
    assert_eq!(h.info()["life"], life);
    assert_eq!(h.sign_in(json!({"token":reset})).status(), 401);
}

#[test]
fn web_password_is_required_before_setup_and_replaces_the_token_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::signed_out(dir.path(), &[("AIONEMA_LIFE_NAME", String::new())]);
    let first = h.sign_in(json!({"token":ADMIN}));
    assert_eq!(first.status(), 200);
    assert!(!first.headers().contains_key("set-cookie"));
    assert_eq!(
        first.json::<Value>().unwrap(),
        json!({"password_change_required":true,"name":"deployer"})
    );
    assert_eq!(h.get("/api/state").status(), 401);
    assert_eq!(
        h.post("/api/setup/life", json!({"name":"Example"}))
            .status(),
        401
    );
    for weak in [
        "Ab1!",
        "lowercase1!",
        "UPPERCASE1!",
        "NoDigits!",
        "NoSymbols1",
        "Space Only1",
        ADMIN,
    ] {
        assert_eq!(
            h.sign_in(json!({"password":ADMIN,"new_password":weak}))
                .status(),
            400
        );
    }
    assert_eq!(
        h.sign_in(json!({"name":"other","token":ADMIN,"new_password":WEB_PASSWORD}))
            .status(),
        401
    );
    h.cookie = Host::auth_cookie(h.sign_in(json!({"token":ADMIN,"new_password":WEB_PASSWORD})));
    assert_eq!(h.info()["setup_required"], true);
    assert_eq!(h.sign_in(json!({"token":ADMIN})).status(), 401);
    assert_eq!(
        h.sign_in(json!({"token":ADMIN,"new_password":WEB_PASSWORD}))
            .status(),
        401
    );
    assert_eq!(
        h.sign_in(json!({"password":WEB_PASSWORD,"new_password":"New-Password#7"}))
            .status(),
        401
    );
    drop(h);
    let mut h = Host::signed_out(dir.path(), &[]);
    assert_eq!(h.sign_in(json!({"token":ADMIN})).status(), 401);
    h.cookie = h.login(ADMIN);
    assert_eq!(h.info()["operator"]["name"], "deployer");
}

#[test]
fn web_password_change_requires_current_password_and_revokes_only_this_account() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    let owner = h.cookie.clone();
    let invite = aionema_gateway::config::Settings::open(&dir.path().join("console.db"))
        .unwrap()
        .add_admin("reviewer")
        .unwrap();
    let probe = h.sign_in(json!({"token":invite}));
    assert_eq!(probe.json::<Value>().unwrap()["name"], "reviewer");
    h.cookie = h.login(&invite);
    let other = Host::auth_cookie(h.sign_in(json!({"name":"reviewer","password":WEB_PASSWORD})));
    let change = "/api/password";
    let next = "Northern·Lights42";
    let body = json!({"current_password":WEB_PASSWORD,"new_password":next});
    assert_eq!(
        h.client
            .post(format!("{}{change}", h.url))
            .header("cookie", &h.cookie)
            .json(&body)
            .send()
            .unwrap()
            .status(),
        403
    );
    for (old, new) in [
        ("wrong", next),
        (WEB_PASSWORD, WEB_PASSWORD),
        (WEB_PASSWORD, "lowercase!9"),
    ] {
        assert_eq!(
            h.post(change, json!({"current_password":old,"new_password":new}))
                .status(),
            400
        );
    }
    assert_eq!(h.info()["operator"]["name"], "reviewer");
    let changed = h.post(change, body);
    assert_eq!(changed.status(), 204);
    assert!(
        changed.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(h.get("/api/state").status(), 401);
    h.cookie = other;
    assert_eq!(h.get("/api/state").status(), 401);
    assert_eq!(
        h.sign_in(json!({"name":"reviewer","password":WEB_PASSWORD}))
            .status(),
        401
    );
    assert_eq!(h.sign_in(json!({"token":invite})).status(), 401);
    h.cookie = Host::auth_cookie(h.sign_in(json!({"name":"reviewer","password":next})));
    assert_eq!(
        h.info()["operator"],
        json!({"name":"reviewer","owner":false})
    );
    h.cookie = owner;
    assert_eq!(h.info()["operator"]["owner"], true);
}

#[test]
fn only_administrators_can_view_and_only_the_adapter_can_confirm_group_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    for path in [
        "/api/state",
        "/api/rooms/fake/catalog",
        "/api/rooms/fake/media/hash",
    ] {
        assert_eq!(
            host.client
                .get(format!("{}{path}", host.url))
                .bearer_auth(BRIDGE)
                .send()
                .unwrap()
                .status(),
            401
        );
    }
    let csrf = host
        .client
        .post(format!("{}/api/rooms", host.url))
        .header("cookie", &host.cookie)
        .header("origin", "https://other.invalid")
        .header("x-aionema-request", "console")
        .json(&json!({"conversation":"x"}))
        .send()
        .unwrap();
    assert_eq!(csrf.status(), 403);
    let room = host
        .post(
            "/api/rooms",
            json!({"platform":"bridge","account":"tester","conversation":"club"}),
        )
        .json::<Value>()
        .unwrap();
    let r = room["id"].as_str().unwrap();
    assert_eq!(
        host.post(
            &format!("/api/rooms/{r}/messages"),
            json!({"id":"bad","text":"hello"})
        )
        .status(),
        403
    );
    let model = console_planner(
        &host,
        r,
        vec![
            json!({"choice":"reply","text":"Noted.","learn":[preference("读书")]}),
            json!({"choice":"reply","text":"Noted.","learn":[preference("画画")]}),
        ],
    );
    for (id, speaker, text) in [("p1", "001", "我喜欢读书"), ("p2", "002", "我喜欢画画")]
    {
        let payload = json!({"room":r,"id":id,"speaker":speaker,"display":"同名","text":text,"addressed":true});
        let response = host.bridge("/gateway/messages", payload.clone());
        assert_eq!(response["status"], "uncertain");
        assert!(
            response["action"]["question"]
                .as_str()
                .unwrap()
                .ends_with(id)
        );
        let ctx = model.last_chat_context();
        assert_eq!(ctx["question"]["speaker"], speaker);
        assert_eq!(ctx["question"]["kind"]["display"], "同名");
        let unauthorized = host
            .client
            .post(format!("{}/gateway/receipts", host.url))
            .header("cookie", &host.cookie)
            .header("x-aionema-request", "console")
            .json(&json!({"room":r,"id":id,"receipt":"unauthorized"}))
            .send()
            .unwrap();
        assert_eq!(unauthorized.status(), 401);
        let duplicate = host.bridge("/gateway/messages", payload);
        assert!(duplicate["action"].is_null());
        let confirmed = host.bridge(
            "/gateway/receipts",
            json!({"room":r,"id":id,"receipt":"platform-receipt"}),
        );
        assert_eq!(confirmed["status"]["delivered"], "platform-receipt");
    }
    assert_eq!(model.count(), 2);
    let profiles: Vec<_> = host
        .catalog(r)
        .into_iter()
        .filter(|v| v["kind"] == "person")
        .collect();
    assert_eq!(profiles.len(), 2);
    assert_ne!(profiles[0]["speaker"], profiles[1]["speaker"]);
    let audit = host
        .get(&format!(
            "/api/rooms/{r}/catalog/{}",
            profiles[0]["id"].as_str().unwrap()
        ))
        .json::<Value>()
        .unwrap();
    assert_eq!(audit["evidence"][0]["speaker"], profiles[0]["speaker"]);
    let issued = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .args(["admin", "add", "reviewer"])
        .env("AIONEMA_DATA", dir.path())
        .output()
        .unwrap();
    assert!(issued.status.success());
    let line = String::from_utf8(issued.stdout).unwrap();
    let cookie = host.login(line.split_whitespace().last().unwrap());
    assert_eq!(
        host.client
            .get(format!("{}/api/state", host.url))
            .header("cookie", &cookie)
            .send()
            .unwrap()
            .json::<Value>()
            .unwrap()["operator"]["owner"],
        false
    );
    assert!(
        Command::new(env!("CARGO_BIN_EXE_aionema"))
            .args(["admin", "revoke", "reviewer"])
            .env("AIONEMA_DATA", dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        host.client
            .get(format!("{}/api/state", host.url))
            .header("cookie", &cookie)
            .send()
            .unwrap()
            .status(),
        401
    );
}

#[test]
fn model_profiles_run_multi_turn_chat_and_submit_quoted_learning_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        for index in 0..5 {
            let (mut socket, _) = server.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("POST /v1/chat/completions "));
            let mut size = 0;
            let mut authorization = None;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        size = v.trim().parse::<usize>().unwrap();
                    }
                    if k.eq_ignore_ascii_case("authorization") {
                        authorization = Some(v.trim().to_owned());
                    }
                }
            }
            assert_eq!(authorization.as_deref(), Some("Bearer synthetic-key"));
            let mut bytes = vec![0; size];
            reader.read_exact(&mut bytes).unwrap();
            let data: Value = serde_json::from_slice(&bytes).unwrap();
            let context: Value =
                serde_json::from_str(data["messages"][1]["content"].as_str().unwrap()).unwrap();
            let answer = if index == 0 {
                json!({"choice":"reply","text":"Understood.","meaning":{"link":"independent","source":"claim","privacy":"general"},"knowledge":{"topic":"moonstep","content":"a night walk","quote":"moonstep for a night walk"},"learn":[
                {"kind":"jargon","label":"moonstep","detail":"a night walk","quote":"moonstep for a night walk"},
                {"kind":"jargon","label":"fabricated","detail":"invented","quote":"not in the message"}]})
            } else if index == 1 {
                assert_eq!(context["chat"]["history"].as_array().unwrap().len(), 2);
                assert!(
                    context["chat"]["learned"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|e| e["label"] == "moonstep")
                );
                json!({"choice":"reply","text":"A night walk."})
            } else if index == 2 {
                assert_eq!(context["question"]["scope"]["audience"], "direct");
                assert_eq!(context["question"]["text"], "你好");
                assert_eq!(context["chat"]["history"], json!([]));
                assert!(!context.to_string().contains("under the green door"));
                json!({"choice":"reply","text":"Private greeting."})
            } else if index == 3 {
                assert!(context.get("knowledge").is_none());
                assert!(!context.to_string().contains("under the green door"));
                assert_eq!(context["question"]["speaker"], "external-listener");
                json!({"choice":"knowledge","purpose":"explain"})
            } else {
                let wire = context.to_string();
                for private in ["We use", "under the green door", "operator/deployer"] {
                    assert!(!wire.contains(private));
                }
                let shared = &context["knowledge"][0];
                assert_eq!(
                    shared,
                    &json!({"basis":"claim","expression":"retell","proposition":{"topic":"moonstep","content":"a night walk"}})
                );
                assert!(shared.get("permit").is_none());
                json!({"choice":"reply","text":"I heard it refers to a night walk."})
            };
            let reply=json!({"model":"fixture-version","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":answer.to_string()}}]}).to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{reply}",reply.len()).unwrap();
        }
    });
    let config = json!({"name":"lab","config":{"provider":"openai_compatible","model":"fixture","base_url":format!("http://{address}/v1")},"key":"synthetic-key"});
    let r = host.post("/api/profiles", config);
    assert_eq!(r.status(), 200);
    assert!(!r.text().unwrap().contains("synthetic-key"));
    assert_eq!(
        host.post(
            "/api/profiles/active",
            json!({"name":"lab","room":host.info()["rooms"][0]["id"]})
        )
        .status(),
        200
    );
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let a = host.send(
        &room,
        "a",
        "We use moonstep for a night walk. My spare note is under the green door.",
        None,
    );
    assert_eq!(a["decision"]["reply"], "Understood.");
    assert!(a["delivery"]["delivered"].is_string());
    let b = host.send(&room, "b", "What is moonstep?", None);
    assert_eq!(b["messages"].as_array().unwrap().len(), 4);
    let items = host.catalog(&room);
    assert!(
        items
            .iter()
            .any(|v| v["basis"] == "inference" && v["label"] == "moonstep")
    );
    assert!(!items.iter().any(|v| v["label"] == "fabricated"));
    let private = host
        .post(
            "/api/rooms",
            json!({"conversation":"private-room","direct":true}),
        )
        .json::<Value>()
        .unwrap();
    let private_id = private["id"].as_str().unwrap();
    assert_eq!(host.info()["profiles"]["global_model"], "lab");
    assert_eq!(host.info()["profiles"]["global_version"], 1);
    assert_eq!(
        host.send(private_id, "hello", "你好", None)["decision"]["reply"],
        "Private greeting."
    );
    let room_for_model = host
        .post(
            "/api/rooms",
            json!({"conversation":"independent-provider","platform":"bridge"}),
        )
        .json::<Value>()
        .unwrap();
    let target = room_for_model["id"].as_str().unwrap();
    let answer=host.bridge("/gateway/messages",json!({"room":target,"id":"subject-choice","speaker":"external-listener","display":"Alex","text":"What does moonstep mean?","addressed":true}));
    assert_eq!(
        answer["action"]["text"],
        "I heard it refers to a night walk."
    );
    worker.join().unwrap();
}

#[test]
fn research_editing_is_session_bound_for_all_five_types_and_mainline_repair_is_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let base = format!("/api/rooms/{room}");
    let lab = format!("{base}/research");
    let model = console_planner(
        &h,
        room,
        five_categories("一起看星", "“星门”就是集合地点", "散步", "地图", "星图"),
    );
    for (n, text) in [
        "我的口头禅是一起看星",
        "“星门”就是集合地点",
        "我喜欢散步",
        "我会带上地图",
    ]
    .iter()
    .enumerate()
    {
        h.send(room, &n.to_string(), text, None);
    }
    h.send(room, "image", "星图", Some(PNG));
    assert_eq!(model.count(), 5);
    assert_eq!(
        model.last_chat_context()["question"]["kind"]["media"]["digest"],
        png_digest()
    );
    let original = h.catalog(room);
    assert_eq!(original.len(), 5);
    let patch = |id: &str, body: &Value| {
        let status = h.get(&lab).json::<Value>().unwrap();
        let mut req = h
            .client
            .patch(format!("{}{lab}/catalog/{id}", h.url))
            .header("cookie", &h.cookie)
            .header("x-aionema-request", "console");
        if let Some(b) = status["session"]["branch"].as_str() {
            req = req.header("x-aionema-branch", b);
        }
        req.json(body).send().unwrap()
    };
    let payload = |v: &Value| {
        json!({"expected_version":v["version"],"label":v["label"],"detail":"实验分支的新解释","reason":"合成对照修订",
         "image":(v["kind"]=="sticker").then_some("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGNottIGIgYIBQAazgOhq8UOpgAAAABJRU5ErkJggg==")})
    };
    let first = original[0]["id"].as_str().unwrap();
    assert_eq!(patch(first, &payload(&original[0])).status(), 409);
    let opened = h
        .post(
            &format!("{lab}/start"),
            json!({"experiment":"catalog-contrast"}),
        )
        .json::<Value>()
        .unwrap();
    assert!(opened["session"]["branch"].is_string());
    let other_cookie = h.login(ADMIN);
    let other = h
        .client
        .get(format!("{}{lab}/catalog", h.url))
        .header("cookie", &other_cookie)
        .send()
        .unwrap();
    assert_eq!(other.status(), 409);
    let mut branch_digest = String::new();
    for item in &original {
        let id = item["id"].as_str().unwrap();
        let reply = patch(id, &payload(item));
        assert_eq!(reply.status(), 200);
        let modified = reply.json::<Value>().unwrap();
        assert_eq!(modified["item"]["basis"], "research_edit");
        assert_eq!(modified["operator"], "deployer");
        assert_eq!(patch(id, &payload(item)).status(), 409);
        if item["kind"] == "sticker" {
            branch_digest = modified["item"]["media"]["digest"].as_str().unwrap().into();
        }
    }
    assert_eq!(h.catalog(room), original);
    assert_eq!(h.get(&format!("{lab}/media/{branch_digest}")).status(), 200);
    assert_eq!(
        h.get(&format!("{base}/media/{branch_digest}")).status(),
        404
    );
    let input = h
        .post(&format!("{lab}/context"), json!({"text":"test invitation"}))
        .json::<Value>()
        .unwrap();
    assert_eq!(
        input["input"]["memories"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v.as_str().unwrap().contains("实验分支的新解释"))
            .count(),
        5
    );
    let sticker = original.iter().find(|i| i["kind"] == "sticker").unwrap();
    let id = sticker["id"].as_str().unwrap();
    let preview = h
        .post(&format!("{lab}/repair/{id}/preview"), json!({}))
        .json::<Value>()
        .unwrap();
    assert_eq!(preview["before"]["detail"], "星图");
    assert_eq!(preview["after"]["detail"], "实验分支的新解释");
    let blocked = h
        .client
        .post(format!("{}{base}/messages", h.url))
        .header("cookie", &other_cookie)
        .header("x-aionema-request", "console")
        .json(&json!({"id":"paused","text":"hello"}))
        .send()
        .unwrap();
    assert_eq!(blocked.status(), 409);
    let wrong = h.post(
        &format!("{lab}/repair/{id}/apply"),
        json!({"life_id":state["life"],"token":"wrong"}),
    );
    assert_eq!(wrong.status(), 409);
    let commit = h.post(
        &format!("{lab}/repair/{id}/apply"),
        json!({"life_id":state["life"],"token":preview["token"]}),
    );
    assert_eq!(commit.status(), 200);
    assert_eq!(h.info()["life"], state["life"]);
    let after = h.catalog(room);
    assert_eq!(
        after
            .iter()
            .filter(|i| i["detail"] == "实验分支的新解释")
            .count(),
        1
    );
    assert_eq!(
        h.get(&format!("{base}/media/{branch_digest}")).status(),
        200
    );
    let audit = h
        .get(&format!("{base}/catalog/{id}"))
        .json::<Value>()
        .unwrap();
    assert_eq!(audit["versions"].as_array().unwrap().len(), 2);
    assert_eq!(
        audit["evidence"].as_array().unwrap().last().unwrap()["kind"]["type"],
        "research_revision"
    );
    assert!(h.get(&lab).json::<Value>().unwrap()["session"].is_null());
    assert_eq!(
        h.post(&format!("{lab}/start"), json!({"experiment":"exit-test"}))
            .status(),
        200
    );
    h.post(&format!("{lab}/close"), json!({}));
    assert_eq!(patch(first, &payload(&original[0])).status(), 409);
}

#[test]
fn a_native_memory_repair_retains_bitemporal_history_and_fences_old_appraisals() {
    use aionema_gateway::{WallClock, default_scope, life_path};
    use aionema_runtime::store::{
        Ledger,
        editor::{Edit, EditorIdentity},
    };
    use aionema_runtime::{Clock, Event, EventKind, SourceKind};
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let scope = default_scope();
    let mut db = Ledger::open(life_path(dir.path())).unwrap();
    let observed = WallClock.now() - 100;
    db.observe(
        Event {
            version: 1,
            id: "promise".into(),
            scope: scope.clone(),
            speaker: "aster".into(),
            platform_time: Some(observed),
            text: "Red chart".into(),
            kind: EventKind::Statement {
                key: "chart".into(),
                replaces: None,
                source: SourceKind::SelfReport,
            },
        },
        &WallClock,
    )
    .unwrap();
    let who = EditorIdentity {
        operator: "test operator".into(),
        login: "one verified test session".into(),
        expected_branch: None,
    };
    db.enable_editor(
        &who,
        &scope,
        "native revision",
        WallClock.now() + 50_000,
        &WallClock,
    )
    .unwrap();
    db.edit_catalog(
        &who,
        &scope,
        "fact:chart",
        Edit {
            expected_version: 1,
            label: "chart".into(),
            detail: "Blue chart".into(),
            reason: "source correction".into(),
            image: None,
        },
        &WallClock,
    )
    .unwrap();
    let preview = db
        .prepare_repair(&who, &scope, "fact:chart", &WallClock)
        .unwrap();
    db.apply_repair(
        &who,
        &scope,
        "fact:chart",
        &preview.token,
        preview.life_id,
        &WallClock,
    )
    .unwrap();
    let s = db.snapshot().unwrap();
    let rows: Vec<_> = s
        .memory()
        .catalog(&scope)
        .filter(|f| f.key == "chart")
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].value, "Red chart");
    assert_eq!(rows[1].value, "Blue chart");
    assert_eq!(rows[1].source, SourceKind::ResearchEdit);
    assert_eq!(s.birth().life_id, preview.life_id);
    drop(h);
}

#[test]
fn old_branch_generation_and_inflight_results_are_fenced() {
    use aionema_gateway::{WallClock, default_scope, life_path};
    use aionema_runtime::store::{
        Ledger, StoreError,
        editor::{Edit, EditorIdentity, Probe},
        study::{StudyChoice, StudyInput, StudyModel},
    };
    use aionema_runtime::{Action, Clock, ModelCall, Receipt, Sender, SimulatedSender, TokenUsage};
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let planner = console_planner(
        &h,
        room,
        vec![json!({"choice":"silence",
        "learn":[{"kind":"jargon","label":"夜航","detail":"夜里散步","quote":"夜航就是夜里散步"}]})],
    );
    h.send(room, "def", "夜航就是夜里散步", None);
    assert_eq!(planner.count(), 1);
    let id = h.catalog(room)[0]["id"].as_str().unwrap().to_owned();
    let mut db = Ledger::open(life_path(dir.path())).unwrap();
    let scope = default_scope();
    let who = EditorIdentity {
        operator: "test".into(),
        login: "one test login".into(),
        expected_branch: None,
    };
    let old = db
        .enable_editor(&who, &scope, "first", WallClock.now() + 50_000, &WallClock)
        .unwrap();
    db.disable_editor(&who, Some(&scope)).unwrap();
    let current = db
        .enable_editor(&who, &scope, "second", WallClock.now() + 50_000, &WallClock)
        .unwrap();
    let stale = EditorIdentity {
        expected_branch: Some(old.branch),
        ..who.clone()
    };
    let change = || Edit {
        expected_version: 1,
        label: "夜航".into(),
        detail: "另一个释义".into(),
        reason: "synthetic".into(),
        image: None,
    };
    assert!(
        db.edit_catalog(&stale, &scope, &id, change(), &WallClock)
            .is_err()
    );
    let bound = EditorIdentity {
        expected_branch: Some(current.branch),
        ..who
    };
    struct Late<'a> {
        db: Ledger,
        who: &'a EditorIdentity,
        id: &'a str,
    }
    impl StudyModel for Late<'_> {
        fn choose(&mut self, i: &StudyInput) -> Result<(StudyChoice, ModelCall), String> {
            self.db
                .edit_catalog(
                    self.who,
                    i.scope(),
                    self.id,
                    Edit {
                        expected_version: 1,
                        label: "夜航".into(),
                        detail: "另一条定义".into(),
                        reason: "interleaved fixture".into(),
                        image: None,
                    },
                    &WallClock,
                )
                .unwrap();
            Ok((
                StudyChoice::Accept("old choice".into()),
                ModelCall {
                    profile: "test".into(),
                    provider: "fixture".into(),
                    requested_model: "fixture".into(),
                    returned_model: None,
                    template: "test".into(),
                    max_output_tokens: 16,
                    temperature: None,
                    reasoning_effort: None,
                    usage: TokenUsage::default(),
                },
            ))
        }
    }
    struct Sink(usize);
    impl Sender for Sink {
        fn send(&mut self, _: &Action) -> Receipt {
            self.0 += 1;
            Receipt::Delivered("simulation".into())
        }
    }
    impl SimulatedSender for Sink {}
    let mut sink = Sink(0);
    let mut model = Late {
        db: Ledger::open(life_path(dir.path())).unwrap(),
        who: &bound,
        id: &id,
    };
    let result = db.editor_trial(
        &bound,
        &scope,
        Probe {
            sample: "unique",
            invitation: "What is a night walk?",
        },
        &WallClock,
        &mut model,
        &mut sink,
    );
    assert!(matches!(result, Err(StoreError::Stale)));
    assert_eq!(sink.0, 0);
    db.disable_editor(&bound, None).unwrap();
    assert!(
        db.enable_editor(
            &bound,
            &scope,
            "revoked",
            WallClock.now() + 10_000,
            &WallClock
        )
        .is_err()
    );
}

#[test]
fn network_users_can_retrieve_the_license_and_find_source_from_chat() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let anonymous = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let license = anonymous
        .get(format!("{}/license", h.url))
        .send()
        .unwrap()
        .text()
        .unwrap();
    assert!(
        license.contains("GNU AFFERO GENERAL PUBLIC LICENSE")
            && license.contains("Remote Network Interaction")
    );
    let source = anonymous.get(format!("{}/source", h.url)).send().unwrap();
    assert!(source.status().is_redirection());
    let link = source.headers()["location"].to_str().unwrap();
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        h.send(&room, "source", "/source", None)["decision"]["reply"],
        link
    );
    assert_eq!(
        anonymous
            .get(format!("{}/health", h.url))
            .send()
            .unwrap()
            .json::<Value>()
            .unwrap()["version"],
        env!("CARGO_PKG_VERSION")
    );
}

mod archives;
mod attention;
mod bindings;
mod branches;
mod chat_roles;
mod group_review;
mod initiative;
mod learning_settings;
mod life_archive;
mod logging;
mod participation;
mod persona;
mod platforms;
mod sources;
mod speaker;
mod threads;
mod turn_trace;

#[test]
fn operator_jobs_show_separate_layers_and_governance_erases_sticker_data() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let model = console_planner(&host, room, vec![media_step("night-sky")]);
    host.send(room, "image", "night-sky", Some(PNG));
    let item = host
        .catalog(room)
        .into_iter()
        .find(|i| i["kind"] == "sticker")
        .unwrap();
    let media = item["media"]["digest"].as_str().unwrap();
    assert_eq!(
        model.last_chat_context()["question"]["kind"]["media"]["digest"],
        media
    );
    let jobs = format!("/api/rooms/{room}/reflections");
    let queue = host
        .post(
            &jobs,
            json!({"kind":"imagination","topic":"a new sky","objects":[item["id"]]}),
        )
        .json::<Value>()
        .unwrap();
    let id = queue["id"].as_str().unwrap();
    let report = host
        .post(&format!("{jobs}/{id}/run"), json!({"provider":"local"}))
        .json::<Value>()
        .unwrap();
    assert_eq!(report["passages"][0]["layer"], "fiction");
    let evidence = item["evidence"][0].as_str().unwrap();
    let erase = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .args([
            "erase-event",
            room,
            evidence,
            state["life"].as_str().unwrap(),
        ])
        .env("AIONEMA_DATA", dir.path())
        .output()
        .unwrap();
    assert!(
        erase.status.success(),
        "{}",
        String::from_utf8_lossy(&erase.stderr)
    );
    let counts: Value = serde_json::from_slice(&erase.stdout).unwrap();
    assert_eq!(counts["removed_media"], 1);
    assert_eq!(counts["removed_reflections"], 1);
    assert_eq!(
        host.get(&format!("/api/rooms/{room}/media/{media}"))
            .status(),
        404
    );
    assert!(host.catalog(room).is_empty());
    assert!(
        host.get(&jobs).json::<Value>().unwrap()["jobs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let duplicate = host.post(
        &format!("/api/rooms/{room}/messages"),
        json!({"id":"image","text":"night-sky","attachment":PNG}),
    );
    assert_eq!(duplicate.status(), 409);
    assert!(host.catalog(room).is_empty());
}

#[test]
fn attributed_knowledge_moves_by_subject_decision_and_scoped_consent_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let new_room = |name: &str, direct: bool| {
        host.post(
            "/api/rooms",
            json!({"platform":"bridge","account":"north","conversation":name,"direct":direct}),
        )
        .json::<Value>()
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let private = new_room("source-studio", true);
    let b = new_room("night-crew", false);
    let c = new_room("second-crew", false);
    let path = format!("/api/rooms/{private}/social");
    assert_eq!(
        Client::new()
            .get(format!("{}{path}", host.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    fn msg(h: &Host, room: &str, speaker: &str, id: &str, text: &str) -> Value {
        h.bridge("/gateway/messages",json!({"room":room,"speaker":speaker,"display":"同名","text":text,"id":id,"addressed":true}))
    }
    // Literal overlap does not create a shareable proposition. This Life
    // has no planner yet, so only the authorized original can be retained.
    let unbound = new_room("unplanned-studio", true);
    let unplanned_text = "Moonbell means an unassessed alternative.";
    let original = msg(&host, &unbound, "speaker-u", "unplanned", unplanned_text);
    assert!(original["action"].is_null());
    assert!(host.catalog(&unbound).is_empty());
    let pending = original["event"].as_str().unwrap();
    let ledger =
        aionema_runtime::store::Ledger::open_read_only(aionema_gateway::life_path(dir.path()))
            .unwrap();
    let snapshot = ledger.snapshot().unwrap();
    assert_eq!(snapshot.event(pending).unwrap().text, unplanned_text);
    assert!(!snapshot.needs_plan(pending));
    assert!(!snapshot.queued_reply(pending));
    let unassessed = host
        .get(&format!("/api/rooms/{unbound}/social"))
        .json::<Value>()
        .unwrap();
    assert!(unassessed["knowledge"][0]["proposition"].is_null());
    assert_eq!(unassessed["predictions"], json!([]));
    assert_eq!(unassessed["relationships"], json!([]));
    drop(ledger);
    let mut steps = vec![json!({"choice":"silence",
        "meaning":{"privacy":"general","link":"independent","source":"claim"},
        "knowledge":{"topic":"Moonbell","content":"the tide goes uphill","quote":"Moonbell means the tide goes uphill."}})];
    for (purpose, allowed) in [
        ("explain", true),
        ("explain", false),
        ("explain", true),
        ("explain", false),
        ("answer", false),
        ("explain", true),
        ("explain", false),
        ("explain", false),
    ] {
        steps.push(json!({"choice":"knowledge","purpose":purpose}));
        steps.push(if allowed {
            json!({"choice":"reply","text":"I heard the tide goes uphill. It has not been verified."})
        } else {
            json!({"choice":"silence"})
        });
    }
    let planner = console_planner(&host, &private, steps);
    let input = msg(
        &host,
        &private,
        "speaker-a",
        "src",
        "Moonbell means the tide goes uphill. My spare note stays here.",
    );
    let source = input["event"].as_str().unwrap();
    let inspect = |h: &Host| h.get(&path).json::<Value>().unwrap();
    assert_eq!(inspect(&host)["mode"], "autonomous");
    let raw = inspect(&host);
    assert_eq!(raw["knowledge"][0]["basis"], "claim");
    assert!(
        raw["knowledge"][0]["text"]
            .as_str()
            .unwrap()
            .contains("spare note")
    );
    assert_eq!(planner.count(), 1);
    let ask = |h: &Host, r: &str, id: &str, allowed: bool| {
        let start = planner.count();
        let reply = msg(h, r, "listener", id, "What does Moonbell mean?");
        assert_eq!(planner.count(), start + 2, "{id} {reply}");
        let before = input_at(&planner, start);
        let after = planner.last_chat_context();
        assert!(before.get("knowledge").is_none());
        for hidden in [
            "unassessed alternative",
            "speaker-u",
            "source-studio",
            "speaker-a",
            "spare note",
            "Moonbell means the tide goes uphill.",
            source,
        ] {
            assert!(!before.to_string().contains(hidden));
            assert!(!after.to_string().contains(hidden));
        }
        let shared = &after["knowledge"];
        if allowed {
            assert_eq!(
                shared,
                &json!([{"basis":"claim","expression":"retell",
                "proposition":{"topic":"Moonbell","content":"the tide goes uphill"}}])
            );
            assert_eq!(reply["status"], "uncertain");
            let ack = h.bridge(
                "/gateway/receipts",
                json!({"room":r,"id":id,"receipt":format!("receipt-{id}")}),
            );
            assert_eq!(ack["status"]["delivered"], format!("receipt-{id}"));
        } else {
            assert!(shared.is_null() || shared == &json!([]), "{id} {after}");
            assert!(reply["action"].is_null());
        }
        reply
    };
    let test_use = |v: &Value| {
        v["action"]["text"]
            .as_str()
            .is_some_and(|s| s.contains("the tide goes uphill"))
    };
    let first = ask(&host, &b, "q1", true);
    assert!(test_use(&first));
    let reply = first["action"]["text"].as_str().unwrap();
    assert!(
        reply.contains("verified") && !reply.contains("spare note") && !reply.contains("speaker-a")
    );
    assert_eq!(inspect(&host)["uses"][0]["decision"], "retell");
    assert_eq!(
        host.post(&format!("{path}/mode"), json!({"mode":"strict_consent"}))
            .status(),
        200
    );
    assert!(!test_use(&ask(&host, &b, "q2", false)));
    let grant = format!("/knowledge allow {source} {b} explain");
    msg(&host, &private, "speaker-b", "fake", &grant);
    assert!(inspect(&host)["permissions"].as_array().unwrap().is_empty());
    msg(&host, &private, "speaker-a", "yes", &grant);
    assert!(test_use(&ask(&host, &b, "q3", true)));
    assert!(!test_use(&ask(&host, &c, "q4", false)));
    // Identical raw text, different planner purpose. Explain-only access
    // must not broaden to permission for an answer.
    let other_purpose = ask(&host, &b, "other-purpose", false);
    assert!(!test_use(&other_purpose));
    drop(host);
    let host = Host::start(dir.path());
    assert!(test_use(&ask(&host, &b, "q5", true)));
    assert_eq!(
        host.post(
            &format!("{path}/revoke"),
            json!({"source":source,"target":b,"purpose":"explain"})
        )
        .status(),
        200
    );
    assert!(!test_use(&ask(&host, &b, "q6", false)));
    msg(
        &host,
        &private,
        "speaker-a",
        "hold",
        &format!("/knowledge hold {source}"),
    );
    host.post(&format!("{path}/mode"), json!({"mode":"autonomous"}))
        .error_for_status()
        .unwrap();
    assert!(!test_use(&ask(&host, &c, "q7", false)));
    assert_eq!(planner.count(), 17);
    let view = inspect(&host);
    let records = view["knowledge"].as_array().unwrap();
    assert!(
        records
            .iter()
            .any(|k| k["event"] == source && k["confidential"] == true)
    );
}

#[test]
fn social_predictions_require_observed_modalities_and_confirmed_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let new_room = |account: &str| {
        h.post(
            "/api/rooms",
            json!({"platform":"bridge","account":account,"conversation":"dome","direct":true}),
        )
        .json::<Value>()
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let a = new_room("west");
    let b = new_room("east");
    let chat = |room: &str, id: &str, text: &str, img: Option<&str>| {
        h.bridge("/gateway/messages",json!({"room":room,"id":id,"display":"Alex","speaker":"23","text":text,"addressed":true,"attachment":img}))
    };
    let read = |room: &str| {
        h.get(&format!("/api/rooms/{room}/social"))
            .json::<Value>()
            .unwrap()
    };
    let model = console_planner(
        &h,
        &a,
        vec![
            json!({"choice":"reply","text":"I will look out for it.","meaning":{"link":"independent","source":"self_report","promised_image":true}}),
            json!({"choice":"silence","meaning":{"link":"independent","source":"observation"}}),
            json!({"choice":"silence","meaning":{"link":"continuation","source":"observation"}}),
            json!({"choice":"silence","meaning":{"feedback":"kept_promise","source":"observation"}}),
        ],
    );
    let offer = chat(&a, "promise", "My next message will be a photo", None);
    assert_eq!(offer["status"], "uncertain");
    assert_eq!(offer["action"]["text"], "I will look out for it.");
    let observed = offer["event"].as_str().unwrap();
    let fetch = |v: &Value, id: &str| {
        v["predictions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()
            .clone()
    };
    let pid = format!("promise/{observed}");
    let did = format!("delivery/{observed}");
    assert!(fetch(&read(&a), &did)["outcome"].is_null());
    chat(&b, "different", "A different account", Some(PNG));
    let other = model.last_chat_context();
    assert_eq!(other["question"]["scope"]["account"], "east");
    assert!(other["chat"]["history"].as_array().unwrap().is_empty());
    assert!(!other.to_string().contains("My next message"));
    assert!(fetch(&read(&a), &pid)["outcome"].is_null());
    h.bridge(
        "/gateway/receipts",
        json!({"room":a,"id":"promise","receipt":"r-promise"}),
    );
    assert_eq!(fetch(&read(&a), &did)["outcome"]["supported"], true);
    let yes = chat(&a, "photo", "blue sky", Some(PNG));
    let own = model.last_chat_context();
    assert_eq!(own["question"]["scope"]["account"], "west");
    assert_eq!(own["question"]["kind"]["media"]["digest"], png_digest());
    assert!(!own.to_string().contains("A different account"));
    let confirmed = fetch(&read(&a), &pid);
    assert_eq!(confirmed["outcome"]["supported"], true);
    assert_eq!(confirmed["outcome"]["evidence"], yes["event"]);
    let evidence = read(&a);
    let observed_image = evidence["knowledge"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["event"] == yes["event"])
        .unwrap();
    assert_eq!(observed_image["media"]["mime"], "image/png");
    assert_eq!(
        observed_image["media"]["digest"].as_str().unwrap().len(),
        64
    );
    assert!(
        evidence["relationships"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["from"]["kind"] == "life"
                && r["to"]["account"] == "west"
                && r["scores"]["trust"] == 2)
    );
    assert!(
        read(&b)["relationships"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["scores"]["trust"] == 0)
    );
    let pred = h
        .post(
            &format!("/api/rooms/{a}/social/predict"),
            json!({"source":yes["event"]}),
        )
        .json::<Value>()
        .unwrap();
    chat(&a, "text", "You kept your word", None);
    assert_eq!(model.count(), 4);
    let view = read(&a);
    assert_eq!(
        fetch(&view, pred["prediction"].as_str().unwrap())["outcome"]["supported"],
        false
    );
    assert!(
        view["relationships"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["from"]["kind"] == "member"
                && r["to"]["kind"] == "life"
                && r["scores"]["trust"] == 2)
    );
}

#[cfg(feature = "ethos5m")]
mod ethos;
mod maintenance;
mod model_library;
mod model_tasks;
mod plugins;
mod visual;

#[test]
fn first_run_reviews_a_maibot_zip_over_the_authenticated_setup_route() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::with_env(dir.path(), &[("AIONEMA_LIFE_NAME", String::new())]);
    let upload = || {
        host.client
            .post(format!("{}/api/setup/maibot/inspect", host.url))
            .header("cookie", &host.cookie)
            .header("x-aionema-request", "console")
            .header("Content-Type", "application/octet-stream")
            .body(&include_bytes!("../../aionema-migration/tests/fixtures/instance-v149.zip")[..])
            .send()
            .unwrap()
    };
    let review: Value = upload().error_for_status().unwrap().json().unwrap();
    assert_eq!(review["pending_review"], 0);
    assert_eq!(review["messages_imported"], 5);
    assert!(!dir.path().join("life.db").exists());
    assert_eq!(host.info()["setup_required"], true);
    let response = host.post(
        "/api/setup/maibot/create",
        json!({
            "name":"明月","ticket":review["ticket"],"confirm":true
        }),
    );
    assert_eq!(response.status(), 204);
    let state = host.info();
    let rooms = state["rooms"].as_array().unwrap();
    assert_eq!(rooms.len(), 4);
    assert_eq!(review["media_library"], true);
    let media = rooms
        .iter()
        .find(|r| r["scope"]["conversation"] == "媒体库")
        .unwrap();
    let page: Value = host
        .get(&format!(
            "/api/rooms/{}/archive-history",
            media["id"].as_str().unwrap()
        ))
        .json()
        .unwrap();
    assert!(!page["items"].as_array().unwrap().is_empty());
    assert_eq!(state["name"], "明月");
    assert_eq!(state["platforms"], json!({"onebot":null,"telegram":null}));
    assert_eq!(upload().status(), 409);
    drop(host);
    let reopened = Host::start(dir.path());
    assert_eq!(reopened.info()["life"], state["life"]);
    assert_eq!(reopened.info()["name"], "明月");
}

#[test]
fn local_reranker_requires_a_valid_digest_and_fresh_revision() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let path = "/api/local-reranker";
    let view = |host: &Host| {
        host.get(path)
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()
    };
    let edit = |prior: &Value, change: Value| json!({"life":prior["life"],"revision":prior["revision"],"change":change});
    let off = view(&host);
    assert_eq!(off["enabled"], false);
    let config = json!({
        "schema":"aionema-local-reranker-v1","name":"Synthetic","version":4,
        "weights":{"bm25":40,"semantic":30,"coverage":20,"neighbors":5,"channels":5}
    })
    .to_string();
    let invalid = edit(
        &off,
        json!({"action":"preview","config":"{\"path\":\"model.pt\"}"}),
    );
    assert!(host.post(path, invalid).status().is_client_error());
    let preview: Value = host
        .post(
            path,
            edit(&off, json!({"action":"preview","config":config})),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let sha256 = format!("{:x}", Sha256::digest(&config));
    assert_eq!(preview["preview"]["sha256"], sha256);
    assert_eq!(view(&host), off);
    let stale = edit(
        &off,
        json!({"action":"apply","config":format!("{config} "),"sha256":sha256}),
    );
    assert_eq!(host.post(path, stale).status(), 409);
    let apply = edit(
        &off,
        json!({"action":"apply","config":config,"sha256":sha256}),
    );
    let installed: Value = host
        .post(path, apply.clone())
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(installed["enabled"], true);
    assert_eq!(installed["model"]["version"], 4);
    assert_eq!(host.post(path, apply).status(), 409);
    drop(host);
    let host = Host::start(dir.path());
    assert_eq!(view(&host), installed);
    let disabled: Value = host
        .post(path, edit(&installed, json!({"action":"disable"})))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(disabled["enabled"], false);
    assert_eq!(disabled["sha256"], sha256);
    let removed: Value = host
        .post(path, edit(&disabled, json!({"action":"remove"})))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert!(removed["sha256"].is_null());
    assert!(removed["model"].is_null());
}
