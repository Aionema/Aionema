//! Exercise only disposable accounts, local WebSocket/HTTP peers and console endpoints.
use super::*;
use std::thread;
use std::time::Instant;
use tokio_tungstenite::tungstenite::{Message, accept};

const LIST: &str = "/api/connections";

fn load(h: &Host, kind: &str) -> Value {
    let response: Value = h.get(LIST).error_for_status().unwrap().json().unwrap();
    response["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["platform"] == kind)
        .unwrap()
        .clone()
}
fn change(h: &Host, kind: &str, action: &str, version: i64, config: Value) -> Response {
    h.post(
        &format!("{LIST}/{kind}"),
        json!({"life":h.info()["life"],"action":action,"version":version,"config":config}),
    )
}
fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(Instant::now() < end, "connection state was not reached");
        thread::sleep(Duration::from_millis(32));
    }
}

#[test]
fn telegram_connections_verify_the_bot_and_resume_polling_at_the_persisted_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let server = PlatformServer::start(dir.path());
    let kind = "telegram";
    let config =
        json!({"endpoint":server.url,"token":BOT_TOKEN,"poll_timeout":1,"reconnect_seconds":1});
    let test = change(&host, kind, "test", 0, config.clone());
    assert_eq!(test.status(), 200);
    assert_eq!(test.json::<Value>().unwrap()["account"], "123456");
    assert_eq!(server.count("/getUpdates"), 0);
    assert_eq!(load(&host, kind)["origin"], "empty");
    server.api.mode.store(7, Ordering::SeqCst);
    let response = change(&host, kind, "connect", 0, config.clone());
    assert_eq!(response.status(), 400);
    assert_eq!(
        response.json::<Value>().unwrap()["error"],
        "adapter.webhook"
    );
    assert_eq!(server.count("/deleteWebhook"), 0);
    server.api.mode.store(0, Ordering::SeqCst);
    let registration = json!({"platform":"telegram","account":"123456","conversation":"-77"});
    let r = host
        .post("/api/rooms", registration)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    let model = planner(
        &host,
        r["id"].as_str().unwrap(),
        vec![json!({"choice":"reply","text":"Iris connected"})],
    );
    let response = change(&host, kind, "connect", 0, config.clone());
    assert_eq!(response.status(), 200);
    assert!(!response.text().unwrap().contains(BOT_TOKEN));
    until(|| server.count("/sendMessage") == 1 && server.count("/getUpdates") >= 2);
    assert_eq!(load(&host, kind)["status"], "online");
    assert_eq!(load(&host, kind)["config"]["token_set"], true);
    let wrong = change(
        &host,
        kind,
        "test",
        1,
        json!({"endpoint":"http://127.0.0.1:1"}),
    );
    assert_eq!(
        wrong.json::<Value>().unwrap()["error"],
        "adapter.token_required"
    );
    assert_eq!(
        change(&host, kind, "disconnect", 0, Value::Null).status(),
        409
    );
    drop(host);
    let requests = server.count("/getUpdates");
    let host = Host::start(dir.path());
    until(|| server.count("/getUpdates") > requests);
    assert_eq!(server.count("/sendMessage"), 1);
    let last = server
        .api
        .requests
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(path, _, _)| path.ends_with("/getUpdates"))
        .unwrap()
        .1
        .clone();
    assert_eq!(last["offset"], 78);
    assert_eq!(model.count(), 1);
    assert_eq!(model.last_chat_context()["question"]["text"], "Hello");
    assert_eq!(
        change(&host, kind, "disconnect", 1, Value::Null).status(),
        200
    );
    assert_eq!(load(&host, kind)["status"], "disabled");
    assert_eq!(change(&host, kind, "forget", 2, Value::Null).status(), 200);
    assert_eq!(load(&host, kind)["config"]["token_set"], false);
}

#[test]
fn websocket_clients_register_the_authenticated_account_and_snowluma_verifies_the_receipt() {
    for (app, detected, seq) in [
        ("SnowLuma", "snowluma", 41),
        ("SnowLuma", "snowluma", 0),
        ("NapCat.Onebot", "napcat", 0),
        ("Other", "onebot_v11", 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::start(dir.path());
        let registration = host
            .post(
                "/api/rooms",
                json!({"platform":"onebot","account":"42","conversation":"77"}),
            )
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap();
        let model = planner(
            &host,
            registration["id"].as_str().unwrap(),
            vec![json!({"choice":"reply","text":"Iris connected"})],
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
        let (end, done) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(7)))
                .unwrap();
            let mut socket = accept(socket).unwrap();
            let read_reply =
                |socket: &mut tokio_tungstenite::tungstenite::WebSocket<std::net::TcpStream>,
                 expected: &str,
                 reply: Value| {
                    let frame = socket.read().unwrap();
                    let v: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                    assert_eq!(v["action"], expected);
                    let body = json!({"status":"ok","retcode":0,"data":reply,"echo":v["echo"]});
                    socket.send(Message::Text(body.to_string().into())).unwrap();
                    v["params"].clone()
                };
            read_reply(
                &mut socket,
                "get_version_info",
                json!({"app_name":app,"protocol_version":"11"}),
            );
            read_reply(
                &mut socket,
                "get_login_info",
                json!({"user_id":42,"nickname":"Vega"}),
            );
            let mut unknown = qq(1, json!("unregistered private text"));
            unknown["group_id"] = json!(123);
            socket
                .send(Message::Text(unknown.to_string().into()))
                .unwrap();
            socket
                .send(Message::Text(
                    qq(2, json!("[CQ:at,qq=42]你好")).to_string().into(),
                ))
                .unwrap();
            let params = read_reply(&mut socket, "send_group_msg", json!({"message_id":9001}));
            assert_eq!(params["group_id"], 77);
            assert!(params["message"].to_string().contains("Iris"));
            if detected == "snowluma" {
                let sent = read_reply(
                    &mut socket,
                    "get_msg",
                    json!({"message_id":9001,"group_id":77,"message_seq":seq,"real_seq":99}),
                );
                assert_eq!(sent["message_id"], 9001);
            }
            done.recv_timeout(Duration::from_secs(10)).unwrap();
            if let Ok(frame) = socket.read() {
                assert!(matches!(frame, Message::Close(_)), "no duplicate action");
            }
        });
        let result = change(
            &host,
            "onebot",
            "connect",
            0,
            json!({"endpoint":endpoint,"client_type":"auto","expected_account":"42","token":"synthetic-connection-token"}),
        );
        assert_eq!(result.status(), 200);
        assert!(
            !result
                .text()
                .unwrap()
                .contains("synthetic-connection-token")
        );
        let path = format!(
            "/api/rooms/{}/participation",
            registration["id"].as_str().unwrap()
        );
        let field = if detected == "snowluma" && seq == 0 {
            "uncertain"
        } else {
            "delivered"
        };
        until(|| host.get(&path).json::<Value>().unwrap()["today"][field] == 1);
        assert_eq!(model.count(), 1);
        assert!(
            !model
                .last_chat_context()
                .to_string()
                .contains("unregistered private text")
        );
        let state = load(&host, "onebot");
        assert_eq!(state["implementation"], detected);
        assert_eq!(state["pending"][0]["conversation"], "123");
        assert!(!state.to_string().contains("unregistered private text"));
        assert_eq!(host.info()["platforms"]["onebot"], "42");
        assert_eq!(
            change(&host, "onebot", "disconnect", 1, Value::Null).status(),
            200
        );
        assert!(host.info()["platforms"]["onebot"].is_null());
        end.send(()).unwrap();
        worker.join().unwrap();
    }
}

#[test]
fn only_the_deployer_can_edit_platform_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    let response = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args(["admin", "add", "observer"])
        .output()
        .unwrap();
    let line = String::from_utf8(response.stdout).unwrap();
    h.cookie = h.login(line.split_whitespace().last().unwrap());
    assert_eq!(h.get(LIST).status(), 403);
    assert_eq!(
        change(
            &h,
            "onebot",
            "save",
            0,
            json!({"endpoint":"ws://127.0.0.1:3100/"})
        )
        .status(),
        403
    );
}
