//! Verify the console, bridge and signed OneBot reply paths against a loopback planner.
use super::bindings::{Endpoint, activate_initial};
use super::platforms::{qq, signed_qq, with_onebot};
use super::*;
mod topics;

const MODEL: &str = "reply-thread-fixture";

fn accepted(response: Response) -> Value {
    let status = response.status();
    let body = response.text().unwrap();
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn room(host: &Host, platform: &str, account: &str, name: &str) -> String {
    accepted(host.post(
        "/api/rooms",
        json!({"platform":platform,"account":account,"conversation":name}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn external(host: &Host, room: &str) -> Endpoint {
    let model = Endpoint::with_learning(MODEL, vec![]);
    model.install(host, MODEL);
    activate_initial(host, room, MODEL);
    model
}

fn anchor(event: &Value, from_subject: bool) -> Value {
    json!({"event":event,"from_subject":from_subject})
}

fn thread_request(host: &Host, room: &str, target: &Value) -> Response {
    host.client
        .get(format!("{}/api/rooms/{room}/thread", host.url))
        .header("cookie", &host.cookie)
        .query(target)
        .send()
        .unwrap()
}

fn messages(host: &Host, room: &str) -> Value {
    accepted(host.get(&format!("/api/rooms/{room}/messages")))["messages"].clone()
}

fn line<'a>(lines: &'a Value, target: &Value) -> &'a Value {
    lines
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row["event"] == target["event"] && row["from_subject"] == target["from_subject"]
        })
        .unwrap_or_else(|| panic!("missing {target} in {lines}"))
}

fn has_line(lines: &Value, target: &Value) -> bool {
    lines
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["event"] == target["event"] && row["from_subject"] == target["from_subject"])
}

fn bridge_body(room: &str, id: &str, speaker: &str, text: &str) -> Value {
    json!({
        "room":room,"id":id,"speaker":speaker,"display":"Mira","text":text,"addressed":true
    })
}

fn ask_bridge(host: &Host, body: Value) -> Response {
    host.client
        .post(format!("{}/gateway/messages", host.url))
        .bearer_auth(BRIDGE)
        .json(&body)
        .send()
        .unwrap()
}

fn confirm(host: &Host, room: &str, id: &str) {
    let receipt = format!("fixture-{id}");
    let result = host.bridge(
        "/gateway/receipts",
        json!({"room":room,"id":id,"receipt":receipt}),
    );
    assert_eq!(result["status"]["delivered"], receipt);
}

#[test]
fn bridge_resolves_member_and_subject_anchors_without_unrelated_group_discussion() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = room(&host, "bridge", "threads", "north-observatory");
    let model = external(&host, &room);

    let root_text = "The north field needs the blue star chart.";
    let root = host.bridge(
        "/gateway/messages",
        bridge_body(&room, "root", "011", root_text),
    );
    let root_member = anchor(&root["event"], false);
    confirm(&host, &room, "root");
    let initial = model.last_chat_context();
    assert!(initial["chat"].get("thread").is_none());

    let mut branch = bridge_body(
        &room,
        "branch",
        "022",
        "I will bring it to the north field.",
    );
    branch["reply_to"] = root_member.clone();
    let branch = host.bridge("/gateway/messages", branch);
    let branch_reply = anchor(&branch["event"], true);
    confirm(&host, &room, "branch");
    let member_input = model.last_chat_context();
    assert_eq!(member_input["question"]["speaker"], "022");
    assert_eq!(member_input["chat"]["thread"]["resolution"], "linked");
    assert_eq!(member_input["chat"]["referenced"]["text"], root_text);
    assert_eq!(member_input["chat"]["referenced"]["speaker"], "011");
    assert_eq!(member_input["chat"]["referenced"]["from_subject"], false);

    let mut unrelated = Vec::new();
    for index in 0..13 {
        let response = host.bridge(
            "/gateway/messages",
            bridge_body(
                &room,
                &format!("other-{index}"),
                if index % 2 == 0 { "011" } else { "022" },
                &format!("Unrelated transit schedule {index}."),
            ),
        );
        unrelated.push(anchor(&response["event"], false));
    }
    let ordinary = model.last_chat_context();
    assert!(ordinary["chat"].get("thread").is_none());
    assert!(!has_line(&ordinary["chat"]["history"], &root_member));

    let mut request = bridge_body(&room, "follow", "033", "Which chart was that?");
    request["reply_to"] = branch_reply.clone();
    let follow = host.bridge("/gateway/messages", request.clone());
    assert_eq!(follow["action"]["text"], format!("{MODEL} live"));
    let follow_member = anchor(&follow["event"], false);
    let context = model.last_chat_context();
    let chat = &context["chat"];
    assert_eq!(chat["thread"]["resolution"], "linked");
    assert_eq!(chat["thread"]["truncated"], false);
    assert_eq!(chat["referenced"]["event"], branch_reply["event"]);
    assert_eq!(chat["referenced"]["from_subject"], true);
    assert_eq!(chat["referenced"]["text"], format!("{MODEL} live"));
    assert!(chat["history"].as_array().unwrap().len() <= 12);
    assert_eq!(line(&chat["history"], &root_member)["text"], root_text);
    assert!(
        unrelated
            .iter()
            .all(|target| !has_line(&chat["history"], target)),
        "{chat}"
    );

    let transcript = messages(&host, &room);
    assert_eq!(line(&transcript, &follow_member)["reply_to"], branch_reply);
    let view = accepted(thread_request(&host, &room, &branch_reply));
    assert_eq!(view["life"], host.info()["life"]);
    assert_eq!(view["room"], room);
    assert_eq!(view["anchor"], branch_reply);
    assert_eq!(view["truncated"], false);
    for entry in [&root_member, &branch_reply, &follow_member] {
        assert!(has_line(&view["lines"], entry), "{view}");
    }
    assert!(
        unrelated
            .iter()
            .all(|target| !has_line(&view["lines"], target))
    );

    let calls = model.count();
    let replay = host.bridge("/gateway/messages", request.clone());
    assert_eq!(replay["event"], follow["event"]);
    assert!(replay["action"].is_null());
    request["reply_to"] = root_member;
    assert_eq!(ask_bridge(&host, request).status(), 409);
    assert_eq!(model.count(), calls);
    assert_eq!(messages(&host, &room), transcript);
}

#[test]
fn operator_replies_and_thread_reads_reject_foreign_unknown_and_erased_anchors() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let initial = host.info();
    let local = initial["rooms"][0]["id"].as_str().unwrap();
    let other = room(&host, "console", "local", "south-observatory");
    let model = external(&host, local);
    let local_path = format!("/api/rooms/{local}/messages");
    let root = host.send(local, "root", "The east dome opens at nine.", None);
    let root_event = &root["messages"][0]["event"];
    let root_member = anchor(root_event, false);
    let root_reply = anchor(root_event, true);
    assert!(has_line(&root["messages"], &root_reply));

    let seeded = host.send(&other, "root", "A different dome closes at six.", None);
    let foreign = anchor(&seeded["messages"][0]["event"], false);
    let unknown = anchor(&json!(format!("chat/{local}/unobserved")), false);
    let before = model.count();
    let forged = json!({"event":root_event,"from_subject":false,"text":"Injected quote"});
    for invalid in [foreign, unknown, forged] {
        assert!(
            thread_request(&host, local, &invalid)
                .status()
                .is_client_error()
        );
        assert!(
            host.post(
                &local_path,
                json!({"id":"follow","text":"Can you explain?","reply_to":invalid}),
            )
            .status()
            .is_client_error()
        );
    }
    assert_eq!(model.count(), before);
    assert_eq!(messages(&host, local), root["messages"]);
    assert_eq!(
        host.client
            .get(format!("{}/api/rooms/{local}/thread", host.url))
            .query(&root_member)
            .send()
            .unwrap()
            .status(),
        401
    );

    let linked = accepted(host.post(
        &local_path,
        json!({"id":"follow","text":"Can you explain?","reply_to":root_reply}),
    ));
    let rows = linked["messages"].as_array().unwrap();
    let follow_member = rows
        .iter()
        .find(|row| row["text"] == "Can you explain?" && row["from_subject"] == false)
        .unwrap();
    assert_eq!(follow_member["reply_to"], root_reply);
    let view = accepted(thread_request(&host, local, &root_member));
    assert!(has_line(&view["lines"], &root_reply));
    let context = model.last_chat_context();
    assert_eq!(context["chat"]["referenced"]["from_subject"], true);
    assert_eq!(context["chat"]["thread"]["resolution"], "linked");
    assert_eq!(model.count(), before + 1);

    let erased = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            local,
            root_event.as_str().unwrap(),
            initial["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        erased.status.success(),
        "{}",
        String::from_utf8_lossy(&erased.stderr)
    );
    let remaining = messages(&host, local);
    for invalid in [&root_member, &root_reply] {
        assert!(!has_line(&remaining, invalid));
        assert!(
            thread_request(&host, local, invalid)
                .status()
                .is_client_error()
        );
        assert!(
            host.post(
                &local_path,
                json!({"id":"after-erasure","text":"Try the erased quote.","reply_to":invalid}),
            )
            .status()
            .is_client_error()
        );
    }
    assert_eq!(model.count(), before + 1);
    assert_eq!(messages(&host, local), remaining);
}

#[test]
fn bridge_subject_anchor_becomes_available_only_after_confirmed_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = room(&host, "bridge", "threads", "bridge-receipts");
    let model = external(&host, &room);
    let first = host.bridge(
        "/gateway/messages",
        bridge_body(&room, "root", "011", "Are you ready to observe?"),
    );
    assert_eq!(first["status"], "uncertain");
    let pending = anchor(&first["event"], true);
    assert!(
        thread_request(&host, &room, &pending)
            .status()
            .is_client_error()
    );
    assert!(!has_line(&messages(&host, &room), &pending));

    let mut quote = bridge_body(&room, "quote", "022", "What did you mean?");
    quote["reply_to"] = pending.clone();
    let before = messages(&host, &room);
    assert!(ask_bridge(&host, quote.clone()).status().is_client_error());
    assert_eq!(model.count(), 1);
    assert_eq!(messages(&host, &room), before);

    confirm(&host, &room, "root");
    let ready = accepted(thread_request(&host, &room, &pending));
    assert_eq!(
        line(&ready["lines"], &pending)["text"],
        format!("{MODEL} live")
    );
    let result = accepted(ask_bridge(&host, quote));
    assert_eq!(result["status"], "uncertain");
    assert_eq!(model.count(), 2);
    assert_eq!(
        model.last_chat_context()["chat"]["referenced"]["event"],
        first["event"]
    );
    assert_eq!(
        line(&messages(&host, &room), &anchor(&result["event"], false))["reply_to"],
        pending
    );
}

#[test]
fn signed_onebot_quotes_use_platform_receipts_and_exclude_recalled_targets() {
    let dir = tempfile::tempdir().unwrap();
    with_onebot(dir.path(), |host| {
        let room = room(host, "onebot", "42", "77");
        host.fixed_group_planning(1);
        let model = external(host, &room);
        let text = "Private synthetic note for the telescope.";
        let opened = accepted(signed_qq(host, qq(1, json!(text))));
        let member = anchor(&opened["event"], false);
        let answer = anchor(&opened["event"], true);
        let receipt = opened["status"]["delivered"].as_str().unwrap();
        let platform_id = receipt.rsplit('/').next().unwrap();
        let mut quote = qq(
            2,
            json!(format!("[CQ:reply,id={platform_id}]Which telescope?")),
        );
        quote["user_id"] = json!(10);
        let replied = accepted(signed_qq(host, quote));
        assert!(replied["status"]["delivered"].is_string());
        let linked = model.last_chat_context();
        assert_eq!(linked["chat"]["thread"]["resolution"], "linked");
        assert_eq!(linked["chat"]["referenced"]["from_subject"], true);
        assert_eq!(linked["chat"]["referenced"]["event"], opened["event"]);
        let reply_member = anchor(&replied["event"], false);
        assert_eq!(
            line(&messages(host, &room), &reply_member)["reply_to"],
            answer
        );
        assert_eq!(line(&linked["chat"]["history"], &member)["text"], text);

        assert_eq!(
            accepted(signed_qq(
                host,
                json!({"post_type":"notice","notice_type":"group_recall","self_id":42,
                    "group_id":77,"user_id":9,"operator_id":9,"message_id":1,"time":102}),
            ))["recalled"],
            true
        );
        assert!(
            thread_request(host, &room, &member)
                .status()
                .is_client_error()
        );
        let after = accepted(signed_qq(
            host,
            qq(
                3,
                json!("[CQ:reply,id=1]Is that original note still available?"),
            ),
        ));
        assert_eq!(after["accepted"], true);
        let after_input = model.last_chat_context();
        assert_eq!(after_input["chat"]["thread"]["resolution"], "unavailable");
        assert!(after_input["chat"]["referenced"].is_null());
        assert!(!after_input["chat"].to_string().contains(text));
        assert!(!has_line(&messages(host, &room), &member));
        assert_eq!(model.count(), 3);
    });
}
