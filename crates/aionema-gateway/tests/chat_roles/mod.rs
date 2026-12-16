//! Real console requests, temporary Lives and synthetic loopback model services.
use super::*;
use bindings::Endpoint;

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
