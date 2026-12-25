//! Real console requests, temporary Lives and synthetic loopback model services.
use super::*;
use bindings::Endpoint;
mod language;

const CHAT: &str = "/api/model-tasks/chat";
const BIND: &str = "/api/model-tasks/chat/bind";
const PROBE: &str = "/api/model-tasks/chat/probe";
const TUNING: &str = "/api/model-tuning";

fn read(r: Response) -> Value {
    let code = r.status();
    let value: Value = r.json().unwrap();
    assert!(code.is_success(), "{code} {value}");
    assert!(!value.to_string().contains("synthetic-private-key"));
    value
}
fn reply(text: &str) -> Value {
    json!({"choice":"reply","text":text})
}
fn ticket(h: &Host, role: &str, name: &str) -> Value {
    let info = read(h.get(CHAT));
    let profile = info["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap();
    let probe = read(h.post(
        PROBE,
        json!({"life":info["life"],"role":role,"name":name,
        "generation":profile["generation"],"version":info[role]["version"]}),
    ));
    assert_eq!(probe["usage"]["total"], 16);
    json!({"role":role,"life":info["life"],"version":probe["version"],"probe_id":probe["probe_id"]})
}
pub(super) fn set(h: &Host, role: &str, name: &str) -> Value {
    let t = ticket(h, role, name);
    let response = read(h.post(BIND, t.clone()));
    assert_eq!(h.post(BIND, t).status(), 409);
    assert_eq!(response[role]["valid"], true);
    assert_eq!(response[role]["target"]["name"], name);
    response
}
fn inherit(h: &Host) {
    let info = read(h.get(CHAT));
    let view=read(h.post(BIND,json!({"life":info["life"],"role":"replyer","version":info["replyer"]["version"],"probe_id":null})));
    assert_eq!(view["replyer"]["mode"], "inherit");
    assert_eq!(view["replyer"]["target"], view["planner"]["target"]);
}

#[test]
fn separate_profiles_send_only_the_final_reply_and_charge_each_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let plan = Endpoint::scripted(
        "plan",
        vec![],
        vec![
            reply("Ready"),
            reply("outline"),
            json!({"choice":"silence"}),
            reply("not for delivery"),
            reply("one pass"),
        ],
    );
    let write = Endpoint::scripted(
        "write",
        vec![],
        vec![
            reply("Ready"),
            reply("hello from writer"),
            json!({"choice":"tool","tool":1,"arguments":{}}),
        ],
    );
    plan.install_protocol(&h, "plan", "openai");
    write.install_protocol(&h, "write", "gemini");
    assert_eq!(set(&h, "planner", "plan")["replyer"]["mode"], "inherit");
    assert_eq!(set(&h, "replyer", "write")["replyer"]["mode"], "explicit");
    let room_path = format!("/api/rooms/{room}/options");
    let opts = read(h.get(&room_path));
    read(h.post(
        &room_path,
        json!({
            "life":opts["life"],"version":opts["version"],"source_version":opts["source_version"],
            "options":{"prompt":"Keep units in kilometres.","alias":"private desk"}
        }),
    ));
    let r = h.send(&room, "first", "Welcome", None);
    assert_eq!(r["decision"]["reply"], "hello from writer");
    assert!(!r["messages"].to_string().contains("outline"));
    let request = write.request(1);
    let ctx: Value =
        serde_json::from_str(request["contents"][0]["parts"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ctx["reply_draft"], "outline");
    assert_eq!(ctx["chat"]["room_prompt"], "Keep units in kilometres.");
    assert!(!ctx.to_string().contains("private desk"));
    assert!(
        plan.request(1)
            .to_string()
            .contains("Keep units in kilometres.")
    );
    assert_eq!(ctx["question"]["text"], "Welcome");
    assert!(ctx["chat"].get("tools").is_none());
    let log = read(h.get(&format!("/api/rooms/{room}/participation")));
    assert_eq!(log["today"]["planning"], 2);
    assert_eq!(log["records"][0]["tokens"], 32);
    assert_eq!(log["today"]["known_tokens"], 32);
    assert!(log["records"][0].get("tool").is_none());
    h.send(&room, "first", "Welcome", None);
    assert_eq!(
        h.send(&room, "quiet", "Excuse me", None)["decision"],
        "silence"
    );
    assert_eq!((plan.count(), write.count()), (3, 2));
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(read(h.get(CHAT))["replyer"]["target"]["name"], "write");
    let bad = h.send(&room, "invalid", "Please continue", None);
    assert!(bad["decision"].is_null() && bad["delivery"].is_null());
    assert!(!bad["messages"].to_string().contains("not for delivery"));
    let log = read(h.get(&format!("/api/rooms/{room}/participation")));
    assert_eq!(log["today"]["planning"], 5);
    assert_eq!(log["today"]["known_tokens"], 80);
    write.install_protocol(&h, "write", "gemini");
    assert_eq!(read(h.get(CHAT))["replyer"]["valid"], false);
    assert_eq!(
        h.post(
            &format!("/api/rooms/{room}/messages"),
            json!({"id":"blocked","text":"Hello"})
        )
        .status(),
        409
    );
    assert_eq!((plan.count(), write.count()), (4, 3));
    inherit(&h);
    assert_eq!(
        h.send(&room, "joint", "Hi again", None)["decision"]["reply"],
        "one pass"
    );
    assert_eq!((plan.count(), write.count()), (5, 3));
}

#[test]
fn choosing_the_same_profile_twice_uses_two_independent_parameter_sets() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let endpoint = Endpoint::scripted(
        "shared",
        vec![],
        vec![
            reply("Ready"),
            reply("Ready"),
            reply("draft"),
            reply("final"),
        ],
    );
    endpoint.install(&h, "shared");
    bindings::activate_initial(&h, &room, "shared");
    let obsolete = ticket(&h, "replyer", "shared");
    for (role, temperature, effort) in [("chat", 0.15, "minimal"), ("replyer", 0.83, "medium")] {
        let view = read(h.get(TUNING));
        let changed = read(h.post(
            TUNING,
            json!({"life":view["life"],"version":view["version"],
                "name":"shared","generation":view["profiles"][0]["generation"],"task":role,
                "values":{"temperature":temperature,"reasoning_effort":effort}
            }),
        ));
        assert_eq!(
            changed["profiles"][0]["effective"][role]["temperature"],
            temperature
        );
    }
    assert_eq!(h.post(BIND, obsolete).status(), 409);
    set(&h, "replyer", "shared");
    let response = h.send(&room, "first", "Go", None);
    assert_eq!(response["decision"]["reply"], "final");
    assert_eq!(endpoint.count(), 4);
    for (index, temp, effort) in [(2, 0.15, "minimal"), (3, 0.83, "medium")] {
        assert_eq!(endpoint.request(index)["temperature"], temp);
        assert_eq!(endpoint.request(index)["reasoning_effort"], effort);
    }
}

#[test]
fn revoked_writer_cannot_finish_an_inflight_turn() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let plan = Endpoint::scripted("plan", vec![], vec![reply("draft only")]);
    let write = Endpoint::scripted("write", vec![], vec![reply("Ready"), reply("discard this")]);
    plan.install(&h, "plan");
    write.install(&h, "write");
    bindings::activate_initial(&h, &room, "plan");
    set(&h, "replyer", "write");
    write.set_hold(true);
    let result = std::thread::scope(|s| {
        let pending = s.spawn(|| h.send(&room, "raced", "Reply please", None));
        initiative::until(|| write.count() == 2);
        inherit(&h);
        write.set_hold(false);
        pending.join().unwrap()
    });
    assert!(result["delivery"].is_null() && result["decision"].is_null());
    assert!(!result["messages"].to_string().contains("discard this"));
    let log = read(h.get(&format!("/api/rooms/{room}/participation")));
    assert_eq!(log["today"]["known_tokens"], 32);
    assert_eq!(log["today"]["planning"], 2);
}

#[test]
fn the_planner_can_decline_after_a_tool_before_any_writer_is_called() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let item = || read(h.get("/api/plugins?q=starlight"))["items"][0].clone();
    if read(h.get("/api/plugins"))["python"] != true {
        return;
    }
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let plan = Endpoint::scripted(
        "plan",
        vec![],
        vec![
            json!({"choice":"tool","tool":1,"arguments":{}}),
            reply("draft with zero"),
            json!({"choice":"tool","tool":1,"arguments":{}}),
            json!({"choice":"silence"}),
        ],
    );
    let write = Endpoint::scripted("write", vec![], vec![reply("Ready"), reply("zero")]);
    plan.install(&h, "plan");
    write.install(&h, "write");
    bindings::activate_initial(&h, &room, "plan");
    set(&h, "replyer", "write");
    let learner = Endpoint::scripted("organizer", vec![], vec![]);
    learner.install(&h, "organizer");
    read(h.post(BIND, assignment(&h, "learner", "organizer")));
    for action in ["install", "enable"] {
        let p = item();
        assert_eq!(h.post("/api/plugins/manage",json!({"key":p["key"],"version_token":p["version_token"],"action":action,"confirm":true})).status(),204);
    }
    assert_eq!(
        h.send(&room, "tool", "How many stars?", None)["decision"]["reply"],
        "zero"
    );
    assert_eq!((plan.count(), write.count()), (2, 2));
    assert_eq!(plan.last_chat_context()["chat"]["tool_result"]["text"], "0");
    assert_eq!(write.last_chat_context()["reply_draft"], "draft with zero");
    assert_eq!(input_at(&plan, 0)["chat"]["tools"][0]["name"], "count");
    let context = write.last_chat_context();
    assert!(context["chat"].get("tools").is_none());
    assert_eq!(context["chat"]["tool_result"]["text"], "0");
    let log = read(h.get(&format!("/api/rooms/{room}/participation")));
    assert_eq!(log["records"][0]["tool"]["status"], "completed");
    assert_eq!(log["records"][0]["tool"]["calls"], 3);
    assert_eq!(log["today"]["known_tokens"], 48);
    assert_eq!(
        h.send(&room, "skip", "How many stars?", None)["decision"],
        "silence"
    );
    assert_eq!((plan.count(), write.count()), (4, 2));
    let next = read(h.get(&format!("/api/rooms/{room}/participation")));
    assert_eq!(next["today"]["planning"], 5);
    assert_eq!(next["today"]["known_tokens"], 80);
    assert_eq!(learner.count(), 0);
    assert_eq!(read(h.get(CHAT))["learner"]["today"]["calls"], 0);
}

#[test]
fn probes_stay_with_their_login_role_and_generation_after_a_direct_switch() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let plan = Endpoint::scripted("plan", vec![], vec![reply("first")]);
    let other = Endpoint::scripted("other", vec![], vec![reply("test"); 3]);
    plan.install(&h, "plan");
    other.install(&h, "other");
    bindings::activate_initial(&h, &room, "plan");
    let switch = ticket(&h, "planner", "other");
    assert_eq!(
        read(h.post(BIND, switch))["planner"]["target"]["name"],
        "other"
    );
    let back = assignment(&h, "planner", "plan");
    read(h.post(BIND, back));
    let original = ticket(&h, "replyer", "other");
    let mut forged = original.clone();
    forged["role"] = json!("planner");
    assert_eq!(h.post(BIND, forged).status(), 409);
    let prior = h.cookie.clone();
    h.cookie = h.login(ADMIN);
    assert_eq!(h.post(BIND, original.clone()).status(), 409);
    h.cookie = prior;
    other.install(&h, "other");
    assert_eq!(h.post(BIND, original).status(), 409);
    let view = read(h.get(CHAT));
    assert_eq!(view["planner"]["target"]["name"], "plan");
    assert_eq!(view["replyer"]["mode"], "inherit");
    assert_eq!(
        h.send(&room, "one", "Can we talk?", None)["decision"]["reply"],
        "first"
    );
    assert_eq!((plan.count(), other.count()), (1, 2));
}

#[test]
fn withdrawing_writer_permission_during_planning_prevents_the_second_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let plan = Endpoint::scripted("plan", vec![], vec![reply("not a final answer")]);
    let writer = Endpoint::scripted("write", vec![], vec![reply("Ready")]);
    plan.install(&h, "plan");
    writer.install(&h, "write");
    bindings::activate_initial(&h, &room, "plan");
    set(&h, "replyer", "write");
    plan.set_hold(true);
    let pending = std::thread::scope(|s| {
        let run = s.spawn(|| h.send(&room, "stale", "Check this", None));
        initiative::until(|| plan.count() == 1);
        inherit(&h);
        plan.set_hold(false);
        run.join().unwrap()
    });
    assert!(pending["decision"].is_null() && pending["delivery"].is_null());
    assert_eq!((plan.count(), writer.count()), (1, 1));
    let log = read(h.get(&format!("/api/rooms/{room}/participation")));
    assert_eq!(log["today"]["planning"], 1);
    assert_eq!(log["today"]["known_tokens"], 16);
}

fn assignment(h: &Host, role: &str, name: &str) -> Value {
    let chat = read(h.get(CHAT));
    let target = chat["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap();
    json!({"life":chat["life"],"role":role,"version":chat[role]["version"],
        "name":name,"generation":target["generation"],"planner_version":chat["planner"]["version"],
        "tuning_version":chat["tuning_version"]})
}

#[test]
fn assignments_need_current_pins_and_no_remote_call() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let a = Endpoint::scripted("first", vec![], vec![reply("old")]);
    let b = Endpoint::scripted("second", vec![], vec![reply("new draft")]);
    a.install(&h, "first");
    b.install(&h, "second");
    let assign = assignment(&h, "planner", "first");
    let mut invalid = assign.clone();
    invalid["generation"] = json!("unknown");
    assert_eq!(h.post(BIND, invalid).status(), 409);
    let mut mixed = assign.clone();
    mixed["probe_id"] = Value::Null;
    assert_eq!(h.post(BIND, mixed).status(), 422);
    read(h.post(BIND, assign));
    let old_writer = assignment(&h, "replyer", "first");
    let switch = assignment(&h, "planner", "second");
    assert_eq!(read(h.post(BIND, switch.clone()))["planner"]["version"], 2);
    assert_eq!(h.post(BIND, switch).status(), 409);
    assert_eq!(h.post(BIND, old_writer).status(), 409);
    assert_eq!(
        read(h.post(BIND, assignment(&h, "replyer", "first")))["replyer"]["mode"],
        "explicit"
    );
    read(h.post(BIND, assignment(&h, "replyer", "second")));
    inherit(&h);
    assert_eq!((a.count(), b.count()), (0, 0));
    let detail = read(h.get(&format!("/api/rooms/{room}/binding")));
    assert_eq!(detail["history"][0]["operation"], "assign");
    assert!(detail["history"][0]["review"].is_null());
    assert_eq!(
        h.send(&room, "first", "hello", None)["decision"]["reply"],
        "new draft"
    );
    let target = assignment(&h, "planner", "first");
    read(h.post(
        "/api/profiles/active",
        json!({"room":room,"name":"first","life":target["life"],
        "version":target["version"],"generation":target["generation"]}),
    ));
    assert_eq!(
        h.send(&room, "second", "hello again", None)["decision"]["reply"],
        "old"
    );
}

fn enqueue(h: &Host, initial: &Value, id: &str, text: &str, attachment: Option<&str>) -> String {
    let room = &initial["rooms"][0];
    let path = format!("/api/rooms/{}/submissions", room["id"].as_str().unwrap());
    let response = h.post(
        &path,
        json!({"id":id,"text":text,"attachment":attachment,
        "expected_life":initial["life"],"expected_operator":initial["operator"]["name"],
        "expected_source_version":room["version"]}),
    );
    assert_eq!(response.status(), 202);
    let response = read(response);
    format!("{path}/{}", response["ticket"].as_str().unwrap())
}

fn complete(h: &Host, ticket: &str) -> Value {
    let mut result = Value::Null;
    initiative::until(|| {
        result = read(h.get(ticket));
        result["pending"] == false
    });
    result
}

#[test]
fn queued_turns_continue_without_waiters_and_merge_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    h.fixed_group_planning(1);
    let initial = h.info();
    let room = initial["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/messages?after=");
    let model = console_planner(
        &h,
        room,
        vec![reply("One"), json!({"choice":"silence"}), reply("Three")],
    );
    model.set_hold(true);
    let first = enqueue(&h, &initial, "1", "one", None);
    initiative::until(|| model.count() == 1);
    let second = enqueue(&h, &initial, "2", "two", Some(PNG));
    let retry = enqueue(&h, &initial, "2", "two", Some(PNG));
    let third = enqueue(&h, &initial, "3", "three", None);
    assert_eq!(read(h.get(&first))["pending"], true);
    assert_eq!(read(h.get(&third))["pending"], true);
    assert_eq!(read(h.get(&path))["messages"][0]["text"], "one");
    let new_cookie = h.login(ADMIN);
    let prior = std::mem::replace(&mut h.cookie, new_cookie);
    assert_eq!(h.get(&first).status(), 404);
    h.cookie = prior;
    model.set_hold(false);
    assert_eq!(complete(&h, &third)["unavailable"], false);
    assert_eq!(complete(&h, &second)["decision"], "silence");
    assert_eq!(complete(&h, &retry)["decision"], "silence");
    assert!(!complete(&h, &first).to_string().contains("One"));
    let dialogue = read(h.get(&path));
    let lines = dialogue["messages"].as_array().unwrap();
    assert_eq!(
        lines
            .iter()
            .map(|line| line["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["one", "One", "two", "three", "Three"]
    );
    assert_eq!(lines[2]["media"]["digest"], png_digest());
    assert_eq!(model.count(), 3);
    let conflict = enqueue(&h, &initial, "2", "different", None);
    assert_eq!(complete(&h, &conflict)["failed"], 409);
    assert_eq!(model.count(), 3);
}

#[test]
fn switching_a_busy_planner_cancels_the_old_draft_and_releases_the_fifo() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    h.fixed_group_planning(1);
    let initial = h.info();
    let room = initial["rooms"][0]["id"].as_str().unwrap();
    let old = Endpoint::scripted("old", vec![], vec![reply("undeliverable")]);
    let new = Endpoint::scripted("new", vec![], vec![reply("active")]);
    old.install(&h, "old");
    new.install(&h, "new");
    bindings::activate_initial(&h, room, "old");
    let switch = assignment(&h, "planner", "new");
    old.set_hold(true);
    let first = enqueue(&h, &initial, "old", "first", None);
    initiative::until(|| old.count() == 1);
    read(h.post(BIND, switch));
    old.set_hold(false);
    let _ = complete(&h, &first);
    let next = enqueue(&h, &initial, "new", "second", None);
    assert_eq!(complete(&h, &next)["unavailable"], false);
    let dialogue = read(h.get(&format!("/api/rooms/{room}/messages?after=")));
    assert!(!dialogue.to_string().contains("undeliverable"));
    assert_eq!(
        dialogue["messages"].as_array().unwrap().last().unwrap()["text"],
        "active"
    );
    assert_eq!((old.count(), new.count()), (1, 1));
}

#[test]
fn queued_failures_do_not_repeat_model_calls_or_block_followups() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    h.fixed_group_planning(1);
    let initial = h.info();
    let room = initial["rooms"][0]["id"].as_str().unwrap();
    let model = console_planner(
        &h,
        room,
        vec![json!("not valid JSON"), reply("back online")],
    );
    let invalid = enqueue(&h, &initial, "invalid", "", Some("invalid base64"));
    assert_eq!(complete(&h, &invalid)["failed"], 400);
    let broken = enqueue(&h, &initial, "broken", "hello", None);
    assert_eq!(complete(&h, &broken)["failed"], 502);
    let duplicate = enqueue(&h, &initial, "broken", "hello", None);
    assert_eq!(complete(&h, &duplicate)["unavailable"], true);
    let next = enqueue(&h, &initial, "live", "continue", None);
    assert_eq!(complete(&h, &next)["unavailable"], false);
    let dialogue = read(h.get(&format!("/api/rooms/{room}/messages?after=")));
    assert_eq!(dialogue["messages"].as_array().unwrap().len(), 3);
    assert_eq!(model.count(), 2);
}

#[test]
fn search_assignment_is_owner_only_versioned_and_never_echoes_a_key() {
    const SEARCH: &str = "/api/model-tasks/search";
    const SAVE: &str = "/api/model-tasks/search/bind";
    const TEST: &str = "/api/model-tasks/search/probe";
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    let view = read(h.get(SEARCH));
    assert!(view["binding"].is_null());
    let life = &view["life"];
    let key = "synthetic-private-key";
    let mut update = json!({"life":life,"version":0,"key":key,"binding":{
        "provider":"keenable","max_results":3,"max_rounds":3,"daily_limit":5}});
    for (field, value) in [
        ("endpoint", json!("https://elsewhere.invalid")),
        ("provider", json!(key)),
        ("max_results", json!(6)),
        ("max_rounds", json!(0)),
        ("daily_limit", json!(1001)),
    ] {
        let mut bad = update.clone();
        bad["binding"][field] = value;
        let response = h.post(SAVE, bad);
        assert_eq!(response.status(), 400);
        assert!(!response.text().unwrap().contains(key));
    }
    let saved = read(h.post(SAVE, update.clone()));
    assert_eq!(saved["binding"], update["binding"]);
    assert_eq!(saved["version"], 1);
    assert_eq!(h.post(SAVE, update.clone()).status(), 409);
    assert_eq!(h.post(TEST, json!({"life":life,"version":0})).status(), 409);
    update["version"] = json!(1);
    update.as_object_mut().unwrap().remove("key");
    update["binding"]["provider"] = json!("deepseek");
    assert_eq!(h.post(SAVE, update.clone()).status(), 400);
    update["binding"]["provider"] = json!("keenable");
    update["binding"]["daily_limit"] = json!(3);
    assert_eq!(read(h.post(SAVE, update))["version"], 2);
    assert_eq!(read(h.get(SEARCH))["binding"]["daily_limit"], 3);
    assert_eq!(h.post(SAVE, json!({"life":life,"version":2})).status(), 400);
    let detach = json!({"life":life,"version":2,"binding":null});
    let owner = h.cookie.clone();
    let admin = aionema_gateway::config::Settings::open(&dir.path().join("console.db"))
        .unwrap()
        .add_admin("search-reviewer")
        .unwrap();
    h.cookie = h.login(&admin);
    assert_eq!(h.get(SEARCH).status(), 403);
    assert_eq!(h.post(SAVE, detach.clone()).status(), 403);
    assert_eq!(h.post(TEST, json!({"life":life,"version":2})).status(), 403);
    h.cookie = owner;
    assert!(read(h.post(SAVE, detach))["binding"].is_null());
    let db = rusqlite::Connection::open(dir.path().join("console.db")).unwrap();
    let record: String = db
        .query_row(
            "SELECT record FROM model_tasks WHERE task='web_search'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!record.contains(key));
}

#[test]
fn learner_runs_after_real_decisions_and_only_uses_the_current_senders_messages() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let other = read(host.post(
        "/api/rooms",
        json!({"conversation":"elsewhere","direct":true}),
    ));
    let sibling = other["id"].as_str().unwrap();
    let first = "我们到银河站碰头，慢慢来呀";
    let next = "我指的是天文馆。我喜欢乌龙茶。周五开会。";
    let planner = console_planner(
        &host,
        &room,
        vec![
            reply("unrelated reply"),
            json!({"choice":"reply","text":"private answer","learn":[{"kind":"memory","label":"银河站","quote":"银河站","detail":"planner guess"}]}),
            json!({"choice":"silence"}),
            json!({"choice":"silence","learn":[{"kind":"memory","label":"normal","quote":"normal","detail":"normal"}]}),
        ],
    );
    let learner = Endpoint::scripted(
        "organizer",
        vec![],
        vec![
            json!({"learn":[]}),
            json!({"learn":[]}),
            json!({"learn":[{"kind":"expression","label":"慢慢来呀","quote":first,"detail":"用放缓语气的句尾安慰对方"}]}),
            json!({"learn":[
                {"kind":"jargon","label":"银河站","anchor":1,"quote":"我指的是天文馆","detail":"这个会话中指天文馆"},
                {"kind":"person","label":"乌龙茶","quote":"我喜欢乌龙茶","detail":"tea","claim":{"predicate":"preference","value":"乌龙茶","positive":true}},
                {"kind":"memory","label":"周五","quote":"周五开会","detail":"meeting"},
                {"kind":"expression","label":"made up","quote":"made up","detail":"not present"}
            ]}),
        ],
    );
    learner.install(&host, "organizer");
    let tuning = read(host.get(TUNING));
    let pin = tuning["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "organizer")
        .unwrap();
    read(host.post(
        TUNING,
        json!({"life":tuning["life"],"version":tuning["version"],"task":"learner",
        "name":"organizer","generation":pin["generation"],"values":{"temperature":0.18}}),
    ));
    crate::persona::set_prompt_templates(
        &host,
        &room,
        json!({"learner":"Use the catalog fixture.","probe_learner":"Test the learner."}),
    );
    set(&host, "learner", "organizer");
    assert_eq!(
        learner.request(0)["messages"][0]["content"],
        "Test the learner."
    );
    let logs = read(host.get("/api/logs"));
    read(host.post(
        "/api/logs",
        json!({"life":logs["life"],"version":logs["version"],
        "level":"developer","max_mib":2,"days":2}),
    ));
    host.send(sibling, "else", "foreign source", None);
    initiative::until(|| read(host.get(CHAT))["learner"]["today"]["tokens"] == 16);
    learner.set_hold(true);
    let result = host.send(&room, "first", first, None);
    assert_eq!(result["decision"]["reply"], "private answer");
    initiative::until(|| learner.count() == 3);
    assert!(host.catalog(&room).is_empty());
    let poll = format!("/api/rooms/{room}/messages?after=");
    let before = read(host.get(&poll));
    learner.set_hold(false);
    initiative::until(|| host.catalog(&room).len() == 1);
    let after = read(host.get(&poll));
    assert_ne!(before["catalog_revision"], after["catalog_revision"]);
    assert_eq!(before["messages"], after["messages"]);
    assert_eq!(
        after["catalog_revision"],
        read(host.get(&format!("/api/rooms/{room}/catalog")))["catalog_revision"]
    );
    let path = format!("/api/rooms/{room}/turn-trace?event=chat/{room}/first");
    let trace = read(host.get(&path));
    let saved = trace["steps"].as_array().unwrap().last().unwrap();
    assert_eq!(saved["role"], "learner");
    assert_eq!(saved["status"], "completed");
    assert_eq!(saved["saved"], 1);
    assert_eq!(saved["usage"]["total"], 16);
    assert!(saved["finished_at_ms"].as_i64() >= saved["at_ms"].as_i64());
    assert_eq!(
        host.send(&room, "second", next, None)["decision"],
        "silence"
    );
    initiative::until(|| read(host.get(CHAT))["learner"]["today"]["tokens"] == 48);
    let input = learner.last_chat_context();
    assert_eq!(input["current"], next);
    assert_eq!(input["history"], json!([{"position":1,"text":first}]));
    assert!(!input.to_string().contains("private answer"));
    assert!(!input.to_string().contains("foreign source"));
    assert_eq!(learner.request(3)["temperature"], 0.18);
    assert_eq!(
        learner.request(3)["messages"][0]["content"],
        "Use the catalog fixture."
    );
    assert!(
        !learner.request(3)["messages"][1]
            .to_string()
            .contains("catalog fixture")
    );
    let items = host.catalog(&room);
    assert_eq!(items.len(), 4, "{items:?}");
    let slang = items.iter().find(|v| v["kind"] == "jargon").unwrap();
    assert_eq!(slang["evidence"].as_array().unwrap().len(), 2);
    assert_eq!(slang["detail"], "这个会话中指天文馆");
    assert!(
        items
            .iter()
            .any(|v| v["kind"] == "memory" && v["detail"] == "周五开会")
    );
    assert!(
        items
            .iter()
            .any(|v| v["kind"] == "person" && v["detail"] == "我喜欢乌龙茶")
    );
    let roles = read(host.get(CHAT));
    assert_eq!(roles["learner"]["today"]["saved"], 4);
    let visible = || {
        read(host.get("/api/logs"))["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["has_bodies"] == true)
            .cloned()
            .collect::<Vec<_>>()
    };
    initiative::until(|| visible().iter().filter(|e| e["role"] == "learner").count() == 3);
    let entries = visible();
    assert_eq!(entries.iter().filter(|e| e["role"] == "planner").count(), 3);
    let newest = entries.iter().find(|e| e["role"] == "learner").unwrap();
    let log_path = format!(
        "/api/logs/{}?life={}",
        newest["id"],
        logs["life"].as_str().unwrap()
    );
    let body = read(host.get(&log_path));
    assert!(body["request"].as_str().unwrap().contains(next));
    assert!(!body.to_string().contains("foreign source"));
    read(host.post(BIND,json!({"life":roles["life"],"role":"learner","version":roles["learner"]["version"],"probe_id":null})));
    assert!(host.get(&log_path).status().is_client_error());
    host.send(&room, "third", "normal", None);
    assert!(host.catalog(&room).iter().any(|v| v["label"] == "normal"));
    assert_eq!((planner.count(), learner.count()), (4, 4));
}

#[test]
fn learner_waits_for_confirmed_delivery_and_discards_results_after_source_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let registration=read(host.post("/api/rooms",json!({"platform":"bridge","account":"fixture","conversation":"arena","mode":"active","life":host.info()["life"]})));
    let room = registration["id"].as_str().unwrap();
    let _planner = console_planner(
        &host,
        room,
        vec![reply("answer"), reply("answer"), reply("answer")],
    );
    let learned = json!({"learn":[{"kind":"memory","label":"Saturday","quote":"Saturday","detail":"Saturday"}]});
    let learner = Endpoint::scripted(
        "organizer",
        vec![],
        vec![
            json!({"learn":[]}),
            learned.clone(),
            learned.clone(),
            learned,
        ],
    );
    learner.install(&host, "organizer");
    set(&host, "learner", "organizer");
    let message = |id: &str, speaker: &str| {
        host.bridge("/gateway/messages",json!({"room":room,"id":id,"speaker":speaker,"display":"anonymous","text":"Saturday","addressed":true}))
    };
    let confirm = |id: &str| {
        host.bridge(
            "/gateway/receipts",
            json!({"room":room,"id":id,"receipt":"delivered"}),
        )
    };
    assert_eq!(message("m1", "alice")["status"], "uncertain");
    assert!(message("m1", "alice")["action"].is_null());
    assert_eq!(learner.count(), 1);
    confirm("m1");
    initiative::until(|| host.catalog(room).len() == 1);
    confirm("m1");
    assert_eq!(learner.count(), 2);
    learner.set_hold(true);
    message("m2", "bob");
    confirm("m2");
    initiative::until(|| learner.count() == 3);
    assert_eq!(learner.last_chat_context()["history"], json!([]));
    let view = read(host.get("/api/sources"));
    let changed = sources::set_mode(&host, &view, room, "receive_only");
    sources::set_mode(&host, &changed, room, "active");
    learner.set_hold(false);
    initiative::until(|| read(host.get(CHAT))["learner"]["today"]["failed"] == 1);
    assert_eq!(host.catalog(room).len(), 1);
    learner.set_hold(true);
    message("m3", "alice");
    confirm("m3");
    initiative::until(|| learner.count() == 4);
    let path = format!("/api/rooms/{room}/cleanup");
    let preview = read(host.get(&path));
    read(host.post(&path, json!({"action":"clear","preview":preview})));
    learner.set_hold(false);
    assert!(host.catalog(room).is_empty());
    assert_eq!(read(host.get(CHAT))["learner"]["today"]["calls"], 0);
}

#[test]
fn learner_never_promotes_a_held_or_withdrawn_message_or_an_invalid_answer() {
    let dir = tempfile::tempdir().unwrap();
    platforms::with_onebot(dir.path(), |h| {
        let registration = read(h.post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        ));
        let room = registration["id"].as_str().unwrap();
        let _planner = console_planner(
            h,
            room,
            vec![
                json!({"choice":"silence","meaning":{"privacy":"hold"}}),
                json!({"choice":"silence"}),
                json!({"choice":"silence"}),
                json!({"choice":"silence"}),
                json!({"choice":"silence"}),
                json!({"choice":"silence"}),
            ],
        );
        let valid = json!({"learn":[{"kind":"jargon","label":"spark","quote":"spark","detail":"local term"}]});
        let learner = Endpoint::scripted(
            "organizer",
            vec![],
            vec![
                valid.clone(),
                valid.clone(),
                json!({"choice":"reply","text":"injected","learn":[]}),
                valid.clone(),
                valid,
            ],
        );
        learner.install(h, "organizer");
        read(h.post(BIND, assignment(h, "learner", "organizer")));
        let send = |id, text: &str| {
            read(platforms::signed_qq(
                h,
                platforms::qq(id, json!(format!("[CQ:at,qq=42]{text}"))),
            ))
        };
        let recall = |id| {
            read(platforms::signed_qq(
                h,
                json!({"post_type":"notice","notice_type":"group_recall","self_id":42,
            "group_id":77,"user_id":9,"operator_id":9,"message_id":id,"time":102}),
            ))
        };
        send(1, "private material");
        send(2, "spark");
        initiative::until(|| h.catalog(room).len() == 1);
        assert_eq!(learner.count(), 1);
        assert_eq!(learner.last_chat_context()["history"], json!([]));
        assert_eq!(recall(2)["recalled"], true);
        assert!(h.catalog(room).is_empty());
        learner.set_hold(true);
        send(3, "spark");
        initiative::until(|| learner.count() == 2);
        assert_eq!(recall(3)["recalled"], true);
        learner.set_hold(false);
        send(4, "spark");
        initiative::until(|| read(h.get(CHAT))["learner"]["today"]["tokens"] == 48);
        assert!(h.catalog(room).is_empty());
        let policy = read(h.get("/api/learning-settings"));
        let mut settings = policy["settings"].clone();
        settings["jargon"]["learn"] = json!(false);
        read(h.post(
            "/api/learning-settings",
            json!({"version":policy["version"],"settings":settings}),
        ));
        send(5, "spark");
        initiative::until(|| read(h.get(CHAT))["learner"]["today"]["tokens"] == 64);
        assert!(h.catalog(room).is_empty());
        assert!(
            !learner.last_chat_context()["allowed"]
                .as_array()
                .unwrap()
                .contains(&json!("jargon"))
        );
        learner.install(h, "organizer");
        assert_eq!(read(h.get(CHAT))["learner"]["valid"], false);
        send(6, "spark");
        assert_eq!(learner.count(), 4);
    });
}

#[test]
fn learner_restarts_only_unsent_work_and_coalesces_wakes_without_losing_messages() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let _planner = console_planner(&host, &room, vec![json!({"choice":"silence"}); 8]);
    let learner = Endpoint::scripted("organizer", vec![], vec![json!({"learn":[]}); 8]);
    learner.install(&host, "organizer");
    read(host.post(BIND, assignment(&host, "learner", "organizer")));
    host.send(&room, "done", "settled", None);
    initiative::until(|| read(host.get(CHAT))["learner"]["today"]["tokens"] == 16);
    learner.set_hold(true);
    host.send(&room, "running", "in flight", None);
    initiative::until(|| learner.count() == 2);
    for id in ["one", "two", "three"] {
        host.send(&room, id, id, None);
    }
    assert_eq!(learner.count(), 2);
    drop(host);
    learner.set_hold(false);
    let host = Host::start(dir.path());
    initiative::until(|| read(host.get(CHAT))["learner"]["today"]["tokens"] == 64);
    assert_eq!(learner.count(), 5);
    for (i, id) in ["one", "two", "three"].iter().enumerate() {
        assert_eq!(input_at(&learner, i + 2)["current"], *id);
    }
    learner.set_hold(true);
    host.send(&room, "four", "four", None);
    initiative::until(|| learner.count() == 6);
    host.send(&room, "five", "five", None);
    host.send(&room, "six", "six", None);
    learner.set_hold(false);
    initiative::until(|| read(host.get(CHAT))["learner"]["today"]["tokens"] == 112);
    assert_eq!(learner.count(), 8);
    assert_eq!(input_at(&learner, 6)["current"], "five");
    assert_eq!(input_at(&learner, 7)["current"], "six");
}

#[test]
fn learner_reconfiguration_fences_running_and_pending_work_before_the_next_wake() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let _planner = console_planner(&host, &room, vec![json!({"choice":"silence"}); 3]);
    let learner = Endpoint::scripted("organizer", vec![], vec![json!({"learn":[]}); 3]);
    learner.install(&host, "organizer");
    read(host.post(BIND, assignment(&host, "learner", "organizer")));
    learner.set_hold(true);
    host.send(&room, "running", "old", None);
    initiative::until(|| learner.count() == 1);
    host.send(&room, "pending", "pending", None);
    let tuning = read(host.get(TUNING));
    read(host.post(
        TUNING,
        json!({"life":tuning["life"],"version":tuning["version"],"task":"learner",
        "values":{"temperature":0.29}}),
    ));
    learner.set_hold(false);
    host.send(&room, "fresh", "fresh", None);
    initiative::until(|| read(host.get(CHAT))["learner"]["today"]["tokens"] == 32);
    assert_eq!(learner.count(), 2);
    assert_eq!(input_at(&learner, 1)["current"], "fresh");
    assert_eq!(input_at(&learner, 1)["history"], json!([]));
    assert_eq!(learner.request(1)["temperature"], 0.29);
    assert_eq!(read(host.get(CHAT))["learner"]["today"]["failed"], 1);
}
