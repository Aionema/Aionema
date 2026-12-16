//! Both ends of every platform connection are local; no real chat account is involved.

mod connections;
mod events;
mod replies;
mod stickers;
use super::bindings::{Endpoint, activate_initial};
use super::*;
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response as AxumResponse},
    routing::any,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};

const BOT_TOKEN: &str = "123456:synthetic-telegram-token";
const QQ_SECRET: &str = "synthetic-onebot-signing-secret";
const TG_SECRET: &str = "synthetic-telegram-callback-secret";

fn planner(h: &Host, room: &str, steps: Vec<Value>) -> Endpoint {
    let model = Endpoint::scripted("platform-fixture", vec![], steps);
    model.install(h, "platform-fixture");
    activate_initial(h, room, "platform-fixture");
    model
}

fn webp() -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        2,
        2,
        image::Rgba([30, 80, 120, 255]),
    ))
    .write_to(&mut buf, image::ImageFormat::WebP)
    .unwrap();
    buf.into_inner()
}

fn sticker(label: &str, digest: &str) -> Value {
    json!({"choice":"silence","learn":[{"kind":"sticker","label":label,"detail":label,"quote":digest}]})
}

fn assert_sticker(model: &Endpoint, digest: &str) {
    let input = model.last_chat_context();
    assert!(
        input["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["kind"] == "sticker" && entry["media"]["digest"] == digest),
        "{input}"
    );
}

#[derive(Clone)]
struct MockApi {
    requests: Arc<Mutex<Vec<(String, Value, bool)>>>,
    mode: Arc<AtomicU8>,
    shared_image: String,
}
async fn handler(
    State(api): State<MockApi>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AxumResponse {
    let path = uri.path().to_owned();
    let data: Value = serde_json::from_slice(&body).unwrap_or_else(|_|{
        if path.ends_with("/sendPhoto") && headers.get("content-type").and_then(|v|v.to_str().ok()).is_some_and(|v|v.starts_with("multipart/form-data;")){
            json!({"png":body.windows(8).any(|w|w==b"\x89PNG\r\n\x1a\n"),"caption":String::from_utf8_lossy(&body).contains("4 → 16")})
        }else{Value::Null}
    });
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok())
        == Some("Bearer synthetic-onebot-api-key");
    let file_id = data
        .get("file_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let offset = data["offset"].as_i64().unwrap_or(0);
    let index = {
        let mut log = api.requests.lock().unwrap();
        log.push((path.clone(), data, auth));
        log.len() as i64
    };
    if path.ends_with("fixture.webp") {
        return ([(axum::http::header::CONTENT_TYPE, "image/webp")], webp()).into_response();
    }
    if path.ends_with("fixture.png") {
        return (
            [(axum::http::header::CONTENT_TYPE, "image/png")],
            STANDARD.decode(PNG).unwrap(),
        )
            .into_response();
    }
    let mode = api.mode.load(Ordering::SeqCst);
    if path.ends_with("/getMe") {
        return axum::Json(
            json!({"ok":true,"result":{"id":123456,"is_bot":true,"username":"VegaBot"}}),
        )
        .into_response();
    }
    if path.ends_with("/get_group_info") && auth {
        return axum::Json(json!({"status":"ok","retcode":0,
            "data":{"group_id":77,"group_name":"Adapter garden"}}))
        .into_response();
    }
    if path.ends_with("/getWebhookInfo") {
        let url = if mode == 7 {
            "https://example.invalid/already-configured"
        } else {
            ""
        };
        return axum::Json(json!({"ok":true,"result":{"url":url}})).into_response();
    }
    if path.ends_with("/getUpdates") {
        let mut message = telegram_message(91);
        message["text"] = json!("Hello");
        message["reply_to_message"] = json!({"message_id":88,"from":{"id":123456}});
        let updates = if offset <= 77 {
            json!([{"update_id":77,"message":message}])
        } else {
            json!([])
        };
        return axum::Json(json!({"ok":true,"result":updates})).into_response();
    }
    if path.ends_with("/getFile") {
        return axum::Json(json!({"ok":true,"result":{"file_path":if file_id=="known-photo"{"photos/fixture.png"}else{"stickers/fixture.webp"}}}))
            .into_response();
    }
    if path.ends_with("/get_image") {
        return axum::Json(json!({"status":"ok","retcode":0,"data":{"file":api.shared_image}}))
            .into_response();
    }
    if mode == 3 {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({"ok":false,"error_code":429})),
        )
            .into_response();
    }
    if mode == 1 {
        return (StatusCode::BAD_GATEWAY, "unconfirmed").into_response();
    }
    if mode == 2 {
        return axum::Json(json!({"status":"failed","retcode":100,"data":null})).into_response();
    }
    if path.starts_with("/bot123456:") {
        axum::Json(json!({"ok":true,"result":{"message_id":1000+index}})).into_response()
    } else {
        axum::Json(json!({"status":"ok","retcode":0,"data":{"message_id":1000+index}}))
            .into_response()
    }
}
struct PlatformServer {
    api: MockApi,
    url: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl PlatformServer {
    fn start(shared_image: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let api = MockApi {
            requests: Default::default(),
            mode: Default::default(),
            shared_image: shared_image.to_string_lossy().into(),
        };
        let svc = api.clone();
        let (stop, rx) = tokio::sync::oneshot::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    axum::serve(
                        listener,
                        Router::new().fallback(any(handler)).with_state(svc),
                    )
                    .with_graceful_shutdown(async {
                        let _ = rx.await;
                    })
                    .await
                    .unwrap();
                })
        });
        Self {
            api,
            url,
            stop: Some(stop),
            thread: Some(thread),
        }
    }
    fn count(&self, suffix: &str) -> usize {
        self.api
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _, _)| p.ends_with(suffix))
            .count()
    }
}
impl Drop for PlatformServer {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.thread.take().unwrap().join().unwrap();
    }
}
pub(super) fn signed_qq(h: &Host, body: Value) -> Response {
    let raw = serde_json::to_vec(&body).unwrap();
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(QQ_SECRET.as_bytes()).unwrap();
    mac.update(&raw);
    h.client
        .post(format!("{}/platforms/onebot", h.url))
        .header(
            "x-signature",
            format!("sha1={:x}", mac.finalize().into_bytes()),
        )
        .body(raw)
        .send()
        .unwrap()
}
pub(super) fn qq(id: i64, message: Value) -> Value {
    json!({"post_type":"message","message_type":"group","self_id":42,"group_id":77,"user_id":9,
    "sender":{"nickname":"Mira"},"message_id":id,"time":100,"message":message})
}
fn tg(h: &Host, message: Value) -> Value {
    let resp = h
        .client
        .post(format!("{}/platforms/telegram", h.url))
        .header("x-telegram-bot-api-secret-token", TG_SECRET)
        .json(&json!({"update_id":message["message_id"],"message":message}))
        .send()
        .unwrap();
    assert_eq!(resp.status(), 200);
    resp.json().unwrap()
}
fn telegram_message(id: i64) -> Value {
    json!({"message_id":id,"date":100,"chat":{"type":"supergroup","id":-77},
    "from":{"id":9,"is_bot":false,"first_name":"Mira"}})
}

pub(super) fn with_onebot(dir: &Path, test: impl FnOnce(&Host)) -> usize {
    let (h, server) = onebot_host(dir);
    test(&h);
    server.count("/send_group_msg")
}

fn onebot_host(dir: &Path) -> (Host, PlatformServer) {
    let shared = dir.join("shared");
    std::fs::create_dir(&shared).unwrap();
    let file = shared.join("fixture.png");
    std::fs::write(&file, STANDARD.decode(PNG).unwrap()).unwrap();
    let server = PlatformServer::start(&file);
    let h = Host::with_env(
        dir,
        &[
            ("AIONEMA_ONEBOT_API_BASE", server.url.clone()),
            ("AIONEMA_ONEBOT_SELF_ID", "42".into()),
            ("AIONEMA_ONEBOT_SECRET", QQ_SECRET.into()),
            (
                "AIONEMA_ONEBOT_ACCESS_TOKEN",
                "synthetic-onebot-api-key".into(),
            ),
            ("AIONEMA_ONEBOT_MEDIA_DIR", shared.to_string_lossy().into()),
        ],
    );
    (h, server)
}

#[test]
fn signed_onebot_array_and_cq_events_preserve_media_quotes_recall_and_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let (h, server) = onebot_host(dir.path());
    let room = h
        .post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        )
        .json::<Value>()
        .unwrap();
    let r = room["id"].as_str().unwrap();
    let png = format!("{:x}", Sha256::digest(STANDARD.decode(PNG).unwrap()));
    h.fixed_group_planning(1);
    let model = planner(
        &h,
        r,
        vec![
            json!({"choice":"reply","text":"已记录。","learn":[{"kind":"jargon","label":"星门",
            "quote":"星门就是集合地点","detail":"集合地点"}]}),
            json!({"choice":"reply","text":"星门是集合地点。"}),
            sticker("晚安", &png),
            json!({"choice":"sticker","digest":png,"text":""}),
            sticker("午安", &png),
            json!({"choice":"reply","text":"First delivery attempt"}),
            json!({"choice":"reply","text":"Second delivery attempt"}),
        ],
    );
    let first = qq(
        1,
        json!([{"type":"at","data":{"qq":"42"}},{"type":"text","data":{"text":"星门就是集合地点"}}]),
    );
    assert_eq!(
        h.client
            .post(format!("{}/platforms/onebot", h.url))
            .header("x-signature", "sha1=00")
            .json(&first)
            .send()
            .unwrap()
            .status(),
        401
    );
    let response = signed_qq(&h, first.clone()).json::<Value>().unwrap();
    assert!(
        response["status"]["delivered"]
            .as_str()
            .unwrap()
            .ends_with("/1001")
    );
    signed_qq(&h, first);
    assert_eq!(model.count(), 1);
    assert_eq!(server.count("/send_group_msg"), 1);
    assert!(
        h.catalog(r)
            .iter()
            .any(|entry| entry["kind"] == "jargon" && entry["label"] == "星门")
    );
    let follow = qq(2, json!("[CQ:reply,id=1001]星门是什么意思？"));
    let follow_res = signed_qq(&h, follow).json::<Value>().unwrap();
    assert!(follow_res["status"]["delivered"].is_string());
    let ctx = model.last_chat_context();
    assert_eq!(ctx["chat"]["referenced"]["event"], response["event"]);
    assert_eq!(ctx["chat"]["referenced"]["from_subject"], true);
    assert!(
        ctx["chat"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["text"].as_str().is_some_and(|s| s.contains("集合地点")))
    );
    let last = server.api.requests.lock().unwrap().last().unwrap().clone();
    assert!(last.2);
    assert_eq!(last.1["group_id"], 77);
    assert!(last.1["message"].to_string().contains("集合地点"));
    let db = aionema_runtime::store::Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
    let snap = db.snapshot().unwrap();
    let event = snap.event(follow_res["event"].as_str().unwrap()).unwrap();
    assert!(
        matches!(&event.kind,aionema_runtime::EventKind::Message{reply_to:Some(link),..} if link.to_subject && link.platform_message=="1001" && link.event.as_deref()==response["event"].as_str())
    );
    let img = qq(
        3,
        json!([{"type":"text","data":{"text":"晚安"}},{"type":"image","data":{"file":"cached.image"}}]),
    );
    assert_eq!(
        signed_qq(&h, img.clone()).json::<Value>().unwrap()["media"],
        "stored"
    );
    signed_qq(&h, img.clone());
    assert_eq!(model.count(), 3);
    assert_eq!(
        model.last_chat_context()["question"]["kind"]["media"]["digest"],
        png
    );
    assert_eq!(server.count("/get_image"), 1);
    let mut unregistered = img;
    unregistered["group_id"] = json!(88);
    let discovered = signed_qq(&h, unregistered).json::<Value>().unwrap();
    assert_eq!(discovered["accepted"], true);
    assert_eq!(discovered["media"], "stored");
    assert!(discovered["status"].is_null());
    assert_eq!(server.count("/get_image"), 2);
    assert_eq!(model.count(), 3);
    assert!(
        signed_qq(&h, qq(4, json!("[CQ:at,qq=42]发个晚安表情")))
            .json::<Value>()
            .unwrap()["status"]["delivered"]
            .is_string()
    );
    assert!(
        server.api.requests.lock().unwrap().last().unwrap().1["message"]
            .to_string()
            .contains("base64://")
    );
    assert_sticker(&model, &png);
    let via_url = qq(
        40,
        json!([{"type":"text","data":{"text":"午安"}},{"type":"image","data":{"file":"from-url.image","url":format!("{}/cdn/fixture.png",server.url)}}]),
    );
    assert_eq!(
        signed_qq(&h, via_url).json::<Value>().unwrap()["media"],
        "stored"
    );
    let requests = server.api.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|(path, _, auth)| path == "/cdn/fixture.png" && !auth)
    );
    drop(requests);
    signed_qq(
        &h,
        json!({"post_type":"notice","notice_type":"group_recall","self_id":42,"group_id":77,"user_id":9,"message_id":40,"time":102}),
    );
    let recall = json!({"post_type":"notice","notice_type":"group_recall","self_id":42,"group_id":77,"user_id":9,"operator_id":9,"message_id":3,"time":102});
    assert_eq!(
        signed_qq(&h, recall).json::<Value>().unwrap()["recalled"],
        true
    );
    assert!(!h.catalog(r).iter().any(|e| e["kind"] == "sticker"));
    server.api.mode.store(2, Ordering::SeqCst);
    assert!(
        signed_qq(&h, qq(5, json!("[CQ:at,qq=42]你好")))
            .json::<Value>()
            .unwrap()["status"]["rejected"]
            .is_string()
    );
    server.api.mode.store(1, Ordering::SeqCst);
    let unknown = qq(6, json!("[CQ:at,qq=42]你好"));
    assert_eq!(
        signed_qq(&h, unknown.clone()).json::<Value>().unwrap()["status"],
        "uncertain"
    );
    let n = server.count("/send_group_msg");
    signed_qq(&h, unknown);
    assert_eq!(server.count("/send_group_msg"), n);
    assert_eq!(model.count(), 7);
}

#[test]
fn disabled_onebot_source_skips_image_requests_but_still_honors_recalls() {
    use super::sources::{accepted, set_mode, source};

    let dir = tempfile::tempdir().unwrap();
    let (host, server) = onebot_host(dir.path());
    let registered = accepted(host.post(
        "/api/rooms",
        json!({"platform":"onebot","account":"42","conversation":"77"}),
    ));
    let room = registered["id"].as_str().unwrap();
    let picture = qq(40, json!("[CQ:image,file=known.image]晚安"));
    let original = accepted(signed_qq(&host, picture));
    assert_eq!(original["media"], "stored");
    assert_eq!(server.count("/get_image"), 1);
    let sent = server.count("/send_group_msg");
    let view = accepted(host.get("/api/sources"));
    let disabled = set_mode(&host, &view, room, "disabled");
    assert_eq!(source(&disabled, room)["today"]["messages"], 1);
    let messages = format!("/api/rooms/{room}/messages");
    assert!(
        accepted(host.get(&messages))["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line["event"] == original["event"])
    );

    let picture = qq(41, json!("[CQ:at,qq=42][CQ:image,file=unseen.image]晚安"));
    let ignored = accepted(signed_qq(&host, picture));
    assert_eq!(ignored["accepted"], false);
    assert_eq!(ignored["reason"], "source_disabled");
    assert_eq!(server.count("/get_image"), 1);
    assert_eq!(server.count("/send_group_msg"), sent);
    assert_eq!(
        source(&accepted(host.get("/api/sources")), room)["today"]["messages"],
        1
    );

    let recall = json!({"post_type":"notice","notice_type":"group_recall","self_id":42,
        "group_id":77,"user_id":9,"message_id":40,"time":102});
    assert_eq!(accepted(signed_qq(&host, recall))["recalled"], true);
    let totals = accepted(host.get("/api/sources"));
    assert_eq!(source(&totals, room)["today"]["messages"], 1);
    assert_eq!(source(&totals, room)["today"]["delivered"], sent);
    assert!(
        !totals
            .to_string()
            .contains(original["event"].as_str().unwrap())
    );
    assert!(!totals.to_string().contains("晚安"));
    assert!(
        accepted(host.get(&messages))["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line["event"] != original["event"])
    );
    assert!(
        !host
            .catalog(room)
            .iter()
            .any(|item| item["kind"] == "sticker")
    );
}

#[test]
fn burst_wait_keeps_both_inputs_and_sends_one_reply_to_the_telegram_topic() {
    let dir = tempfile::tempdir().unwrap();
    let server = PlatformServer::start(&dir.path().join("unused"));
    let host = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_TELEGRAM_BOT_TOKEN", BOT_TOKEN.into()),
            ("AIONEMA_TELEGRAM_WEBHOOK_SECRET", TG_SECRET.into()),
            ("AIONEMA_TELEGRAM_API_BASE", server.url.clone()),
        ],
    );
    let room = host
        .post(
            "/api/rooms",
            json!({
                "platform":"telegram", "account":"123456","conversation":"-77","topic":"55"
            }),
        )
        .json::<Value>()
        .unwrap();
    let id = room["id"].as_str().unwrap();
    let model = super::participation::burst_planner(&host, id, 1, 2);
    super::participation::enable_burst_wait(&host, id);
    let send = |number, text: &str| {
        let mut message = telegram_message(number);
        message["message_thread_id"] = json!(55);
        message["text"] = json!(text);
        tg(&host, message)
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(|| send(1, "The meeting time"));
        super::participation::wait_for_queued(&host, id, "1");
        let last = send(2, "is now seven.");
        assert_eq!(first.join().unwrap()["status"], "suppressed");
        assert!(last["status"]["delivered"].is_string());
    });
    assert_eq!(model.count(), 2);
    let input = model.last_chat_context();
    assert_eq!(input["chat"]["history"][0]["text"], "The meeting time");
    assert_eq!(input["question"]["text"], "is now seven.");
    assert_eq!(server.count("/sendMessage"), 1);
    assert_eq!(
        server.api.requests.lock().unwrap().last().unwrap().1["message_thread_id"],
        55
    );
}

#[test]
fn telegram_secret_utf16_mentions_replies_file_downloads_and_native_stickers() {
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
    let room = h
        .post(
            "/api/rooms",
            json!({"platform":"telegram","account":"123456","conversation":"-77"}),
        )
        .json::<Value>()
        .unwrap();
    let r = room["id"].as_str().unwrap();
    assert_eq!(
        h.client
            .post(format!("{}/platforms/telegram", h.url))
            .json(&json!({}))
            .send()
            .unwrap()
            .status(),
        401
    );
    let image = format!("{:x}", Sha256::digest(STANDARD.decode(PNG).unwrap()));
    let webp = format!("{:x}", Sha256::digest(webp()));
    h.fixed_group_planning(1);
    let model = planner(
        &h,
        r,
        vec![
            json!({"choice":"reply","text":"Hello from Iris"}),
            sticker("晚安", &webp),
            json!({"choice":"sticker","digest":webp,"text":""}),
            sticker("早安", &image),
            json!({"choice":"sticker","digest":image,"text":""}),
            json!({"choice":"reply","text":"One attempt"}),
        ],
    );
    let mut first = telegram_message(1);
    first["text"] = json!("🌙 @asterbot 你好");
    first["entities"] = json!([{"type":"mention","offset":3,"length":9}]);
    let sent = tg(&h, first.clone());
    assert_eq!(
        model.last_chat_context()["question"]["kind"]["addressed"],
        true
    );
    assert!(
        sent["status"]["delivered"]
            .as_str()
            .unwrap()
            .ends_with("/1001")
    );
    let last = server.api.requests.lock().unwrap().last().unwrap().clone();
    assert_eq!(last.0, format!("/bot{BOT_TOKEN}/sendMessage"));
    assert_eq!(last.1["reply_parameters"]["message_id"], 1);
    assert_eq!(last.1["chat_id"], -77);
    tg(&h, first.clone());
    assert_eq!(server.count("/sendMessage"), 1);
    let mut sticker = telegram_message(2);
    sticker["sticker"] =
        json!({"file_id":"known-sticker","emoji":"晚安","is_animated":false,"is_video":false});
    let mut foreign = sticker.clone();
    foreign["chat"]["id"] = json!(-88);
    assert_eq!(tg(&h, foreign)["accepted"], false);
    assert_eq!(server.count("/getFile"), 0);
    assert_eq!(tg(&h, sticker.clone())["media"], "stored");
    assert_eq!(tg(&h, sticker)["media"], "redelivery");
    assert_eq!(server.count("/getFile"), 1);
    assert_eq!(server.count("/stickers/fixture.webp"), 1);
    assert!(h.catalog(r).iter().any(|e| e["kind"] == "sticker"));
    let mut reply = telegram_message(3);
    reply["text"] = json!("发个晚安表情");
    reply["reply_to_message"] = json!({"message_id":1001,"from":{"id":123456,"is_bot":true}});
    assert!(tg(&h, reply)["status"]["delivered"].is_string());
    let last = server.api.requests.lock().unwrap().last().unwrap().clone();
    assert_sticker(&model, &webp);
    assert_eq!(
        model.last_chat_context()["chat"]["referenced"]["event"],
        sent["event"]
    );
    assert_eq!(last.0, format!("/bot{BOT_TOKEN}/sendSticker"));
    assert_eq!(last.1["sticker"], "known-sticker");
    let mut photo = telegram_message(4);
    photo["photo"] = json!([{"file_id":"known-photo","file_size":128}]);
    photo["caption"] = json!("早安");
    assert_eq!(tg(&h, photo)["media"], "stored");
    assert_eq!(server.count("/photos/fixture.png"), 1);
    let mut ask = telegram_message(5);
    ask["text"] = json!("发个早安表情");
    ask["reply_to_message"] = json!({"message_id":1001,"from":{"id":123456}});
    assert!(tg(&h, ask)["status"]["delivered"].is_string());
    assert_sticker(&model, &image);
    assert_eq!(
        server.api.requests.lock().unwrap().last().unwrap().1["photo"],
        "known-photo"
    );
    server.api.mode.store(3, Ordering::SeqCst);
    let mut limited = first.clone();
    limited["message_id"] = json!(6);
    assert!(tg(&h, limited.clone())["status"]["rejected"].is_string());
    let calls = server.count("/sendMessage");
    tg(&h, limited);
    assert_eq!(server.count("/sendMessage"), calls);
    let mut echo = first;
    echo["from"]["is_bot"] = json!(true);
    assert_eq!(tg(&h, echo)["accepted"], false);
    assert_eq!(model.count(), 6);
}

#[test]
fn reconnect_direct_messages_forum_topics_and_suspension_stay_isolated() {
    let dir = tempfile::tempdir().unwrap();
    let server = PlatformServer::start(&dir.path().join("unused"));
    let envs = [
        ("AIONEMA_ONEBOT_API_BASE", server.url.clone()),
        ("AIONEMA_ONEBOT_SELF_ID", "42".into()),
        ("AIONEMA_ONEBOT_SECRET", QQ_SECRET.into()),
        ("AIONEMA_TELEGRAM_BOT_TOKEN", BOT_TOKEN.into()),
        ("AIONEMA_TELEGRAM_WEBHOOK_SECRET", TG_SECRET.into()),
        ("AIONEMA_TELEGRAM_API_BASE", server.url.clone()),
    ];
    let h = Host::with_env(dir.path(), &envs);
    let room = h
        .post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"9","direct":true}),
        )
        .json::<Value>()
        .unwrap();
    let private = room["id"].as_str().unwrap();
    let model = planner(
        &h,
        private,
        vec![
            json!({"choice":"reply","text":"已记录。","learn":[{"kind":"person","label":"海边散步",
            "quote":"我喜欢在海边散步","detail":"海边散步","claim":{"predicate":"preference","value":"海边散步","positive":true}}]}),
            json!({"choice":"reply","text":"Hello from this topic"}),
        ],
    );
    let mut dm = qq(
        7,
        json!([{"type":"text","data":{"text":"我喜欢在海边散步"}}]),
    );
    dm["message_type"] = json!("private");
    let accepted = signed_qq(&h, dm.clone()).json::<Value>().unwrap();
    assert!(accepted["status"]["delivered"].is_string());
    assert_eq!(server.count("/send_private_msg"), 1);
    let topic = h
        .post(
            "/api/rooms",
            json!({"platform":"telegram","account":"123456","conversation":"-77","topic":"55"}),
        )
        .json::<Value>()
        .unwrap();
    let t = topic["id"].as_str().unwrap();
    let mut message = telegram_message(11);
    message["message_thread_id"] = json!(55);
    message["reply_to_message"] = json!({"message_id":1,"from":{"id":123456}});
    message["text"] = json!("你好");
    assert!(tg(&h, message.clone())["status"]["delivered"].is_string());
    assert_eq!(
        server.api.requests.lock().unwrap().last().unwrap().1["message_thread_id"],
        55
    );
    let mut other = message.clone();
    other["message_thread_id"] = json!(56);
    assert_eq!(tg(&h, other)["reason"], "unregistered_scope");
    assert_eq!(model.count(), 2);
    let ctx = model.last_chat_context();
    assert_eq!(ctx["question"]["scope"]["topic"], "55");
    assert!(!ctx.to_string().contains("海边散步"));
    assert!(h.catalog(t).is_empty());
    assert!(h.catalog(private).iter().any(|e| e["kind"] == "person"));
    let life = h.info()["life"].clone();
    drop(h);
    let h = Host::with_env(dir.path(), &envs);
    assert_eq!(h.info()["life"], life);
    assert_eq!(
        signed_qq(&h, dm.clone()).json::<Value>().unwrap()["media"],
        "redelivery"
    );
    assert_eq!(tg(&h, message)["media"], "redelivery");
    assert_eq!(server.count("/send_private_msg"), 1);
    assert_eq!(server.count("/sendMessage"), 1);
    dm["message"] = json!("changed content");
    assert_eq!(signed_qq(&h, dm).status(), 409);
    assert_eq!(
        h.post("/api/lifecycle", json!({"active":false})).status(),
        200
    );
    let mut sticker = telegram_message(12);
    sticker["message_thread_id"] = json!(55);
    sticker["sticker"] = json!({"file_id":"fixture","is_animated":false,"is_video":false});
    assert_eq!(tg(&h, sticker)["reason"], "inactive");
    assert_eq!(server.count("/getFile"), 0);
    let recall = json!({"post_type":"notice","notice_type":"friend_recall","self_id":42,"user_id":9,"message_id":7,"time":110});
    assert_eq!(
        signed_qq(&h, recall).json::<Value>().unwrap()["recalled"],
        true
    );
    assert!(h.catalog(private).is_empty());
    assert_eq!(model.count(), 2);
}

#[test]
fn same_name_recall_uses_authenticated_accounts_and_visible_platform_quotes() {
    let dir = tempfile::tempdir().unwrap();
    let server = PlatformServer::start(&dir.path().join("unused"));
    let h = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_TELEGRAM_BOT_TOKEN", BOT_TOKEN.into()),
            ("AIONEMA_TELEGRAM_WEBHOOK_SECRET", TG_SECRET.into()),
            ("AIONEMA_TELEGRAM_USERNAME", "asterbot".into()),
            ("AIONEMA_TELEGRAM_API_BASE", server.url.clone()),
            ("AIONEMA_ONEBOT_API_BASE", server.url.clone()),
            ("AIONEMA_ONEBOT_SELF_ID", "42".into()),
            ("AIONEMA_ONEBOT_SECRET", QQ_SECRET.into()),
            (
                "AIONEMA_ONEBOT_ACCESS_TOKEN",
                "synthetic-onebot-api-key".into(),
            ),
        ],
    );
    let mut steps = Vec::new();
    for _ in 0..2 {
        for item in ["blue chart", "red chart"] {
            steps.push(json!({"choice":"silence","learn":[{"kind":"memory","label":item,"quote":item,"detail":item}]}));
        }
        steps.extend([
            json!({"choice":"memory","operation":"memory.search","arguments":{"person":"self","query":"chart","kind":"semantic"}}),
            json!({"choice":"reply","text":"You promised the blue chart."}),
            json!({"choice":"reply","text":"Two members share that name. Which one?"}),
            json!({"choice":"memory","operation":"memory.search","arguments":{"person":"quote","query":"chart","kind":"semantic"}}),
            json!({"choice":"reply","text":"The quoted member promised the blue chart."}),
        ]);
    }
    h.fixed_group_planning(1);
    let model = planner(&h, h.info()["rooms"][0]["id"].as_str().unwrap(), steps);
    for (platform, account, room) in [("telegram", "123456", "-77"), ("onebot", "42", "77")] {
        h.post(
            "/api/rooms",
            json!({"platform":platform,"account":account,"conversation":room}),
        )
        .error_for_status()
        .unwrap();
        let send = |id: i64, speaker: i64, text: &str, quote: Option<i64>| {
            if platform == "telegram" {
                let mut m = telegram_message(id);
                m["from"]["id"] = json!(speaker);
                m["text"] = json!(text);
                if text.starts_with("@asterbot ") {
                    m["entities"] = json!([{"type":"mention","offset":0,"length":9}]);
                }
                if let Some(ref_id) = quote {
                    m["reply_to_message"] = json!({"message_id":ref_id,"from":{"id":9}});
                }
                tg(&h, m)
            } else {
                let quote = quote
                    .map(|n| format!("[CQ:reply,id={n}]"))
                    .unwrap_or_default();
                let mut m = qq(
                    id,
                    json!(format!(
                        "{quote}{}",
                        text.replace("@asterbot ", "[CQ:at,qq=42]")
                    )),
                );
                m["user_id"] = json!(speaker);
                signed_qq(&h, m)
                    .error_for_status()
                    .unwrap()
                    .json::<Value>()
                    .unwrap()
            }
        };
        let latest = || {
            let sent = server.api.requests.lock().unwrap();
            let last = &sent.last().unwrap().1;
            if platform == "telegram" {
                last["text"].as_str().unwrap().to_string()
            } else {
                last["message"].to_string()
            }
        };
        assert_eq!(
            send(61, 9, "I promised to bring the blue chart", None)["accepted"],
            true
        );
        assert_eq!(
            send(62, 10, "I promised to bring the red chart", None)["accepted"],
            true
        );
        assert!(
            send(63, 9, "@asterbot What did I promise?", None)["status"]["delivered"].is_string()
        );
        assert!(latest().contains("blue chart") && !latest().contains("red chart"));
        let ctx = model.last_chat_context();
        let evidence = ctx["chat"]["recollections"].to_string();
        assert_eq!(ctx["chat"]["tool_result"]["operation"], "memory.search");
        assert!(
            evidence.contains("blue chart") && !evidence.contains("red chart"),
            "{ctx}"
        );
        assert!(
            send(64, 11, "@asterbot What did Mira promise?", None)["status"]["delivered"]
                .is_string()
        );
        assert!(latest().contains("share that name") && !latest().contains("chart"));
        let ctx = model.last_chat_context();
        let people = ctx["chat"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|line| line["display"] == "Mira" && line["from_subject"] == false)
            .map(|line| line["speaker"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(people.len(), 2, "{ctx}");
        assert!(ctx["chat"]["tool_result"].is_null());
        assert!(
            send(65, 11, "@asterbot What did Mira promise?", Some(61))["status"]["delivered"]
                .is_string()
        );
        assert!(latest().contains("blue chart") && !latest().contains("red chart"));
        let ctx = model.last_chat_context();
        let evidence = ctx["chat"]["recollections"].to_string();
        assert_eq!(ctx["chat"]["tool_result"]["operation"], "memory.search");
        assert!(
            evidence.contains("blue chart") && !evidence.contains("red chart"),
            "{ctx}"
        );
        let quoted = &ctx["chat"]["referenced"];
        assert_eq!(quoted["from_subject"], false);
        assert!(quoted["text"].as_str().unwrap().contains("blue chart"));
    }
    assert_eq!(model.count(), 14);
}

#[test]
fn initiative_quotes_the_onebot_source_and_opens_a_telegram_topic_without_a_fake_reply() {
    use super::initiative::{install, until};
    let dir = tempfile::tempdir().unwrap();
    let server = PlatformServer::start(&dir.path().join("unused"));
    let host = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_ONEBOT_API_BASE", server.url.clone()),
            ("AIONEMA_ONEBOT_SELF_ID", "42".into()),
            ("AIONEMA_ONEBOT_SECRET", QQ_SECRET.into()),
            ("AIONEMA_TELEGRAM_BOT_TOKEN", BOT_TOKEN.into()),
            ("AIONEMA_TELEGRAM_WEBHOOK_SECRET", TG_SECRET.into()),
            ("AIONEMA_TELEGRAM_API_BASE", server.url.clone()),
        ],
    );
    let register = |scope| {
        host.post("/api/rooms", scope)
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let group = register(json!({"platform":"onebot","account":"42","conversation":"77"}));
    let topic = register(
        json!({"platform":"telegram","account":"123456","conversation":"-77","topic":"55"}),
    );
    host.fixed_group_planning(1);
    let model = install(
        &host,
        &group,
        vec![
            json!({"choice":"wait"}),
            json!({"choice":"reply","text":"Are the maps ready?"}),
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"Shall we look at the moon?"}),
        ],
    );
    let path = format!("/api/rooms/{topic}/initiative");
    let view = host.get(&path).json::<Value>().unwrap();
    host.post(
        &path,
        json!({"action":"authorize","life":view["life"],"version":view["version"],"enabled":true}),
    )
    .error_for_status()
    .unwrap();
    let first = qq(203, json!("I'll check the maps."));
    assert!(signed_qq(&host, first.clone()).status().is_success());
    until(|| server.count("/send_group_msg") == 1);
    assert!(signed_qq(&host, first).status().is_success());
    let mut m = telegram_message(35);
    m["message_thread_id"] = json!(55);
    m["text"] = json!("The moon is out.");
    assert_eq!(tg(&host, m)["accepted"], true);
    until(|| server.count("/sendMessage") == 1);
    assert_eq!(model.count(), 4);
    let ctx = model.last_chat_context();
    assert_eq!(ctx["question"]["kind"]["reason"], "opening");
    assert!(!ctx.to_string().contains("maps"));
    let sent = server.api.requests.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[0].1["message"][0],
        json!({"type":"reply","data":{"id":"203"}})
    );
    assert_eq!(
        sent[0].1["message"][1]["data"]["text"],
        "Are the maps ready?"
    );
    assert_eq!(sent[1].1["message_thread_id"], 55);
    assert!(sent[1].1.get("reply_parameters").is_none());
    assert_eq!(sent[1].1["text"], "Shall we look at the moon?");
}

#[test]
fn plugin_image_uses_the_original_onebot_and_telegram_destinations_once() {
    let dir = tempfile::tempdir().unwrap();
    let server = PlatformServer::start(&dir.path().join("unused"));
    let h = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_ONEBOT_API_BASE", server.url.clone()),
            ("AIONEMA_ONEBOT_SELF_ID", "42".into()),
            ("AIONEMA_ONEBOT_SECRET", QQ_SECRET.into()),
            (
                "AIONEMA_ONEBOT_ACCESS_TOKEN",
                "synthetic-onebot-api-key".into(),
            ),
            ("AIONEMA_TELEGRAM_BOT_TOKEN", BOT_TOKEN.into()),
            ("AIONEMA_TELEGRAM_WEBHOOK_SECRET", TG_SECRET.into()),
            ("AIONEMA_TELEGRAM_USERNAME", "asterbot".into()),
            ("AIONEMA_TELEGRAM_API_BASE", server.url.clone()),
        ],
    );
    if !crate::plugins::images::install(&h) {
        return;
    }
    for room in [
        json!({"platform":"onebot","account":"42","conversation":"77"}),
        json!({"platform":"telegram","account":"123456","conversation":"-77"}),
    ] {
        h.post("/api/rooms", room).error_for_status().unwrap();
    }
    let command = "/sparkline 4 7 6 12 10 16";
    let mut update = telegram_message(44);
    update["text"] = json!(command);
    for _ in 0..2 {
        let response = signed_qq(&h, qq(43, json!(command)))
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap();
        assert!(response["status"]["delivered"].is_string(), "{response}");
        let result = tg(&h, update.clone());
        assert!(result["status"]["delivered"].is_string(), "{result}");
    }
    assert_eq!(server.count("/send_group_msg"), 1);
    assert_eq!(server.count("/sendPhoto"), 1);
    let requests = server.api.requests.lock().unwrap();
    let qq = &requests[0].1;
    assert_eq!(qq["group_id"], 77);
    assert_eq!(qq["message"][1]["data"]["text"], "4 → 16");
    assert!(
        qq["message"][2]["data"]["file"]
            .as_str()
            .unwrap()
            .starts_with("base64://iVBOR")
    );
    assert_eq!(requests[1].1, json!({"png":true,"caption":true}));
}
