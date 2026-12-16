use super::*;
use std::thread;
use tokio_tungstenite::tungstenite::{Message, accept};

#[test]
fn websocket_sticker_fetches_inline_data_without_media_origins_or_remote_paths() {
    for name in ["SnowLuma", "NapCat.Onebot"] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::start(dir.path());
        let registration: Value = host
            .post(
                "/api/rooms",
                json!({"platform":"onebot","account":"42","conversation":"9","direct":true}),
            )
            .error_for_status()
            .unwrap()
            .json()
            .unwrap();
        let room = registration["id"].as_str().unwrap();
        let digest = png_digest();
        let model = planner(
            &host,
            room,
            vec![sticker("delighted", &digest), sticker("forbidden", &digest)],
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
        let trap = TcpListener::bind("127.0.0.1:0").unwrap();
        trap.set_nonblocking(true).unwrap();
        let forbidden = format!("http://{}/private.png", trap.local_addr().unwrap());
        let (stop, done) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            let mut socket = accept(socket).unwrap();
            let response =
                |socket: &mut tokio_tungstenite::tungstenite::WebSocket<std::net::TcpStream>,
                 action: &str,
                 data: Value| {
                    let frame = socket.read().unwrap();
                    let call: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                    assert_eq!(call["action"], action);
                    let body = json!({"status":"ok","retcode":0,"data":data,"echo":call["echo"]});
                    socket.send(Message::Text(body.to_string().into())).unwrap();
                    call["params"].clone()
                };
            response(
                &mut socket,
                "get_version_info",
                json!({"app_name":name,"protocol_version":"11"}),
            );
            response(
                &mut socket,
                "get_login_info",
                json!({"user_id":42,"nickname":"Iris"}),
            );
            for id in [1, 2] {
                let mut event = qq(
                    id,
                    json!([{"type":"image","data":{
                    "file":"fixture.image","url":forbidden,"sub_type":if id==1{"1"}else{"0"}}}]),
                );
                event["message_type"] = json!("private");
                event.as_object_mut().unwrap().remove("group_id");
                socket
                    .send(Message::Text(event.to_string().into()))
                    .unwrap();
                let data = if id == 2 {
                    json!({"file":"/untrusted/fixture.png","url":forbidden})
                } else if name == "SnowLuma" {
                    json!({"file":format!("base64://{PNG}")})
                } else {
                    json!({"base64":PNG,"file":"/remote/cache"})
                };
                assert_eq!(
                    response(&mut socket, "get_image", data),
                    json!({"file":"fixture.image"})
                );
            }
            done.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        host.post("/api/connections/onebot",
            json!({"life":host.info()["life"],"action":"connect","version":0,
                "config":{"endpoint":endpoint,"client_type":"auto","expected_account":"42","token":"synthetic-connection-token"}}))
            .error_for_status().unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while model.count() < 2 {
            assert!(std::time::Instant::now() < end);
            thread::sleep(Duration::from_millis(32));
        }
        let items = host.catalog(room);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["label"], "delighted");
        assert_eq!(items[0]["media"]["presentation"], "sticker");
        assert_eq!(
            model.last_chat_context()["question"]["text"],
            "[unavailable image]"
        );
        assert!(
            !model
                .last_chat_context()
                .to_string()
                .contains("private.png")
        );
        assert_eq!(
            trap.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        stop.send(()).unwrap();
        worker.join().unwrap();
    }
}
