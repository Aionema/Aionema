//! Synthetic image evidence through the console, with three loopback profiles.
use super::*;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, Uri},
    routing::post,
};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

const POLICY: &str = "/api/visual-memory";
const SECRET: &str = "synthetic-visual-key";
const QUERY: &str = "Which rendezvous venue?";

#[derive(Default)]
struct Calls {
    contexts: Vec<Value>,
    images: usize,
    texts: Vec<String>,
    pause: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
}

type Log = Arc<Mutex<Calls>>;

async fn respond(
    State(log): State<Log>,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    assert_eq!(headers["authorization"], format!("Bearer {SECRET}"));
    let mut calls = log.lock().unwrap();
    let model = body["model"].as_str().unwrap();
    if model == "vectors" {
        assert_eq!(uri.path(), "/v1/embeddings");
        let input = body["input"].as_str().unwrap();
        assert!(!input.contains(PNG));
        calls.texts.push(input.to_owned());
        // Only this paraphrase matches the first picture in vector space.
        let vector = if input == QUERY || input.contains("NORTH-417") {
            [1, 0]
        } else {
            [0, 1]
        };
        return Json(json!({"model":"vectors-r1","data":[{"index":0,"embedding":vector}]}));
    }
    assert_eq!(uri.path(), "/v1/chat/completions");
    let input = &body["messages"][1]["content"];
    let answer = match model {
        "vision" | "alternate" => {
            let url = input[1]["image_url"]["url"].as_str().unwrap();
            let image = url.strip_prefix("data:image/png;base64,").unwrap();
            calls.images += 1;
            let ocr = if image == PNG {
                if let Some((started, wait)) = calls.pause.take() {
                    started.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                // The same bytes must be observed independently in another room.
                if calls.images == 1 {
                    "NORTH-417"
                } else {
                    "EAST-612"
                }
            } else {
                "sample"
            };
            json!({"description":"A timetable","ocr":ocr,"category":"screenshot",
                   "tags":["sign"],"uncertain":["small print"]})
        }
        "planner" => {
            assert!(!body.to_string().contains(PNG));
            let context: Value = serde_json::from_str(input.as_str().unwrap()).unwrap();
            let answer = context["chat"]["pictures"][0]["picture"]["ocr"]
                .as_str()
                .unwrap_or("No visual evidence");
            let choice = json!({"choice":"reply","text":answer});
            calls.contexts.push(context);
            choice
        }
        _ => panic!("unexpected profile"),
    };
    Json(
        json!({"model":format!("{model}-r1"),"choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":answer.to_string()}}]}),
    )
}

struct Models {
    calls: Log,
    base: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Models {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.worker.take().unwrap().join().unwrap();
    }
}

impl Models {
    fn install(h: &Host, room: &str) -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", socket.local_addr().unwrap());
        let calls = Log::default();
        let api = Router::new()
            .route("/v1/chat/completions", post(respond))
            .route("/v1/embeddings", post(respond))
            .with_state(calls.clone());
        let (stop, rx) = tokio::sync::oneshot::channel();
        let worker = thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let listener = tokio::net::TcpListener::from_std(socket).unwrap();
                    axum::serve(listener, api)
                        .with_graceful_shutdown(async {
                            let _ = rx.await;
                        })
                        .await
                        .unwrap();
                });
        });
        let models = Self {
            calls,
            base,
            stop: Some(stop),
            worker: Some(worker),
        };
        for name in ["planner", "vision", "vectors"] {
            models.register(h, name, name);
        }
        bindings::activate_initial(h, room, "planner");
        Self::bind(h, "vision", "vision");
        Self::bind(h, "text_embedding", "vectors");
        let probes = std::mem::take(&mut *models.calls.lock().unwrap());
        assert_eq!(probes.images, 1);
        assert_eq!(probes.texts, ["A red circle on a blue square."]);
        models
    }

    fn register(&self, h: &Host, name: &str, model: &str) {
        state(h.post("/api/profiles", json!({
            "name":name, "key":SECRET,
            "config":{"provider":"openai_compatible","model":model,"base_url":self.base,"timeout_seconds":4}
        })));
    }

    fn bind(h: &Host, task: &str, name: &str) {
        let view = state(h.get("/api/model-tasks"));
        let profile = view["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap();
        let row = |view: &Value| {
            view["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["task"] == task)
                .unwrap()
                .clone()
        };
        let tested = state(h.post("/api/model-tasks/probe",json!({
                "life":view["life"],"task":task,"name":name,"generation":profile["generation"],"version":row(&view)["version"]
            })));
        let item = row(&tested);
        let applied = state(h.post("/api/model-tasks/bind",json!({
                "life":view["life"],"task":task,"version":item["version"],"probe_id":item["last"]["id"]
            })));
        assert_eq!(row(&applied)["binding"]["valid"], true);
    }

    fn last_chat(&self) -> Value {
        self.calls.lock().unwrap().contexts.last().unwrap()["chat"].clone()
    }

    fn counts(&self) -> (usize, usize, usize) {
        let calls = self.calls.lock().unwrap();
        (calls.contexts.len(), calls.images, calls.texts.len())
    }
}

fn state(response: Response) -> Value {
    let data: Value = response.error_for_status().unwrap().json().unwrap();
    assert!(!data.to_string().contains(SECRET));
    data
}

fn change(view: &Value, enabled: bool) -> Value {
    json!({"life":view["life"],"version":view["version"],"token":view["token"],
           "enabled":enabled,"semantic":enabled,"allow_direct":false,"daily_limit":100,"confirm":true})
}

fn room(h: &Host, name: &str, direct: bool) -> String {
    state(h.post("/api/rooms", json!({"conversation":name,"direct":direct})))["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn pictures(h: &Host, room: &str, query: &str) -> Value {
    state(h.get(&format!("/api/rooms/{room}/pictures?{query}")))["items"].clone()
}

#[test]
fn current_image_then_semantic_recall_beyond_history_keep_the_same_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    let policy = state(h.get(POLICY));
    assert_eq!(policy["enabled"], false);
    assert_eq!(policy["vision"], "vision");
    assert_eq!(policy["embedding"], "vectors");
    assert_eq!(policy["planner"], "planner");
    h.send(&group, "old", "Before consent", Some(PNG));
    assert_eq!(models.counts(), (1, 0, 0));
    assert!(models.last_chat().get("pictures").is_none());
    let update = change(&policy, true);
    let enabled = state(h.post(POLICY, update.clone()));
    assert_eq!(enabled["enabled"], true);
    assert_eq!(h.post(POLICY, update).status(), 409);
    h.send(&group, "old", "Before consent", Some(PNG));
    assert_eq!(models.counts(), (1, 0, 0));
    assert_eq!(pictures(&h, &group, ""), json!([]));

    let first = h.send(&group, "board", "Posted schedule", Some(PNG));
    assert_eq!(first["decision"]["reply"], "NORTH-417");
    let original = format!("chat/{group}/board");
    let rows = pictures(&h, &group, "q=north");
    assert_eq!(rows[0]["event"], original);
    assert_eq!(rows[0]["caption"], "Posted schedule");
    assert_eq!(rows[0]["picture"]["ocr"], "NORTH-417");
    assert_eq!(models.last_chat()["pictures"], rows);
    assert_eq!(pictures(&h, &group, &format!("event={original}")), rows);
    let stats = state(h.get(POLICY));
    assert_eq!(stats["stats"]["pictures"], 1);
    assert_eq!(stats["stats"]["indexed"], 1);
    assert_eq!(stats["stats"]["failed"], 0);
    assert_eq!(models.counts(), (2, 1, 1));
    h.send(&group, "board", "Posted schedule", Some(PNG));
    assert_eq!(models.counts(), (2, 1, 1));

    for i in 0..13 {
        h.send(&group, &format!("filler{i}"), &format!("Zzz{i}"), None);
    }
    assert!(models.last_chat().get("pictures").is_none());
    let before = models.counts();
    assert_eq!(pictures(&h, &group, "q=rendezvous"), json!([]));
    assert_eq!(models.counts(), before);
    let recalled = h.send(&group, "recall", QUERY, None);
    assert_eq!(recalled["decision"]["reply"], "NORTH-417");
    assert!(
        models
            .calls
            .lock()
            .unwrap()
            .texts
            .iter()
            .any(|text| text == QUERY)
    );
    let chat = models.last_chat();
    let history = chat["history"].as_array().unwrap();
    assert_eq!(history.len(), 12);
    assert!(history.iter().all(|line| line["event"] != original));
    assert_eq!(chat["pictures"], rows);
    let sources = state(h.get(&format!(
        "/api/rooms/{group}/reply-sources?event=chat/{group}/recall"
    )));
    assert!(
        sources["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"] == original && r["text"] == "Posted schedule")
    );
}

#[test]
fn only_the_owner_can_grant_and_each_room_keeps_its_own_picture_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    let first = room(&h, "first", false);
    let models = Models::install(&h, &first);
    let grant = change(&state(h.get(POLICY)), true);
    let issued = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args(["admin", "add", "reviewer"])
        .output()
        .unwrap();
    assert!(issued.status.success());
    let owner = h.cookie.clone();
    h.cookie = h.login(
        std::str::from_utf8(&issued.stdout)
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap(),
    );
    assert_eq!(h.get(POLICY).status(), 403);
    assert_eq!(h.post(POLICY, grant.clone()).status(), 403);
    h.cookie = owner;
    let mut unconfirmed = grant.clone();
    unconfirmed["confirm"] = json!(false);
    assert_eq!(h.post(POLICY, unconfirmed).status(), 403);
    let enabled = state(h.post(POLICY, grant));
    let second = room(&h, "second", false);
    let direct = room(&h, "private", true);
    h.send(&direct, "private", "Private caption", Some(PNG));
    h.send(&first, "confidential", "Keep this private", Some(PNG));
    assert_eq!(models.counts().1, 0);
    assert_eq!(models.counts().2, 0);
    assert_eq!(pictures(&h, &direct, ""), json!([]));

    h.send(&first, "photo", "First caption", Some(PNG));
    h.send(&second, "photo", "Second caption", Some(PNG));
    assert_eq!(models.counts().1, 2);
    let a = pictures(&h, &first, "");
    let b = pictures(&h, &second, "");
    assert_eq!(a[0]["digest"], b[0]["digest"]);
    assert_eq!(a[0]["picture"]["ocr"], "NORTH-417");
    assert_eq!(b[0]["picture"]["ocr"], "EAST-612");
    assert_eq!(models.last_chat()["pictures"], b);
    assert!(!models.last_chat().to_string().contains("First caption"));
    let id = a[0]["event"].as_str().unwrap();
    assert_eq!(pictures(&h, &second, &format!("event={id}")), json!([]));
    h.send(&first, "hold", &format!("/knowledge hold {id}"), None);
    assert_eq!(pictures(&h, &first, ""), json!([]));
    assert_eq!(pictures(&h, &second, ""), b);
    h.send(&first, "ask", QUERY, None);
    assert!(models.last_chat().get("pictures").is_none());

    assert!(
        !models.last_chat()["history"]
            .to_string()
            .contains("NORTH-417")
    );
    let revoked = state(h.post(POLICY, change(&enabled, false)));
    assert_eq!(revoked["enabled"], false);
    assert_eq!(pictures(&h, &second, ""), json!([]));
    let (_, vision, embedding) = models.counts();
    h.send(&second, "after", "After revocation", Some(PNG));
    assert_eq!(models.counts().1, vision);
    assert_eq!(models.counts().2, embedding);
    assert!(models.last_chat().get("pictures").is_none());
    state(h.post(POLICY, change(&revoked, true)));
    assert_eq!(pictures(&h, &second, ""), json!([]));
}

#[test]
fn lowering_the_limit_preserves_the_index_and_local_recall_without_resetting_usage() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
    h.send(&group, "board", "Schedule", Some(PNG));
    let initial = state(h.get(POLICY));
    let rows = pictures(&h, &group, "q=north");
    assert_eq!(initial["stats"]["today"], 2);
    assert_eq!(initial["stats"]["indexed"], 1);
    let mut lower = change(&initial, true);
    lower["daily_limit"] = json!(1);
    let limited = state(h.post(POLICY, lower));
    assert_eq!(limited["daily_limit"], 1);
    assert_eq!(limited["stats"], initial["stats"]);
    assert_eq!(pictures(&h, &group, "q=north"), rows);
    // Both the vector query and a fresh image in another scope are out of budget.
    h.send(&group, "lookup", "NORTH-417", None);
    assert_eq!(models.last_chat()["pictures"], rows);
    let other = room(&h, "new", false);
    h.send(&other, "fresh", "New attachment", Some(PNG));
    assert!(models.last_chat().get("pictures").is_none());
    assert_eq!(models.counts(), (3, 1, 1));
    assert_eq!(state(h.get(POLICY))["stats"], initial["stats"]);
    let mut raise = change(&limited, true);
    raise["daily_limit"] = json!(3);
    let resumed = state(h.post(POLICY, raise));
    assert_eq!(resumed["stats"], initial["stats"]);
    h.send(&group, "paraphrase", QUERY, None);
    assert_eq!(models.last_chat()["pictures"], rows);
    h.send(&group, "exhausted", QUERY, None);
    assert!(models.last_chat().get("pictures").is_none());
    assert_eq!(models.counts(), (5, 1, 2));
    assert_eq!(state(h.get(POLICY))["stats"]["today"], 3);
}

#[test]
fn replacing_the_verified_vision_service_or_active_planner_requires_fresh_consent() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    let enabled = state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
    h.send(&group, "first", "Initial", Some(PNG));
    models.register(&h, "alternate", "alternate");
    Models::bind(&h, "vision", "vision");
    let unchanged = state(h.get(POLICY));
    assert_eq!(unchanged["enabled"], true);
    assert_eq!(unchanged["stats"]["indexed"], 1);
    Models::bind(&h, "vision", "alternate");
    let rotated = state(h.get(POLICY));
    assert_eq!(rotated["vision"], "alternate");
    assert_eq!(rotated["enabled"], false);
    assert_eq!(rotated["stats"]["today"], 2);
    assert_eq!(pictures(&h, &group, ""), json!([]));
    assert_eq!(h.post(POLICY, change(&enabled, true)).status(), 409);
    state(h.post(POLICY, change(&rotated, true)));
    h.send(&group, "second", "New grant", Some(PNG));
    assert_eq!(state(h.get(POLICY))["stats"]["indexed"], 1);
    models.register(&h, "planner", "replacement");
    let detached = state(h.get(POLICY));
    assert!(detached["planner"].is_null());
    assert_eq!(detached["enabled"], false);
    assert_eq!(detached["stats"]["today"], 4);
    assert_eq!(pictures(&h, &group, ""), json!([]));
}

#[test]
fn revocation_during_a_direct_image_request_discards_the_late_result() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let direct = room(&h, "private", true);
    let models = Models::install(&h, &direct);
    let mut grant = change(&state(h.get(POLICY)), true);
    grant["allow_direct"] = json!(true);
    let enabled = state(h.post(POLICY, grant));
    let (started, arrived) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    models.calls.lock().unwrap().pause = Some((started, wait));
    thread::scope(|threads| {
        let pending = threads.spawn(|| h.send(&direct, "late", "Private image", Some(PNG)));
        arrived.recv_timeout(Duration::from_secs(3)).unwrap();
        let revoked = state(h.post(POLICY, change(&enabled, false)));
        assert_eq!(revoked["enabled"], false);
        resume.send(()).unwrap();
        let result = pending.join().unwrap();
        assert_eq!(result["decision"]["reply"], "No visual evidence");
    });
    assert_eq!(models.counts(), (1, 1, 0));
    assert!(models.last_chat().get("pictures").is_none());
    assert_eq!(pictures(&h, &direct, ""), json!([]));
}

#[test]
fn signed_onebot_recall_cancels_the_waiting_turn_before_a_picture_can_leave_again() {
    let dir = tempfile::tempdir().unwrap();
    let sends = platforms::with_onebot(dir.path(), |h| {
        let room = state(h.post(
            "/api/rooms",
            json!({
                "platform":"onebot","account":"42","conversation":"77"
            }),
        ));
        let group = room["id"].as_str().unwrap();
        let models = Models::install(h, group);
        state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
        let (started, arrived) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        models.calls.lock().unwrap().pause = Some((started, wait));
        thread::scope(|threads| {
            let pending = threads.spawn(|| {
                platforms::signed_qq(
                    h,
                    platforms::qq(
                        17,
                        json!([
                            {"type":"at","data":{"qq":"42"}},
                            {"type":"text","data":{"text":"Read the sign"}},
                            {"type":"image","data":{"file":"cached.image"}}
                        ]),
                    ),
                )
            });
            arrived.recv_timeout(Duration::from_secs(3)).unwrap();
            let response = platforms::signed_qq(
                h,
                json!({
                    "post_type":"notice","notice_type":"group_recall","self_id":42,
                    "group_id":77,"user_id":9,"message_id":17,"time":102
                }),
            );
            assert_eq!(state(response)["recalled"], true);
            resume.send(()).unwrap();
            assert_eq!(state(pending.join().unwrap())["accepted"], true);
        });
        assert_eq!(models.counts(), (0, 1, 0));
        assert_eq!(pictures(h, group, ""), json!([]));
    });
    assert_eq!(sends, 0);
}
