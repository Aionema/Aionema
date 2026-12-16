//! Signed and authenticated loopback adapters. Every selected history line
//! comes from a distinct native ledger row, including both sides of one event.
use super::*;

fn say(target: Value) -> Value {
    json!({"choice":"reply","text":"fixture answer","reply_to":target})
}

#[test]
fn signed_onebot_explicit_replies_bind_the_original_or_delivered_side_once() {
    let dir = tempfile::tempdir().unwrap();
    let (h, server) = onebot_host(dir.path());
    let room: Value = h
        .post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let id = room["id"].as_str().unwrap();
    let model = planner(
        &h,
        id,
        vec![
            say(json!("current")),
            say(json!(1)),
            say(json!(2)),
            say(json!("none")),
        ],
    );
    let mut origin = None;
    for (offset, remote) in [Some("41"), Some("41"), Some("1001"), None]
        .into_iter()
        .enumerate()
    {
        let mut msg = qq(41 + offset as i64, json!("[CQ:at,qq=42]payload"));
        msg["user_id"] = json!(9 + offset);
        let sent: Value = signed_qq(&h, msg.clone())
            .error_for_status()
            .unwrap()
            .json()
            .unwrap();
        assert!(sent["status"]["delivered"].is_string(), "{sent}");
        origin.get_or_insert(sent["event"].clone());
        let segments = server.api.requests.lock().unwrap().last().unwrap().1["message"].clone();
        if let Some(remote) = remote {
            assert_eq!(segments[0], json!({"type":"reply","data":{"id":remote}}));
        } else {
            assert_eq!(segments.as_array().unwrap().len(), 1);
            assert_eq!(segments[0]["type"], "text");
        }
        let replay: Value = signed_qq(&h, msg)
            .error_for_status()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(replay["media"], "redelivery");
        assert_eq!(server.count("/send_group_msg"), offset + 1);
        assert_eq!(model.count(), offset + 1);
    }
    let history: Value = h.get(&format!("/api/rooms/{id}/messages")).json().unwrap();
    let answers = history["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|line| line["from_subject"] == true)
        .collect::<Vec<_>>();
    assert_eq!(answers.len(), 4);
    for (i, side) in [false, false, true].into_iter().enumerate() {
        assert_eq!(
            answers[i]["reply_to"],
            json!({"event":origin,"from_subject":side})
        );
    }
    assert!(answers[3].get("reply_to").is_none());
}

#[test]
fn telegram_explicit_quotes_and_standalone_media_stay_in_the_forum_topic() {
    let dir = tempfile::tempdir().unwrap();
    let server = PlatformServer::start(&dir.path().join("unused"));
    let h = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_TELEGRAM_BOT_TOKEN", BOT_TOKEN.into()),
            ("AIONEMA_TELEGRAM_WEBHOOK_SECRET", TG_SECRET.into()),
            ("AIONEMA_TELEGRAM_USERNAME", "asterbot".into()),
            ("AIONEMA_TELEGRAM_API_BASE", server.url.clone()),
        ],
    );
    let room: Value = h
        .post(
            "/api/rooms",
            json!({"platform":"telegram","account":"123456","conversation":"-77","topic":"55"}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let digest = format!("{:x}", Sha256::digest(STANDARD.decode(PNG).unwrap()));
    let model = planner(
        &h,
        room["id"].as_str().unwrap(),
        vec![
            say(json!("current")),
            say(json!(2)),
            say(json!("none")),
            sticker("fixture", &digest),
            json!({"choice":"sticker","digest":digest,"text":"","reply_to":1}),
            json!({"choice":"sticker","digest":digest,"text":"","reply_to":"none"}),
        ],
    );
    for (i, want) in [Some(71), Some(1001), None, None, Some(71), None]
        .into_iter()
        .enumerate()
    {
        let mut m = telegram_message(71 + i as i64);
        m["message_thread_id"] = json!(55);
        let entities = json!([{"type":"mention","offset":0,"length":9}]);
        if i == 3 {
            m["photo"] = json!([{"file_id":"known-photo","file_size":128}]);
            m["caption"] = json!("@asterbot fixture");
            m["caption_entities"] = entities;
        } else {
            m["text"] = json!("@asterbot fixture");
            m["entities"] = entities;
        }
        let sent = tg(&h, m.clone());
        assert_eq!(model.count(), i + 1);
        if i == 3 {
            assert_eq!(sent["media"], "stored");
            continue;
        }
        assert!(sent["status"]["delivered"].is_string(), "{sent}");
        let (endpoint, body, _) = server.api.requests.lock().unwrap().last().unwrap().clone();
        assert_eq!(body["message_thread_id"], 55);
        assert_eq!(body["chat_id"], -77);
        if i > 3 {
            assert!(endpoint.ends_with("/sendPhoto"));
            assert_eq!(body["photo"], "known-photo");
        } else {
            assert!(endpoint.ends_with("/sendMessage"))
        }
        if let Some(remote) = want {
            assert_eq!(body["reply_parameters"]["message_id"], remote);
        } else {
            assert!(body.get("reply_parameters").is_none());
        }
        assert_eq!(tg(&h, m)["media"], "redelivery");
    }
    assert_eq!(server.count("/sendPhoto"), 2);
    assert_eq!(server.count("/sendMessage"), 3);
}

#[test]
fn bridge_returns_native_targets_but_never_accepts_a_model_supplied_event_id() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room: Value = h
        .post(
            "/api/rooms",
            json!({"platform":"bridge","account":"test","conversation":"quotes"}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let id = room["id"].as_str().unwrap();
    let model = planner(
        &h,
        id,
        vec![
            say(json!("current")),
            say(json!(2)),
            say(json!("none")),
            say(json!({"event":"fake","from_subject":true})),
        ],
    );
    let body = |i: usize| json!({"room":id,"id":i.to_string(),"speaker":"member","display":"Name","addressed":true,"text":"fixture"});
    let mut source = None;
    for i in 1..=3 {
        let sent = h.bridge("/gateway/messages", body(i));
        source.get_or_insert(sent["event"].clone());
        let target = &sent["action"]["reply_to"];
        if i == 3 {
            assert_eq!(target, "none")
        } else {
            assert_eq!(*target, json!({"event":source,"from_subject":i==2}));
        }
        let ack = h.bridge(
            "/gateway/receipts",
            json!({"room":id,"id":i.to_string(),"receipt":format!("posted-{i}")}),
        );
        assert_eq!(ack["status"]["delivered"], format!("posted-{i}"));
        assert!(h.bridge("/gateway/messages", body(i))["action"].is_null());
    }
    let bad = h
        .client
        .post(format!("{}/gateway/messages", h.url))
        .bearer_auth(BRIDGE)
        .json(&body(4))
        .send()
        .unwrap();
    assert_eq!(bad.status(), 502);
    assert_eq!(model.count(), 4);
    assert!(h.bridge("/gateway/messages", body(4))["action"].is_null());
    assert_eq!(model.count(), 4);
}

#[test]
fn the_planner_selects_the_quote_after_a_read_and_the_writer_cannot_change_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let plan = planner(
        &host,
        &room,
        vec![
            json!({"choice":"silence"}),
            json!({"choice":"memory","operation":"memory.search","arguments":{"query":"synthetic"}}),
            json!({"choice":"reply","text":"outline","reply_to":1}),
            json!({"choice":"reply","text":"second outline","reply_to":1}),
        ],
    );
    let writer = Endpoint::scripted(
        "write",
        vec![],
        vec![
            json!({"choice":"reply","text":"Ready"}),
            json!({"choice":"reply","text":"written"}),
            json!({"choice":"reply","text":"forged","reply_to":"none"}),
        ],
    );
    writer.install(&host, "write");
    crate::chat_roles::set(&host, "replyer", "write");
    let source = host.send(&room, "a", "synthetic", None);
    let response = host.send(&room, "b", "read first", None);
    assert_eq!(plan.count(), 3);
    assert_eq!(
        plan.last_chat_context()["chat"]["tool_result"]["operation"],
        "memory.search"
    );
    assert_eq!(writer.last_chat_context()["reply_draft"], "outline");
    let sent = response["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(sent["text"], "written");
    assert_eq!(
        sent["reply_to"],
        json!({"event":source["messages"][0]["event"],"from_subject":false})
    );
    let refused = host.send(&room, "c", "another", None);
    assert_eq!(writer.count(), 3);
    assert!(refused["decision"].is_null() && refused["delivery"].is_null());
    assert!(!refused["messages"].to_string().contains("forged"));
}
