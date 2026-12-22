//! Local signed callbacks and disposable WebSocket sessions only.
use super::*;
use std::net::TcpStream;
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const SETTINGS: &str = "/api/connections/onebot/events";

fn received(response: Response) -> Value {
    let code = response.status();
    let data = response.text().unwrap();
    assert_eq!(code, 200, "{data}");
    serde_json::from_str(&data).unwrap()
}
fn register(h: &Host) -> String {
    received(h.post(
        "/api/rooms",
        json!({"platform":"onebot","account":"42","conversation":"77"}),
    ))["id"]
        .as_str()
        .unwrap()
        .into()
}
fn policy(h: &Host) -> Value {
    let data = received(h.get("/api/connections"));
    let item = data["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["platform"] == "onebot")
        .unwrap();
    let p = &item["event_policy"];
    json!({"life":data["life"],"account":item["account"],"version":item["version"],
        "revision":p["revision"],"events":p["events"]})
}
fn set(h: &Host, enabled: &[&str]) {
    let mut next = policy(h);
    for (name, value) in next["events"].as_object_mut().unwrap() {
        *value = json!(enabled.contains(&name.as_str()));
    }
    received(h.post(SETTINGS, next.clone()));
    assert_eq!(next["events"], policy(h)["events"]);
}
fn silent() -> Value {
    json!({"choice":"silence"})
}
fn answer() -> Value {
    json!({"choice":"reply","text":"Local acknowledgement"})
}
fn push(h: &Host, event: Value) -> Value {
    received(signed_qq(h, event))
}
fn poke(time: i64) -> Value {
    json!({"post_type":"notice","notice_type":"notify","sub_type":"poke","self_id":42,
        "group_id":77,"user_id":9,"target_id":42,"time":time})
}
fn reaction(id: i64) -> Value {
    json!({"post_type":"notice","notice_type":"group_msg_emoji_like","self_id":42,"group_id":77,
        "user_id":10,"message_id":id,"time":1100,"likes":[{"emoji_id":"66","count":2}]})
}
fn withdrawal(id: i64) -> Value {
    json!({"post_type":"notice","notice_type":"group_recall","self_id":42,
        "group_id":77,"user_id":9,"operator_id":12,"message_id":id,"time":1200})
}
fn restriction(at: i64, seconds: u64) -> Value {
    json!({"post_type":"notice","notice_type":"group_ban","sub_type":if seconds>0{"ban"}else{"lift_ban"},
        "self_id":42,"group_id":77,"operator_id":9,"user_id":42,"time":at,"duration":seconds})
}
fn typed(model: &Endpoint, kind: &str) -> Value {
    let input = model.last_chat_context();
    let question = &input["question"];
    let event = &question["kind"]["interaction"];
    assert_eq!(event["kind"], kind, "{input}");
    assert_eq!(question["text"], "");
    event.clone()
}
fn wait(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(8));
    }
}

#[test]
fn signed_events_are_opt_in_versioned_structured_and_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let (h, server) = onebot_host(dir.path());
    let room = register(&h);
    let initial = policy(&h);
    assert_eq!(
        initial["events"],
        json!({"poke":false,"recall":false,"face":false,"reaction":false,"mute":false})
    );
    h.fixed_group_planning(1);
    let model = planner(
        &h,
        &room,
        vec![silent(), answer(), silent(), silent(), silent(), silent()],
    );
    for event in [poke(4), qq(1, json!("[CQ:face,id=42]")), reaction(1)] {
        assert_eq!(push(&h, event)["accepted"], false);
    }
    assert_eq!(model.count(), 0);
    let mut wrong = initial.clone();
    wrong["account"] = json!("73");
    assert_eq!(h.post(SETTINGS, wrong).status(), 409);
    let mixed = qq(2, json!("Before[CQ:face,id=14]after"));
    push(&h, mixed.clone());
    assert_eq!(model.last_chat_context()["question"]["text"], "Beforeafter");
    assert!(
        model.last_chat_context()["question"]["kind"]
            .get("interaction")
            .is_none()
    );
    set(&h, &["poke", "face", "reaction"]);
    assert_eq!(h.post(SETTINGS, initial).status(), 409);
    push(&h, mixed);
    assert_eq!(model.count(), 1);
    let a = push(&h, poke(5));
    assert!(a["status"]["delivered"].is_string());
    let event = typed(&model, "poke");
    assert_eq!(event["target"], "42");
    assert_eq!(event["subject_target"], true);
    let sent = server.api.requests.lock().unwrap()[0].1.clone();
    assert_eq!(
        sent["message"],
        json!([{"type":"text","data":{"text":"Local acknowledgement"}}])
    );
    assert_eq!(push(&h, poke(5))["media"], "redelivery");
    assert_eq!(model.count(), 2);
    let raw = qq(3, json!([{"type":"face","data":{"id":"73"}}]));
    let source = push(&h, raw);
    assert_eq!(
        typed(&model, "face")["emojis"],
        json!([{"id":"73","count":1}])
    );
    push(&h, qq(4, json!("A[CQ:face,id=8,text=wave]B")));
    let context = model.last_chat_context();
    assert_eq!(context["question"]["text"], "AB");
    assert_eq!(
        context["question"]["kind"]["interaction"]["emojis"][0]["description"],
        "wave"
    );
    assert_eq!(
        context["question"]["kind"]["interaction"]["emojis"][0]["id"],
        "8"
    );
    assert_eq!(push(&h, reaction(999))["accepted"], false);
    push(&h, reaction(3));
    let event = typed(&model, "reaction");
    assert_eq!(event["emojis"], json!([{"id":"66","count":2}]));
    assert_eq!(event["target"], "9");
    assert_eq!(
        model.last_chat_context()["chat"]["referenced"]["event"],
        source["event"]
    );
    let mut removed = reaction(3);
    removed["likes"][0]["count"] = json!(0);
    push(&h, removed);
    assert_eq!(typed(&model, "reaction")["emojis"][0]["count"], 0);
    assert_eq!(model.count(), 6);
    let mut forged = poke(9);
    forged["self_id"] = json!(999);
    assert_eq!(signed_qq(&h, forged).status(), 403);
    assert_eq!(server.count("/send_group_msg"), 1);
}

#[test]
fn withdrawal_removes_the_source_before_optional_planning() {
    let dir = tempfile::tempdir().unwrap();
    let (h, server) = onebot_host(dir.path());
    let room = register(&h);
    h.fixed_group_planning(1);
    let model = planner(&h, &room, vec![silent(), silent(), silent()]);
    push(&h, qq(1, json!("First withdrawn text")));
    assert_eq!(push(&h, withdrawal(1))["recalled"], true);
    assert_eq!(model.count(), 1);
    set(&h, &["recall"]);
    push(&h, qq(2, json!("Second withdrawn text")));
    let notice = withdrawal(2);
    let mut forged = notice.clone();
    forged["user_id"] = json!(40);
    assert_eq!(signed_qq(&h, forged).status(), 403);
    assert_eq!(push(&h, notice.clone())["recalled"], true);
    assert_eq!(typed(&model, "recall")["target"], "9");
    let context = model.last_chat_context();
    assert_eq!(context["question"]["speaker"], "12");
    assert!(!context.to_string().contains("withdrawn text"));
    assert!(context["question"]["kind"].get("reply_to").is_none());
    push(&h, notice);
    assert_eq!(model.count(), 3);
    assert_eq!(server.count("/send_group_msg"), 0);
}

#[test]
fn disabling_a_held_notice_invalidates_its_delivery() {
    for choice in [
        answer(),
        json!({"choice":"memory","operation":"memory.search","arguments":{"query":"test"}}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (h, server) = onebot_host(dir.path());
        let room = register(&h);
        let model = planner(&h, &room, vec![choice, answer()]);
        set(&h, &["poke"]);
        model.set_hold(true);
        let status = thread::scope(|s| {
            let first = s.spawn(|| push(&h, poke(9)));
            wait(|| model.count() == 1);
            set(&h, &[]);
            set(&h, &["poke"]);
            model.set_hold(false);
            first.join().unwrap()
        });
        assert!(status["status"].is_null(), "{status}");
        assert_eq!(server.count("/send_group_msg"), 0);
        assert_eq!(model.count(), 1);
    }
}

#[test]
fn connection_mutes_apply_even_when_notifications_are_off_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (h, server) = onebot_host(dir.path());
    let room = register(&h);
    h.fixed_group_planning(1);
    let model = planner(&h, &room, vec![answer(), answer(), silent(), answer()]);
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        - 10;
    model.set_hold(true);
    let status = thread::scope(|s| {
        let first = s.spawn(|| push(&h, qq(1, json!("First"))));
        wait(|| model.count() == 1);
        assert_eq!(push(&h, restriction(at, 600))["restricted"], true);
        model.set_hold(false);
        first.join().unwrap()
    });
    assert!(status["status"]["rejected"].is_string(), "{status}");
    assert_eq!(server.count("/send_group_msg"), 0);
    set(&h, &["mute"]);
    drop(h);
    let h = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_ONEBOT_API_BASE", server.url.clone()),
            ("AIONEMA_ONEBOT_SELF_ID", "42".into()),
            ("AIONEMA_ONEBOT_SECRET", QQ_SECRET.into()),
        ],
    );
    assert_eq!(policy(&h)["events"]["mute"], true);
    let status = push(&h, qq(2, json!("Second")));
    assert!(status["status"]["rejected"].is_string(), "{status}");
    assert_eq!(server.count("/send_group_msg"), 0);
    push(&h, restriction(at + 1, 0));
    let event = typed(&model, "unmute");
    assert_eq!(event["subject_target"], true);
    assert_eq!(event["duration_seconds"], 0);
    assert!(push(&h, qq(3, json!("Third")))["status"]["delivered"].is_string());
    assert_eq!(server.count("/send_group_msg"), 1);
}

#[test]
fn websocket_clients_share_the_same_account_controls_and_do_not_quote_notice_ids() {
    use std::sync::mpsc;
    use tokio_tungstenite::tungstenite::{Message, accept};
    for product in ["SnowLuma", "NapCat.Onebot"] {
        let dir = tempfile::tempdir().unwrap();
        let (h, server) = onebot_host(dir.path());
        let room = register(&h);
        h.fixed_group_planning(1);
        let model = planner(&h, &room, vec![answer(), silent()]);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
        let (begin, start) = mpsc::channel();
        let (out, sent) = mpsc::channel();
        let worker = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            let mut socket = accept(socket).unwrap();
            let exchange = |socket: &mut tokio_tungstenite::tungstenite::WebSocket<TcpStream>,
                            operation: &str,
                            data: Value| {
                let frame = socket.read().unwrap();
                let call: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(call["action"], operation);
                let result = json!({"echo":call["echo"],"status":"ok","retcode":0,"data":data});
                socket
                    .send(Message::Text(result.to_string().into()))
                    .unwrap();
                call["params"].clone()
            };
            exchange(
                &mut socket,
                "get_version_info",
                json!({"app_name":product,"protocol_version":"11"}),
            );
            exchange(
                &mut socket,
                "get_login_info",
                json!({"user_id":42,"nickname":"Vega"}),
            );
            start.recv_timeout(Duration::from_secs(6)).unwrap();
            socket
                .send(Message::Text(poke(1).to_string().into()))
                .unwrap();
            let params = exchange(&mut socket, "send_group_msg", json!({"message_id":555}));
            if product == "SnowLuma" {
                exchange(
                    &mut socket,
                    "get_msg",
                    json!({"message_id":555,"group_id":77,"message_seq":15}),
                );
            }
            out.send(params).unwrap();
            start.recv_timeout(Duration::from_secs(6)).unwrap();
            for event in [poke(2), qq(12, json!("Receipt"))] {
                socket
                    .send(Message::Text(event.to_string().into()))
                    .unwrap();
            }
            if let Ok(frame) = socket.read() {
                assert!(matches!(frame, Message::Close(_)));
            }
        });
        let life = h.info()["life"].clone();
        received(h.post(
            "/api/connections/onebot",
            json!({"life":life,"version":0,"action":"connect",
            "config":{"endpoint":endpoint,"client_type":"auto","expected_account":"42"}}),
        ));
        set(&h, &["poke"]);
        begin.send(()).unwrap();
        let params = sent.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(params["group_id"], 77);
        assert_eq!(
            params["message"],
            json!([{"type":"text","data":{"text":"Local acknowledgement"}}])
        );
        assert_eq!(typed(&model, "poke")["target"], "42");
        set(&h, &[]);
        begin.send(()).unwrap();
        wait(|| model.count() >= 2);
        assert_eq!(model.last_chat_context()["question"]["text"], "Receipt");
        received(h.post(
            "/api/connections/onebot",
            json!({"life":life,"version":1,"action":"disconnect"}),
        ));
        worker.join().unwrap();
        assert_eq!(model.count(), 2);
        assert_eq!(server.count("/send_group_msg"), 0);
    }
}

#[test]
fn a_non_owner_cannot_enable_forwarding_and_another_account_starts_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, server) = onebot_host(dir.path());
    set(&h, &["poke"]);
    let mut edit = policy(&h);
    edit["events"]["recall"] = json!(true);
    let response = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args(["admin", "add", "reader"])
        .output()
        .unwrap();
    let token = String::from_utf8(response.stdout).unwrap();
    h.cookie = h.login(token.split_whitespace().last().unwrap());
    assert_eq!(h.post(SETTINGS, edit).status(), 403);
    drop(h);
    let second = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_ONEBOT_API_BASE", server.url.clone()),
            ("AIONEMA_ONEBOT_SELF_ID", "24".into()),
            ("AIONEMA_ONEBOT_SECRET", QQ_SECRET.into()),
        ],
    );
    let fresh = policy(&second);
    assert_eq!(fresh["account"], "24");
    assert_eq!(fresh["revision"], 0);
    assert!(
        fresh["events"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v == false)
    );
}

#[test]
fn incomplete_optional_fields_cannot_bypass_governance_or_fabricate_an_actor() {
    let dir = tempfile::tempdir().unwrap();
    let (h, server) = onebot_host(dir.path());
    let room = register(&h);
    h.fixed_group_planning(1);
    let model = planner(&h, &room, vec![silent(), answer(), answer()]);
    set(&h, &["reaction", "mute", "recall"]);
    let text = "Ordinary notify.poke group_ban text";
    push(
        &h,
        qq(
            710,
            json!([{"type":"face","data":{"id":"not-an-id"}},{"type":"text","data":{"text":text}}]),
        ),
    );
    let first = model.last_chat_context();
    assert_eq!(first["question"]["text"], text);
    assert!(first["question"]["kind"].get("interaction").is_none());
    let mut withdrawn = withdrawal(710);
    withdrawn["operator_id"] = json!("unknown");
    assert_eq!(push(&h, withdrawn)["recalled"], true);
    assert_eq!(push(&h, reaction(710))["accepted"], false);
    assert_eq!(model.count(), 1);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        - 15;
    let mut mute = restriction(now, 600);
    mute.as_object_mut().unwrap().remove("operator_id");
    assert_eq!(push(&h, mute.clone())["restricted"], true);
    assert_eq!(model.count(), 1);
    let quiet = push(&h, qq(711, json!("One")));
    assert!(quiet["status"]["rejected"].is_string());
    let mut lift = restriction(now + 2, 0);
    lift.as_object_mut().unwrap().remove("operator_id");
    push(&h, lift);
    assert_eq!(push(&h, mute)["accepted"], false);
    assert!(push(&h, qq(712, json!("Two")))["status"]["delivered"].is_string());
    assert_eq!(model.count(), 3);
    assert_eq!(server.count("/send_group_msg"), 1);
}
