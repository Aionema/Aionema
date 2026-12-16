//! Owner-only local marketplace and synthetic commands. Never refresh the remote index.
mod dependencies;
mod filters;
mod generation;
mod history;
pub(super) mod images;
mod registry;
mod storage;
mod tools;

use super::*;

// Exported by the standalone SDK. Only the built-in package needs to
// carry the worker source in this checkout.
pub(super) fn native_example(name: &str) -> Value {
    let builtin: Value =
        serde_json::from_str(include_str!("../../python/starlight.aionema-plugin")).unwrap();
    if name == "starlight" {
        return builtin;
    }
    let all: Value = serde_json::from_str(include_str!("fixtures/examples.json")).unwrap();
    assert_eq!(all["runtime_sha256"], builtin["runtime"]["sha256"]);
    let mut sample = all["examples"][name].clone();
    assert!(sample.is_object());
    sample["runtime"] = builtin["runtime"].clone();
    sample
}

const LIST: &str = "/api/plugins?source=aionema&q=starlight";
const MANAGE: &str = "/api/plugins/manage";
const INVOKE: &str = "/api/plugins/invoke";

fn listing(host: &Host) -> Value {
    let data: Value = host.get(LIST).error_for_status().unwrap().json().unwrap();
    assert_eq!(data["total"], 1);
    assert_eq!(data["items"][0]["id"], "aionema.starlight");
    data
}

fn action(item: &Value, name: &str) -> Value {
    json!({"key":item["key"],"version_token":item["version_token"],"action":name,"confirm":true})
}

fn review_request(item: &Value) -> Value {
    json!({"key":item["key"],"version_token":item["version_token"]})
}

fn diagnostics(host: &Host, item: &Value) -> Value {
    host.post("/api/plugins/history", review_request(item))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap()
}

fn review(host: &Host, item: &Value) -> Value {
    host.post("/api/plugins/review", review_request(item))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap()
}

fn reviewed_update(host: &Host, item: &Value) -> Value {
    let mut command = action(item, "update");
    command["review_id"] = review(host, item)["review_id"].clone();
    command
}

fn reviewed_rollback(host: &Host, item: &Value) -> Value {
    let mut request = review_request(item);
    request["action"] = json!("rollback");
    let report: Value = host
        .post("/api/plugins/review", request)
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(report["to"]["version"], item["rollback_version"]);
    let mut command = action(item, "rollback");
    command["review_id"] = report["review_id"].clone();
    command
}

fn change(host: &Host, item: &Value, name: &str) -> Value {
    assert_eq!(
        host.post(MANAGE, action(item, name)).status(),
        204,
        "{name}"
    );
    listing(host)["items"][0].clone()
}

fn count(item: &Value) -> Value {
    json!({"key":item["key"],"version_token":item["version_token"],
           "kind":"tool","name":"count","text":""})
}

fn requests(dir: &Path) -> usize {
    let db =
        aionema_runtime::store::Ledger::open_read_only(aionema_gateway::life_path(dir)).unwrap();
    db.snapshot()
        .unwrap()
        .trace()
        .iter()
        .filter(|row| row.stage == aionema_runtime::Stage::PluginRequested)
        .count()
}

#[test]
fn owner_can_import_and_install_without_python_but_cannot_bypass_authorization() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("no-python");
    let mut host = Host::with_env(
        dir.path(),
        &[("AIONEMA_PLUGIN_PYTHON", missing.display().to_string())],
    );
    assert_eq!(
        host.client
            .get(format!("{}{LIST}", host.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    let data = listing(&host);
    assert_eq!(data["python"], false);
    let item = &data["items"][0];
    let install = action(item, "install");
    let owner = host.cookie.clone();
    let issued = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args(["admin", "add", "reviewer"])
        .output()
        .unwrap();
    assert!(issued.status.success());
    host.cookie = host.login(
        std::str::from_utf8(&issued.stdout)
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap(),
    );
    assert_eq!(host.get(LIST).status(), 403);
    assert_eq!(
        host.post("/api/plugins/history", review_request(item))
            .status(),
        403
    );
    assert_eq!(
        host.post("/api/plugins/review", review_request(item))
            .status(),
        403
    );
    assert_eq!(host.post(MANAGE, install.clone()).status(), 403);
    host.cookie = owner;

    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let model = super::bindings::Endpoint::scripted(
        "approval-fixture",
        vec![],
        vec![
            json!({"choice":"silence","learn":[{"kind":"jargon","label":"Moonbell",
            "quote":"Moonbell means the end of a shift.","detail":"the end of a shift"}]}),
        ],
    );
    model.install(&host, "approval-fixture");
    super::bindings::activate_initial(&host, room, "approval-fixture");
    host.send(room, "source", "Moonbell means the end of a shift.", None);
    assert_eq!(model.count(), 1);
    assert!(
        host.catalog(room)
            .iter()
            .any(|row| row["label"] == "Moonbell")
    );
    let lab = format!("/api/rooms/{room}/research");
    host.post(
        &format!("{lab}/start"),
        json!({"experiment":"plugin-access"}),
    )
    .error_for_status()
    .unwrap();
    assert_eq!(host.get(LIST).status(), 409);
    assert_eq!(host.post(MANAGE, install.clone()).status(), 409);
    host.post(&format!("{lab}/close"), json!({}))
        .error_for_status()
        .unwrap();

    let actual = native_example("starlight");
    let runtime = &actual["runtime"];
    assert_eq!(item["runtime"]["protocol"], 1);
    assert_eq!(item["runtime"]["version"], runtime["version"]);
    assert_eq!(item["runtime"]["sha256"], runtime["sha256"]);
    assert!(item["runtime"].get("source").is_none());
    for (field, wrong) in [
        ("protocol", json!(2)),
        ("version", json!("1.0.0")),
        ("source", json!("pass")),
        ("sha256", json!("0".repeat(64))),
    ] {
        let mut bad = actual.clone();
        bad["runtime"][field] = wrong;
        assert_eq!(host.post("/api/plugins/import", bad).status(), 400);
    }
    assert_eq!(host.post("/api/plugins/import", actual).status(), 204);
    assert_eq!(listing(&host)["items"][0]["installed"], false);
    let installed = change(&host, item, "install");
    assert_eq!(installed["installed"], true);
    assert_eq!(installed["enabled"], false);
    assert_eq!(requests(dir.path()), 0);
    assert_eq!(host.post(MANAGE, install).status(), 409);
    assert_eq!(host.post(INVOKE, count(&installed)).status(), 403);
    assert!(
        host.post(MANAGE, action(&installed, "enable"))
            .status()
            .is_client_error()
    );
    assert!(host.send(room, "disabled", "/starlight Mira", None)["decision"].is_null());
    assert_eq!(change(&host, &installed, "remove")["installed"], false);
}

#[test]
fn one_grant_and_config_cover_all_rooms_while_counters_and_replays_stay_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let data = listing(&host);
    if data["python"] != true {
        return;
    }
    let info = host.info();
    let group = info["rooms"][0]["id"].as_str().unwrap();
    let create = |name: &str, direct: bool| {
        host.post("/api/rooms", json!({"conversation":name,"direct":direct}))
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let private = create("Mira", true);
    let installed = change(&host, &data["items"][0], "install");
    let mut unconfirmed = action(&installed, "enable");
    unconfirmed["confirm"] = json!(false);
    assert!(host.post(MANAGE, unconfirmed).status().is_client_error());
    let mut forged = action(&installed, "enable");
    forged["version_token"] = json!("forged");
    assert_eq!(host.post(MANAGE, forged).status(), 409);
    let enabled = change(&host, &installed, "enable");
    assert_eq!(host.post(INVOKE, count(&installed)).status(), 409);
    let future = create("North slope", false);
    let rooms = [group, private.as_str(), future.as_str()];
    let send = |room: &str, id: &str, text: &str| {
        let result = host.send(room, id, text, None);
        if !result["decision"].is_null() {
            assert!(result["delivery"]["delivered"].is_string(), "{result}");
        }
        result["decision"].clone()
    };
    for room in rooms {
        assert_eq!(
            send(room, "first", "/starlight Mira")["reply"],
            "你好，Mira！ ✦ 1"
        );
    }
    // The same event is acknowledged again. The next fresh command reveals any double increment.
    send(group, "first", "/starlight Mira");
    assert_eq!(requests(dir.path()), rooms.len());
    let debug: Value = host
        .post(INVOKE, count(&enabled))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(debug["text"], "0");
    let mut config = action(&enabled, "configure");
    config["config"] = json!({"greeting":"晚安","step":2,"show_count":true});
    assert_eq!(host.post(MANAGE, config).status(), 204);
    let configured = &listing(&host)["items"][0];
    for room in rooms {
        assert_eq!(
            send(room, "second", "/aionema.starlight:starlight Mira")["reply"],
            "晚安，Mira！ ✦ 3"
        );
    }
    let disabled = change(&host, configured, "disable");
    assert!(send(&private, "off", "/starlight Mira").is_null());
    let enabled = change(&host, &disabled, "enable");
    assert_eq!(
        send(group, "third", "/starlight Mira")["reply"],
        "晚安，Mira！ ✦ 5"
    );
    let mut remove = action(&enabled, "remove");
    remove["data_policy"] = json!("clear");
    assert_eq!(host.post(MANAGE, remove).status(), 204);
    assert_eq!(listing(&host)["items"][0]["installed"], false);
    for room in rooms {
        assert!(send(room, "removed", "/starlight Mira").is_null());
    }
}

#[test]
fn native_hooks_edit_only_the_planning_view_and_the_proposed_reply() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let model = super::bindings::Endpoint::scripted(
        "Assistant: Sky",
        vec![],
        vec![
            json!({"choice":"reply","text":"First draft from the planner"}),
            json!({"choice":"reply","text":"Assistant: Sky live"}),
            json!({"choice":"reply","text":"Assistant: Sky live","topic":1}),
            json!({"choice":"reply","text":"Assistant: Sky live"}),
            json!({"choice":"reply","text":"Assistant: Sky live"}),
            json!({"choice":"silence"}),
            json!({"choice":"silence"}),
        ],
    );
    model.install(&host, "sky");
    super::bindings::activate_initial(&host, &room, "sky");

    let demo = native_example("hooks");
    let mut ungranted = demo.clone();
    ungranted["manifest"]["capabilities"] = json!(["log", "reply"]);
    assert_eq!(host.post("/api/plugins/import", ungranted).status(), 400);
    assert_eq!(host.post("/api/plugins/import", demo).status(), 204);
    let list = || {
        host.get("/api/plugins?q=demo.hooks")
            .json::<Value>()
            .unwrap()["items"][0]
            .clone()
    };
    let command = |op| assert_eq!(host.post(MANAGE, action(&list(), op)).status(), 204);
    command("install");
    let send = |id, text| host.send(&room, id, text, None)["decision"].clone();
    command("enable");
    let mut local = action(&list(), "configure");
    local["config"] = list()["config"].clone();
    local["config"]["blocked_terms"] = json!(["First draft"]);
    assert_eq!(host.post(MANAGE, local).status(), 204);
    assert_eq!(send("hello", "Hello"), "silence");
    assert_eq!(send("hello", "Hello"), "silence");
    assert_eq!(model.count(), 1);
    assert_eq!(model.last_chat_context()["question"]["text"], "Hello");
    command("disable");
    assert_eq!(send("first", "Campsite?")["reply"], "Assistant: Sky live");
    command("enable");
    let mut cfg = action(&list(), "configure");
    cfg["config"] = list()["config"].clone();
    cfg["config"]["keep_ratio"] = json!(0);
    assert_eq!(host.post(MANAGE, cfg.clone()).status(), 204);
    let long = format!("campsite {}?", "a".repeat(16374));
    assert_eq!(send("next", &long)["reply"], "Sky live");
    let ctx = model.last_chat_context();
    assert_eq!(ctx["question"]["text"], long);
    // The matching member line survives. Dropping its answer still invalidates
    // the proposal, even when the planner returns the formerly valid position.
    assert!(
        ctx["chat"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line["text"] == "Campsite?")
    );
    assert!(ctx["chat"].get("topic").is_none());
    let transcript = host
        .get(&format!("/api/rooms/{room}/messages"))
        .json::<Value>()
        .unwrap();
    let next = transcript["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| line["text"] == long)
        .unwrap();
    assert!(next.get("topic").is_none());
    assert_eq!(
        ctx["chat"]["plugin_hints"],
        json!(["Answer the question first."])
    );
    assert!(
        ctx["chat"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["from_subject"] == false)
    );
    assert_eq!(send("next", &long)["reply"], "Sky live");
    assert_eq!(model.count(), 3);
    cfg["version_token"] = list()["version_token"].clone();
    cfg["config"]["blocked_terms"] = json!(["Sky"]);
    assert_eq!(host.post(MANAGE, cfg).status(), 204);
    assert_eq!(send("veto", "Again?"), "silence");
    assert_eq!(model.count(), 4);
    command("disable");
    assert_eq!(send("after", "Ready?")["reply"], "Assistant: Sky live");
    let ctx = model.last_chat_context();
    assert!(ctx["chat"].get("plugin_hints").is_none());
    let replies = ctx["chat"]["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["from_subject"] == true)
        .map(|l| l["text"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies, ["Assistant: Sky live", "Sky live"]);

    // The text filter must also cover the directly quoted copy of an
    // assistant line. Its inbound counterpart remains a distinct source.
    command("enable");
    let target = format!("chat/{room}/first");
    let quote = |id: &str, from_subject: bool| {
        host.post(
            &format!("/api/rooms/{room}/messages"),
            json!({"id":id,"text":"Which message?",
                   "reply_to":{"event":target,"from_subject":from_subject}}),
        )
        .error_for_status()
        .unwrap();
        model.last_chat_context()
    };
    let filtered = quote("filtered-quote", true);
    assert!(filtered["chat"]["referenced"].is_null());
    assert_eq!(filtered["chat"]["thread"]["resolution"], "unavailable");
    assert!(filtered["question"]["kind"]["reply_to"].is_null());
    assert!(!filtered.to_string().contains("Assistant: Sky live"));
    let member = quote("member-quote", false);
    assert_eq!(member["chat"]["referenced"]["text"], "Campsite?");
    assert_eq!(member["chat"]["referenced"]["from_subject"], false);
    assert!(!member.to_string().contains("Assistant: Sky live"));
    let mut keep = action(&list(), "configure");
    keep["config"] = list()["config"].clone();
    keep["config"]["keep_ratio"] = json!(1);
    assert_eq!(host.post(MANAGE, keep).status(), 204);
    assert_eq!(send("intact", "Which campsite?"), "silence");
    assert!(model.last_chat_context()["chat"]["topic"]["candidates"].is_array());
}

fn observer(host: &Host) -> Value {
    host.get("/api/plugins?q=demo.observer")
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap()["items"][0]
        .clone()
}

fn wait_observers(host: &Host, observations: u64, receipts: u64) -> Value {
    let end = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        let item = observer(host);
        let rows = &item["observers"];
        if rows[0]["completed"] == observations && rows[1]["completed"] == receipts {
            for i in [0, 1] {
                assert_eq!(rows[i]["failed"], 0);
                assert_eq!(rows[i]["dropped"], 0);
            }
            return rows.clone();
        }
        assert!(
            std::time::Instant::now() < end,
            "unexpected observer results: {rows}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn subscriptions_follow_committed_messages_and_receipt_changes_only() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let pkg = native_example("observer");
    let mut invalid = pkg.clone();
    invalid["manifest"]["capabilities"] = json!(["log", "message_observed"]);
    assert_eq!(host.post("/api/plugins/import", invalid).status(), 400);
    assert_eq!(host.post("/api/plugins/import", pkg).status(), 204);
    let change = |op| {
        assert_eq!(
            host.post(MANAGE, action(&observer(&host), op)).status(),
            204
        )
    };
    change("install");
    change("enable");
    let item = observer(&host);
    let check = host.post(
        INVOKE,
        json!({"key":item["key"],"version_token":item["version_token"],
        "name":"receipt","kind":"delivery_recorded","text":"rejected"}),
    );
    let out: Value = check.error_for_status().unwrap().json().unwrap();
    assert!(out["logs"][0].as_str().unwrap().contains("rejected"));
    assert_eq!(out["text"], "");
    wait_observers(&host, 0, 0);
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let raw: Value = host
        .post(
            "/api/rooms",
            json!({"platform":"bridge","account":"north","conversation":"unplanned"}),
        )
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let input = json!({"room":raw["id"],"id":"before","speaker":"001","display":"Guest","text":"Same message","addressed":true});
    assert!(host.bridge("/gateway/messages", input.clone())["action"].is_null());
    assert!(host.catalog(raw["id"].as_str().unwrap()).is_empty());
    let model = super::bindings::Endpoint::scripted(
        "observer-fixture",
        vec![],
        vec![
            json!({"choice":"silence","meaning":{"privacy":"hold"}}),
            json!({"choice":"reply","text":"One acknowledged reply"}),
            json!({"choice":"reply","text":"Bridge reply"}),
            json!({"choice":"reply","text":"After restart"}),
        ],
    );
    model.install(&host, "observer-fixture");
    super::bindings::activate_initial(&host, &room, "observer-fixture");
    assert!(host.bridge("/gateway/messages", input)["action"].is_null());
    assert_eq!(model.count(), 0);
    model.set_hold(true);
    let held = std::thread::scope(|thread| {
        let pending = thread.spawn(|| host.send(&room, "held", "Same message", None));
        super::initiative::until(|| model.count() == 1);
        let waiting = observer(&host);
        model.set_hold(false);
        assert_eq!(waiting["observers"][0]["completed"], 0);
        pending.join().unwrap()
    });
    assert!(held["delivery"].is_null());
    assert_eq!(model.count(), 1);
    wait_observers(&host, 0, 0);
    for _ in 0..2 {
        assert!(host.send(&room, "a", "Same message", None)["delivery"]["delivered"].is_string());
    }
    assert_eq!(wait_observers(&host, 1, 1)[1]["last_status"], "delivered");
    host.send(&room, "control", "/source", None);
    let new:Value=host.post("/api/rooms",json!({
        "platform":"bridge","account":"north","conversation":"synthetic-private","direct":true
    })).json().unwrap();
    let body = json!({"room":new["id"],"id":"m","speaker":"private-id","display":"Guest","text":"private-text","addressed":true});
    for _ in 0..2 {
        host.bridge("/gateway/messages", body.clone());
    }
    let rows = wait_observers(&host, 2, 2);
    assert_eq!(rows[1]["last_status"], "uncertain");
    for _ in 0..2 {
        host.bridge(
            "/gateway/receipts",
            json!({"room":new["id"],"id":"m","receipt":"private-ref"}),
        );
    }
    let final_rows = wait_observers(&host, 2, 3);
    assert_eq!(final_rows[1]["last_status"], "delivered");
    assert!(!final_rows.to_string().contains("private"));
    change("disable");
    drop(host);
    let host = Host::start(dir.path());
    assert_eq!(
        host.post(MANAGE, action(&observer(&host), "enable"))
            .status(),
        204
    );
    host.bridge("/gateway/messages", body);
    host.bridge(
        "/gateway/receipts",
        json!({"room":new["id"],"id":"m","receipt":"private-ref"}),
    );
    host.send(&room, "next", "Hello", None);
    wait_observers(&host, 1, 1);
    assert_eq!(model.count(), 4);
}

#[test]
fn reloading_a_plugin_preserves_data_and_starts_a_new_health_window() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let data = listing(&host);
    if data["python"] != true {
        return;
    }
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_string();
    let installed = change(&host, &data["items"][0], "install");
    assert_eq!(installed["health"]["state"], "disabled");
    let enabled = change(&host, &installed, "enable");
    assert_eq!(enabled["health"]["state"], "idle");
    let greet = |host: &Host, id: &str| {
        host.send(&room, id, "/starlight Vesper", None)["decision"]["reply"].clone()
    };
    assert_eq!(greet(&host, "one"), "你好，Vesper！ ✦ 1");
    let current = diagnostics(&host, &enabled);
    assert_eq!(current["health"]["state"], "healthy");
    assert_eq!(current["entries"][0]["kind"], "command");
    assert_eq!(current["entries"][0]["room"].as_str().unwrap().len(), 12);
    let mut unconfirmed = action(&enabled, "reload");
    unconfirmed["confirm"] = json!(false);
    assert!(host.post(MANAGE, unconfirmed).status().is_client_error());
    let new = change(&host, &enabled, "reload");
    assert_eq!(new["enabled"], true);
    assert_eq!(new["health"]["calls"], 0);
    assert_eq!(new["storage"]["rooms"], 1);
    assert_eq!(host.post(INVOKE, count(&enabled)).status(), 409);
    assert_eq!(greet(&host, "one"), "你好，Vesper！ ✦ 1");
    assert_eq!(greet(&host, "two"), "你好，Vesper！ ✦ 2");
    drop(host);
    let host = Host::start(dir.path());
    let info = diagnostics(&host, &new);
    assert_eq!(info["health"]["calls"], 1);
    assert_eq!(info["entries"][1]["kind"], "reload");
    assert_eq!(info["lost"], 0);
    for hidden in [
        "Vesper",
        "Star count updated",
        "你好",
        room.as_str(),
        "generation",
        "config",
    ] {
        assert!(!info.to_string().contains(hidden));
    }
    let mut remove = action(&new, "remove");
    remove["data_policy"] = json!("clear");
    assert_eq!(host.post(MANAGE, remove).status(), 204);
    let absent = listing(&host)["items"][0].clone();
    assert!(absent["health"].is_null());
    assert_eq!(absent["has_history"], true);
    assert_eq!(diagnostics(&host, &absent)["entries"][0]["kind"], "remove");
}

#[test]
fn plugin_detail_uses_the_exact_catalog_key_and_current_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let item = &listing(&host)["items"][0];
    let path = format!("/api/plugins?key={}", item["key"].as_str().unwrap());
    assert_eq!(
        host.client
            .get(format!("{}{path}", host.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    let read = |path: &str| {
        host.get(path)
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()
    };
    let view = read(&path);
    assert_eq!(view["total"], 1);
    assert_eq!(view["items"][0], *item);
    assert_eq!(read("/api/plugins?key=unknown")["total"], 0);
    assert_eq!(read(&format!("{path}&view=installed"))["total"], 0);
    assert_eq!(host.post(MANAGE, action(item, "install")).status(), 204);
    let current = read(&path);
    assert_eq!(current["items"][0]["installed"], true);
    assert_ne!(current["items"][0]["version_token"], item["version_token"]);
}
