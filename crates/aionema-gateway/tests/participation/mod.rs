//! Daily participation through the console, an authenticated bridge, and local OneBot HTTP.
use super::bindings::{Endpoint, activate_initial};
use super::platforms::{qq, signed_qq, with_onebot};
use super::*;
use axum::{Json, Router, extract::State, routing::post};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use tokio::sync::oneshot;

const MODEL: &str = "participation-fixture";

fn accepted(response: Response) -> Value {
    let status = response.status();
    let body = response.text().unwrap();
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn bridge_room(host: &Host, name: &str, topic: Option<&str>, direct: bool) -> String {
    accepted(host.post(
        "/api/rooms",
        json!({
            "platform":"bridge","account":"rhythm","conversation":name,"topic":topic,"direct":direct
        }),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn path(room: &str) -> String {
    format!("/api/rooms/{room}/participation")
}

fn read(host: &Host, room: &str) -> Value {
    accepted(host.get(&path(room)))
}

fn configure(view: &Value, policy: &Value) -> Value {
    json!({"action":"configure","life":view["life"],"version":view["version"],"policy":policy})
}

fn pause(view: &Value, minutes: u32) -> Value {
    json!({"action":"pause","life":view["life"],"version":view["status"]["pause_version"],"minutes":minutes})
}

fn ingress(host: &Host, room: &str, id: &str, content: &str, addressed: bool) -> Value {
    host.bridge(
        "/gateway/messages",
        json!({"room":room,"id":id,"speaker":"001","display":"Mira","text":content,"addressed":addressed}),
    )
}

fn confirm(host: &Host, room: &str, id: &str) -> Value {
    host.bridge(
        "/gateway/receipts",
        json!({"room":room,"id":id,"receipt":format!("accepted-{id}")}),
    )
}

fn delivered(host: &Host, room: &str, id: &str, content: &str, addressed: bool) -> Value {
    let response = ingress(host, room, id, content, addressed);
    assert_eq!(response["status"], "uncertain", "{response}");
    assert_eq!(response["action"]["text"], format!("{MODEL} live"));
    assert_eq!(
        confirm(host, room, id)["status"]["delivered"],
        format!("accepted-{id}")
    );
    response["event"].clone()
}

fn record<'a>(view: &'a Value, event: &Value) -> &'a Value {
    let mut matching = view["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["event"] == *event);
    let row = matching
        .next()
        .unwrap_or_else(|| panic!("missing {event} in {view}"));
    assert!(matching.next().is_none(), "multiple records for {event}");
    row
}

fn held(view: &Value, event: &Value, reason: &str) {
    let row = record(view, event);
    assert_eq!(row["kind"], "chat");
    assert_eq!(row["planner"], "external");
    assert_eq!(row["decision"], "reply");
    assert_eq!(row["outcome"], "held");
    assert_eq!(row["reason"], reason);
    assert_eq!(row["tokens"], 16);
}

fn transcript(host: &Host, room: &str) -> Value {
    accepted(host.get(&format!("/api/rooms/{room}/messages")))["messages"].clone()
}

/// Only the scripted planner labels a subsequent turn as a continuation.
pub(super) fn burst_planner(host: &Host, room: &str, standalone: usize, count: usize) -> Endpoint {
    host.fixed_group_planning(1);
    let choices = (0..count)
        .map(|i| {
            let link = if i < standalone {
                "independent"
            } else {
                "continuation"
            };
            json!({"choice":"reply","text":format!("{MODEL} live"),"meaning":{"link":link}})
        })
        .collect();
    let model = Endpoint::scripted(MODEL, vec![], choices);
    model.install(host, MODEL);
    activate_initial(host, room, MODEL);
    model
}
pub(super) fn external(host: &Host, room: &str) -> Endpoint {
    let model = Endpoint::with_learning(MODEL, vec![]);
    model.install(host, MODEL);
    activate_initial(host, room, MODEL);
    model
}

#[test]
fn the_same_signed_message_can_be_unplanned_silent_when_mentioned_or_answered_without_a_mention() {
    let dir = tempfile::tempdir().unwrap();
    let sends = with_onebot(dir.path(), |host| {
        let room = accepted(host.post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        ));
        let room = room["id"].as_str().unwrap();
        let model = Endpoint::scripted(
            MODEL,
            vec![],
            vec![
                json!({"choice":"silence"}),
                json!({"choice":"reply","text":"I can help."}),
            ],
        );
        model.install(host, MODEL);
        let text = "I promised to bring a chart.";
        let mentioned = |n| {
            qq(
                n,
                json!([{"type":"at","data":{"qq":"42"}},{"type":"text","data":{"text":text}}]),
            )
        };
        let first = accepted(signed_qq(host, mentioned(1)));
        assert_eq!(model.count(), 0);
        let unbound = read(host, room);
        let row = record(&unbound, &first["event"]);
        assert_eq!(row["planner"], "none");
        assert!(row["decision"].is_null());
        assert_eq!(row["outcome"], "unavailable");
        assert_eq!(unbound["today"]["planning"], 0);
        assert!(host.catalog(room).is_empty());
        let raw = transcript(host, room);
        assert_eq!(raw.as_array().unwrap().len(), 1);
        assert_eq!(raw[0]["text"], text);
        host.fixed_group_planning(1);
        activate_initial(host, room, MODEL);
        assert_eq!(
            accepted(signed_qq(host, mentioned(1)))["media"],
            "redelivery"
        );
        assert_eq!(model.count(), 0);
        let silent = accepted(signed_qq(host, mentioned(2)));
        assert_eq!(model.count(), 1);
        assert_eq!(model.last_chat_context()["question"]["text"], text);
        let view = read(host, room);
        let row = record(&view, &silent["event"]);
        assert_eq!(row["planner"], "external");
        assert_eq!(row["addressed"], true);
        assert_eq!(row["decision"], "silence");
        assert_eq!(view["today"]["delivered"], 0);
        assert!(host.catalog(room).is_empty());
        let ordinary = qq(3, json!(text));
        let answered = accepted(signed_qq(host, ordinary.clone()));
        assert!(answered["status"]["delivered"].is_string(), "{answered}");
        assert_eq!(model.last_chat_context()["question"]["text"], text);
        assert_eq!(accepted(signed_qq(host, ordinary))["media"], "redelivery");
        assert_eq!(model.count(), 2);
        let view = read(host, room);
        let row = record(&view, &answered["event"]);
        assert_eq!(row["addressed"], false);
        assert_eq!(row["decision"], "reply");
        assert_eq!(row["outcome"], "delivered");
        assert_eq!(view["today"]["messages"], 3);
        assert_eq!(view["today"]["planning"], 2);
        assert_eq!(view["today"]["delivered"], 1);
        let lines = transcript(host, room);
        let sent = lines
            .as_array()
            .unwrap()
            .iter()
            .filter(|line| line["from_subject"] == true)
            .collect::<Vec<_>>();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["text"], "I can help.");
        assert!(host.catalog(room).is_empty());
    });
    assert_eq!(sends, 1);
}

#[test]
fn group_cooldown_preserves_planning_and_inbox_and_exempts_explicit_mentions() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let group = bridge_room(&host, "star-club", None, false);
    let direct = bridge_room(&host, "star-club", None, true);
    host.fixed_group_planning(1);
    let model = external(&host, &group);
    let initial = read(&host, &group);
    assert_eq!(initial["life"], host.info()["life"]);
    assert_eq!(initial["room"], group);
    assert_eq!(
        initial["policy"],
        json!({
            "group_mode":"open","group_interval_seconds":0,"direct_interval_seconds":0,
            "group_daily_limit":0,"quiet":null,"burst_wait_ms":0
        })
    );
    let mut policy = initial["policy"].clone();
    policy["group_interval_seconds"] = json!(3600);
    policy["direct_interval_seconds"] = json!(3600);
    accepted(host.post(&path(&group), configure(&initial, &policy)));

    delivered(&host, &group, "opening", "The telescope is ready.", false);
    let text = "The observing log is on the table.";
    let response = ingress(&host, &group, "held", text, false);
    assert!(response["action"].is_null(), "{response}");
    assert_eq!(model.count(), 2);
    assert_eq!(model.last_chat_context()["question"]["text"], text);
    let event = response["event"].clone();
    let group_view = read(&host, &group);
    held(&group_view, &event, "cooldown");
    assert_eq!(record(&group_view, &event)["addressed"], false);
    assert!(
        transcript(&host, &group)
            .as_array()
            .unwrap()
            .iter()
            .any(|line| { line["event"] == event && line["text"] == text })
    );

    let duplicate = ingress(&host, &group, "held", text, false);
    assert_eq!(duplicate["event"], event);
    assert!(duplicate["action"].is_null());
    assert_eq!(model.count(), 2);
    assert_eq!(read(&host, &group)["records"], group_view["records"]);
    let mention = delivered(&host, &group, "mention", "Could you check the chart?", true);
    let mention_input = model.last_chat_context();
    let history = mention_input["chat"]["history"].as_array().unwrap();
    assert!(history.iter().any(|line| line["text"] == text));

    let first_dm = delivered(
        &host,
        &direct,
        "opening",
        "My private observing note.",
        false,
    );
    let second_dm = ingress(&host, &direct, "held", "A second private note.", false);
    assert!(second_dm["action"].is_null());
    assert_eq!(model.count(), 5);

    let group_view = read(&host, &group);
    assert_eq!(record(&group_view, &mention)["addressed"], true);
    assert_eq!(record(&group_view, &mention)["outcome"], "delivered");
    assert_eq!(group_view["status"]["today_unaddressed"], 1);
    assert_eq!(
        group_view["today"],
        json!({"messages":3,"planning":3,"delivered":2,"held":1,"uncertain":0,"known_tokens":48,"unmetered":0})
    );
    let direct_view = read(&host, &direct);
    held(&direct_view, &second_dm["event"], "cooldown");
    assert_eq!(record(&direct_view, &first_dm)["addressed"], true);
    assert_eq!(
        direct_view["today"],
        json!({"messages":2,"planning":2,"delivered":1,"held":1,"uncertain":0,"known_tokens":32,"unmetered":0})
    );
    assert!(
        group_view["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["event"] != first_dm)
    );
    assert!(
        direct_view["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["event"] != event)
    );
}

#[test]
fn life_policy_covers_future_rooms_and_daily_quota_spans_only_topics_in_the_same_group() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = bridge_room(&host, "sky-survey", Some("north"), false);
    host.fixed_group_planning(1);
    let model = external(&host, &room);
    let initial = read(&host, &room);
    let mut policy = initial["policy"].clone();
    policy["group_daily_limit"] = json!(1);
    let request = configure(&initial, &policy);
    let saved = accepted(host.post(&path(&room), request.clone()));
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["operator"], "deployer");
    assert!(saved["updated_at"].as_i64().unwrap() > 0);

    let sibling = bridge_room(&host, "sky-survey", Some("south"), false);
    let other = bridge_room(&host, "another-survey", Some("south"), false);
    for candidate in [&sibling, &other] {
        let view = read(&host, candidate);
        assert_eq!(view["life"], saved["life"]);
        assert_eq!(view["version"], saved["version"]);
        assert_eq!(view["policy"], policy);
        assert_eq!(view["records"], json!([]));
    }
    assert_eq!(host.post(&path(&sibling), request).status(), 409);

    let first = delivered(&host, &room, "same-id", "The north field is clear.", false);
    let blocked = ingress(
        &host,
        &sibling,
        "same-id",
        "The south field is clear.",
        false,
    );
    assert!(blocked["action"].is_null());
    let mention = delivered(
        &host,
        &sibling,
        "mention",
        "Check the southern chart?",
        true,
    );
    let allowed = delivered(&host, &other, "same-id", "Another group is ready.", false);
    assert_eq!(model.count(), 4);

    let north = read(&host, &room);
    assert_eq!(record(&north, &first)["outcome"], "delivered");
    assert_eq!(north["records"].as_array().unwrap().len(), 1);
    assert_eq!(north["today"]["planning"], 1);
    assert_eq!(north["today"]["delivered"], 1);
    assert_eq!(north["today"]["known_tokens"], 16);
    let south = read(&host, &sibling);
    held(&south, &blocked["event"], "daily_limit");
    assert_eq!(record(&south, &mention)["outcome"], "delivered");
    assert_eq!(south["records"].as_array().unwrap().len(), 2);
    assert_eq!(south["today"]["planning"], 2);
    assert_eq!(south["today"]["delivered"], 1);
    assert_eq!(south["today"]["known_tokens"], 32);
    assert_eq!(south["status"]["today_unaddressed"], 1);
    let other = read(&host, &other);
    assert_eq!(record(&other, &allowed)["outcome"], "delivered");
    assert_eq!(other["records"].as_array().unwrap().len(), 1);
}

#[test]
fn pause_is_durable_and_scoped_and_reconciles_an_already_handed_off_reply() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = bridge_room(&host, "paused-room", None, false);
    let other = bridge_room(&host, "open-room", None, false);
    host.fixed_group_planning(1);
    let model = external(&host, &room);
    let pending = ingress(
        &host,
        &room,
        "pending",
        "An answer may already be on its way.",
        true,
    );
    assert_eq!(pending["status"], "uncertain");
    assert_eq!(pending["action"]["text"], format!("{MODEL} live"));
    let before = read(&host, &room);
    assert_eq!(record(&before, &pending["event"])["outcome"], "uncertain");
    assert_eq!(before["today"]["uncertain"], 1);
    assert_eq!(before["today"]["delivered"], 0);
    let paused = accepted(host.post(&path(&room), pause(&before, 10)));
    assert_eq!(paused["status"]["reason"], "paused");
    assert_ne!(
        paused["status"]["pause_version"],
        before["status"]["pause_version"]
    );
    assert!(paused["status"]["paused_until"].as_i64().unwrap() > paused["now"].as_i64().unwrap());
    assert_eq!(host.post(&path(&room), pause(&before, 0)).status(), 409);
    assert!(read(&host, &other)["status"]["paused_until"].is_null());

    drop(host);
    let host = Host::start(dir.path());
    let restored = read(&host, &room);
    assert_eq!(restored["life"], before["life"]);
    assert_eq!(
        restored["status"]["paused_until"],
        paused["status"]["paused_until"]
    );
    assert_eq!(restored["records"], paused["records"]);
    assert_eq!(
        confirm(&host, &room, "pending")["status"]["delivered"],
        "accepted-pending"
    );
    assert_eq!(
        confirm(&host, &room, "pending")["status"]["delivered"],
        "accepted-pending"
    );
    let duplicate = ingress(
        &host,
        &room,
        "pending",
        "An answer may already be on its way.",
        true,
    );
    assert!(duplicate["action"].is_null());
    assert_eq!(model.count(), 1);

    let blocked = ingress(&host, &room, "paused", "A new invitation.", true);
    assert!(blocked["action"].is_null());
    delivered(
        &host,
        &other,
        "paused",
        "This source can still speak.",
        false,
    );
    assert_eq!(model.count(), 3);
    let current = read(&host, &room);
    held(&current, &blocked["event"], "paused");
    assert_eq!(current["today"]["uncertain"], 0);
    assert_eq!(current["today"]["delivered"], 1);
    assert_eq!(record(&current, &pending["event"])["outcome"], "delivered");
    let resumed = accepted(host.post(&path(&room), pause(&current, 0)));
    assert!(resumed["status"]["paused_until"].is_null());
    delivered(&host, &room, "resumed", "The source has resumed.", false);
    assert_eq!(model.count(), 4);
}

#[test]
fn participation_writes_require_current_daily_admin_authority() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let other = bridge_room(&host, "separate-source", None, false);
    let current = read(&host, &other);
    let mut policy = current["policy"].clone();
    policy["group_mode"] = json!("addressed");
    let update = configure(&current, &policy);
    assert_eq!(
        host.client
            .post(format!("{}{}", host.url, path(&other)))
            .bearer_auth(BRIDGE)
            .header("x-aionema-request", "console")
            .json(&update)
            .send()
            .unwrap()
            .status(),
        401
    );
    let source = "我会把蓝色星图带到集合点";
    let model = Endpoint::scripted(
        MODEL,
        vec![],
        vec![
            json!({"choice":"silence","learn":[{"kind":"memory","label":"蓝色星图","detail":source,"quote":source}]}),
        ],
    );
    model.install(&host, MODEL);
    activate_initial(&host, room, MODEL);
    host.send(room, "research-source", source, None);
    assert_eq!(model.count(), 1);
    assert!(
        host.catalog(room)
            .iter()
            .any(|entry| entry["detail"] == source)
    );
    accepted(host.post(
        &format!("/api/rooms/{room}/research/start"),
        json!({"experiment":"participation-contrast"}),
    ));
    assert_eq!(host.post(&path(&other), update.clone()).status(), 409);
    let research = read(&host, room);
    assert_eq!(host.post(&path(room), pause(&research, 10)).status(), 409);
    assert_eq!(
        host.post(&format!("/api/rooms/{room}/research/close"), json!({}))
            .status(),
        204
    );

    let rotated = accepted(host.post(&path(&other), update));
    let issued = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .args(["admin", "add", "rhythm-editor"])
        .env("AIONEMA_DATA", dir.path())
        .output()
        .unwrap();
    assert!(issued.status.success());
    let token = String::from_utf8(issued.stdout).unwrap();
    let cookie = host.login(token.split_whitespace().last().unwrap());
    assert!(
        Command::new(env!("CARGO_BIN_EXE_aionema"))
            .args(["admin", "revoke", "rhythm-editor"])
            .env("AIONEMA_DATA", dir.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        host.client
            .post(format!("{}{}", host.url, path(&other)))
            .header("cookie", cookie)
            .header("x-aionema-request", "console")
            .json(&configure(&rotated, &current["policy"]))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(read(&host, room)["policy"], policy);
}

struct Gate {
    entered: mpsc::Sender<()>,
    release: Mutex<Option<oneshot::Receiver<()>>>,
}

#[derive(Clone, Default)]
struct Script {
    choices: Arc<Vec<Value>>,
    planned: Arc<AtomicUsize>,
    attempted: Arc<AtomicUsize>,
    gate: Option<Arc<Gate>>,
}

async fn reply(State(script): State<Script>, Json(_): Json<Value>) -> Json<Value> {
    let index = script.planned.fetch_add(1, Ordering::Relaxed);
    if let Some(gate) = &script.gate {
        let release = gate.release.lock().unwrap().take();
        if let Some(release) = release {
            gate.entered.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(6), release)
                .await
                .unwrap()
                .unwrap();
        }
    }
    let result = script
        .choices
        .get(index)
        .cloned()
        .unwrap_or_else(|| json!({"choice":"reply","text":format!("{MODEL} live")}));
    Json(json!({
        "model":MODEL,
        "choices":[{"finish_reason":"stop","message":{"role":"assistant","content":result.to_string()}}],
        "usage":{"prompt_tokens":12,"completion_tokens":4,"total_tokens":16}
    }))
}

async fn send_group(State(script): State<Script>, Json(body): Json<Value>) -> Json<Value> {
    script.attempted.fetch_add(1, Ordering::Relaxed);
    match body["message"][0]["data"]["id"].as_str() {
        Some("2") => Json(json!({"status":"failed","retcode":100,"data":null})),
        Some("3") => Json(json!({"status":"ok","retcode":0,"data":{}})),
        other => panic!("unexpected OneBot send for {other:?}"),
    }
}

struct Service {
    url: String,
    script: Script,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Service {
    fn start(gate: Option<Gate>, choices: Vec<Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let script = Script {
            choices: Arc::new(choices),
            gate: gate.map(Arc::new),
            ..Script::default()
        };
        let routes = Router::new()
            .route("/v1/chat/completions", post(reply))
            .route("/send_group_msg", post(send_group))
            .with_state(script.clone());
        let (stop, closed) = oneshot::channel();
        let worker = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    axum::serve(listener, routes)
                        .with_graceful_shutdown(async {
                            let _ = closed.await;
                        })
                        .await
                        .unwrap();
                });
        });
        Self {
            url,
            script,
            stop: Some(stop),
            worker: Some(worker),
        }
    }

    fn install(&self, host: &Host, room: &str) {
        host.fixed_group_planning(1);
        accepted(host.post(
            "/api/profiles",
            json!({"name":MODEL,"config":{"provider":"openai_compatible","model":MODEL,
                "base_url":format!("{}/v1",self.url),"max_output_tokens":768},"key":"synthetic-private-key"}),
        ));
        activate_initial(host, room, MODEL);
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.worker.take().unwrap().join().unwrap();
    }
}

#[test]
fn model_decline_and_platform_rejection_and_uncertainty_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::start(None, vec![json!({"choice":"decline"})]);
    let host = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_ONEBOT_API_BASE", service.url.clone()),
            ("AIONEMA_ONEBOT_SELF_ID", "42".into()),
            (
                "AIONEMA_ONEBOT_SECRET",
                "synthetic-onebot-signing-secret".into(),
            ),
        ],
    );
    let room = accepted(host.post(
        "/api/rooms",
        json!({"platform":"onebot","account":"42","conversation":"77"}),
    ));
    let room = room["id"].as_str().unwrap();
    service.install(&host, room);

    let decline = accepted(signed_qq(&host, qq(1, json!("Decline this invitation."))));
    assert!(decline["accepted"].as_bool().unwrap());
    assert_eq!(service.script.attempted.load(Ordering::Relaxed), 0);
    let rejected = accepted(signed_qq(&host, qq(2, json!("Try the rejected send."))));
    assert!(rejected["status"]["rejected"].is_string());
    let update = qq(3, json!("Try the unconfirmed send."));
    let unknown = accepted(signed_qq(&host, update.clone()));
    assert_eq!(unknown["status"], "uncertain");
    assert_eq!(accepted(signed_qq(&host, update))["media"], "redelivery");
    assert_eq!(service.script.planned.load(Ordering::Relaxed), 3);
    assert_eq!(service.script.attempted.load(Ordering::Relaxed), 2);
    let view = read(&host, room);
    let declined = record(&view, &decline["event"]);
    assert_eq!(declined["planner"], "external");
    assert_eq!(declined["decision"], "decline");
    assert_eq!(record(&view, &rejected["event"])["outcome"], "rejected");
    assert_eq!(record(&view, &unknown["event"])["outcome"], "uncertain");
    assert_eq!(
        view["today"],
        json!({"messages":3,"planning":3,"delivered":0,"held":0,"uncertain":1,"known_tokens":48,"unmetered":0})
    );
}

#[test]
fn permission_change_while_external_planning_is_in_flight_vetoes_handoff() {
    change_during_planning(false);
}

#[test]
fn participation_change_does_not_invalidate_the_active_text_hook_pipeline() {
    change_during_planning(true);
}

fn change_during_planning(with_hooks: bool) {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = bridge_room(&host, "race-room", None, false);
    let (entered, waiting) = mpsc::channel();
    let (release, blocked) = oneshot::channel();
    let service = Service::start(
        Some(Gate {
            entered,
            release: Mutex::new(Some(blocked)),
        }),
        vec![],
    );
    service.install(&host, &room);

    if with_hooks {
        let list = || accepted(host.get("/api/plugins?q=demo.hooks"));
        if list()["python"] != true {
            return;
        }
        let demo = crate::plugins::native_example("hooks");
        assert_eq!(host.post("/api/plugins/import", demo).status(), 204);
        for action in ["install", "enable"] {
            let item = &list()["items"][0];
            let update = json!({"action":action,"key":item["key"],"version_token":item["version_token"],"confirm":true});
            assert_eq!(host.post("/api/plugins/manage", update).status(), 204);
        }
    }

    let view = read(&host, &room);
    let content = "A live proposal while group participation is being changed.";
    std::thread::scope(|thread| {
        let turn = thread.spawn(|| ingress(&host, &room, "racing", content, false));
        waiting.recv_timeout(Duration::from_secs(4)).unwrap();
        let mut policy = view["policy"].clone();
        policy["group_mode"] = json!("silent");
        let saved = host.post(&path(&room), configure(&view, &policy));
        release.send(()).unwrap();
        assert_eq!(accepted(saved)["policy"], policy);
        let response = turn.join().unwrap();
        assert!(response["action"].is_null(), "{response}");
        let live = read(&host, &room);
        let row = record(&live, &response["event"]);
        let reason = row["reason"].as_str().unwrap();
        assert!(
            matches!(reason, "settings_changed" | "group_silent"),
            "{row}"
        );
        held(&live, &response["event"], reason);
        assert_eq!(live["today"]["planning"], 1);
        assert_eq!(live["today"]["delivered"], 0);
        assert_eq!(live["today"]["uncertain"], 0);
        assert!(
            transcript(&host, &room)
                .as_array()
                .unwrap()
                .iter()
                .any(|line| line["text"] == content)
        );
    });
    assert_eq!(service.script.planned.load(Ordering::Relaxed), 1);
}

const BURST_WAIT_MS: u64 = 3_000;

#[test]
fn stale_console_drafts_never_move_to_another_life_or_operator() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/messages");
    let mut draft = json!({
        "id":"draft", "text":"A local test message.",
        "expected_life":state["life"], "expected_operator":"previous-operator"
    });
    assert_eq!(host.post(&path, draft.clone()).status(), 409);
    draft["expected_operator"] = state["operator"]["name"].clone();
    draft["expected_life"] = json!("00000000-0000-0000-0000-000000000000");
    assert_eq!(host.post(&path, draft.clone()).status(), 409);
    assert!(transcript(&host, room).as_array().unwrap().is_empty());
    draft["expected_life"] = state["life"].clone();
    assert_eq!(host.post(&path, draft).status(), 200);
}

pub(super) fn enable_burst_wait(host: &Host, room: &str) {
    let before = read(host, room);
    let mut policy = before["policy"].clone();
    policy["burst_wait_ms"] = json!(BURST_WAIT_MS);
    let changed = accepted(host.post(&path(room), configure(&before, &policy)));
    assert_eq!(changed["policy"]["burst_wait_ms"], BURST_WAIT_MS);
    let conversation = accepted(host.get(&format!("/api/rooms/{room}/messages")));
    assert_eq!(conversation["burst_wait_ms"], BURST_WAIT_MS);
}

pub(super) fn wait_for_queued(host: &Host, room: &str, id: &str) {
    let event = format!("chat/{room}/{id}");
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let view = read(host, room);
        if view["records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["event"] == event && row["outcome"] == "queued")
        {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{event} did not reach the reply window: {view}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn burst_message(room: &str, id: &str, speaker: &str, addressed: bool) -> Value {
    json!({
        "room":room,"id":id,"speaker":speaker,"display":"Mira",
        "text":format!("Synthetic turn {id}."),
        "addressed":addressed
    })
}

#[test]
fn burst_wait_plans_each_bridge_message_and_hands_off_only_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = bridge_room(&host, "burst-bridge", None, false);
    let model = burst_planner(&host, &room, 2, 4);
    let root = ingress(&host, &room, "anchor", "The chart is ready.", false);
    assert!(root["action"].is_object());
    confirm(&host, &room, "anchor");
    enable_burst_wait(&host, &room);

    let request = |id| {
        let mut body = burst_message(&room, id, "001", false);
        body["reply_to"] = json!({"event":root["event"],"from_subject":false});
        body
    };
    let submit = |id| host.bridge("/gateway/messages", request(id));
    let (first, second, last) = std::thread::scope(|thread| {
        let first = thread.spawn(|| submit("first"));
        wait_for_queued(&host, &room, "first");
        let repeat = submit("first");
        assert!(repeat["action"].is_null(), "{repeat}");
        assert!(repeat["status"].is_null(), "{repeat}");
        assert_eq!(repeat["waiting"], true);
        assert_eq!(model.count(), 2);

        let second = thread.spawn(|| submit("second"));
        wait_for_queued(&host, &room, "second");
        let last = submit("last");
        (first.join().unwrap(), second.join().unwrap(), last)
    });

    for previous in [first, second] {
        assert_eq!(previous["status"], "suppressed");
        assert!(previous["action"].is_null(), "{previous}");
        held(&read(&host, &room), &previous["event"], "continued");
    }
    assert_eq!(last["status"], "uncertain");
    assert!(last["action"].is_object(), "{last}");
    let context = model.last_chat_context();
    let history = context["chat"]["history"].as_array().unwrap();
    for text in ["Synthetic turn first.", "Synthetic turn second."] {
        assert!(
            history
                .iter()
                .any(|line| line["text"] == text && line["from_subject"] == false)
        );
    }
    // The only delivered reply in the quoted exchange is the original anchor.
    assert_eq!(
        history
            .iter()
            .filter(|line| line["from_subject"] == true)
            .count(),
        1
    );
    confirm(&host, &room, "last");
    assert!(submit("last")["action"].is_null());
    assert_eq!(model.count(), 4);
    let view = read(&host, &room);
    assert_eq!(record(&view, &last["event"])["outcome"], "delivered");
    assert_eq!(
        transcript(&host, &room)
            .as_array()
            .unwrap()
            .iter()
            .filter(|line| line["from_subject"] == false)
            .count(),
        4
    );
}

#[test]
fn burst_wait_distinguishes_topics_speakers_mentions_and_quote_targets() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let north = bridge_room(&host, "burst-topics", Some("north"), false);
    let south = bridge_room(&host, "burst-topics", Some("south"), false);
    host.fixed_group_planning(1);
    let model = external(&host, &north);
    let first = ingress(&host, &north, "root-a", "A note about maps.", false);
    let second = ingress(&host, &north, "root-b", "A note about telescopes.", false);
    enable_burst_wait(&host, &north);

    // Both authors have the same display name. The two quotes select different
    // targets, then the addressed reply repeats the second target.
    let cases = [
        (&north, "north-a", "001", false, None),
        (&north, "north-b", "002", false, None),
        (&south, "south-b", "002", false, None),
        (&north, "quote-a", "002", false, Some(&first["event"])),
        (&north, "quote-b", "002", false, Some(&second["event"])),
        (&north, "mention", "002", true, Some(&second["event"])),
    ];
    std::thread::scope(|thread| {
        let mut pending = Vec::new();
        let host = &host;
        for (room, id, speaker, addressed, target) in cases {
            let mut request = burst_message(room, id, speaker, addressed);
            if let Some(target) = target {
                request["reply_to"] = json!({"event":target,"from_subject":false});
            }
            pending.push(thread.spawn(move || host.bridge("/gateway/messages", request)));
            wait_for_queued(host, room, id);
        }
        let view = read(host, &south);
        accepted(host.post(&path(&south), pause(&view, 10)));
        for ((room, id, _, _, _), pending) in cases.into_iter().zip(pending) {
            let result = pending.join().unwrap();
            if id == "south-b" {
                assert_eq!(result["status"], "suppressed");
                assert!(result["action"].is_null(), "{result}");
                held(&read(host, room), &result["event"], "paused");
            } else {
                assert_eq!(result["status"], "uncertain", "{id}: {result}");
                assert!(result["action"].is_object(), "{id}: {result}");
            }
        }
    });
    assert_eq!(model.count(), 2 + cases.len());
}

#[test]
fn burst_wait_sends_only_one_signed_onebot_reply() {
    let dir = tempfile::tempdir().unwrap();
    let sends = with_onebot(dir.path(), |host| {
        let room = accepted(host.post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        ));
        let room = room["id"].as_str().unwrap();
        let model = burst_planner(host, room, 1, 2);
        enable_burst_wait(host, room);
        let start = qq(1, json!("The chart is ready."));
        let end = qq(2, json!("I left it on the telescope."));
        std::thread::scope(|thread| {
            let first = thread.spawn(|| accepted(signed_qq(host, start)));
            wait_for_queued(host, room, "1");
            let second = accepted(signed_qq(host, end.clone()));
            let first = first.join().unwrap();
            assert_eq!(first["status"], "suppressed");
            held(&read(host, room), &first["event"], "continued");
            assert!(second["status"]["delivered"].is_string(), "{second}");
            let replay = accepted(signed_qq(host, end));
            assert_eq!(replay["media"], "redelivery");
            assert_eq!(replay["status"], second["status"]);
        });
        assert_eq!(model.count(), 2);
    });
    assert_eq!(sends, 1);
}

#[test]
fn room_options_are_scoped_in_live_requests_and_can_return_to_inheritance() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let second = host
        .post("/api/rooms", json!({"conversation":"Mira","direct":true}))
        .json::<Value>()
        .unwrap();
    let direct = second["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/options");
    let request = |read: &Value, values: Value| {
        json!({
            "life":info["life"],"version":read["version"],"source_version":read["source_version"],"options":values
        })
    };
    let before = host
        .get(&path)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(before["effective"]["history_limit"], 12);
    let update = request(
        &before,
        json!({
            "alias":"Library desk","pinned":true,"prompt":"Use the local atlas vocabulary.",
            "history_limit":0,"burst_wait_ms":15, "pause_learning":true
        }),
    );
    let edited = host
        .post(&path, update.clone())
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(host.post(&path, update).status(), 409);
    assert_eq!(edited["effective"]["burst_wait_ms"], 15);
    let current = host.info();
    let row = current["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room)
        .unwrap();
    assert_eq!(row["alias"], "Library desk");
    assert_eq!(row["pinned"], true);
    assert!(!current.to_string().contains("local atlas vocabulary"));
    let messages = host
        .get(&format!("/api/rooms/{room}/messages?after="))
        .json::<Value>()
        .unwrap();
    assert_eq!(messages["burst_wait_ms"], 15);
    let planner = crate::bindings::Endpoint::scripted("planner", vec![], vec![]);
    planner.install(&host, "planner");
    crate::bindings::activate_initial(&host, room, "planner");
    host.send(room, "local", "Skyglass means violet tide.", None);
    let sent = planner.last_chat_context();
    assert_eq!(
        sent["chat"]["room_prompt"],
        "Use the local atlas vocabulary."
    );
    assert!(!sent.to_string().contains("Library desk"));
    assert!(host.catalog(room).is_empty());
    host.send(direct, "different", "Hello", None);
    assert!(
        planner.last_chat_context()["chat"]
            .get("room_prompt")
            .is_none()
    );
    drop(host);
    let host = Host::start(dir.path());
    let saved = host
        .get(&path)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(saved["options"], edited["options"]);
    let reset = host
        .post(&path, request(&saved, json!({})))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(reset["effective"], reset["defaults"]);
    assert_eq!(reset["options"]["prompt"], "");
    host.send(room, "reset", "Hi", None);
    assert!(
        planner.last_chat_context()["chat"]
            .get("room_prompt")
            .is_none()
    );
}
