//! Real SDK workers and local provider fixtures through the authenticated host.
use super::*;
use crate::bindings::{Endpoint, activate_initial};
use crate::initiative::until;

fn bind(host: &Host, room: &str, protocol: &str, choices: Vec<Value>) -> Endpoint {
    let model = Endpoint::scripted("planner", vec![], choices);
    model.install_protocol(host, "planner", protocol);
    activate_initial(host, room, "planner");
    model
}

fn tool(arguments: Value) -> Value {
    json!({"choice":"tool","tool":1,"arguments":arguments})
}

fn participation(host: &Host, room: &str) -> Value {
    host.get(&format!("/api/rooms/{room}/participation"))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap()
}

// Inspect the bytes delivered to the intended provider, including the absence
// of a second tool menu. No configuration or storage travels with the schema.
fn pair(model: &Endpoint, start: usize, path: &str, item: &Value, arguments: Value, text: &str) {
    let input = |index| {
        let body = model.request(index);
        serde_json::from_str::<Value>(body.pointer(path).unwrap().as_str().unwrap()).unwrap()
    };
    let first = input(start);
    let second = input(start + 1);
    let entry = item["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "tool")
        .unwrap();
    assert_eq!(
        first["chat"]["tools"],
        json!([{
            "plugin":item["id"], "name":entry["name"],
            "description":entry["description"], "parameters":entry["parameters"]
        }])
    );
    assert!(first["chat"].get("tool_result").is_none());
    assert_eq!(first["question"], second["question"]);
    assert!(second["chat"].get("tools").is_none());
    assert_eq!(
        second["chat"]["tool_result"],
        json!({
            "plugin":item["id"], "name":entry["name"], "scope":first["question"]["scope"],
            "arguments":arguments, "text":text
        })
    );
}

#[test]
fn chat_completions_reads_only_live_counter_sources_in_the_current_room() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let data = listing(&host);
    if data["python"] != true {
        return;
    }
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other: Value = host
        .post("/api/rooms", json!({"conversation":"Mira","direct":true}))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let installed = change(&host, &data["items"][0], "install");
    let item = change(&host, &installed, "enable");
    let mut choices = Vec::new();
    for text in ["One star.", "None here.", "None now."] {
        choices.extend([tool(json!({})), json!({"choice":"reply","text":text})]);
    }
    let model = bind(&host, room, "openai_compatible", choices);
    let path = "/messages/1/content";
    for _ in 0..2 {
        let command = host.send(room, "add", "/starlight Mira", None);
        assert_eq!(command["decision"]["reply"], "你好，Mira！ ✦ 1");
    }
    assert_eq!(model.count(), 0);
    let ask = |room, id| host.send(room, id, "How many stars?", None)["decision"]["reply"].clone();
    // A grant change in a different room cannot retire this read.
    let other_id = other["id"].as_str().unwrap();
    model.set_hold(true);
    let response = std::thread::scope(|thread| {
        let pending = thread.spawn(|| ask(room, "total"));
        until(|| model.count() == 1);
        let view = crate::sources::accepted(host.get("/api/sources"));
        crate::sources::set_mode(&host, &view, other_id, "receive_only");
        model.set_hold(false);
        pending.join().unwrap()
    });
    let view = crate::sources::accepted(host.get("/api/sources"));
    crate::sources::set_mode(&host, &view, other_id, "active");
    assert_eq!(response, "One star.");
    assert_eq!(ask(room, "total"), "One star.");
    assert_eq!(model.count(), 2);
    pair(&model, 0, path, &item, json!({}), "1");
    let log = participation(&host, room);
    assert_eq!(
        log["records"][0]["tool"],
        json!({
            "plugin":"aionema.starlight","name":"count","status":"completed","calls":2
        })
    );
    assert_eq!(log["records"][0]["tokens"], 32);
    assert_eq!(log["today"]["planning"], 2);
    assert_eq!(log["today"]["known_tokens"], 32);
    assert_eq!(ask(other["id"].as_str().unwrap(), "total"), "None here.");
    pair(&model, 2, path, &item, json!({}), "0");

    let erase = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            room,
            &format!("chat/{room}/add"),
            info["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        erase.status.success(),
        "{}",
        String::from_utf8_lossy(&erase.stderr)
    );
    assert_eq!(ask(room, "again"), "None now.");
    pair(&model, 4, path, &item, json!({}), "0");
    assert_eq!(model.count(), 6);
}

#[test]
fn responses_checks_arguments_and_allows_only_one_read_only_tool() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let mut package = json!({
        "manifest":serde_json::from_str::<Value>(include_str!("../../../../sdk/python/examples/units/manifest.json")).unwrap(),
        "code":include_str!("../../../../sdk/python/examples/units/plugin.py")
    });
    let item = || {
        host.get("/api/plugins?q=demo.units")
            .json::<Value>()
            .unwrap()["items"][0]
            .clone()
    };
    let manage = |op| assert_eq!(host.post(MANAGE, action(&item(), op)).status(), 204);
    assert_eq!(
        host.post("/api/plugins/import", package.clone()).status(),
        204
    );
    manage("install");
    manage("enable");
    let args = json!({"value":5,"unit":"km"});
    let invalid = json!({"value":5,"unit":"km","precision":true});
    let debug = |args: &Value| {
        let mut request = count(&item());
        request["name"] = json!("convert_distance");
        request["text"] = json!(args.to_string());
        host.post(INVOKE, request)
    };
    assert_eq!(debug(&invalid).status(), 400);
    assert_eq!(debug(&args).json::<Value>().unwrap()["text"], "3.11 mi");
    let ask = tool(args.clone());
    let model = bind(
        &host,
        &room,
        "openai",
        vec![
            ask.clone(),
            json!({"choice":"reply","text":"About three miles."}),
            tool(invalid),
            ask.clone(),
            ask.clone(),
            ask.clone(),
            json!({"choice":"silence"}),
            ask.clone(),
            json!({"choice":"unexpected"}),
            ask,
        ],
    );
    let send = |id| host.send(&room, id, "Convert 5 km.", None);
    let success = send("convert");
    assert_eq!(success["decision"]["reply"], "About three miles.");
    assert!(!success["messages"].to_string().contains("3.11 mi"));
    pair(&model, 0, "/input", &item(), args, "3.11 mi");
    let check = |id, status, calls: usize, decision: Value| {
        let before = model.count();
        let response = send(id);
        assert_eq!(response["decision"], decision);
        assert!(response["delivery"].is_null());
        assert_eq!(model.count(), before + calls);
        let log = participation(&host, &room);
        let row = &log["records"][0];
        assert_eq!(row["tool"]["status"], status, "{row}");
        assert_eq!(row["tool"]["calls"], calls);
        assert_eq!(row["tokens"], calls * 16);
        assert_eq!(log["today"]["planning"], model.count());
        assert_eq!(log["today"]["delivered"], 1);
        assert!(!log.to_string().contains("3.11 mi"));
    };
    check("wrong-type", "invalid", 1, Value::Null);
    check("again", "repeated", 2, Value::Null);
    check("quiet", "completed", 2, json!("silence"));
    check("bad-answer", "invalid", 2, Value::Null);

    // A worker bypassing SDK validation still cannot write during a tool call,
    // even if the package has storage and log rights for other components.
    package["manifest"]["version"] = json!("0.2.0-alpha.1");
    package["manifest"]["capabilities"] = json!(["planner_tool", "storage", "log"]);
    package["code"] = json!(
        r#"import json, sys
class Worker:
    def serve(self, pipe):
        req = json.loads(sys.stdin.readline())
        out = dict(protocol=1, request_id=req["request_id"], text="raw",
                   storage={"count":"1"}, logs=["unexpected"])
        pipe.write((json.dumps(out) + "\n").encode())
plugin = Worker()
"#
    );
    assert_eq!(host.post("/api/plugins/import", package).status(), 204);
    manage("update");
    manage("enable");
    check("write", "failed", 1, Value::Null);
}

#[test]
fn gemini_drops_the_tool_request_if_its_grant_changes_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let data = listing(&host);
    if data["python"] != true {
        return;
    }
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let installed = change(&host, &data["items"][0], "install");
    let enabled = change(&host, &installed, "enable");
    let model = bind(
        &host,
        &room,
        "gemini",
        vec![
            tool(json!({})),
            json!({"choice":"reply","text":"No stars."}),
            tool(json!({})),
        ],
    );
    let send = |id| host.send(&room, id, "Count the stars.", None);
    assert_eq!(send("first")["decision"]["reply"], "No stars.");
    pair(
        &model,
        0,
        "/contents/0/parts/0/text",
        &enabled,
        json!({}),
        "0",
    );
    model.set_hold(true);
    let response = std::thread::scope(|thread| {
        let pending = thread.spawn(|| send("race"));
        until(|| model.count() == 3);
        let disabled = change(&host, &enabled, "disable");
        change(&host, &disabled, "enable");
        model.set_hold(false);
        pending.join().unwrap()
    });
    assert!(response["delivery"].is_null());
    assert!(response["decision"].is_null());
    let log = participation(&host, &room);
    assert_eq!(log["records"][0]["tool"]["status"], "stale");
    assert_eq!(log["today"]["planning"], 3);
    assert_eq!(log["today"]["known_tokens"], 48);
    assert_eq!(model.count(), 3);
}
