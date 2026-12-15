//! Exercise the real administrator and ordinary model HTTP paths with synthetic room data.
use super::bindings::{Endpoint, activate_initial};
use super::*;

const GLOBAL: &str = "/api/learning-settings";

fn path(room: &str) -> String {
    format!("/api/rooms/{room}/learning-settings")
}
fn read(host: &Host, room: &str) -> Value {
    host.get(&path(room))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap()
}
fn write(host: &Host, room: &str, before: &Value, settings: &Value) -> Value {
    host.post(
        &path(room),
        json!({"version":before["version"],"settings":settings}),
    )
    .error_for_status()
    .unwrap()
    .json()
    .unwrap()
}
fn defaults() -> Value {
    let enabled = json!({"learn":true,"use":true});
    json!({"expression":enabled,"jargon":enabled,"sticker":enabled,"person":enabled,"memory":enabled})
}

#[test]
fn one_life_policy_covers_present_and_future_rooms_and_requires_current_admin_authority() {
    let d = tempfile::tempdir().unwrap();
    let host = Host::start(d.path());
    let state = host.info();
    let group = &state["rooms"][0];
    let room = group["id"].as_str().unwrap();
    let sibling: Value = host
        .post(
            "/api/rooms",
            json!({"conversation":group["scope"]["conversation"],"direct":true}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let other = sibling["id"].as_str().unwrap();
    assert_ne!(room, other);
    let initial: Value = host.get(GLOBAL).error_for_status().unwrap().json().unwrap();
    assert_eq!(initial["settings"], defaults());
    assert_eq!(initial["life"], state["life"]);
    assert!(initial.get("scope").is_none());
    assert_eq!(read(&host, room), initial);
    assert_eq!(initial["version"], 0);
    assert!(initial["operator"].is_null());
    assert!(initial["updated_at"].is_null());
    let mut policy = defaults();
    policy["jargon"]["use"] = json!(false);
    policy["expression"]["learn"] = json!(false);
    policy["sticker"]["use"] = json!(false);
    let a: Value = host
        .post(
            GLOBAL,
            json!({"version":initial["version"],"settings":policy}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(a["version"], 1);
    assert_eq!(a["settings"], policy);
    assert_eq!(a["operator"], "deployer");
    assert!(a["updated_at"].as_i64().unwrap() > 0);
    let restore = json!({"version":1,"settings":defaults()});
    assert_eq!(
        host.post(&path(room), json!({"version":0,"settings":defaults()}))
            .status(),
        409
    );
    assert_eq!(
        host.client
            .get(format!("{}{GLOBAL}", host.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        host.client
            .post(format!("{}{GLOBAL}", host.url))
            .header("cookie", &host.cookie)
            .json(&restore)
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(read(&host, other), a);
    let future: Value = host
        .post(
            "/api/rooms",
            json!({"conversation":"new group","topic":"night"}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let future = future["id"].as_str().unwrap();
    assert_eq!(read(&host, future), a);
    for id in [other, future] {
        host.send(id, "off", "My catchphrase is watch the stars", None);
        assert!(
            host.catalog(id)
                .iter()
                .all(|item| item["kind"] != "expression")
        );
    }
    host.send(other, "private", "Moonrise means a private walk.", None);
    assert!(
        host.catalog(other)
            .iter()
            .any(|item| item["label"] == "Moonrise")
    );
    assert!(
        !host
            .catalog(room)
            .iter()
            .any(|item| item["label"] == "Moonrise")
    );
    assert_eq!(host.get(&path("unknown-room")).status(), 404);
    assert!(
        host.post(
            &path(room),
            json!({"version":1,"settings":{"jargon":{"learn":true,"use":true}}})
        )
        .status()
        .is_client_error()
    );
    drop(host);
    let host = Host::start(d.path());
    assert_eq!(read(&host, room), a);
    host.send(room, "research-source", "我会把蓝色星图带到集合点", None);
    host.post(
        &format!("/api/rooms/{room}/research/start"),
        json!({"experiment":"room-settings-contrast"}),
    )
    .error_for_status()
    .unwrap();
    assert_eq!(host.post(&path(room), restore.clone()).status(), 409);
    assert_eq!(host.post(GLOBAL, restore.clone()).status(), 409);
    assert_eq!(host.post(&path(other), restore.clone()).status(), 409);
    assert_eq!(read(&host, room), a);
    host.post(&format!("/api/rooms/{room}/research/close"), json!({}))
        .error_for_status()
        .unwrap();
    let issued = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", d.path())
        .args(["admin", "add", "settings-editor"])
        .output()
        .unwrap();
    assert!(issued.status.success());
    let secret = String::from_utf8(issued.stdout).unwrap();
    let cookie = host.login(secret.split_whitespace().last().unwrap());
    let session = host
        .client
        .get(format!("{}{}", host.url, path(room)))
        .header("cookie", &cookie)
        .send()
        .unwrap();
    assert_eq!(session.status(), 200);
    let revoke = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", d.path())
        .args(["admin", "revoke", "settings-editor"])
        .output()
        .unwrap();
    assert!(revoke.status.success());
    assert_eq!(
        host.client
            .post(format!("{}{GLOBAL}", host.url))
            .header("cookie", cookie)
            .header("x-aionema-request", "console")
            .json(&restore)
            .send()
            .unwrap()
            .status(),
        401
    );
    let restored = write(&host, other, &a, &defaults());
    assert_eq!(restored["version"], 2);
    assert_eq!(restored["settings"], defaults());
    assert_eq!(host.get(GLOBAL).json::<Value>().unwrap(), restored);
    assert_eq!(read(&host, room), restored);
}

#[test]
fn ordinary_model_request_keeps_history_and_filters_catalog_and_learning_independently() {
    let d = tempfile::tempdir().unwrap();
    let host = Host::start(d.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let origin = "我们群里“星门”就是集合地点";
    host.send(room, "origin", origin, None);
    let original = host
        .catalog(room)
        .into_iter()
        .find(|r| r["kind"] == "jargon" && r["label"] == "星门")
        .unwrap();
    let endpoint = Endpoint::with_learning(
        "learning-fixture",
        vec![
            json!({"kind":"jargon","label":"copper tide","detail":"synthetic proposal","quote":"copper tide"}),
        ],
    );
    endpoint.install(&host, "learning-fixture");
    activate_initial(&host, room, "learning-fixture");
    let mut settings = defaults();
    settings["jargon"]["learn"] = json!(false);
    let before = write(&host, room, &read(&host, room), &settings);
    let first = host.send(
        room,
        "learn-off",
        "星门是什么意思？ A note mentions copper tide.",
        None,
    );
    assert_eq!(first["decision"]["reply"], "learning-fixture live");
    let input = endpoint.last_chat_context();
    let catalog = input["chat"]["learned"].as_array().unwrap();
    assert!(catalog.iter().any(|e| e["id"] == original["id"]));
    assert!(
        !host
            .catalog(room)
            .iter()
            .any(|v| v["label"] == "copper tide")
    );
    settings["jargon"] = json!({"learn":true,"use":false});
    write(&host, room, &before, &settings);
    host.send(
        room,
        "use-off",
        "再说说星门。 A second note mentions copper tide.",
        None,
    );
    let input = endpoint.last_chat_context();
    let catalog = input["chat"]["learned"].as_array().unwrap();
    assert!(catalog.iter().all(|v| v["kind"] != "jargon"));
    assert!(
        input["chat"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line["text"] == origin)
    );
    let admin = host.catalog(room);
    assert!(admin.iter().any(|v| v["id"] == original["id"]));
    assert!(
        admin
            .iter()
            .any(|v| v["label"] == "copper tide" && v["basis"] == "inference")
    );
    let detail: Value = host
        .get(&format!(
            "/api/rooms/{room}/catalog/{}",
            original["id"].as_str().unwrap()
        ))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        detail["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["text"] == origin)
    );
}

#[test]
fn sticker_use_controls_outgoing_choice_and_retains_operator_media_access() {
    let d = tempfile::tempdir().unwrap();
    let host = Host::start(d.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    host.send(room, "source-png", "晚安", Some(PNG));
    let sticker = host
        .catalog(room)
        .into_iter()
        .find(|v| v["kind"] == "sticker")
        .unwrap();
    let digest = sticker["media"]["digest"].as_str().unwrap();
    let mut settings = defaults();
    settings["sticker"]["use"] = json!(false);
    let disabled = write(&host, room, &read(&host, room), &settings);
    let reply = host.send(room, "no-sticker", "发个晚安表情", None);
    assert!(reply["decision"]["sticker"].is_null());
    assert!(reply["messages"].as_array().unwrap().last().unwrap()["media"].is_null());
    assert_eq!(
        host.get(&format!("/api/rooms/{room}/media/{digest}"))
            .status(),
        200
    );
    settings["sticker"] = json!({"learn":false,"use":true});
    write(&host, room, &disabled, &settings);
    host.send(room, "sticker-observed-again", "新图片用法", Some(PNG));
    let existing = host
        .catalog(room)
        .into_iter()
        .find(|r| r["id"] == sticker["id"])
        .unwrap();
    assert_eq!(existing, sticker);
    let back = host.send(room, "use-sticker", "发个晚安表情", None);
    assert_eq!(back["decision"]["sticker"]["digest"], digest);
}

#[test]
fn old_forms_cannot_silently_enable_people_or_memory() {
    let d = tempfile::tempdir().unwrap();
    let host = Host::start(d.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let mut policy = defaults();
    policy["person"]["learn"] = json!(false);
    policy["memory"]["use"] = json!(false);
    let previous = write(&host, room, &read(&host, room), &policy);
    let mut legacy = defaults();
    let fields = legacy.as_object_mut().unwrap();
    fields.remove("person");
    fields.remove("memory");
    legacy["expression"]["learn"] = json!(false);
    let result = write(&host, room, &previous, &legacy);
    policy["expression"]["learn"] = json!(false);
    assert_eq!(result["settings"], policy);
    host.send(room, "empty", "我喜欢散步", None);
    assert!(host.catalog(room).is_empty());
    host.send(room, "promise", "我答应带相机", None);
    assert_eq!(host.catalog(room)[0]["kind"], "memory");
    let result = host.send(room, "ask", "我答应过什么？", None);
    assert!(
        !result["decision"]["reply"]
            .as_str()
            .unwrap()
            .contains("相机")
    );
}
