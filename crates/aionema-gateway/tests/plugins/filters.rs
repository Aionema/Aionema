//! Exercise the first-party catalog filters in a disposable local Life.
use super::*;
use crate::bindings::{Endpoint, activate_initial};

fn item(host: &Host) -> Value {
    host.get("/api/plugins?q=demo.filters")
        .json::<Value>()
        .unwrap()["items"][0]
        .clone()
}

fn install(host: &Host) -> bool {
    if listing(host)["python"] != true {
        return false;
    }
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../sdk/python/examples/filters/manifest.json"
    ))
    .unwrap();
    let code = include_str!("../../../../sdk/python/examples/filters/plugin.py");
    let mut missing = manifest.clone();
    missing["capabilities"] = json!(["filter_recall"]);
    assert_eq!(
        host.post(
            "/api/plugins/import",
            json!({"manifest":missing,"code":code})
        )
        .status(),
        400
    );
    assert_eq!(
        host.post(
            "/api/plugins/import",
            json!({"manifest":manifest,"code":code})
        )
        .status(),
        204
    );
    for op in ["install", "enable"] {
        assert_eq!(host.post(MANAGE, action(&item(host), op)).status(), 204);
    }
    true
}

fn report(host: &Host, room: &str) -> Value {
    host.get(&format!("/api/rooms/{room}/participation"))
        .json::<Value>()
        .unwrap()["records"][0]["filters"]
        .clone()
}

fn bind(host: &Host, room: &str, steps: Vec<Value>) -> Endpoint {
    let model = Endpoint::scripted("catalog-fixture", vec![], steps);
    model.install(host, "filters");
    activate_initial(host, room, "filters");
    model
}

fn suggestion(term: &str, meaning: &str) -> Value {
    json!({"kind":"jargon","label":term,"quote":term,"detail":meaning})
}

#[test]
fn filters_keep_history_and_separate_explicit_learning_from_proposals() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if !install(&host) {
        return;
    }
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let source = "Sandbox means a temporary room";
    host.send(room, "old", source, None);
    host.send(room, "known", "Northstar means our meeting place", None);
    let known = host.catalog(room);
    assert!(known.iter().any(|entry| entry["label"] == "Sandbox"));
    let model = bind(
        &host,
        room,
        vec![
            json!({"choice":"reply","text":"Checking.","learn":[
                suggestion("Trail","forest path"),suggestion("Cove","tentative name"),
                suggestion("Missing","absent from message"),
                {"kind":"sticker","label":"Trail","quote":"Trail","detail":"not media"}
            ]}),
            json!({"choice":"silence","learn":[suggestion("Blue","starlight")]}),
            json!({"choice":"silence","learn":[suggestion("Dawn","arrival time")]}),
            json!({"choice":"reply","text":"Still here."}),
        ],
    );
    let result = host.send(room, "query", "Sandbox, Northstar, Trail and Cove?", None);
    assert_eq!(result["decision"]["reply"], "Checking.");
    let input = model.last_chat_context();
    let learned = input["chat"]["learned"].as_array().unwrap();
    assert_eq!(learned.len(), 1, "{input}");
    assert_eq!(learned[0]["label"], "Northstar");
    assert!(
        input["chat"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["text"] == source)
    );
    assert_eq!(
        report(&host, room),
        json!({
            "recall":{"total":2,"kept":1,"failed":false},
            "learning":{"total":2,"kept":1,"failed":false}
        })
    );
    let catalog = host.catalog(room);
    assert!(known.iter().all(|v| catalog.contains(v)));
    assert!(
        catalog
            .iter()
            .any(|v| v["label"] == "Trail" && v["basis"] == "inference")
    );
    assert!(
        !catalog
            .iter()
            .any(|v| v["label"] == "Cove" || v["label"] == "Missing")
    );

    let settings = "/api/learning-settings";
    let update = |learn, use_catalog| {
        let old = host.get(settings).json::<Value>().unwrap();
        let mut policy = old["settings"].clone();
        policy["jargon"] = json!({"learn":learn,"use":use_catalog});
        let response = host.post(
            settings,
            json!({"version":old["version"],"settings":policy}),
        );
        assert_eq!(response.status(), 200);
    };
    update(false, true);
    host.send(room, "learning-off", "Sandbox and Blue?", None);
    assert!(report(&host, room).get("learning").is_none());
    assert!(!host.catalog(room).iter().any(|v| v["label"] == "Blue"));
    update(true, false);
    host.send(room, "use-off", "Sandbox and Dawn?", None);
    let report_value = report(&host, room);
    assert!(report_value.get("recall").is_none());
    assert_eq!(report_value["learning"]["kept"], 1);
    assert!(host.catalog(room).iter().any(|v| v["label"] == "Dawn"));
    update(true, true);

    drop(host);
    let host = Host::start(dir.path());
    let reply = host.send(room, "reopen", "Sandbox?", None);
    assert_eq!(reply["decision"]["reply"], "Still here.");
    assert_eq!(report(&host, room)["recall"]["kept"], 0);
    assert_eq!(model.count(), 4);
    let erase = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            room,
            &format!("chat/{room}/query"),
            state["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(erase.status.success());
    assert!(!host.catalog(room).iter().any(|v| v["label"] == "Trail"));
}

#[test]
fn debugging_filters_is_isolated_and_a_hidden_sticker_cannot_be_sent_from_history() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if !install(&host) {
        return;
    }
    let meta = item(&host);
    let room = &host.info()["rooms"][0]["id"].as_str().unwrap().to_string();
    let preview = |rows: Value| {
        host.post(
            INVOKE,
            json!({"key":meta["key"],"version_token":meta["version_token"],
        "kind":"filter_recall","name":"hide_labels","text":rows.to_string()}),
        )
    };
    let mut entry =
        json!({"kind":"jargon","label":"Sandbox","basis":"observation","detail":"Synthetic"});
    let out = preview(json!([entry])).json::<Value>().unwrap();
    assert_eq!(out["omit"], json!([0]));
    assert_eq!(out["text"], "");
    entry["speaker"] = json!("extra");
    assert_eq!(preview(json!([entry])).status(), 400);
    assert!(host.catalog(room).is_empty());
    host.send(room, "sticker", "Sandbox", Some(PNG));
    let original = host
        .catalog(room)
        .into_iter()
        .find(|r| r["kind"] == "sticker")
        .unwrap();
    let digest = original["media"]["digest"].as_str().unwrap();
    let model = bind(
        &host,
        room,
        vec![json!({"choice":"sticker","digest":digest,"text":""})],
    );
    let response = host.send(room, "ask", "Send the Sandbox sticker", None);
    assert_eq!(model.count(), 1);
    assert_eq!(response["decision"], "silence");
    assert_eq!(report(&host, room)["recall"]["kept"], 0);
    assert!(host.catalog(room).contains(&original));
    assert_eq!(
        host.get(&format!("/api/rooms/{room}/media/{digest}"))
            .status(),
        200
    );
    let mut stale = action(&meta, "configure");
    stale["config"] = meta["config"].clone();
    assert_eq!(host.post(MANAGE, stale).status(), 204);
    assert_eq!(preview(json!([])).status(), 409);
}

#[test]
fn one_omission_covers_a_consolidated_copy_and_repairs_are_visible_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if !install(&host) {
        return;
    }
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    host.send(room, "old", "Sandbox means a draft note", None);
    let entry = host
        .catalog(room)
        .into_iter()
        .find(|r| r["kind"] == "jargon")
        .unwrap();
    let id = entry["id"].as_str().unwrap();
    let jobs = format!("/api/rooms/{room}/reflections");
    let queue = host
        .post(
            &jobs,
            json!({"kind":"consolidation","topic":"Sandbox","objects":[id]}),
        )
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    let task = queue["id"].as_str().unwrap();
    host.post(&format!("{jobs}/{task}/run"), json!({"provider":"local"}))
        .error_for_status()
        .unwrap();
    let model = bind(&host, room, vec![]);
    let active = item(&host);
    assert_eq!(host.post(MANAGE, action(&active, "disable")).status(), 204);
    host.send(room, "before", "What does Sandbox mean?", None);
    assert_eq!(model.last_chat_context()["consolidated"][0]["id"], id);
    assert_eq!(
        host.post(MANAGE, action(&item(&host), "enable")).status(),
        204
    );
    host.send(room, "filtered", "Read Sandbox?", None);
    let shown = model.last_chat_context();
    assert!(shown.get("consolidated").is_none());
    assert_eq!(shown["chat"]["learned"], json!([]));
    assert_eq!(
        report(&host, room)["recall"],
        json!({"total":1,"kept":0,"failed":false})
    );

    let lab = format!("/api/rooms/{room}/research");
    let opened = host
        .post(
            &format!("{lab}/start"),
            json!({"experiment":"repair-catalog"}),
        )
        .json::<Value>()
        .unwrap();
    host.client.patch(format!("{}{lab}/catalog/{id}",host.url))
        .header("cookie",&host.cookie)
        .header("x-aionema-request","console")
        .header("x-aionema-branch",opened["session"]["branch"].as_str().unwrap())
        .json(&json!({"expected_version":entry["version"],"label":"OpenField","detail":"new route","reason":"synthetic correction"}))
        .send().unwrap().error_for_status().unwrap();
    let preview = host
        .post(&format!("{lab}/repair/{id}/preview"), json!({}))
        .json::<Value>()
        .unwrap();
    host.post(
        &format!("{lab}/repair/{id}/apply"),
        json!({"life_id":state["life"],"token":preview["token"]}),
    )
    .error_for_status()
    .unwrap();
    host.send(room, "after", "OpenField or Sandbox?", None);
    let updated = model.last_chat_context();
    assert_eq!(updated["chat"]["learned"][0]["detail"], "new route");
    assert_eq!(updated["chat"]["learned"][0]["basis"], "research_edit");
    assert!(updated.get("consolidated").is_none());
    assert_eq!(report(&host, room)["recall"]["kept"], 1);
}
