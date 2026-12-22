//! Source access and spending through authenticated HTTP with synthetic chats.
use super::{initiative::until, participation::external, *};

const SOURCES: &str = "/api/sources";

#[track_caller]
pub(super) fn accepted(response: Response) -> Value {
    let status = response.status();
    let body = response.text().unwrap();
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn room_scope(topic: &str, mode: &str, life: &Value) -> Value {
    json!({"platform":"bridge","account":"source-fixture","conversation":"observatory",
        "topic":topic,"life":life,"mode":mode})
}

pub(super) fn source<'a>(view: &'a Value, room: &str) -> &'a Value {
    row(&view["sources"], room)
}

fn row<'a>(list: &'a Value, room: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == room)
        .unwrap_or_else(|| panic!("missing room {room} in {list}"))
}

fn request(view: &Value, room: &str, mode: &str) -> Value {
    json!({"life":view["life"],"version":source(view, room)["version"],"mode":mode})
}

pub(super) fn set_mode(host: &Host, view: &Value, room: &str, mode: &str) -> Value {
    accepted(host.post(&format!("{SOURCES}/{room}"), request(view, room, mode)))
}

fn input(room: &str, id: &str, text: &str, addressed: bool) -> Value {
    json!({"room":room,"id":id,"text":text,"addressed":addressed,"speaker":"001","display":"Mira"})
}

fn transcript(host: &Host, room: &str) -> Value {
    accepted(host.get(&format!("/api/rooms/{room}/messages")))["messages"].clone()
}

#[test]
fn chat_processing_tracks_the_versioned_source_without_changing_room_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let life = host.info()["life"].clone();
    let north = accepted(host.post("/api/rooms", room_scope("north", "receive_only", &life)));
    let other = accepted(host.post("/api/rooms", room_scope("south", "active", &life)));
    let id = north["id"].as_str().unwrap();
    let path = format!("/api/rooms/{id}/options");
    let settings = |view: &Value| {
        json!({
            "life": life, "source_version": view["source_version"], "version": view["version"],
            "options": {"prompt":"Use the atlas.", "group_planning":{"min_probability":17,"max_probability":49},
                "mode":"addressed", "pause_learning":true}
        })
    };
    let before = accepted(host.get(&path));
    assert_eq!(before["source_mode"], "receive_only");
    let saved = accepted(host.post(&path, settings(&before)));
    assert_eq!(saved["source_mode"], "receive_only");
    let sources = accepted(host.get(SOURCES));
    let enabled = set_mode(&host, &sources, id, "active");
    let on = accepted(host.get(&path));
    assert_eq!(on["source_mode"], "active");
    assert_eq!(on["source_version"], source(&enabled, id)["version"]);
    assert_eq!(on["options"], saved["options"]);
    assert_eq!(host.post(&path, settings(&saved)).status(), 409);
    let disabled = set_mode(&host, &enabled, id, "receive_only");
    let off = accepted(host.get(&path));
    assert_eq!(off["source_mode"], "receive_only");
    assert_eq!(off["source_version"], source(&disabled, id)["version"]);
    assert_eq!(off["version"], saved["version"]);
    assert_eq!(off["options"], saved["options"]);
    let sibling = source(&disabled, other["id"].as_str().unwrap());
    assert_eq!(sibling["mode"], "active");
    assert_eq!(sibling["version"], other["version"]);
    let stopped = set_mode(&host, &disabled, id, "disabled");
    assert_eq!(host.get(&path).status(), 403);
    assert_eq!(
        host.post(&format!("{SOURCES}/{id}"), request(&disabled, id, "active"))
            .status(),
        409
    );
    assert_eq!(source(&stopped, id)["mode"], "disabled");
}

#[test]
fn source_modes_keep_history_and_receipts_while_counting_only_accepted_work() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let initial = accepted(host.get(SOURCES));
    let life = &initial["life"];
    assert_eq!(life, &host.info()["life"]);
    assert_eq!(
        initial["learning"],
        accepted(host.get("/api/learning-settings"))["settings"]
    );
    assert_eq!(initial["budgets"]["initiative"]["enabled"], false);
    assert_eq!(initial["budgets"]["visual"]["used"], 0);
    assert_eq!(initial["budgets"]["strict"], Value::Null);

    let north = accepted(host.post("/api/rooms", room_scope("north", "active", life)));
    let north = north["id"].as_str().unwrap();
    let registration = room_scope("south", "receive_only", life);
    let south = accepted(host.post("/api/rooms", registration.clone()));
    assert_eq!(south["mode"], "receive_only");
    let south_id = south["id"].as_str().unwrap();
    let listed = host.info();
    let room = row(&listed["rooms"], south_id);
    assert_eq!(room["mode"], south["mode"]);
    assert_eq!(room["version"], south["version"]);
    let same = accepted(host.post("/api/rooms", registration.clone()));
    assert_eq!(same, south);
    let mut conflicting = registration;
    conflicting["mode"] = json!("active");
    assert_eq!(host.post("/api/rooms", conflicting).status(), 409);

    host.fixed_group_planning(1);
    let model = external(&host, north);
    let rhythm_path = format!("/api/rooms/{north}/participation");
    let rhythm = accepted(host.get(&rhythm_path));
    let mut policy = rhythm["policy"].clone();
    policy["group_daily_limit"] = json!(1);
    let rhythm = accepted(host.post(
        &rhythm_path,
        json!({"action":"configure","life":life,"version":rhythm["version"],"policy":policy}),
    ));
    let initiative_path = format!("/api/rooms/{north}/initiative");
    let initiative = accepted(host.get(&initiative_path));
    accepted(host.post(
        &initiative_path,
        json!({"action":"authorize","life":life,"version":initiative["version"],"enabled":true}),
    ));
    let first = input(north, "first", "The northern chart is ready.", false);
    let pending = host.bridge("/gateway/messages", first.clone());
    assert!(pending["action"].is_object(), "{pending}");
    let revision = accepted(host.get(SOURCES));
    assert_eq!(source(&revision, north)["initiative_authorized"], true);
    assert_eq!(source(&revision, north)["today"]["uncertain"], 1);
    assert_eq!(source(&revision, south_id)["planner"], "off");

    let expression = "我的口头禅是到点收星";
    for (id, body) in [("learn", expression), ("control", "/source")] {
        let accepted = host.bridge("/gateway/messages", input(south_id, id, body, true));
        assert!(accepted["event"].is_string(), "{accepted}");
        assert!(accepted["action"].is_null(), "{accepted}");
    }
    assert_eq!(model.count(), 1);
    assert!(host.catalog(south_id).is_empty());
    assert!(
        transcript(&host, south_id)
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line["text"] == expression)
    );
    assert!(!model.last_chat_context().to_string().contains(expression));

    accepted(host.post(
        &rhythm_path,
        json!({"action":"pause","life":life,"version":rhythm["status"]["pause_version"],"minutes":10}),
    ));
    let muted = host.bridge(
        "/gateway/messages",
        input(north, "muted", "The roof is closing.", true),
    );
    assert!(muted["action"].is_null(), "{muted}");
    let paused = accepted(host.get(SOURCES));
    let north_view = source(&paused, north);
    assert_eq!(north_view["reason"], "paused");
    assert_eq!(north_view["planner"], "external");
    assert_eq!(north_view["today"]["held"], 1);
    assert_eq!(model.count(), 2);

    let disabled = set_mode(&host, &paused, north, "disabled");
    let north_view = source(&disabled, north);
    assert_eq!(north_view["mode"], "disabled");
    assert_eq!(north_view["can_send"], false);
    assert_eq!(north_view["initiative_authorized"], false);
    assert_eq!(source(&disabled, south_id)["version"], south["version"]);
    assert_eq!(
        host.post(
            &format!("{SOURCES}/{north}"),
            request(&paused, north, "active")
        )
        .status(),
        409
    );
    drop(host);

    let host = Host::start(dir.path());
    let restored = accepted(host.get(SOURCES));
    assert_eq!(source(&restored, north)["mode"], "disabled");
    assert_eq!(source(&restored, north)["version"], north_view["version"]);
    let history = transcript(&host, north);
    assert!(
        history
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line["event"] == pending["event"])
    );
    let mut stopped = input(north, "stopped", "This source is stopped.", true);
    stopped["attachment"] = json!("ignore this undecodable attachment");
    let skipped = host.bridge("/gateway/messages", stopped);
    assert_eq!(skipped["accepted"], false);
    assert_eq!(skipped["reason"], "source_disabled");
    assert_eq!(transcript(&host, north), history);
    let receipt = host.bridge(
        "/gateway/receipts",
        json!({"room":north,"id":"first","receipt":"first-delivered"}),
    );
    assert_eq!(receipt["status"]["delivered"], "first-delivered");
    let final_view = accepted(host.get(SOURCES));
    assert_eq!(final_view["planner"], "external");
    assert!(
        !final_view
            .to_string()
            .contains("The northern chart is ready.")
    );
    assert_eq!(
        final_view["today"],
        json!({"messages":4,"planning":2,"initiatives":0,"delivered":1,"held":1,
            "uncertain":0,"known_tokens":32,"unmetered":0})
    );
    for room in [north, south_id] {
        let row = source(&final_view, room);
        assert_eq!(row["group_limit"], 1);
        assert_eq!(row["group_used"], 1);
    }
    let south_today = &source(&final_view, south_id)["today"];
    assert_eq!(south_today["messages"], 2);
    assert_eq!(south_today["planning"], 0);
    let resumed = set_mode(&host, &final_view, north, "active");
    assert_eq!(source(&resumed, north)["initiative_authorized"], false);
    assert!(host.bridge("/gateway/messages", first)["action"].is_null());
    assert_eq!(model.count(), 2);
}

#[test]
fn revoking_source_access_fences_a_model_call_even_after_immediate_restoration() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let life = host.info()["life"].clone();
    let registered = accepted(host.post("/api/rooms", room_scope("race", "active", &life)));
    let room = registered["id"].as_str().unwrap();
    let model = external(&host, room);
    let view = accepted(host.get(SOURCES));
    let message = input(room, "race", "Could you read the chart?", true);
    model.set_hold(true);
    let response = std::thread::scope(|thread| {
        let turn = thread.spawn(|| host.bridge("/gateway/messages", message.clone()));
        until(|| model.count() == 1);
        let changed = set_mode(&host, &view, room, "receive_only");
        set_mode(&host, &changed, room, "active");
        model.set_hold(false);
        turn.join().unwrap()
    });
    assert!(response["action"].is_null(), "{response}");
    assert_eq!(transcript(&host, room).as_array().unwrap().len(), 1);
    assert!(host.bridge("/gateway/messages", message)["action"].is_null());
    let view = accepted(host.get(SOURCES));
    assert_eq!(source(&view, room)["today"]["planning"], 1);
    assert_eq!(source(&view, room)["today"]["known_tokens"], 16);
    assert_eq!(model.count(), 1);
    // The global settings did not change. Editing an unrelated destination
    // cannot invalidate a prepared reply that used no shared material.
    let unrelated = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    model.set_hold(true);
    let fresh = std::thread::scope(|thread| {
        let next = thread.spawn(|| {
            host.bridge(
                "/gateway/messages",
                input(room, "fresh", "And the new chart?", true),
            )
        });
        until(|| model.count() == 2);
        set_mode(&host, &view, &unrelated, "disabled");
        model.set_hold(false);
        next.join().unwrap()
    });
    assert!(fresh["action"].is_object(), "{fresh}");
    assert_eq!(model.count(), 2);
}

#[test]
fn source_changes_require_the_current_life_and_a_daily_administrator() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other = accepted(host.post("/api/rooms", room_scope("other", "active", &info["life"])));
    let other = other["id"].as_str().unwrap();
    let view = accepted(host.get(SOURCES));
    let update = request(&view, room, "disabled");
    let path = format!("{SOURCES}/{room}");
    for method in [reqwest::Method::GET, reqwest::Method::POST] {
        let endpoint = if method == reqwest::Method::GET {
            SOURCES
        } else {
            &path
        };
        assert_eq!(
            host.client
                .request(method, format!("{}{endpoint}", host.url))
                .bearer_auth(BRIDGE)
                .header("x-aionema-request", "console")
                .json(&update)
                .send()
                .unwrap()
                .status(),
            401
        );
    }
    let mut wrong_life = update.clone();
    wrong_life["life"] = json!("00000000-0000-0000-0000-000000000000");
    assert!(host.post(&path, wrong_life).status().is_client_error());
    let model = super::bindings::Endpoint::scripted(
        "scope-fixture",
        vec![],
        vec![
            json!({"choice":"silence","learn":[{"kind":"memory","label":"蓝色星图",
            "detail":"蓝色星图","quote":"我会把蓝色星图带到集合点"}]}),
            json!({"choice":"silence"}),
        ],
    );
    model.install(&host, "scope-fixture");
    super::bindings::activate_initial(&host, room, "scope-fixture");
    host.send(room, "research-source", "我会把蓝色星图带到集合点", None);
    assert!(
        host.catalog(room)
            .iter()
            .any(|row| row["label"] == "蓝色星图")
    );
    assert_eq!(model.count(), 1);
    accepted(host.post(
        &format!("/api/rooms/{room}/research/start"),
        json!({"experiment":"source-permission-contrast"}),
    ));
    assert_eq!(host.post(&path, update).status(), 409);
    let researching = accepted(host.get(SOURCES));
    assert_eq!(source(&researching, room)["mode"], "active");
    assert_eq!(source(&researching, room)["editable"], false);
    assert_eq!(source(&researching, other)["editable"], true);
    let independent = set_mode(&host, &researching, other, "disabled");
    assert_eq!(source(&independent, other)["mode"], "disabled");
    assert_eq!(source(&independent, room)["mode"], "active");
    assert_eq!(
        host.post(&format!("/api/rooms/{room}/research/close"), json!({}))
            .status(),
        204
    );
    let restricted = set_mode(&host, &accepted(host.get(SOURCES)), room, "receive_only");
    assert_eq!(source(&restricted, room)["can_send"], false);
    assert!(
        host.post(
            &format!("/api/rooms/{room}/messages"),
            json!({"id":"not-accepted","text":"This composer is disabled."}),
        )
        .status()
        .is_client_error()
    );
    assert!(
        transcript(&host, room)
            .as_array()
            .unwrap()
            .iter()
            .all(|line| { line["text"] != "This composer is disabled." })
    );
    let restored = set_mode(&host, &restricted, room, "active");
    let old = source(&view, room)["version"].clone();
    let path_chat = format!("/api/rooms/{room}/messages");
    let mut stale = json!({"id":"prior-send","text":"This draft predates the permission change.",
        "expected_source_version":old});
    assert_eq!(host.post(&path_chat, stale.clone()).status(), 409);
    let refreshed = accepted(host.get(&format!("{path_chat}?after=")));
    assert_eq!(refreshed["mode"], "active");
    assert_eq!(refreshed["version"], source(&restored, room)["version"]);
    stale["expected_source_version"] = refreshed["version"].clone();
    assert_eq!(model.count(), 1);
    assert_eq!(host.post(&path_chat, stale).status(), 200);
    assert_eq!(model.count(), 2);
    assert_eq!(host.post("/api/logout", json!({})).status(), 204);
    assert_eq!(
        host.post(&path, request(&restricted, room, "active"))
            .status(),
        401
    );
}

#[test]
fn the_strict_daily_budget_keeps_reservations_separate_from_reported_usage() {
    use aionema_gateway::{WallClock, life_path, resolve};
    use aionema_runtime::{
        Choice, Clock, Context, EVENT_VERSION, Event, EventKind, Model, TokenQuote,
        store::{
            Ledger,
            attention::{Limits, Policy},
        },
    };
    struct Offline;
    impl Model for Offline {
        fn token_quote(&self, _: &Context) -> Result<TokenQuote, String> {
            Ok(TokenQuote {
                input: 3,
                max_output: 7,
            })
        }
        fn decide(&mut self, _: &Context) -> Result<Choice, String> {
            Ok(Choice::Silence)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let add = |topic| {
        accepted(host.post("/api/rooms", room_scope(topic, "active", &info["life"])))["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let north = add("north");
    let south = add("south");
    let mut db = Ledger::open(life_path(dir.path())).unwrap();
    let scope = resolve(&db, &north).unwrap();
    db.configure_attention(
        Policy::MentionsOnly,
        Limits {
            retained_bytes: 100_000,
            conversation_bytes: 80_000,
            checkpoint_bytes: 200_000,
            hot_bytes: 8_192,
            turn_tokens: 20,
            online_tokens_per_day: 100,
            calls_per_group_per_day: 5,
            unaddressed_replies_per_group_per_day: 3,
            background_jobs_per_day: 4,
            background_tokens_per_day: 500,
            batch_ms: 0,
            window_ms: 10_000,
        },
        &WallClock,
    )
    .unwrap();
    db.observe(
        Event {
            id: "test-opportunity".into(),
            scope,
            version: EVENT_VERSION,
            speaker: "sample-member".into(),
            text: "Synthetic reservation".into(),
            platform_time: None,
            kind: EventKind::Question {
                key: None,
                addressed: true,
                deadline: WallClock.now() + 10_000,
            },
        },
        &WallClock,
    )
    .unwrap();
    db.decide("test-opportunity", &WallClock, &mut Offline)
        .unwrap();
    let view = accepted(host.get(SOURCES));
    let strict = &view["budgets"]["strict"];
    assert_eq!(strict["tokens"], json!({"used":10,"limit":100}));
    assert_eq!(strict["background_jobs"]["limit"], 4);
    assert_eq!(strict["background_tokens"]["limit"], 500);
    for topic in [&north, &south] {
        assert_eq!(
            source(&view, topic)["strict_calls"],
            json!({"used":1,"limit":5})
        );
    }
    assert_eq!(
        source(&view, info["rooms"][0]["id"].as_str().unwrap())["strict_calls"]["used"],
        0
    );
    assert_eq!(view["today"]["known_tokens"], 0);
    assert!(!view.to_string().contains("Synthetic reservation"));
}

#[test]
fn an_unbound_bridge_never_learns_or_retries_an_old_observation_after_binding() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let initial = host.info();
    let scope = accepted(host.post("/api/rooms", room_scope("raw", "active", &initial["life"])));
    let room = scope["id"].as_str().unwrap();
    let body = input(room, "before", "Moonbell means the end of a shift.", true);
    let first = host.bridge("/gateway/messages", body.clone());
    assert!(first["action"].is_null(), "{first}");
    assert!(host.catalog(room).is_empty());
    let db = aionema_runtime::store::Ledger::open_read_only(aionema_gateway::life_path(dir.path()))
        .unwrap();
    let event = first["event"].as_str().unwrap();
    let snapshot = db.snapshot().unwrap();
    assert!(!snapshot.needs_plan(event));
    assert!(!snapshot.queued_reply(event));
    assert_eq!(snapshot.event(event).unwrap().text, body["text"]);
    let model = super::bindings::Endpoint::scripted(
        "late-binding",
        vec![],
        vec![
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"Decision from the new planner","learn":[{"kind":"jargon",
            "label":"Moonbell","quote":"Moonbell means the end of a shift.","detail":"the end of a shift"}]}),
        ],
    );
    model.install(&host, "late-binding");
    host.fixed_group_planning(1);
    super::bindings::activate_initial(&host, room, "late-binding");
    assert!(host.bridge("/gateway/messages", body.clone())["action"].is_null());
    assert_eq!(model.count(), 0);
    let mut next = body.clone();
    next["id"] = "silent".into();
    assert!(host.bridge("/gateway/messages", next.clone())["action"].is_null());
    assert_eq!(model.count(), 1);
    assert!(host.catalog(room).is_empty());
    next["id"] = "reply".into();
    next["addressed"] = false.into();
    let proposal = host.bridge("/gateway/messages", next);
    assert_eq!(proposal["action"]["text"], "Decision from the new planner");
    assert_eq!(model.count(), 2);
    assert_eq!(
        model.last_chat_context()["question"]["kind"]["addressed"],
        false
    );
    assert!(
        host.catalog(room)
            .iter()
            .any(|entry| entry["label"] == "Moonbell")
    );
    assert!(!db.snapshot().unwrap().needs_plan(event));
}

#[test]
fn cleanup_is_versioned_scoped_and_deleted_chats_only_return_on_explicit_restore() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other = accepted(host.post(
        "/api/rooms",
        room_scope("other", "receive_only", &info["life"]),
    ));
    let other = other["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/cleanup");
    let other_path = format!("/api/rooms/{other}/cleanup");
    let get = |url: &str| accepted(host.get(url));
    let before = get(&path);
    assert_eq!(before["messages"], 0);
    host.send(room, "old", "Synthetic previous turn", Some(PNG));
    host.bridge(
        "/gateway/messages",
        input(other, "surviving", "Other original", false),
    );
    let clear = |v: &Value| json!({"action":"clear","preview":v});
    assert_eq!(host.post(&path, clear(&before)).status(), 409);
    let preview = get(&path);
    assert_eq!(preview["messages"], 1);
    assert_eq!(preview["media"], 1);
    assert!(!preview.to_string().contains("Synthetic previous turn"));
    assert_eq!(host.post(&other_path, clear(&preview)).status(), 409);
    let mut forged = preview.clone();
    forged["learned"] = json!(48);
    assert_eq!(host.post(&path, clear(&forged)).status(), 409);
    let cleared = accepted(host.post(&path, clear(&preview)));
    assert_eq!(cleared["deleted"], false);
    assert_eq!(cleared["erasure"]["removed_media"], 1);
    assert_eq!(transcript(&host, room), json!([]));
    assert_eq!(transcript(&host, other)[0]["text"], "Other original");
    assert_eq!(host.post(&path, clear(&preview)).status(), 409);
    host.send(room, "new", "Fresh turn", None);
    let again = get(&path);
    assert_eq!(again["messages"], 1);
    let deleted = accepted(host.post(&path, json!({"action":"delete","preview":again})));
    assert_eq!(deleted["deleted"], true);
    assert_eq!(
        host.get(&format!("/api/rooms/{room}/messages")).status(),
        404
    );
    assert!(
        host.info()["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["id"] != room)
    );
    let sources = get(SOURCES);
    assert_eq!(source(&sources, room)["deleted"], true);
    assert_eq!(source(&sources, room)["mode"], "disabled");
    let restored = set_mode(&host, &sources, room, "active");
    assert_eq!(source(&restored, room)["deleted"], false);
    assert_eq!(transcript(&host, room), json!([]));
    assert_eq!(transcript(&host, other)[0]["text"], "Other original");
}

#[test]
fn the_only_chat_can_be_deleted_without_losing_the_life_or_the_source_controls() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let id = info["rooms"][0]["id"].as_str().unwrap();
    let url = format!("/api/rooms/{id}/cleanup");
    let preview = accepted(host.get(&url));
    assert_eq!(
        host.client
            .get(format!("{}{url}", host.url))
            .bearer_auth(BRIDGE)
            .send()
            .unwrap()
            .status(),
        401
    );
    accepted(host.post(&url, json!({"action":"delete","preview":preview})));
    assert_eq!(host.info()["rooms"], json!([]));
    assert_eq!(host.info()["life"], info["life"]);
    let sources = accepted(host.get(SOURCES));
    let fresh = accepted(host.post("/api/rooms", json!({"conversation":"New"})));
    assert_eq!(host.info()["rooms"][0]["id"], fresh["id"]);
    assert_eq!(source(&sources, id)["deleted"], true);
}
