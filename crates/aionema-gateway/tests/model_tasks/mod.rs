//! Life-scoped assignments through the console and a synthetic loopback provider.
use super::*;
use std::sync::mpsc;
use std::thread;

const LIST: &str = "/api/model-tasks";
const PROBE: &str = "/api/model-tasks/probe";
const BIND: &str = "/api/model-tasks/bind";
const TUNING: &str = "/api/model-tuning";
const SECRET: &str = "synthetic-task-credential";

fn state(response: Response) -> Value {
    let view: Value = response.error_for_status().unwrap().json().unwrap();
    assert!(!view.to_string().contains(SECRET));
    view
}

fn install(h: &Host, socket: &TcpListener) -> Value {
    let base = format!("http://{}/v1", socket.local_addr().unwrap());
    h.post("/api/profiles", json!({"name":"fixture","key":SECRET,
        "config":{"provider":"openai_compatible","model":"sample","base_url":base,"timeout_seconds":5}
    })).error_for_status().unwrap();
    state(h.get(LIST))
}

fn item<'a>(view: &'a Value, task: &str) -> &'a Value {
    view["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["task"] == task)
        .unwrap()
}

fn probe_request(view: &Value, task: &str) -> Value {
    json!({"life":view["life"],"task":task,"version":item(view,task)["version"],
           "name":"fixture","generation":view["profiles"][0]["generation"]})
}

fn bind_request(view: &Value, task: &str) -> Value {
    let row = item(view, task);
    json!({"life":view["life"],"task":task,"version":row["version"],"probe_id":row["last"]["id"]})
}

fn reply(socket: &TcpListener, answer: impl FnOnce(Value) -> Value) {
    let (mut stream, _) = socket.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut length = 0;
    let mut authenticated = false;
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some((header, value)) = line.split_once(':') {
            if header.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
            if header.eq_ignore_ascii_case("authorization") {
                authenticated = value.trim() == format!("Bearer {SECRET}");
            }
        }
    }
    assert!(authenticated);
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).unwrap();
    let body: Value = serde_json::from_slice(&payload).unwrap();
    assert!(!body.to_string().contains("private fixture"));
    let result = answer(body).to_string();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{result}", result.len()).unwrap();
}

fn settings(view: &Value, target: &str, values: Value) -> Value {
    let mut update = json!({"life":view["life"],"version":view["version"],"values":values});
    if target == "fixture" {
        update["name"] = json!(target);
        update["generation"] = view["profiles"][0]["generation"].clone();
    } else {
        update["task"] = json!(target);
    }
    update
}

#[test]
fn tuning_merges_each_field_without_changing_the_live_binding_or_inflight_chat() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", socket.local_addr().unwrap());
    state(h.post(
        "/api/profiles",
        json!({
            "name":"fixture","key":SECRET,
            "config":{"provider":"openai_compatible","model":"test","base_url":base,
                "temperature":0.3,"reasoning":{"effort":"low"}}
        }),
    ));
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    bindings::activate_initial(&h, &room, "fixture");
    let old = state(h.get(TUNING));
    assert_eq!(
        old["profiles"][0]["overrides"],
        json!({"temperature":0.3,"reasoning_effort":"low"})
    );
    assert_eq!(
        old["profiles"][0]["effective"]["chat"]["max_output_tokens"],
        1024
    );
    let update = settings(
        &old,
        "chat",
        json!({"temperature":0.9,"top_p":0.77,"reasoning_effort":"high","max_output_tokens":4096}),
    );
    let tuned = state(h.post(TUNING, update.clone()));
    assert_eq!(h.post(TUNING, update).status(), 409);
    assert_eq!(
        tuned["profiles"][0]["effective"]["chat"]["temperature"],
        0.3
    );
    assert_eq!(
        tuned["profiles"][0]["effective"]["image_embedding"],
        json!({"timeout_seconds":60})
    );
    let (arrived, wait) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let model = socket.try_clone().unwrap();
    let worker = thread::spawn(move || {
        let answer = json!({"choice":"reply","text":"OK"}).to_string();
        let chat = json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":answer}}]});
        reply(&model, |b| {
            assert_eq!(b["temperature"], 0.3);
            assert_eq!(b["top_p"], 0.77);
            assert_eq!(b["reasoning_effort"], "low");
            assert_eq!(b["max_tokens"], 4096);
            arrived.send(()).unwrap();
            paused.recv_timeout(Duration::from_secs(5)).unwrap();
            chat.clone()
        });
        reply(&model, |b| {
            assert_eq!(b["temperature"], 0.9);
            assert_eq!(b["reasoning_effort"], "high");
            chat
        });
        reply(&model, |b| {
            assert_eq!(b["temperature"], 0.5);
            assert_eq!(b["max_tokens"], 2048);
            assert!(b.get("reasoning_effort").is_none());
            json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":json!({"description":"Red circle","ocr":"","category":"illustration","tags":[],"uncertain":[]}).to_string()}}]})
        });
        reply(&model, |b| {
            assert_eq!(b.as_object().unwrap().len(), 3);
            assert_eq!(b["encoding_format"], "float");
            json!({"data":[{"embedding":[1,2]}]})
        });
    });
    let cleared = thread::scope(|s| {
        let pending = s.spawn(|| h.send(&room, "first", "hello", None));
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let cleared = state(h.post(TUNING, settings(&tuned, "fixture", json!({}))));
        resume.send(()).unwrap();
        assert_eq!(pending.join().unwrap()["decision"]["reply"], "OK");
        cleared
    });
    assert_eq!(
        h.send(&room, "second", "again", None)["decision"]["reply"],
        "OK"
    );
    let active = h.info()["profiles"].clone();
    assert_eq!(active["global_model"], "fixture");
    assert_eq!(active["global_version"], 1);
    let vision = json!({"temperature":0.5,"max_output_tokens":2048});
    let mut tuning = state(h.post(TUNING, settings(&cleared, "vision", vision.clone())));
    let mut view = state(h.get(LIST));
    for task in ["vision", "text_embedding"] {
        view = state(h.post(PROBE, probe_request(&view, task)));
        view = state(h.post(BIND, bind_request(&view, task)));
        assert_eq!(item(&view, task)["binding"]["valid"], true);
    }
    worker.join().unwrap();
    tuning = state(h.post(TUNING, settings(&tuning, "chat", json!({}))));
    assert_eq!(state(h.get(LIST)), view);
    tuning = state(h.post(TUNING, settings(&tuning, "vision", json!({}))));
    tuning = state(h.post(TUNING, settings(&tuning, "vision", vision)));
    let changed = state(h.get(LIST));
    assert_eq!(item(&changed, "vision")["binding"]["valid"], false);
    assert_eq!(
        item(&changed, "text_embedding"),
        item(&view, "text_embedding")
    );
    tuning = state(h.post(
        TUNING,
        settings(&tuning, "text_embedding", json!({"timeout_seconds":12})),
    ));
    assert_eq!(
        item(&state(h.get(LIST)), "text_embedding")["binding"]["valid"],
        false
    );
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(state(h.get(TUNING)), tuning);
    assert_eq!(tuning["profiles"][0]["overrides"], json!({}));
    let previous = settings(&tuning, "fixture", json!({"temperature":1}));
    install(&h, &socket);
    assert_eq!(h.post(TUNING, previous).status(), 409);
    assert_eq!(
        state(h.get(TUNING))["profiles"][0]["overrides"],
        json!({"timeout_seconds":5})
    );
}

#[test]
fn tuning_rejects_bad_fields_foreign_lives_and_inactive_writes() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    state(h.post(
        "/api/profiles",
        json!({
            "name":"fixture","key":SECRET,
            "config":{"provider":"openai","model":"gpt-4o","base_url":"http://127.0.0.1:1/v1"}
        }),
    ));
    let original = state(h.get(TUNING));
    assert_eq!(original["profiles"][0]["reasoning_efforts"], json!([]));
    assert!(original["profiles"][0]["effective"]["image_embedding"].is_null());
    for (task, values) in [
        ("chat", json!({"temperature":2.1})),
        ("chat", json!({"top_p":-0.01})),
        ("vision", json!({"max_output_tokens":131073})),
        ("chat", json!({"timeout_seconds":0})),
        ("chat", json!({"reasoning_effort":"bad value"})),
        ("image_embedding", json!({"temperature":0})),
        ("text_embedding", json!({"timeout_seconds":601})),
        ("chat", json!({"api_key_env":SECRET})),
        ("fixture", json!({"reasoning_effort":"high"})),
    ] {
        let r = h.post(TUNING, settings(&original, task, values));
        assert_eq!(r.status(), 400);
        assert!(!r.text().unwrap().contains(SECRET));
    }
    let mut other = settings(&original, "chat", json!({}));
    other["life"] = json!(uuid::Uuid::new_v4());
    assert_eq!(h.post(TUNING, other).status(), 409);
    assert_eq!(state(h.get(TUNING)), original);
    let updated = state(h.post(
        TUNING,
        settings(&original, "chat", json!({"reasoning_effort":"high"})),
    ));
    assert_eq!(updated["defaults"]["chat"]["reasoning_effort"], "high");
    assert!(
        updated["profiles"][0]["effective"]["chat"]
            .get("reasoning_effort")
            .is_none()
    );
    h.post("/api/lifecycle", json!({"active":false}))
        .error_for_status()
        .unwrap();
    assert!(
        h.post(TUNING, settings(&updated, "chat", json!({})))
            .status()
            .is_client_error()
    );
}

#[test]
fn all_three_tasks_survive_restart_and_require_a_fresh_probe_after_profile_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let before = h.info();
    h.send(
        before["rooms"][0]["id"].as_str().unwrap(),
        "first",
        "private fixture",
        None,
    );
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let model = socket.try_clone().unwrap();
    let worker = thread::spawn(move || {
        reply(&model, |body| {
            assert!(body["messages"][1]["content"][1]["image_url"]["url"].is_string());
            json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":json!({"description":"Red circle","ocr":"","category":"illustration","tags":[],"uncertain":[]}).to_string()}}],
                "usage":{"prompt_tokens":32,"completion_tokens":2,"total_tokens":34}})
        });
        reply(&model, |body| {
            assert_eq!(body["input"], "A red circle on a blue square.");
            json!({"data":[{"embedding":[1,2,3]}]})
        });
        reply(&model, |body| {
            assert!(body["messages"][0]["content"][0]["image_url"]["url"].is_string());
            json!({"data":[{"embedding":[1,2]}]})
        });
        reply(
            &model,
            |_| json!({"data":[{"embedding":[0,0]}],"debug":SECRET}),
        );
    });
    let mut view = install(&h, &socket);
    assert_eq!(view["life"], before["life"]);
    assert_eq!(view["items"].as_array().unwrap().len(), 3);
    for task in ["vision", "text_embedding", "image_embedding"] {
        let request = probe_request(&view, task);
        assert_eq!(request["version"], 0);
        view = state(h.post(PROBE, request.clone()));
        assert_eq!(h.post(PROBE, request).status(), 409);
        assert!(item(&view, task)["binding"].is_null());
        view = state(h.post(BIND, bind_request(&view, task)));
        assert_eq!(item(&view, task)["binding"]["valid"], true);
    }
    let vision = &item(&view, "vision")["binding"]["probe"];
    assert_eq!(vision["preview"], "Red circle");
    assert_eq!(vision["usage"]["total"], 34);
    assert_eq!(
        item(&view, "text_embedding")["binding"]["probe"]["dimensions"],
        3
    );
    assert_eq!(
        item(&view, "image_embedding")["binding"]["probe"]["dimensions"],
        2
    );
    let prior = item(&view, "text_embedding").clone();
    view = state(h.post(PROBE, probe_request(&view, "text_embedding")));
    worker.join().unwrap();
    let failed = item(&view, "text_embedding");
    assert!(failed["last"]["error"].is_string());
    assert_eq!(failed["binding"], prior["binding"]);
    let mut retry = bind_request(&view, "text_embedding");
    assert_eq!(h.post(BIND, retry.clone()).status(), 409);
    retry["probe_id"] = prior["last"]["id"].clone();
    assert_eq!(h.post(BIND, retry).status(), 409);
    assert_eq!(
        h.info()["profiles"]["global_version"],
        before["profiles"]["global_version"]
    );
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(state(h.get(LIST)), view);
    let rotated = install(&h, &socket);
    for row in rotated["items"].as_array().unwrap() {
        assert_eq!(row["binding"]["valid"], false);
    }
    let mut clear = bind_request(&rotated, "vision");
    assert_eq!(h.post(BIND, clear.clone()).status(), 409);
    clear.as_object_mut().unwrap().remove("probe_id");
    assert!(h.post(BIND, clear.clone()).status().is_client_error());
    clear["probe_id"] = Value::Null;
    let cleared = state(h.post(BIND, clear));
    assert!(item(&cleared, "vision")["binding"].is_null());
    assert_eq!(
        item(&cleared, "image_embedding"),
        item(&rotated, "image_embedding")
    );
}

#[test]
fn probe_releases_settings_and_rechecks_life_and_generation_before_saving() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let view = install(&h, &socket);
    let request = probe_request(&view, "text_embedding");
    let mut other = request.clone();
    other["life"] = json!(uuid::Uuid::new_v4());
    assert_eq!(h.post(PROBE, other).status(), 409);
    let (arrived, wait) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let model = socket.try_clone().unwrap();
    let worker = thread::spawn(move || {
        reply(&model, |_| {
            arrived.send(()).unwrap();
            paused.recv_timeout(Duration::from_secs(4)).unwrap();
            json!({"data":[{"embedding":[1,2]}]})
        })
    });
    thread::scope(|s| {
        let pending = s.spawn(|| h.post(PROBE, request.clone()));
        wait.recv_timeout(Duration::from_secs(4)).unwrap();
        let busy = state(h.get(LIST));
        assert_eq!(item(&busy, "text_embedding")["version"], 1);
        assert_eq!(h.post(PROBE, request.clone()).status(), 409);
        let rotated = install(&h, &socket);
        resume.send(()).unwrap();
        assert_eq!(pending.join().unwrap().status(), 409);
        assert_eq!(state(h.get(LIST)), rotated);
    });
    worker.join().unwrap();
    h.post("/api/lifecycle", json!({"active":false}))
        .error_for_status()
        .unwrap();
    assert!(h.post(PROBE, request).status().is_client_error());
}
