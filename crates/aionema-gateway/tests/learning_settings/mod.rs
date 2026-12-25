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
    json!({"expression":enabled,"jargon":enabled,"sticker":enabled,"person":enabled,"memory":enabled,
        "planning_round_limit":8,"interpretation_threshold":3,
        "group_planning":{"min_messages":2,"max_messages":5,"min_probability":60,"max_probability":100,
            "wait_ms":800,"recent_messages":3,"preview_chars":384},
        "preferences":{"history_limit":12,"learning_threshold":1,"half_life_days":14,
        "recall_limit":4,"cooldown_minutes":10}})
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
    let endpoint = Endpoint::with_learning(
        "policy-fixture",
        vec![
            json!({"kind":"expression","label":"watch the stars","detail":"watch the stars","quote":"watch the stars"}),
            json!({"kind":"jargon","label":"Moonrise","detail":"a private walk","quote":"Moonrise means a private walk."}),
            json!({"kind":"memory","label":"蓝色星图","detail":"蓝色星图","quote":"我会把蓝色星图带到集合点"}),
        ],
    );
    endpoint.install(&host, "policy-fixture");
    activate_initial(&host, room, "policy-fixture");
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
    let endpoint = Endpoint::with_learning(
        "learning-fixture",
        vec![
            json!({"kind":"jargon","label":"星门","detail":"集合地点","quote":origin}),
            json!({"kind":"jargon","label":"copper tide","detail":"synthetic proposal","quote":"copper tide"}),
        ],
    );
    endpoint.install(&host, "learning-fixture");
    activate_initial(&host, room, "learning-fixture");
    host.send(room, "origin", origin, None);
    let original = host
        .catalog(room)
        .into_iter()
        .find(|r| r["kind"] == "jargon" && r["label"] == "星门")
        .unwrap();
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
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let expected = format!(
        "{:x}",
        Sha256::digest(
            base64::engine::general_purpose::STANDARD
                .decode(PNG)
                .unwrap()
        )
    );
    let suggest = json!({"choice":"silence","learn":[{"kind":"sticker","label":"晚安","detail":"晚安","quote":expected}]});
    let endpoint = Endpoint::scripted(
        "sticker-fixture",
        vec![],
        vec![
            suggest.clone(),
            json!({"choice":"reply","text":"Good night"}),
            suggest,
            json!({"choice":"sticker","digest":expected,"text":"晚安"}),
        ],
    );
    endpoint.install(&host, "sticker-fixture");
    activate_initial(&host, room, "sticker-fixture");
    host.send(room, "source-png", "晚安", Some(PNG));
    let sticker = host
        .catalog(room)
        .into_iter()
        .find(|v| v["kind"] == "sticker")
        .unwrap();
    let digest = sticker["media"]["digest"].as_str().unwrap();
    assert_eq!(digest, expected);
    let mut settings = defaults();
    settings["sticker"]["use"] = json!(false);
    let disabled = write(&host, room, &read(&host, room), &settings);
    let reply = host.send(room, "no-sticker", "发个晚安表情", None);
    assert!(reply["decision"]["sticker"].is_null());
    assert!(
        endpoint.last_chat_context()["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["kind"] != "sticker")
    );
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
    assert!(
        endpoint.last_chat_context()["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "sticker")
    );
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
    let planner = Endpoint::with_learning(
        "legacy-form",
        vec![
            json!({"kind":"person","label":"散步","quote":"我喜欢散步","detail":"散步",
            "claim":{"predicate":"preference","value":"散步","positive":true}}),
            json!({"kind":"memory","label":"相机","quote":"我答应带相机","detail":"相机"}),
        ],
    );
    planner.install(&host, "legacy-form");
    activate_initial(&host, room, "legacy-form");
    host.send(room, "empty", "我喜欢散步", None);
    assert!(host.catalog(room).is_empty());
    host.send(room, "promise", "我答应带相机", None);
    assert_eq!(host.catalog(room)[0]["kind"], "memory");
    let result = host.send(room, "ask", "我答应过什么？", None);
    assert!(
        planner.last_chat_context()["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["kind"] != "memory")
    );
    assert!(
        !result["decision"]["reply"]
            .as_str()
            .unwrap()
            .contains("相机")
    );
}

#[test]
fn memory_preferences_are_versioned_across_chats_without_losing_an_override() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let initial = read(&h, room);
    let mut settings = defaults();
    assert_eq!(initial["settings"], settings);
    settings["preferences"] = json!({"history_limit":128,"learning_threshold":5,
        "half_life_days":3650,"recall_limit":0,"cooldown_minutes":1440});
    let updated = write(&h, room, &initial, &settings);
    assert_eq!(updated["settings"], settings);
    assert_eq!(updated["version"], 1);
    let next: Value = h
        .post(
            "/api/rooms",
            json!({"conversation":"New preferences room","direct":true}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let other = next["id"].as_str().unwrap();
    assert_eq!(read(&h, other), updated);
    let options = |id: &str| format!("/api/rooms/{id}/options");
    let get = |id: &str| {
        h.get(&options(id))
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()
    };
    let chat = get(room);
    assert_eq!(chat["defaults"]["history_limit"], 128);
    assert_eq!(chat["effective"]["history_limit"], 128);
    let changed: Value = h
        .post(
            &options(room),
            json!({"life":state["life"],"version":chat["version"],
        "source_version":chat["source_version"],"options":{"history_limit":96}}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(changed["effective"]["history_limit"], 96);
    for (field, invalid) in [
        ("history_limit", 129),
        ("history_limit", -1),
        ("learning_threshold", 0),
        ("learning_threshold", 6),
        ("half_life_days", 0),
        ("half_life_days", 3651),
        ("recall_limit", 5),
        ("cooldown_minutes", 1441),
    ] {
        let mut bad = settings.clone();
        bad["preferences"][field] = json!(invalid);
        assert!(
            h.post(GLOBAL, json!({"version":1,"settings":bad}))
                .status()
                .is_client_error(),
            "{field}"
        );
        assert_eq!(read(&h, room), updated);
    }
    let mut legacy = settings.clone();
    legacy.as_object_mut().unwrap().remove("preferences");
    legacy["person"]["learn"] = json!(false);
    let preserved = write(&h, other, &updated, &legacy);
    assert_eq!(
        preserved["settings"]["preferences"],
        settings["preferences"]
    );
    assert_eq!(preserved["settings"]["person"]["learn"], false);
    assert_eq!(
        h.post(GLOBAL, json!({"version":1,"settings":defaults()}))
            .status(),
        409
    );
    let mut minimum = defaults();
    minimum["preferences"] = json!({"history_limit":0,"learning_threshold":1,"half_life_days":1,
        "recall_limit":4,"cooldown_minutes":0});
    let limited = write(&h, other, &preserved, &minimum);
    assert_eq!(get(room)["defaults"]["history_limit"], 0);
    assert_eq!(get(room)["effective"]["history_limit"], 96);
    assert_eq!(get(other)["effective"]["history_limit"], 0);
    let separate = tempfile::tempdir().unwrap();
    let second = Host::start(separate.path());
    assert_ne!(second.info()["life"], state["life"]);
    assert_eq!(
        second.get(GLOBAL).json::<Value>().unwrap()["settings"],
        defaults()
    );
    drop(second);
    drop(h);
    let reopened = Host::start(dir.path());
    assert_eq!(read(&reopened, room), limited);
    let reset = write(&reopened, room, &limited, &defaults());
    assert_eq!(reset["settings"], defaults());
    assert_eq!(read(&reopened, other), reset);
    let view = reopened.get(&options(room)).json::<Value>().unwrap();
    assert_eq!(view["defaults"]["history_limit"], 12);
    assert_eq!(view["effective"]["history_limit"], 96);
}

#[test]
fn group_planning_is_life_wide_versioned_and_preserved_by_older_forms() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let read_global =
        |h: &Host| -> Value { h.get(GLOBAL).error_for_status().unwrap().json().unwrap() };
    let initial = read_global(&host);
    assert_eq!(initial["settings"], defaults());
    let mut policy = defaults();
    policy["group_planning"] = json!({"min_messages":1,"max_messages":16,
        "min_probability":0,"max_probability":0,"wait_ms":5000,"recent_messages":0,"preview_chars":0});
    let saved = write(&host, room, &initial, &policy);
    assert_eq!(saved["version"], 1);
    assert_eq!(read_global(&host), saved);

    let reject = |bad: Value| {
        let mut invalid = policy.clone();
        invalid["group_planning"] = bad;
        assert!(
            host.post(GLOBAL, json!({"version":1,"settings":invalid}))
                .status()
                .is_client_error()
        );
        assert_eq!(read_global(&host), saved);
    };
    reject(Value::Null);
    reject(json!({"max_messages":5,"recent_messages":3,"preview_chars":384}));
    for (field, invalid) in [
        ("min_messages", json!(0)),
        ("min_messages", json!(6)),
        ("max_messages", json!(1)),
        ("max_messages", json!(17)),
        ("max_probability", json!(59)),
        ("min_probability", json!(101)),
        ("max_probability", json!(101)),
        ("min_probability", json!(-1)),
        ("min_probability", json!(0.5)),
        ("wait_ms", json!(-1)),
        ("wait_ms", json!(5001)),
        ("recent_messages", json!(-1)),
        ("recent_messages", json!(129)),
        ("preview_chars", json!(1)),
        ("preview_chars", json!(63)),
        ("preview_chars", json!(4097)),
        ("preview_chars", json!("384")),
        ("unknown", json!(true)),
    ] {
        let mut bad = defaults()["group_planning"].clone();
        bad[field] = invalid;
        reject(bad);
    }

    let mut legacy = defaults();
    legacy.as_object_mut().unwrap().remove("group_planning");
    legacy["preferences"]["history_limit"] = json!(1);
    let restored = write(&host, room, &saved, &legacy);
    assert_eq!(
        restored["settings"]["group_planning"],
        policy["group_planning"]
    );
    assert_eq!(restored["version"], 2);
    assert_eq!(
        host.post(GLOBAL, json!({"version":1,"settings":defaults()}))
            .status(),
        409
    );
    drop(host);
    let host = Host::start(dir.path());
    assert_eq!(read_global(&host), restored);
    let mut tuned = restored["settings"].clone();
    tuned["group_planning"] = json!({"min_messages":1,"max_messages":1,
        "min_probability":100,"max_probability":100,"wait_ms":0,"recent_messages":128,"preview_chars":4096});
    let changed: Value = host
        .post(GLOBAL, json!({"version":2,"settings":tuned}))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(changed["settings"], tuned);
    assert_eq!(read(&host, room), changed);
    assert_eq!(
        write(&host, room, &changed, &defaults())["settings"],
        defaults()
    );
}
