//! Life-scoped assignments through the console and a synthetic loopback provider.
use super::*;
use std::sync::mpsc;
use std::thread;

const LIST: &str = "/api/model-tasks";
const PROBE: &str = "/api/model-tasks/probe";
const BIND: &str = "/api/model-tasks/bind";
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
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some((header, value)) = line.split_once(':') {
            if header.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).unwrap();
    let body: Value = serde_json::from_slice(&payload).unwrap();
    assert!(!body.to_string().contains("private fixture"));
    let result = answer(body).to_string();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{result}", result.len()).unwrap();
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
            json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"Red circle"}}],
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
