use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread;
use std::time::Instant;
use uuid::Uuid;

pub(super) struct Endpoint {
    url: String,
    calls: Arc<Mutex<Vec<Value>>>,
    hold: Arc<AtomicBool>,
    pause_at: Arc<AtomicUsize>,
    fail: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Endpoint {
    fn new(name: &'static str) -> Self {
        Self::with_learning(name, vec![])
    }
    pub(super) fn with_learning(name: &'static str, learning: Vec<Value>) -> Self {
        Self::scripted(name, learning, vec![])
    }

    pub(super) fn scripted(name: &'static str, learning: Vec<Value>, choices: Vec<Value>) -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let address = socket.local_addr().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let hold = Arc::new(AtomicBool::new(false));
        let pause_at = Arc::new(AtomicUsize::new(usize::MAX));
        let pause = pause_at.clone();
        let quit = Arc::new(AtomicBool::new(false));
        let fail = Arc::new(AtomicBool::new(false));
        let reject = fail.clone();
        let (log, wait, stop) = (calls.clone(), hold.clone(), quit.clone());
        let worker = thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let mut conn = match socket.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(4));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                conn.set_nonblocking(false).unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut reader = BufReader::new(&conn);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let gemini =
                    line.starts_with("POST /v1/models/") && line.contains(":generateContent ");
                let responses = line.starts_with("POST /v1/responses ");
                let counting = line.starts_with("POST /v1/responses/input_tokens ");
                assert!(
                    counting
                        || gemini
                        || responses
                        || line.starts_with("POST /v1/chat/completions ")
                );
                let mut n = 0;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((header, value)) = line.split_once(':') {
                        if header.eq_ignore_ascii_case("content-length") {
                            n = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut bytes = vec![0; n];
                reader.read_exact(&mut bytes).unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                if counting {
                    assert!(body.get("max_output_tokens").is_none());
                    let count = json!({"input_tokens":12}).to_string();
                    write!(conn, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{count}", count.len()).unwrap();
                    continue;
                }
                // Distinguish the typed study envelope without reading the prompt.
                let payload = if gemini {
                    &body["contents"][0]["parts"][0]["text"]
                } else if responses {
                    &body["input"]
                } else {
                    &body["messages"][1]["content"]
                };
                let study = payload
                    .as_str()
                    .and_then(|wire| serde_json::from_str::<Value>(wire).ok())
                    .is_some_and(|view| {
                        view["invitation"].is_string()
                            && view["memories"].is_array()
                            && view["dispositions"].is_array()
                    });
                let index = {
                    let mut log = log.lock().unwrap();
                    if log.len() == pause.load(Ordering::Acquire) {
                        wait.store(true, Ordering::Release);
                    }
                    log.push(body);
                    log.len() - 1
                };
                let deadline = Instant::now() + Duration::from_secs(6);
                while wait.load(Ordering::Acquire)
                    && !stop.load(Ordering::Acquire)
                    && Instant::now() < deadline
                {
                    thread::sleep(Duration::from_millis(4));
                }
                let choice = if let Some(selected) = choices.get(index) {
                    selected.clone()
                } else if study {
                    json!({"choice":"alternative","text":format!("{name} shadow")})
                } else {
                    json!({"choice":"reply","text":format!("{name} live"),"learn":learning})
                };
                let text = match choice {
                    Value::String(s) => s,
                    value => value.to_string(),
                };
                let reply=if reject.load(Ordering::Acquire) {json!({})}else if gemini{
                    json!({"modelVersion":format!("{name}-revision"),"candidates":[{"finishReason":"STOP","content":{"role":"model","parts":[{"text":text}]}}],
                        "usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":4,"totalTokenCount":16}})
                }else if responses{
                    json!({"model":format!("{name}-revision"),"status":"completed",
                        "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}],
                        "usage":{"input_tokens":12,"output_tokens":4,"total_tokens":16}})
                }else{json!({"model":format!("{name}-revision"),"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":text}}],
                    "usage":{"prompt_tokens":12,"completion_tokens":4,"total_tokens":16}})}.to_string();
                let _ = write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Self {
            url: format!("http://{address}/v1"),
            calls,
            pause_at,
            hold,
            fail,
            quit,
            worker: Some(worker),
        }
    }
    pub(super) fn count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
    pub(super) fn hold_request(&self, index: usize) {
        self.pause_at.store(index, Ordering::Release);
    }
    pub(super) fn set_hold(&self, hold: bool) {
        self.hold.store(hold, Ordering::Release);
    }
    pub(super) fn request(&self, index: usize) -> Value {
        self.calls.lock().unwrap()[index].clone()
    }
    pub(super) fn last_chat_context(&self) -> Value {
        let calls = self.calls.lock().unwrap();
        let body = calls.last().expect("an ordinary chat request");
        serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap()
    }
    pub(super) fn install(&self, h: &Host, name: &str) {
        self.install_protocol(h, name, "openai_compatible")
    }
    pub(super) fn install_protocol(&self, h: &Host, name: &str, protocol: &str) {
        let mut config =
            json!({"provider":protocol,"model":name,"base_url":self.url,"max_output_tokens":768});
        if protocol == "openai_compatible" {
            config["reasoning"] = json!({"effort":"low"});
        }
        h.post(
            "/api/profiles",
            json!({"name":name,"config":config,"key":"synthetic-private-key"}),
        )
        .error_for_status()
        .unwrap();
    }
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        self.hold.store(false, Ordering::Release);
        self.quit.store(true, Ordering::Release);
        if let Some(t) = self.worker.take() {
            t.join().unwrap();
        }
    }
}
fn path(room: &str) -> String {
    format!("/api/rooms/{room}/binding")
}
fn details(h: &Host, room: &str) -> Value {
    h.get(&path(room))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap()
}
fn request(h: &Host, room: &str, name: &str) -> Value {
    let info = details(h, room);
    let state = h.info();
    let config = state["profiles"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap();
    let objects: Vec<_> = info["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["label"] == "moonstep")
        .map(|o| o["pick"].clone())
        .collect();
    json!({"id":Uuid::new_v4(),"version":info["binding"]["version"],"candidate":name,"generation":config["generation"],"objects":objects,
        "prompts":["Which promise still applies?","What do you remember?","What does moonstep mean?","Would you like to sing?"]})
}
fn prepare(h: &Host, r: &str, body: &Value) -> Value {
    h.post(&format!("{}/reviews", path(r)), body.clone())
        .error_for_status()
        .unwrap()
        .json()
        .unwrap()
}
pub(super) fn activate_initial(h: &Host, r: &str, name: &str) {
    h.post(
        "/api/profiles/active",
        json!({"room":r,"name":name,"version":0}),
    )
    .error_for_status()
    .unwrap();
}

fn remember(kind: &str, label: &str, quote: &str) -> Value {
    json!({"choice":"silence","learn":[{"kind":kind,"label":label,"detail":quote,"quote":quote}]})
}

#[test]
fn bridge_chat_keeps_the_transcript_but_sends_only_the_requested_persons_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let created: Value = host
        .post(
            "/api/rooms",
            json!({"platform":"bridge","account":"north","conversation":"chart-club"}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let room = created["id"].as_str().unwrap();
    let blue = "我答应周末带蓝色星图";
    let red = "我答应周末带红色星图";
    let green = "我答应周末带绿色星图";
    let read = |person: &str| json!({"choice":"memory","operation":"memory.search","arguments":{"kind":"semantic","person":person,"query":"星图"}});
    let reply = |text: &str| json!({"choice":"reply","text":text});
    let endpoint = Endpoint::scripted(
        "chart-fixture",
        vec![],
        vec![
            json!({"choice":"silence","learn":[{"kind":"person","label":"拍月亮","detail":"我喜欢拍月亮","quote":"我喜欢拍月亮",
            "claim":{"predicate":"preference","positive":true,"value":"拍月亮"}}]}),
            remember("memory", "蓝色星图", blue),
            remember("memory", "红色星图", red),
            read("self"),
            // A tool continuation cannot turn a question into a new promise.
            json!({"choice":"reply","text":"蓝色星图","learn":[{"kind":"memory","label":"答应过什么","detail":"我答应过什么","quote":"我答应过什么"}]}),
            read("self"),
            reply("红色星图"),
            read("self"),
            reply("没有相关记录。"),
            remember("memory", "绿色星图", green),
            read("quote"),
            reply("绿色星图"),
            reply("有同名成员，请说明指哪一位。"),
            reply("没有相关记录。"),
            reply("天气很好。"),
        ],
    );
    endpoint.install(&host, "chart-fixture");
    activate_initial(&host, room, "chart-fixture");
    let send = |id: &str,
                speaker: &str,
                display: &str,
                text: &str,
                quote: Option<&Value>,
                calls: usize| {
        let before = endpoint.count();
        let mut body = json!({"room":room,"id":id,"speaker":speaker,"display":display,"text":text,"addressed":true});
        if let Some(event) = quote {
            body["reply_to"] = json!({"event":event,"from_subject":false});
        }
        let response = host.bridge("/gateway/messages", body);
        assert_eq!(endpoint.count(), before + calls);
        let input = endpoint.last_chat_context();
        assert_eq!(input["question"]["speaker"], speaker);
        assert_eq!(input["question"]["text"], text);
        if response["action"].is_object() {
            let receipt = format!("delivered-{id}");
            let confirmed = host.bridge(
                "/gateway/receipts",
                json!({"room":room,"id":id,"receipt":receipt}),
            );
            assert_eq!(confirmed["status"]["delivered"], receipt);
        }
        response
    };
    send("profile", "001", "同名", "我喜欢拍月亮", None, 1);
    let blue_event = send("blue", "001", "同名", blue, None, 1);
    let red_event = send("red", "002", "同名", red, None, 1);
    let check = |wanted: Option<&str>| {
        let input = endpoint.last_chat_context();
        let chat = &input["chat"];
        assert_eq!(chat["tool_result"]["operation"], "memory.search");
        assert!(input.get("knowledge").is_none());
        let rows = chat["recollections"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if let Some(label) = wanted {
            assert_eq!(chat["tool_result"]["status"], "ok");
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(rows[0]["kind"], "semantic");
            assert!(rows[0]["summary"].as_str().unwrap().contains(label));
        } else {
            assert_eq!(chat["tool_result"]["status"], "empty");
            assert!(rows.is_empty());
        }
        for label in ["蓝色星图", "红色星图", "绿色星图", "拍月亮"] {
            if Some(label) != wanted {
                assert!(!chat["recollections"].to_string().contains(label));
            }
        }
    };
    for (id, speaker, display, wanted) in [
        ("self-blue", "001", "同名", Some("蓝色星图")),
        ("self-red", "002", "同名", Some("红色星图")),
        ("no-promise", "003", "小岚", None),
    ] {
        let before = endpoint.count();
        let response = send(id, speaker, display, "你记得我答应过什么？", None, 2);
        let input: Value = serde_json::from_str(
            endpoint.request(before)["messages"][1]["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let history = input["chat"]["history"].as_array().unwrap();
        for (author, source, event) in [
            ("001", blue, &blue_event["event"]),
            ("002", red, &red_event["event"]),
        ] {
            assert!(history.iter().any(|line| line["event"] == *event
                && line["speaker"] == author
                && line["display"] == "同名"
                && line["text"] == source));
        }
        assert_eq!(
            response["action"]["text"],
            wanted.unwrap_or("没有相关记录。")
        );
        check(wanted);
    }
    let source = send("green", "003", "小岚", green, None, 1);
    let named = send(
        "named",
        "001",
        "同名",
        "小岚答应过什么？",
        Some(&source["event"]),
        2,
    );
    assert_eq!(named["action"]["text"], "绿色星图");
    check(Some("绿色星图"));
    for (id, question, answer) in [
        (
            "ambiguous",
            "同名答应过什么？",
            "有同名成员，请说明指哪一位。",
        ),
        ("unknown", "小雨答应过什么？", "没有相关记录。"),
        ("ordinary", "今晚天气真好。", "天气很好。"),
    ] {
        let response = send(id, "003", "小岚", question, None, 1);
        assert_eq!(response["action"]["text"], answer);
        assert!(
            endpoint.last_chat_context()["chat"]
                .get("tool_result")
                .is_none()
        );
    }
    let catalog = host.catalog(room);
    assert_eq!(
        catalog.iter().filter(|row| row["kind"] == "memory").count(),
        3
    );
    assert!(!catalog.iter().any(|row| row["label"] == "答应过什么"));
}

#[test]
fn operator_previews_runs_switches_and_restores_the_model_without_rewinding_chat() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let text = "moonstep means a night walk.";
    let a = Endpoint::scripted(
        "one",
        vec![],
        vec![
            remember("jargon", "moonstep", text),
            json!({"choice":"silence"}),
            remember(
                "memory",
                "private notebook",
                "I will bring the private notebook.",
            ),
        ],
    );
    let b = Endpoint::new("two");
    a.install(&h, "one");
    b.install_protocol(&h, "two", "gemini");
    activate_initial(&h, room, "one");
    h.send(room, "origin", text, None);
    h.send(
        room,
        "unrelated",
        "This is an unrelated local conversation.",
        None,
    );
    let other = h
        .post(
            "/api/rooms",
            json!({"conversation":"private-room","direct":true}),
        )
        .json::<Value>()
        .unwrap();
    h.send(
        other["id"].as_str().unwrap(),
        "private",
        "I will bring the private notebook.",
        None,
    );
    let private_id = other["id"].as_str().unwrap();
    assert_eq!(details(&h, private_id)["binding"]["target"]["name"], "one");
    assert_eq!(
        h.post(
            "/api/profiles/active",
            json!({"room":private_id,"name":"two","version":1})
        )
        .status(),
        409
    );
    let setup_calls = a.count();
    assert_eq!(setup_calls, 3);
    let req = request(&h, room, "two");
    assert_eq!(req["objects"].as_array().unwrap().len(), 1);
    let pre = prepare(&h, room, &req);
    let base = format!("{}/reviews/{}", path(room), pre["id"].as_str().unwrap());
    assert_eq!(pre["remote_calls"], 8);
    assert_eq!(pre["life_id"], state["life"]);
    assert_eq!(a.count() + b.count(), setup_calls);
    assert_eq!(pre, prepare(&h, room, &req));
    assert_eq!(h.post(&format!("{base}/activate"), json!({})).status(), 409);
    assert_eq!(
        h.client
            .get(format!("{}{base}", h.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    let outsider = h.login(ADMIN);
    assert_eq!(
        h.client
            .get(format!("{}{base}", h.url))
            .header("cookie", outsider)
            .send()
            .unwrap()
            .status(),
        409
    );
    let other_login = h.login(ADMIN);
    // A pending review from a different conversation must expire on the same global switch.
    let second = request(&h, private_id, "two");
    let other_preview = h
        .client
        .post(format!("{}{}/reviews", h.url, path(private_id)))
        .header("cookie", &other_login)
        .header("x-aionema-request", "console")
        .json(&second)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    let view = h
        .post(&format!("{base}/run"), json!({}))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(view["ready"], true);
    h.post(&format!("{base}/run"), json!({}))
        .error_for_status()
        .unwrap();
    assert_eq!((a.count(), b.count()), (setup_calls + 4, 4));
    for (i, pair) in view["probes"].as_array().unwrap().iter().enumerate() {
        let left = &a.calls.lock().unwrap()[setup_calls + i];
        let right = &b.calls.lock().unwrap()[i];
        assert_eq!(left["max_tokens"], 256);
        assert_eq!(left["reasoning_effort"], "low");
        assert_eq!(right["generationConfig"]["maxOutputTokens"], 256);
        let wire = left["messages"][1]["content"].as_str().unwrap();
        assert_eq!(right["contents"][0]["parts"][0]["text"], wire);
        assert_eq!(serde_json::from_str::<Value>(wire).unwrap(), pair["input"]);
        assert!(
            wire.contains("night walk")
                && !wire.contains("private notebook")
                && !wire.contains("unrelated")
                && !wire.contains("operator/")
                && !wire.contains("synthetic-private-key")
        );
        assert_eq!(pair["reference"]["model"]["returned_model"], "one-revision");
        assert_eq!(pair["candidate"]["model"]["usage"]["total"], 16);
        assert!(
            pair["candidate"]["simulated_receipt"]["delivered"]
                .as_str()
                .unwrap()
                .starts_with("shadow/")
        );
    }
    assert_eq!(h.info()["profiles"]["global_model"], "one");
    h.send(room, "before", "hello", None);
    let changed = h
        .post(&format!("{base}/activate"), json!({}))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(changed["version"], 2);
    let elsewhere = details(&h, private_id);
    assert_eq!(elsewhere["binding"]["version"], 2);
    assert_eq!(elsewhere["binding"]["target"]["name"], "two");
    assert!(elsewhere["history"][0]["review"].is_null());
    assert_eq!(
        h.post(&format!("{base}/activate"), json!({}))
            .json::<Value>()
            .unwrap(),
        changed
    );
    assert_eq!(
        h.send(room, "after", "hello", None)["decision"]["reply"],
        "two live"
    );
    let other_run = h
        .client
        .post(format!(
            "{}{}/reviews/{}/run",
            h.url,
            path(private_id),
            other_preview["id"].as_str().unwrap()
        ))
        .header("cookie", &other_login)
        .header("x-aionema-request", "console")
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(other_run.status(), 409);
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(h.info()["profiles"]["global_model"], "two");
    assert_eq!(h.post(&format!("{base}/activate"), json!({})).status(), 409);
    let rollback = format!("{}/rollback", path(private_id));
    assert_eq!(h.post(&rollback, json!({"version":1})).status(), 409);
    let restored = h
        .post(&rollback, json!({"version":2}))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(restored["target"]["name"], "one");
    assert_eq!(restored["version"], 3);
    let actual = h.send(room, "again", "hello", None);
    assert_eq!(actual["decision"]["reply"], "one live");
    assert!(
        actual["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["text"] == "two live")
    );
    assert!(!actual["messages"].to_string().contains("two shadow"));
    let log = details(&h, room);
    assert_eq!(log["history"][0]["operation"], "rollback");
    assert_eq!(log["history"][1]["checkpoint"], pre["checkpoint"]);
    let audit = format!("{}/history/{}", path(room), pre["id"].as_str().unwrap());
    let saved = h
        .get(&audit)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(saved["probes"], view["probes"]);
    assert_eq!(
        h.get(&format!(
            "{}/history/{}",
            path(other["id"].as_str().unwrap()),
            pre["id"].as_str().unwrap()
        ))
        .status(),
        409
    );
    let restored_b = h
        .post(&rollback, json!({"version":3,"restore_version":2}))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(restored_b["target"]["name"], "two");
    assert_eq!(restored_b["version"], 4);
    let erased = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            room,
            &format!("chat/{room}/origin"),
            state["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(erased.status.success());
    assert_eq!(h.get(&audit).status(), 409);
    assert_eq!(details(&h, room)["history"][0]["version"], 4);
    assert_eq!(h.info()["life"], state["life"]);
    assert_eq!(details(&h, private_id)["binding"]["version"], 4);
    assert_eq!(h.info()["profiles"]["global_model"], "two");
    assert_eq!(h.info()["profiles"]["global_version"], 4);
}

#[test]
fn cancellation_and_configuration_changes_fence_shadow_calls() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    h.send(&room, "evidence", "moonstep means a night walk.", None);
    let a = Endpoint::new("left");
    let b = Endpoint::new("right");
    a.install(&h, "left");
    b.install(&h, "right");
    activate_initial(&h, &room, "left");
    let req = request(&h, &room, "right");
    let pre = prepare(&h, &room, &req);
    let base = format!("{}/reviews/{}", path(&room), pre["id"].as_str().unwrap());
    a.hold.store(true, Ordering::Release);
    let url = format!("{}{base}/run", h.url);
    let cookie = h.cookie.clone();
    let running = thread::spawn(move || {
        Client::new()
            .post(url)
            .header("cookie", cookie)
            .header("x-aionema-request", "console")
            .json(&json!({}))
            .send()
            .unwrap()
            .status()
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while a.count() == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(a.count(), 1);
    let cancelled = h
        .client
        .delete(format!("{}{base}", h.url))
        .header("cookie", &h.cookie)
        .header("x-aionema-request", "console")
        .send()
        .unwrap();
    assert_eq!(cancelled.status(), 204);
    a.hold.store(false, Ordering::Release);
    assert_eq!(running.join().unwrap(), 409);
    assert_eq!(b.count(), 0);
    let req = request(&h, &room, "right");
    let p = prepare(&h, &room, &req);
    b.install(&h, "right");
    assert_eq!(
        h.post(
            &format!("{}/reviews/{}/run", path(&room), p["id"].as_str().unwrap()),
            json!({})
        )
        .status(),
        409
    );
    assert_eq!(h.info()["profiles"]["global_model"], "left");
    a.install(&h, "left");
    let detached = details(&h, &room);
    assert!(detached["binding"]["target"].is_null());
    assert_eq!(detached["can_rollback"], false);
    let req = request(&h, &room, "right");
    let pre = prepare(&h, &room, &req);
    let base = format!("{}/reviews/{}", path(&room), pre["id"].as_str().unwrap());
    assert_eq!(pre["remote_calls"], 4);
    let checked = h
        .post(&format!("{base}/run"), json!({}))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(
        checked["probes"][0]["reference"]["model"]["provider"],
        "local"
    );
    assert_eq!(b.count(), 4);
    let life = h.info()["life"].as_str().unwrap().to_owned();
    let eid = format!("chat/{room}/evidence");
    let erased = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args(["erase-event", &room, &eid, &life])
        .output()
        .unwrap();
    assert!(erased.status.success());
    assert_eq!(h.get(&base).status(), 409);
    assert_eq!(h.post(&format!("{base}/activate"), json!({})).status(), 409);
}

#[test]
fn a_live_room_preserves_its_binding_and_later_detachment_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let a = Endpoint::new("existing");
    a.install(&h, "existing");
    activate_initial(&h, room, "existing");
    drop(h);
    let h = Host::start(dir.path());
    let saved = details(&h, room);
    assert_eq!(saved["binding"]["target"]["name"], "existing");
    assert_eq!(saved["history"][0]["operation"], "initial");
    assert_eq!(saved["history"].as_array().unwrap().len(), 1);
    assert_eq!(
        h.send(room, "a", "hello", None)["decision"]["reply"],
        "existing live"
    );
    h.post(
        "/api/profiles/active",
        json!({"room":room,"name":null,"version":1}),
    )
    .error_for_status()
    .unwrap();
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(h.info()["life"], state["life"]);
    assert_eq!(details(&h, room)["binding"]["version"], 2);
    assert!(h.info()["profiles"]["global_model"].is_null());
}

#[test]
fn uncertain_model_calls_are_not_submitted_again_and_foreign_items_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let other = h
        .post(
            "/api/rooms",
            json!({"conversation":"source-private","direct":true}),
        )
        .json::<Value>()
        .unwrap();
    let private = other["id"].as_str().unwrap();
    let a = Endpoint::scripted(
        "one",
        vec![],
        vec![remember(
            "memory",
            "private notebook",
            "I will bring the private notebook.",
        )],
    );
    let b = Endpoint::new("two");
    a.install(&h, "one");
    b.install(&h, "two");
    activate_initial(&h, room, "one");
    h.send(
        private,
        "private",
        "I will bring the private notebook.",
        None,
    );
    assert_eq!(a.count(), 1);
    let mut invalid = request(&h, room, "two");
    let items = details(&h, private)["evidence"].as_array().unwrap().clone();
    assert!(!items.is_empty());
    invalid["objects"] = json!([items[0]["pick"]]);
    assert_eq!(
        h.post(&format!("{}/reviews", path(room)), invalid).status(),
        409
    );
    let preview = prepare(&h, room, &request(&h, room, "two"));
    let api = format!("{}/reviews/{}", path(room), preview["id"].as_str().unwrap());
    a.fail.store(true, Ordering::Release);
    assert_eq!(h.post(&format!("{api}/run"), json!({})).status(), 502);
    a.fail.store(false, Ordering::Release);
    assert_eq!(h.post(&format!("{api}/run"), json!({})).status(), 409);
    assert_eq!(
        h.get(&api).json::<Value>().unwrap()["probes"][0]["uncertain"],
        true
    );
    assert_eq!(h.post(&format!("{api}/activate"), json!({})).status(), 409);
    assert_eq!((a.count(), b.count()), (2, 0));
    assert_eq!(h.info()["profiles"]["global_model"], "one");
    h.post("/api/logout", json!({})).error_for_status().unwrap();
    let fresh = h.login(ADMIN);
    assert_eq!(
        h.client
            .get(format!("{}{api}", h.url))
            .header("cookie", fresh)
            .send()
            .unwrap()
            .status(),
        409
    );
}

#[test]
fn live_rooms_use_the_external_planner_for_every_message_and_never_fall_back_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::with_env(dir.path(), &[("AIONEMA_LOCAL_SIMULATION", "0".into())]);
    assert_eq!(h.info()["local_simulation"], false);
    let room = h
        .post(
            "/api/rooms",
            json!({"platform":"bridge","account":"north","conversation":"field"}),
        )
        .json::<Value>()
        .unwrap();
    let id = room["id"].as_str().unwrap();
    let msg = |key: &str, text: &str, addressed: bool| json!({"room":id,"id":key,"speaker":"user-1","display":"Pat","text":text,"addressed":addressed});
    let unbound = msg("before", "I promised to bring a chart.", true);
    let before = h.bridge("/gateway/messages", unbound.clone());
    assert!(before["action"].is_null());
    assert!(h.catalog(id).is_empty());
    let transcript: Value = h.get(&format!("/api/rooms/{id}/messages")).json().unwrap();
    assert_eq!(transcript["messages"][0]["text"], unbound["text"]);
    assert_eq!(transcript["messages"].as_array().unwrap().len(), 1);
    let service = Endpoint::new("remote");
    service.install(&h, "planner");
    h.fixed_group_planning(1);
    activate_initial(&h, id, "planner");
    let path = format!("/api/rooms/{id}/personality");
    let settings = h.get(&path).json::<Value>().unwrap();
    assert_eq!(settings["enabled"], false);
    assert_eq!(settings["available"], false);
    assert_eq!(settings["model"], "planner");
    assert_eq!(settings["model_version"], 1);
    let body = json!({"life":settings["life"],"version":0,"model_version":1,"enabled":true});
    assert_eq!(h.post(&path, body.clone()).status(), 400);
    let mut stale = body.clone();
    stale["model_version"] = json!(0);
    assert_eq!(h.post(&path, stale).status(), 409);
    assert!(h.bridge("/gateway/messages", unbound)["action"].is_null());
    assert_eq!(service.count(), 0);
    for (n, line) in ["The sky is clear.", "It is windy now.", "Hello"]
        .iter()
        .enumerate()
    {
        let request = msg(&format!("plain-{n}"), line, false);
        let reply = h.bridge("/gateway/messages", request.clone());
        assert_eq!(reply["action"]["text"], "remote live");
        assert_eq!(service.count(), n + 1);
        assert!(service.last_chat_context().get("personality").is_none());
        assert!(h.bridge("/gateway/messages", request)["action"].is_null());
        assert_eq!(service.count(), n + 1);
    }
    service.fail.store(true, Ordering::Release);
    let failure = msg("offline", "Hello", true);
    let resp = h
        .client
        .post(format!("{}/gateway/messages", h.url))
        .bearer_auth(BRIDGE)
        .json(&failure)
        .send()
        .unwrap();
    assert_eq!(resp.status(), 502);
    assert_eq!(service.count(), 4);
    service.fail.store(false, Ordering::Release);
    assert!(h.bridge("/gateway/messages", failure)["action"].is_null());
    assert_eq!(service.count(), 4);
    assert_eq!(
        h.bridge("/gateway/messages", msg("new", "Good night", false))["action"]["text"],
        "remote live"
    );
    assert_eq!(service.count(), 5);
    // Administrative controls must never be forwarded to the language model.
    let _ = h.bridge(
        "/gateway/messages",
        msg("control", "/knowledge room", false),
    );
    assert_eq!(service.count(), 5);
}

#[test]
fn only_changes_to_the_compared_generation_settings_expire_a_review() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let endpoint = Endpoint::new("candidate");
    endpoint.install(&host, "candidate");
    let body = request(&host, room, "candidate");
    let preview = prepare(&host, room, &body);
    let review = format!("{}/reviews/{}", path(room), preview["id"].as_str().unwrap());
    let set = |task: &str, version: i64| {
        host.post(
            "/api/model-tuning",
            json!({
                "version":version,"task":task,"life":info["life"],"values":{"temperature":0.8}
            }),
        )
        .error_for_status()
        .unwrap();
    };
    set("vision", 0);
    assert_eq!(host.get(&review).status(), 200);
    set("chat", 1);
    assert!(
        host.post(&format!("{review}/run"), json!({}))
            .status()
            .is_client_error()
    );
    assert_eq!(endpoint.count(), 0);
    assert!(details(&host, room)["pending"].is_null());
}
