//! Synthetic image evidence through the console, with loopback model profiles.
use super::*;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, Uri},
    routing::post,
};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

mod corrections;
#[cfg(feature = "ethos5m")]
mod local_e5;
mod rebuild;
mod stickers;

const POLICY: &str = "/api/visual-memory";
const REBUILD: &str = "/api/visual-memory/rebuild";
const SECRET: &str = "synthetic-visual-key";
const QUERY: &str = "Which rendezvous venue?";
const CORRECTED_OCR: &str = "SOUTH-208";
const RELATED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGNw2xIFRAwQCgAk7gVRYSKZ9gAAAABJRU5ErkJggg==";
const UNRELATED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGM4IbcFiBggFAAtNgZpYjwCJAAAAABJRU5ErkJggg==";

#[derive(Default)]
struct Calls {
    contexts: Vec<Value>,
    next_choice: Option<Value>,
    next_picture: Option<Value>,
    next_vector: Option<[i32; 2]>,
    images: Vec<String>,
    vision_prompts: Vec<(String, String, u64)>,
    texts: Vec<String>,
    image_embeddings: Vec<(String, String)>,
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
    if matches!(model, "image-vectors" | "rotated-image-vectors") {
        assert_eq!(uri.path(), "/v1/embeddings");
        assert!(body.get("input").is_none());
        assert_eq!(body["encoding_format"], "float");
        let message = &body["messages"][0];
        assert_eq!(message["role"], "user");
        let content = &message["content"];
        assert_eq!(content.as_array().unwrap().len(), 2);
        assert_eq!(content[0]["type"], "image_url");
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[1]["text"], "Represent this image for retrieval.");
        let image = content[0]["image_url"]["url"]
            .as_str()
            .unwrap()
            .strip_prefix("data:image/png;base64,")
            .unwrap();
        calls.image_embeddings.push((model.into(), image.into()));
        // The fixture supplies a cosine of 0.96 for distinct images.
        let vector = match image {
            PNG => [1, 0],
            RELATED_PNG => [24, 7],
            UNRELATED_PNG => [0, 1],
            _ => [1, 1],
        };
        return Json(
            json!({"model":format!("{model}-r1"),"data":[{"index":0,"embedding":vector}]}),
        );
    }
    if model == "vectors" {
        assert_eq!(uri.path(), "/v1/embeddings");
        let input = body["input"].as_str().unwrap();
        assert!(!input.contains(PNG));
        calls.texts.push(input.to_owned());
        let vector = calls.next_vector.take().unwrap_or([0, 1]);
        return Json(json!({"model":"vectors-r1","data":[{"index":0,"embedding":vector}]}));
    }
    assert_eq!(uri.path(), "/v1/chat/completions");
    let input = &body["messages"][1]["content"];
    let answer = match model {
        "vision" | "alternate" => {
            let url = input[1]["image_url"]["url"].as_str().unwrap();
            let image = url.strip_prefix("data:image/png;base64,").unwrap();
            calls.images.push(image.to_owned());
            calls.vision_prompts.push((
                body["messages"][0]["content"].as_str().unwrap().into(),
                input[0]["text"].as_str().unwrap().into(),
                body["max_tokens"].as_u64().unwrap(),
            ));
            let ocr = if image == PNG {
                if let Some((started, wait)) = calls.pause.take() {
                    started.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(6)).unwrap();
                }
                // The same bytes must be observed independently in another room.
                if calls.images.len() == 1 {
                    "NORTH-417"
                } else {
                    "EAST-612"
                }
            } else {
                "sample"
            };
            calls.next_picture.take().unwrap_or_else(|| {
                json!({"description":"A timetable","ocr":ocr,"category":"screenshot",
                   "tags":["sign"],"uncertain":["small print"]})
            })
        }
        "planner" => {
            let request = body.to_string();
            for image in [PNG, RELATED_PNG, UNRELATED_PNG] {
                assert!(!request.contains(image));
            }
            let context: Value = serde_json::from_str(input.as_str().unwrap()).unwrap();
            if context["question"]["kind"]["media"].is_object() {
                let rules = body["messages"][0]["content"].as_str().unwrap();
                assert!(rules.contains("the image is unread, not empty or missing"));
            }
            let answer = context["chat"]["pictures"][0]["picture"]["ocr"]
                .as_str()
                .unwrap_or("No visual evidence");
            let choice = calls
                .next_choice
                .take()
                .unwrap_or_else(|| json!({"choice":"reply","text":answer}));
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
        Self::with_planner(h, room, None)
    }

    fn with_planner(h: &Host, room: &str, planner: Option<&bindings::Endpoint>) -> Self {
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
        if let Some(planner) = planner {
            planner.install(h, "planner");
        } else {
            models.register(h, "planner", "planner");
        }
        for name in ["vision", "vectors"] {
            models.register(h, name, name);
        }
        bindings::activate_initial(h, room, "planner");
        Self::bind(h, "vision", "vision");
        Self::bind(h, "text_embedding", "vectors");
        let probes = std::mem::take(&mut *models.calls.lock().unwrap());
        assert_eq!(probes.images.len(), 1);
        assert_eq!(probes.texts, ["A red circle on a blue square."]);
        models
    }

    fn register(&self, h: &Host, name: &str, model: &str) {
        state(h.post("/api/profiles", json!({
            "name":name, "key":SECRET,
            "config":{"provider":"openai_compatible","model":model,"base_url":self.base,"timeout_seconds":6}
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

    // Select the next synthetic embedding by call order. Other requests
    // receive the orthogonal vector, regardless of caption or wording.
    fn aligned(&self) {
        let mut calls = self.calls.lock().unwrap();
        assert!(calls.next_vector.replace([1, 0]).is_none());
    }

    fn next_choice(&self, choice: Value) {
        let mut calls = self.calls.lock().unwrap();
        assert!(calls.next_choice.replace(choice).is_none());
    }

    fn last_chat(&self) -> Value {
        self.calls.lock().unwrap().contexts.last().unwrap()["chat"].clone()
    }

    fn counts(&self) -> (usize, usize, usize) {
        let calls = self.calls.lock().unwrap();
        (calls.contexts.len(), calls.images.len(), calls.texts.len())
    }

    fn bind_image_embedding(&self, h: &Host, name: &str) {
        self.register(h, name, name);
        Models::bind(h, "image_embedding", name);
        let mut calls = self.calls.lock().unwrap();
        let (model, sample) = calls.image_embeddings.pop().unwrap();
        assert_eq!(model, name);
        assert!(![PNG, RELATED_PNG, UNRELATED_PNG].contains(&sample.as_str()));
    }

    fn image_embeddings(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().image_embeddings.clone()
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

fn similar(h: &Host, room: &str, event: &str) -> Value {
    pictures(h, room, &format!("similar={event}"))
}

#[test]
fn unbound_and_held_images_are_unavailable_to_later_planning_or_rebuilds() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let gallery = room(&host, "preflight", false);
    host.send(&gallery, "raw", "Attachment", Some(UNRELATED_PNG));
    let planner = bindings::Endpoint::scripted(
        "planner",
        vec![],
        vec![
            json!({"choice":"silence","meaning":{"privacy":"hold"}}),
            json!({"choice":"silence"}),
        ],
    );
    let models = Models::with_planner(&host, &gallery, Some(&planner));
    let policy = state(host.post(POLICY, change(&state(host.get(POLICY)), true)));
    assert_eq!(planner.count(), 0);
    assert_eq!(models.counts(), (0, 0, 0));
    // The granted vision service may prepare an image for the very turn
    // in which the planner places the source on hold.
    host.send(&gallery, "held", "Attachment", Some(PNG));
    assert_eq!(planner.count(), 1);
    assert_eq!(models.counts(), (0, 1, 1));
    assert_eq!(pictures(&host, &gallery, ""), json!([]));
    let preview = state(host.post(
        REBUILD,
        json!({"action":"preview","life":policy["life"],"version":policy["version"],
        "token":policy["token"],"room":gallery,"limit":10}),
    ));
    assert_eq!(preview["preview"]["eligible"], 0);
    host.send(&gallery, "fresh", "Attachment", None);
    assert_eq!(planner.count(), 2);
    let chat = &planner.last_chat_context()["chat"];
    assert!(chat.get("pictures").is_none());
    assert!(!chat.to_string().contains("NORTH-417"));
    assert_eq!(models.counts(), (0, 1, 1));
}

#[test]
fn failed_planning_keeps_the_meter_but_blocks_search_rebuild_and_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let gallery = room(&host, "failed-turn", false);
    let planner = bindings::Endpoint::scripted(
        "planner",
        vec![],
        vec![
            json!("invalid action"),
            json!({"choice":"silence"}),
            json!({"choice":"silence"}),
        ],
    );
    let models = Models::with_planner(&host, &gallery, Some(&planner));
    let policy = state(host.post(POLICY, change(&state(host.get(POLICY)), true)));
    let inbound = host.post(
        &format!("/api/rooms/{gallery}/messages"),
        json!({"id":"failure","text":"synthetic attachment","attachment":PNG}),
    );
    assert_eq!(inbound.status(), 502);
    assert_eq!(planner.count(), 1);
    assert_eq!(
        planner.last_chat_context()["chat"]["pictures"][0]["picture"]["ocr"],
        "NORTH-417"
    );
    assert_eq!(models.counts(), (0, 1, 1));
    assert_eq!(pictures(&host, &gallery, ""), json!([]));
    let stats = state(host.get(POLICY));
    assert_eq!(stats["stats"]["today"], 2);
    assert_eq!(stats["stats"]["pictures"], 0);
    assert_eq!(stats["stats"]["indexed"], 0);
    let preview = state(host.post(
        REBUILD,
        json!({"action":"preview","life":policy["life"],"version":policy["version"],
        "token":policy["token"],"room":gallery,"limit":10}),
    ));
    assert_eq!(preview["preview"]["eligible"], 0);
    host.send(&gallery, "next", "NORTH-417", None);
    assert_eq!(planner.count(), 2);
    assert!(
        planner.last_chat_context()["chat"]
            .get("pictures")
            .is_none()
    );
    assert_eq!(models.counts(), (0, 1, 1));
    host.send(&gallery, "new", "independent", Some(PNG));
    assert_eq!(models.counts(), (0, 2, 2));
    assert_eq!(planner.count(), 3);
    let rows = pictures(&host, &gallery, "");
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["picture"]["ocr"], "EAST-612");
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
    assert!(policy["image_embedding"].is_null());
    assert_eq!(policy["image_semantic"], false);
    assert_eq!(policy["planner"], "planner");
    h.send(&group, "old", "Before consent", Some(PNG));
    assert_eq!(models.counts(), (1, 0, 0));
    assert!(models.last_chat().get("pictures").is_none());
    let update = change(&policy, true);
    let enabled = state(h.post(POLICY, update.clone()));
    assert_eq!(enabled["enabled"], true);
    assert_eq!(enabled["image_semantic"], false);
    assert_eq!(h.post(POLICY, update).status(), 409);
    h.send(&group, "old", "Before consent", Some(PNG));
    assert_eq!(models.counts(), (1, 0, 0));
    assert_eq!(pictures(&h, &group, ""), json!([]));

    models.aligned();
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
    assert_eq!(stats["stats"]["image_indexed"], 0);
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
    models.aligned();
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
    let diagnostics = state(h.get(&format!(
        "/api/rooms/{group}/turn-trace?event=chat/{group}/recall"
    )));
    assert_eq!(diagnostics["recall"][0]["channels"][6], 1, "{diagnostics}");
    assert!(!diagnostics["recall"].to_string().contains("NORTH-417"));
    assert!(!chat["recollections"].to_string().contains("NORTH-417"));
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
fn picture_recall_distinguishes_same_files_from_similarity_within_each_room() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    models.bind_image_embedding(&h, "image-vectors");
    let mut grant = change(&state(h.get(POLICY)), true);
    grant["semantic"] = json!(false);
    grant["image_semantic"] = json!(true);
    let active = state(h.post(POLICY, grant));
    assert_eq!(active["image_embedding"], "image-vectors");
    assert_eq!(active["image_semantic"], true);
    assert_eq!(active["semantic"], false);

    h.send(&group, "original", "First caption", Some(PNG));
    h.send(&group, "nearby", "Related image", Some(RELATED_PNG));
    h.send(&group, "unrelated", "Different image", Some(UNRELATED_PNG));
    h.send(&group, "copy", "New caption", Some(PNG));
    assert_eq!(models.counts(), (4, 3, 0));
    assert_eq!(
        models.image_embeddings(),
        [PNG, RELATED_PNG, UNRELATED_PNG]
            .map(|image| ("image-vectors".to_owned(), image.to_owned()))
    );

    let original = format!("chat/{group}/original");
    let copy = format!("chat/{group}/copy");
    let nearby = format!("chat/{group}/nearby");
    let response = state(h.get(&format!("/api/rooms/{group}/pictures?similar={original}")));
    assert_eq!(response["life"], active["life"]);
    let items = response["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["event"], copy);
    assert_eq!(items[0]["caption"], "New caption");
    assert_eq!(items[0]["match_kind"], "same_file");
    assert!(items[0]["similarity_milli"].is_null());
    assert_eq!(items[1]["event"], nearby);
    assert_eq!(items[1]["match_kind"], "visual_similarity");
    assert_eq!(items[1]["similarity_milli"], 960);
    let chat = models.last_chat();
    let recalled = chat["pictures"].as_array().unwrap();
    assert!(
        recalled
            .iter()
            .any(|r| r["event"] == copy && r["caption"] == "New caption")
    );
    assert!(recalled.iter().any(|r| r["event"] == original
        && r["match_kind"] == "same_file"
        && r["caption"] == "First caption"));
    assert!(recalled.iter().any(|r| r["event"] == nearby
        && r["match_kind"] == "visual_similarity"
        && r["similarity_milli"] == 960));

    let other = room(&h, "other gallery", false);
    h.send(&other, "foreign", "Other room caption", Some(PNG));
    let foreign = format!("chat/{other}/foreign");
    assert_eq!(similar(&h, &other, &foreign), json!([]));
    assert_eq!(similar(&h, &other, &original), json!([]));
    assert_eq!(similar(&h, &group, &foreign), json!([]));
    assert_eq!(similar(&h, &group, &original), response["items"]);
    assert_eq!(models.last_chat()["pictures"].as_array().unwrap().len(), 1);
    assert_eq!(models.last_chat()["pictures"][0]["event"], foreign);
    assert_eq!(
        models.image_embeddings(),
        [PNG, RELATED_PNG, UNRELATED_PNG, PNG]
            .map(|image| ("image-vectors".to_owned(), image.to_owned()))
    );

    let current = state(h.get(POLICY));
    let mut pause = change(&current, true);
    pause["semantic"] = json!(false);
    let paused = state(h.post(POLICY, pause));
    assert_eq!(paused["image_semantic"], false);
    assert_eq!(paused["stats"]["image_indexed"], 0);
    assert_eq!(paused["stats"]["pictures"], current["stats"]["pictures"]);
    assert_eq!(similar(&h, &group, &original), json!([items[0]]));
}

#[test]
fn image_embedding_consent_starts_with_new_pictures_and_rotation_preserves_text_recall() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    let mut unbound = change(&state(h.get(POLICY)), true);
    unbound["image_semantic"] = json!(true);
    assert_eq!(h.post(POLICY, unbound).status(), 400);
    models.bind_image_embedding(&h, "image-vectors");
    let baseline = state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
    assert_eq!(baseline["image_embedding"], "image-vectors");
    assert_eq!(baseline["image_semantic"], false);
    models.aligned();
    h.send(&group, "legacy", "Old caption", Some(PNG));
    let before = state(h.get(POLICY));
    assert_eq!(before["stats"]["indexed"], 1);
    assert_eq!(before["stats"]["image_indexed"], 0);
    let mut grant = change(&before, true);
    grant["image_semantic"] = json!(true);
    let active = state(h.post(POLICY, grant));
    assert_eq!(active["stats"], before["stats"]);
    assert!(models.image_embeddings().is_empty());

    h.send(&group, "new", "Fresh caption", Some(RELATED_PNG));
    assert_eq!(
        models.image_embeddings(),
        [("image-vectors".to_owned(), RELATED_PNG.to_owned())]
    );
    let indexed = state(h.get(POLICY));
    assert_eq!(indexed["stats"]["image_indexed"], 1);
    assert_eq!(indexed["stats"]["indexed"], 2);
    assert_eq!(indexed["stats"]["pictures"], 2);
    let rows = pictures(&h, &group, "");
    models.bind_image_embedding(&h, "rotated-image-vectors");
    let rotated = state(h.get(POLICY));
    assert_eq!(rotated["image_embedding"], "rotated-image-vectors");
    assert_eq!(rotated["image_semantic"], false);
    assert_eq!(rotated["enabled"], true);
    assert_eq!(rotated["semantic"], true);
    let mut retained = indexed["stats"].clone();
    retained["image_indexed"] = json!(0);
    assert_eq!(rotated["stats"], retained);
    assert_eq!(pictures(&h, &group, ""), rows);
    models.aligned();
    h.send(&group, "query", QUERY, None);
    assert_eq!(
        models.last_chat()["pictures"][0]["event"],
        format!("chat/{group}/legacy")
    );
    h.send(
        &group,
        "unapproved",
        "Before fresh consent",
        Some(UNRELATED_PNG),
    );
    assert_eq!(models.image_embeddings().len(), 1);

    let mut regrant = change(&state(h.get(POLICY)), true);
    regrant["image_semantic"] = json!(true);
    state(h.post(POLICY, regrant));
    h.send(
        &group,
        "after-rotation",
        "New service caption",
        Some(RELATED_PNG),
    );
    assert_eq!(
        models.image_embeddings(),
        [
            ("image-vectors".to_owned(), RELATED_PNG.to_owned()),
            ("rotated-image-vectors".to_owned(), RELATED_PNG.to_owned()),
        ]
    );
    assert_eq!(state(h.get(POLICY))["stats"]["image_indexed"], 1);
}

#[test]
fn image_encoding_uses_the_same_daily_budget_as_description() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    models.bind_image_embedding(&h, "image-vectors");
    let mut grant = change(&state(h.get(POLICY)), true);
    grant["semantic"] = json!(false);
    grant["image_semantic"] = json!(true);
    grant["daily_limit"] = json!(1);
    state(h.post(POLICY, grant));

    h.send(&group, "limited", "Budget for one request", Some(PNG));
    let limited = state(h.get(POLICY));
    assert_eq!(limited["stats"]["today"], 1);
    assert_eq!(limited["stats"]["pictures"], 1);
    assert_eq!(limited["stats"]["image_indexed"], 0);
    assert!(models.image_embeddings().is_empty());

    let mut raise = change(&limited, true);
    raise["semantic"] = json!(false);
    raise["image_semantic"] = json!(true);
    raise["daily_limit"] = json!(3);
    state(h.post(POLICY, raise));
    h.send(
        &group,
        "available",
        "Budget for both requests",
        Some(RELATED_PNG),
    );
    let used = state(h.get(POLICY));
    assert_eq!(used["stats"]["today"], 3);
    assert_eq!(used["stats"]["image_indexed"], 1);
    assert_eq!(
        models.image_embeddings(),
        [("image-vectors".to_owned(), RELATED_PNG.to_owned())]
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
    assert_eq!(h.get(REBUILD).status(), 403);
    assert_eq!(
        h.post(
            REBUILD,
            json!({"action":"preview","life":grant["life"],"version":grant["version"],
                  "token":grant["token"],"room":first,"limit":1}),
        )
        .status(),
        403
    );
    assert_eq!(h.post(POLICY, grant.clone()).status(), 403);
    h.cookie = owner;
    let mut unconfirmed = grant.clone();
    unconfirmed["confirm"] = json!(false);
    assert_eq!(h.post(POLICY, unconfirmed).status(), 403);
    let enabled = state(h.post(POLICY, grant));
    let second = room(&h, "second", false);
    let direct = room(&h, "private", true);
    h.send(&direct, "private", "Private caption", Some(PNG));
    h.send(&first, "command", "/source", Some(PNG));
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
fn a_picture_in_a_backlog_is_described_before_the_first_planning_call_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = state(h.post(
        "/api/rooms",
        json!({
            "platform":"bridge","account":"sky","conversation":"gallery"
        }),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.fixed_group_planning(3);
    let planner =
        bindings::Endpoint::scripted("planner", vec![], vec![json!({"choice":"silence"}); 4]);
    let models = Models::with_planner(&h, &group, Some(&planner));
    state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
    let line = |id| json!({"id":id,"room":group,"speaker":"guest","display":"Sky","text":"Look","addressed":true});
    let mut image = line("pic");
    image["attachment"] = json!(PNG);
    crate::group_review::queued(
        &h,
        &group,
        &[line("before"), image, line("after")],
        &planner,
    );
    let view = input_at(&planner, 2);
    assert_eq!(view["chat"]["pictures"][0]["event"], view["question"]["id"]);
    assert_eq!(view["chat"]["pictures"][0]["picture"]["ocr"], "NORTH-417");
    assert_eq!(models.counts().1, 1);
}

#[test]
fn signed_onebot_image_only_turn_waits_for_the_current_description() {
    let dir = tempfile::tempdir().unwrap();
    let sends = platforms::with_onebot(dir.path(), |h| {
        let room = state(h.post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        ));
        let group = room["id"].as_str().unwrap();
        h.fixed_group_planning(1);
        let models = Models::install(h, group);
        state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
        let (started, arrived) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        models.calls.lock().unwrap().pause = Some((started, wait));
        thread::scope(|threads| {
            let pending = threads.spawn(|| {
                platforms::signed_qq(
                    h,
                    platforms::qq(17, json!([{"type":"image","data":{"file":"cached.image"}}])),
                )
            });
            arrived.recv_timeout(Duration::from_secs(3)).unwrap();
            // Exceed the optional index budget but stay inside the vision timeout.
            thread::sleep(Duration::from_secs(4));
            resume.send(()).unwrap();
            assert_eq!(state(pending.join().unwrap())["accepted"], true);
        });
        let calls = models.calls.lock().unwrap();
        assert_eq!(calls.images.len(), 1);
        assert_eq!(calls.contexts.len(), 1);
        let input = &calls.contexts[0];
        assert_eq!(input["question"]["text"], "");
        let current = &input["chat"]["pictures"][0];
        assert_eq!(current["event"], input["question"]["id"]);
        assert_eq!(current["picture"]["ocr"], "NORTH-417");
    });
    assert_eq!(sends, 1);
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

#[test]
fn text_memory_sends_only_confirmed_sources_and_retires_changed_recipients() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "text-only", false);
    let direct = room(&h, "text-only", true);
    let models = Models::install(&h, &group);
    let path = format!("/api/rooms/{group}/text-memory");
    let other = format!("/api/rooms/{direct}/text-memory");
    let initial = state(h.get(&path));
    let payload = |view: &Value, change: Value| json!({"life":view["life"],"token":view["status"]["token"],"confirm":true,"change":change});
    assert_eq!(initial["status"]["enabled"], false);
    assert_eq!(initial["service"]["model"], "vectors");
    h.send(&group, "old", "A bronze arch", None);
    h.send(&direct, "private", "Unapproved direct message", None);
    assert_eq!(models.counts().2, 0);
    let enable = payload(&initial, json!({"action":"enable","daily_limit":20}));
    let mut unconfirmed = enable.clone();
    unconfirmed["confirm"] = json!(false);
    assert_eq!(h.post(&path, unconfirmed).status(), 403);
    assert_eq!(h.post(&other, enable.clone()).status(), 409);
    let enabled = state(h.post(&path, enable));
    assert_eq!(enabled["status"]["enabled"], true);
    let preview = state(h.post(
        &path,
        payload(&enabled, json!({"action":"preview","limit":10})),
    ));
    let batch = &preview["status"]["preview"];
    let count = batch["count"].as_u64().unwrap();
    assert!(count > 0);
    assert!(!preview.to_string().contains("bronze"));
    assert_eq!(models.counts().2, 0);
    let start = payload(
        &enabled,
        json!({"action":"start","limit":10,"receipt":batch["receipt"]}),
    );
    let running = state(h.post(&path, start.clone()));
    assert_eq!(h.post(&path, start).status(), 409);
    let step = json!({"life":enabled["life"],"token":running["status"]["token"],"confirm":true});
    for _ in 0..count {
        state(h.post(&format!("{path}/step"), step.clone()));
    }
    let published = state(h.get(&path));
    assert_eq!(published["status"]["indexed"], count);
    assert_eq!(published["status"]["used"], count);
    assert!(
        models
            .calls
            .lock()
            .unwrap()
            .texts
            .iter()
            .any(|s| s == "A bronze arch")
    );
    h.send(&direct, "denied", "Still not authorized", None);
    assert_eq!(models.counts().2, count as usize);
    h.send(&group, "fresh", "Another arch", None);
    assert!(
        models
            .calls
            .lock()
            .unwrap()
            .texts
            .iter()
            .any(|s| s == "Another arch")
    );
    assert!(
        !models
            .calls
            .lock()
            .unwrap()
            .texts
            .iter()
            .any(|s| s.contains("direct message"))
    );
    models.register(&h, "vectors", "replacement-model");
    let retired = state(h.get(&path));
    assert_eq!(retired["status"]["enabled"], false);
    assert_eq!(retired["status"]["indexed"], 0);
    assert!(retired["status"]["used"].as_u64().unwrap() > count);
}

#[test]
fn memory_workspace_reads_visual_metadata_locally_and_drops_it_on_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let group = room(&host, "visual-workspace", false);
    let private = room(&host, "visual-workspace", true);
    let models = Models::install(&host, &group);
    let policy = state(host.get(POLICY));
    let granted = state(host.post(POLICY, change(&policy, true)));
    host.send(&group, "sign", "Read the timetable", Some(PNG));
    let before = models.counts();
    let get =
        |room: &str, query: &str| state(host.get(&format!("/api/rooms/{room}/long-term{query}")));
    let response = get(&group, "?kind=media&q=NORTH-417");
    let rows = response["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["origin"]["type"], "picture");
    assert_eq!(
        rows[0]["record"]["evidence"][0]["event"],
        format!("chat/{group}/sign")
    );
    assert!(response["media_token"].is_string());
    assert_eq!(
        get(&group, "/media-status")["media_token"],
        response["media_token"]
    );
    assert!(
        get(&group, "/graph?q=NORTH-417")
            .to_string()
            .contains("media_for")
    );
    assert_eq!(get(&private, "?kind=media&q=NORTH-417")["total"], 0);
    assert!(get(&private, "/media-status")["media_token"].is_null());
    assert_eq!(models.counts(), before);
    state(host.post(POLICY, change(&granted, false)));
    assert!(get(&group, "/media-status")["media_token"].is_null());
    assert_eq!(get(&group, "?kind=media&history=true")["total"], 0);
    assert!(
        !get(&group, "?q=NORTH-417&history=true")
            .to_string()
            .contains("NORTH-417")
    );
    assert_eq!(models.counts(), before);
}

fn description(h: &Host, room: &str, line: &Value) -> Response {
    let chat = state(h.get(&format!("/api/rooms/{room}/messages?after=")));
    h.client
        .get(format!("{}/api/rooms/{room}/media-description", h.url))
        .header("cookie", &h.cookie)
        .query(&[
            ("life", chat["life"].as_str().unwrap().to_string()),
            ("event", line["event"].as_str().unwrap().to_owned()),
            ("source_version", chat["version"].to_string()),
            ("from_subject", line["from_subject"].to_string()),
            (
                "digest",
                line["media"]["digest"].as_str().unwrap().to_owned(),
            ),
        ])
        .send()
        .unwrap()
}

#[test]
fn vision_output_tokens_apply_to_new_requests_and_keep_complete_local_descriptions() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let other = room(&h, "other", false);
    let models = Models::install(&h, &group);
    let old = state(h.get(POLICY));
    assert!(old["vision_output_tokens"].is_null());
    assert_eq!(old["inherited_vision_output_tokens"], 1024);
    let mut limit = change(&old, false);
    limit["confirm"] = json!(false);
    for n in [json!(0), json!(-1), json!(1.5), json!(131073)] {
        limit["vision_output_tokens"] = n;
        assert!(h.post(POLICY, limit.clone()).status().is_client_error());
    }
    limit["vision_output_tokens"] = json!(213);
    let preset = state(h.post(POLICY, limit.clone()));
    assert_eq!(preset["vision_output_tokens"], 213);
    assert_eq!(preset["enabled"], false);
    assert_eq!(h.post(POLICY, limit).status(), 409);
    let mut missing_consent = change(&preset, true);
    missing_consent["vision_output_tokens"] = json!(244);
    missing_consent["confirm"] = json!(false);
    assert_eq!(h.post(POLICY, missing_consent).status(), 403);
    Models::bind(&h, "vision", "vision");
    assert_eq!(
        models
            .calls
            .lock()
            .unwrap()
            .vision_prompts
            .last()
            .unwrap()
            .2,
        213
    );
    let enabled = state(h.post(POLICY, change(&preset, true)));
    assert_eq!(enabled["vision_output_tokens"], 213);
    let tuning = state(h.get("/api/model-tuning"));
    assert_eq!(tuning["vision_output_tokens"], 213);
    let profile = tuning["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "vision")
        .unwrap();
    assert_eq!(profile["effective"]["vision"]["max_output_tokens"], 213);
    assert_eq!(profile["effective"]["chat"]["max_output_tokens"], 1024);
    assert!(
        profile["effective"]["text_embedding"]
            .get("max_output_tokens")
            .is_none()
    );
    let root = format!("/api/rooms/{group}/research");
    let session = state(h.post(&format!("{root}/start"), json!({"mode":"maintenance"})));
    let url = format!("{root}/prompts");
    let roles = state(
        h.client
            .get(format!("{}{url}", h.url))
            .header("cookie", &h.cookie)
            .header(
                "x-aionema-branch",
                session["session"]["branch"].as_str().unwrap(),
            )
            .send()
            .unwrap(),
    );
    assert!(
        !roles["templates"]["vision"]
            .as_str()
            .unwrap()
            .contains("1536")
    );
    let mut edit = json!({"life":roles["life"],"version":roles["version"],"planner":roles["planner"],"replyer":roles["replyer"],
        "templates":{"vision":"Local image brief.","vision_query":"Read this picture."}});
    let saved = state(h.post(&url, edit.clone()));
    assert_eq!(saved["templates"]["vision"], "Local image brief.");
    assert_eq!(h.post(&url, edit.clone()).status(), 409);
    edit["version"] = saved["version"].clone();
    edit["templates"] = json!({"not_a_host_instruction":"Invalid"});
    assert!(h.post(&url, edit).status().is_client_error());
    assert!(
        h.post(&format!("{root}/close"), json!({}))
            .status()
            .is_success()
    );
    let long = format!("{}，末尾还有站台信息🚆", "长描述".repeat(90));
    models.calls.lock().unwrap().next_picture = Some(json!({"description":long,
        "category":"screenshot","ocr":"NORTH-417","tags":["sign"],"uncertain":[]}));
    h.send(&group, "schedule", "A platform note", Some(PNG));
    {
        let calls = models.calls.lock().unwrap();
        let (system, query, budget) = calls.vision_prompts.last().unwrap();
        assert_eq!(*budget, 213);
        assert_eq!(system, "Local image brief.");
        assert_eq!(query, "Read this picture.");
    }
    assert_eq!(
        models.last_chat()["pictures"][0]["picture"]["description"],
        long
    );
    let messages = state(h.get(&format!("/api/rooms/{group}/messages")));
    let original = &messages["messages"][0];
    let calls = models.counts();
    let view = state(description(&h, &group, original));
    assert_eq!(view["observation"]["picture"]["description"], long);
    assert_eq!(view["observation"]["picture"]["ocr"], "NORTH-417");
    assert!(view["sticker"].is_null());
    assert_eq!(description(&h, &other, original).status(), 404);
    let mut wrong = original.clone();
    wrong["from_subject"] = json!(true);
    assert_eq!(description(&h, &group, &wrong).status(), 404);
    let mut changed = change(&enabled, true);
    changed["vision_output_tokens"] = json!(2048);
    changed["confirm"] = json!(false);
    let next = state(h.post(POLICY, changed));
    assert_eq!(next["vision_output_tokens"], 2048);
    assert_eq!(next["enabled"], true);
    assert_eq!(
        state(description(&h, &group, original))["observation"]["picture"]["description"],
        long
    );
    assert_eq!(models.counts(), calls);
    h.send(&group, "another", "second image", Some(RELATED_PNG));
    assert_eq!(
        models
            .calls
            .lock()
            .unwrap()
            .vision_prompts
            .last()
            .unwrap()
            .2,
        2048
    );
    let mut reset = change(&next, true);
    reset["vision_output_tokens"] = Value::Null;
    reset["confirm"] = json!(false);
    let inherited = state(h.post(POLICY, reset));
    assert!(inherited["vision_output_tokens"].is_null());
    h.send(&group, "third", "third image", Some(UNRELATED_PNG));
    assert_eq!(
        models
            .calls
            .lock()
            .unwrap()
            .vision_prompts
            .last()
            .unwrap()
            .2,
        1024
    );
    state(h.post(POLICY, change(&inherited, false)));
    assert!(state(description(&h, &group, original))["observation"].is_null());
}
