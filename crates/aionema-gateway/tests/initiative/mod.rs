//! Exercise the real scheduler with local chat completions and synthetic identities.
use super::bindings::{Endpoint, activate_initial};
use super::*;
use std::time::Instant;

fn accepted(response: Response) -> Value {
    let code = response.status();
    let body = response.text().unwrap();
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}
fn path(room: &str) -> String {
    format!("/api/rooms/{room}/initiative")
}
fn read(host: &Host, room: &str) -> Value {
    accepted(host.get(&path(room)))
}
fn log(host: &Host, room: &str) -> Value {
    accepted(host.get(&format!("/api/rooms/{room}/participation")))
}
fn lines(host: &Host, room: &str) -> Value {
    accepted(host.get(&format!("/api/rooms/{room}/messages")))["messages"].clone()
}
fn authorize(host: &Host, room: &str, enabled: bool) -> Value {
    let view = read(host, room);
    accepted(host.post(
        &path(room),
        json!({"life":view["life"],"version":view["version"],
        "action":"authorize","enabled":enabled}),
    ))
}

pub(super) fn install(host: &Host, room: &str, steps: Vec<Value>) -> Endpoint {
    configure(
        host,
        room,
        steps,
        json!({"opening_seconds":1,"follow_up_seconds":1,"window_seconds":20,"daily_limit":2}),
    )
}

fn configure(host: &Host, room: &str, steps: Vec<Value>, policy: Value) -> Endpoint {
    let model = Endpoint::scripted("initiative", vec![], steps);
    model.install(host, "initiative");
    activate_initial(host, room, "initiative");
    let view = read(host, room);
    assert_eq!(view["policy"]["opening_seconds"], 0);
    assert_eq!(view["policy"]["follow_up_seconds"], 0);
    assert_eq!(view["policy"]["commitments"], false);
    assert_eq!(view["policy"]["offset_minutes"], 0);
    assert_eq!(view["authorized"], false);
    let change = json!({"action":"configure","life":view["life"],"version":view["version"],
        "policy":policy});
    let configured = accepted(host.post(&path(room), change.clone()));
    assert_eq!(configured["blocked"], "unauthorized");
    assert_eq!(host.post(&path(room), change).status(), 409);
    assert_eq!(authorize(host, room, true)["authorized"], true);
    model
}
#[track_caller]
pub(super) fn until(mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(6);
    while !condition() {
        assert!(Instant::now() < end, "scheduled outcome did not arrive");
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn wait_survives_restart_and_a_timer_never_impersonates_an_inbound_message() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let model = install(
        &host,
        room,
        vec![
            json!({"choice":"wait"}),
            json!({"choice":"reply","text":"Did the clouds clear?"}),
            json!({"choice":"reply","text":"Good to hear."}),
            json!({"choice":"silence"}),
        ],
    );
    let first = host.send(room, "clouds", "I will check the sky.", None);
    assert_eq!(first["decision"], "wait");
    let context = model.last_chat_context();
    assert_eq!(context["chat"]["follow_up_seconds"], 1);
    assert!(context["chat"].get("commitments").is_none());
    let anchor = &first["messages"][0]["event"];
    let scheduled = read(&host, room);
    assert_eq!(scheduled["candidate"]["reason"], "follow_up");
    assert_eq!(scheduled["candidate"]["anchor"], *anchor);
    let path = format!("/api/rooms/{room}/messages");
    let cursor = accepted(host.get(&format!("{path}?after=")))["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let updates = format!("{path}?after={cursor}");
    assert_eq!(host.get(&updates).status(), 204);
    drop(host);
    let host = Host::start(dir.path());
    until(|| lines(&host, room).as_array().unwrap().len() == 2);
    let transcript = accepted(host.get(&updates))["messages"].clone();
    let follow = &transcript[1];
    assert_eq!(follow["text"], "Did the clouds clear?");
    assert_eq!(follow["from_subject"], true);
    assert_eq!(follow["initiative"], "follow_up");
    assert_eq!(
        follow["reply_to"],
        json!({"event":anchor,"from_subject":false})
    );
    let context = model.last_chat_context();
    assert_eq!(context["question"]["kind"]["type"], "initiative");
    assert_eq!(context["question"]["text"], "");
    assert_eq!(context["chat"]["referenced"]["event"], *anchor);
    assert_eq!(context["chat"]["history"].as_array().unwrap().len(), 1);
    let stats = log(&host, room);
    assert_eq!(stats["today"]["messages"], 1);
    assert_eq!(stats["today"]["initiatives"], 1);
    assert_eq!(stats["today"]["known_tokens"], 32);
    assert_eq!(stats["records"][0]["kind"], "follow_up");
    assert_eq!(stats["records"][0]["outcome"], "delivered");
    let review = host
        .client
        .get(format!("{}/api/rooms/{room}/reply-sources", host.url))
        .header("cookie", &host.cookie)
        .query(&[("event", follow["event"].as_str().unwrap())])
        .send()
        .unwrap();
    assert_eq!(accepted(review)["sources"][0]["event"], *anchor);
    let response=accepted(host.post(&format!("/api/rooms/{room}/messages"),
        json!({"id":"clear","text":"Yes!","reply_to":{"event":follow["event"],"from_subject":true}})));
    assert_eq!(
        response["messages"][2]["reply_to"]["event"],
        follow["event"]
    );
    assert_eq!(
        model.last_chat_context()["chat"]["referenced"]["text"],
        follow["text"]
    );
    let next = read(&host, room);
    assert_eq!(next["candidate"]["reason"], "opening", "{next}");
    until(|| log(&host, room)["records"][0]["decision"] == "silence");
    assert_eq!(model.count(), 4);
    assert_eq!(
        model.last_chat_context()["question"]["kind"]["reason"],
        "opening"
    );
    assert_eq!(lines(&host, room).as_array().unwrap().len(), 4);
    assert_eq!(read(&host, room)["blocked"], "daily_limit");
    assert_eq!(read(&host, room)["used_today"], 2);
    assert_eq!(log(&host, room)["today"]["messages"], 2);
}

#[test]
fn withdrawing_timer_permission_preserves_an_ordinary_reply_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let model = install(
        &host,
        room,
        vec![json!({"choice":"reply","text":"Here is the chart."})],
    );
    model.set_hold(true);
    let reply = std::thread::scope(|s| {
        let response = s.spawn(|| host.send(room, "chart", "May I have the chart?", None));
        until(|| model.count() == 1);
        assert_eq!(authorize(&host, room, false)["authorized"], false);
        model.set_hold(false);
        response.join().unwrap()
    });
    assert!(reply["delivery"]["delivered"].is_string());
    assert_eq!(reply["messages"][1]["text"], "Here is the chart.");
    assert!(read(&host, room)["candidate"].is_null());
    assert_eq!(model.count(), 1);
}

#[test]
fn revoke_during_planning_blocks_delivery_and_does_not_rearm_the_same_input() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let model = install(
        &host,
        room,
        vec![
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"Discard me."}),
        ],
    );
    let other = accepted(host.post(
        "/api/rooms",
        json!({"platform":"console","account":"local","conversation":"other"}),
    ));
    let other = other["id"].as_str().unwrap();
    let separate = read(&host, other);
    assert_eq!(separate["policy"]["opening_seconds"], 1);
    assert_eq!(separate["authorized"], false);
    assert_eq!(
        host.send(room, "first", "That was a fine evening.", None)["decision"],
        "silence"
    );
    model.set_hold(true);
    until(|| model.count() == 2);
    assert_eq!(authorize(&host, room, false)["authorized"], false);
    model.set_hold(false);
    until(|| log(&host, room)["records"][0]["outcome"] != "planning");
    assert_eq!(lines(&host, room).as_array().unwrap().len(), 1);
    assert_eq!(log(&host, room)["today"]["delivered"], 0);
    assert!(authorize(&host, room, true)["candidate"].is_null());
    assert_eq!(read(&host, room)["used_today"], 1);
}

fn bridge_room(host: &Host) -> String {
    accepted(host.post(
        "/api/rooms",
        json!({"platform":"bridge","account":"fixture","conversation":"north"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn confirm_once(host: &Host, room: &str, sent: &Value) {
    let receipt = json!({"room":room,"initiative":sent["event"],"receipt":"accepted-once"});
    let confirmed = host.bridge("/gateway/receipts", receipt.clone());
    assert_eq!(confirmed["status"]["delivered"], "accepted-once");
    assert_eq!(host.bridge("/gateway/receipts", receipt), confirmed);
}

#[test]
fn bridge_claims_one_action_and_confirms_the_timer_in_its_original_scope() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = &bridge_room(&host);
    let model = install(
        &host,
        room,
        vec![
            json!({"choice":"wait"}),
            json!({"choice":"reply","text":"Still there?"}),
        ],
    );
    let poll = || host.bridge("/gateway/initiative", json!({"room":room}));
    assert_eq!(
        host.post("/gateway/initiative", json!({"room":room}))
            .status(),
        401
    );
    let start=host.bridge("/gateway/messages",json!({"room":room,"id":"north-1","speaker":"m","display":"Mira","addressed":true,"text":"Back soon."}));
    assert!(start["action"].is_null());
    assert!(poll()["event"].is_null());
    until(|| read(&host, room)["blocked"].is_null());
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(poll);
        let b = poll();
        (a.join().unwrap(), b)
    });
    let sent = if a["action"].is_object() { &a } else { &b };
    assert_ne!(a["action"].is_object(), b["action"].is_object());
    assert_eq!(sent["status"], "uncertain");
    assert_eq!(sent["anchor"], start["event"]);
    assert_eq!(sent["reason"], "follow_up");
    assert_eq!(model.count(), 2);
    assert_eq!(lines(&host, room).as_array().unwrap().len(), 1);
    confirm_once(&host, room, sent);
    assert!(poll()["event"].is_null());
    assert_eq!(lines(&host, room)[1]["text"], "Still there?");
    assert_eq!(model.count(), 2);
}

fn track_commitments(host: &Host, room: &str, steps: Vec<Value>) -> Endpoint {
    configure(
        host,
        room,
        steps,
        json!({"opening_seconds":0,"follow_up_seconds":0,"commitments":true,
               "offset_minutes":60,"window_seconds":60,"daily_limit":5}),
    )
}

fn member(host: &Host, room: &str, id: &str, speaker: &str, text: &str) -> Value {
    let response = host.bridge(
        "/gateway/messages",
        json!({"room":room,"id":id,"speaker":speaker,"display":"Mira","addressed":true,"text":text}),
    );
    assert!(response["action"].is_null());
    response["event"].clone()
}

fn commitment<'a>(view: &'a Value, item: &str) -> &'a Value {
    view["commitments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["item"] == item)
        .unwrap_or_else(|| panic!("missing {item} in {view}"))
}

#[test]
fn commitments_wake_independently_after_rescheduling_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = &bridge_room(&host);
    let model = track_commitments(
        &host,
        room,
        vec![
            json!({"choice":"silence","commitments":[
                {"action":"add","item":"寄星图","when":"2秒后","after_seconds":2},
                {"action":"add","item":"借望远镜","when":"60秒后","after_seconds":60}]}),
            json!({"choice":"silence","commitments":[{"action":"reschedule","target":2,"when":"3秒后","after_seconds":3}]}),
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"星图寄了吗？"}),
            json!({"choice":"silence"}),
        ],
    );
    let plan = "我会2秒后寄星图，60秒后借望远镜。";
    let origin = member(&host, room, "plan", "01", plan);
    assert_eq!(model.last_chat_context()["chat"]["commitments"], json!([]));
    let moved = member(&host, room, "move", "01", "借望远镜改到3秒后。");
    let context = model.last_chat_context();
    let move_clock = context["chat"]["observed_at_ms"].as_i64().unwrap();
    assert_eq!(context["chat"]["offset_minutes"], 60);
    assert_eq!(context["chat"]["commitments"][0]["item"], "寄星图");
    assert_eq!(context["chat"]["commitments"][1]["item"], "借望远镜");
    member(&host, room, "aside", "02", "今天的云真好看。");
    assert_eq!(model.last_chat_context()["chat"]["commitments"], json!([]));
    assert_eq!(model.count(), 3);
    drop(host);

    let host = Host::start(dir.path());
    let view = read(&host, room);
    assert_eq!(commitment(&view, "寄星图")["anchor"], origin);
    let telescope = commitment(&view, "借望远镜");
    assert_eq!(telescope["origin"], origin);
    assert_eq!(telescope["anchor"], moved);
    assert_eq!(telescope["status"], "pending");
    let poll = || host.bridge("/gateway/initiative", json!({"room":room}));
    until(|| read(&host, room)["blocked"].is_null());
    let sent = poll();
    assert_eq!(sent["reason"], "commitment");
    assert_eq!(sent["anchor"], origin);
    assert_eq!(sent["action"]["text"], "星图寄了吗？");
    assert_eq!(sent["status"], "uncertain");
    let context = model.last_chat_context();
    assert_eq!(context["chat"]["referenced"]["event"], origin);
    assert_eq!(context["chat"]["commitments"].as_array().unwrap().len(), 1);
    assert_eq!(context["chat"]["commitments"][0]["item"], "寄星图");
    confirm_once(&host, room, &sent);
    let transcript = lines(&host, room);
    assert_eq!(transcript.as_array().unwrap().len(), 4);
    let changed_at = transcript[1]["at"].as_i64().unwrap();
    assert_eq!(move_clock, changed_at);
    assert_eq!(telescope["due_at"], changed_at + 3_000);
    assert_eq!(telescope["expires_at"], changed_at + 63_000);
    assert_eq!(transcript[3]["reply_to"]["event"], origin);
    assert_eq!(transcript[3]["initiative"], "commitment");
    let record = &log(&host, room)["records"][0];
    assert_eq!(record["kind"], "commitment");
    assert_eq!(record["outcome"], "delivered");

    until(|| read(&host, room)["blocked"].is_null());
    let silent = poll();
    assert_eq!(silent["anchor"], moved);
    assert!(silent["action"].is_null());
    assert_eq!(
        model.last_chat_context()["chat"]["commitments"][0]["item"],
        "借望远镜"
    );
    assert!(poll()["event"].is_null());
    assert_eq!(model.count(), 5);
}

#[test]
fn namesakes_only_edit_their_own_commitments_and_an_operator_can_dismiss_by_key() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = &bridge_room(&host);
    let model = track_commitments(
        &host,
        room,
        vec![
            json!({"choice":"silence","commitments":[{"action":"add","item":"订车票"}]}),
            json!({"choice":"silence","commitments":[
                {"action":"add","item":"买胶卷","when":"60秒后","after_seconds":60},
                {"action":"add","item":"充电","when":"晚些时候"}]}),
            json!({"choice":"silence","commitments":[{"action":"cancel","target":1}]}),
            json!({"choice":"silence","commitments":[{"action":"complete","target":1}]}),
        ],
    );
    member(&host, room, "ticket", "01", "我回头订车票。");
    let plan = "我会60秒后买胶卷，晚些时候充电。";
    member(&host, room, "film", "02", plan);
    assert_eq!(model.last_chat_context()["chat"]["commitments"], json!([]));
    member(&host, room, "cancel", "02", "我不买胶卷了。");
    member(&host, room, "done", "02", "充电完成了。");
    let context = model.last_chat_context();
    assert_eq!(context["chat"]["commitments"].as_array().unwrap().len(), 1);
    assert_eq!(context["chat"]["commitments"][0]["item"], "充电");
    let view = read(&host, room);
    let ticket = commitment(&view, "订车票");
    assert_eq!(ticket["speaker"], "01");
    assert_eq!(ticket["status"], "unscheduled");
    assert!(ticket["due_at"].is_null());
    assert_eq!(commitment(&view, "买胶卷")["status"], "cancelled");
    assert_eq!(commitment(&view, "充电")["status"], "completed");
    assert!(view["candidate"].is_null());
    let dismiss = json!({"action":"dismiss","life":view["life"],"version":view["version"],
                         "key":ticket["key"]});
    let adapter = host
        .client
        .post(format!("{}{}", host.url, path(room)))
        .header("x-aionema-request", "console")
        .bearer_auth(BRIDGE)
        .json(&dismiss)
        .send()
        .unwrap();
    assert_eq!(adapter.status(), 401);
    let mut stale = dismiss.clone();
    stale["version"] = json!(0);
    assert_eq!(host.post(&path(room), stale).status(), 409);
    let changed = accepted(host.post(&path(room), dismiss));
    assert_eq!(commitment(&changed, "订车票")["status"], "cancelled");
    assert_eq!(model.count(), 4);
}
