//! Only a temporary console and loopback scripted providers. Never include a
//! captured request, response or session token in an assertion message.
use super::*;
use bindings::{Endpoint, activate_initial};

const LOGS: &str = "/api/logs";
const EXPORT: &str = "/api/logs/export";
const MARKER: &str = "diagnostic-only-672f";

fn accepted(response: Response) -> Value {
    assert!(response.status().is_success());
    assert_eq!(response.headers()["cache-control"], "no-store");
    let v: Value = response.json().unwrap();
    let text = v.to_string();
    assert!(
        !text.contains("synthetic-private-key") && !text.contains(ADMIN) && !text.contains(BRIDGE)
    );
    v
}

fn read(h: &Host) -> Value {
    accepted(h.get(LOGS))
}
fn changes(before: &Value, level: &str) -> Value {
    json!({"life":before["life"],"version":before["version"],"level":level,"max_mib":2,"days":3})
}
fn level(h: &Host, name: &str) -> Value {
    let request = changes(&read(h), name);
    let next = accepted(h.post(LOGS, request));
    assert_eq!(next["level"], name);
    next
}
fn path(log: &Value, n: usize) -> String {
    let id = log["entries"][n]["id"].as_i64().unwrap();
    let life = log["life"].as_str().unwrap();
    format!("{LOGS}/{id}?life={life}")
}
fn detail(h: &Host, log: &Value, n: usize) -> Value {
    assert_eq!(log["entries"][n]["has_bodies"], true);
    let row = accepted(h.get(&path(log, n)));
    assert_eq!(row["life"], log["life"]);
    assert_eq!(row["id"], log["entries"][n]["id"]);
    assert_eq!(row["version"], log["version"]);
    row
}
fn decoded(detail: &Value, field: &str) -> Value {
    serde_json::from_str(detail[field].as_str().unwrap()).unwrap()
}
fn hidden(h: &Host, path: &str) {
    let result = h.get(path);
    assert!(result.status().is_client_error());
    assert!(!result.text().unwrap().contains(MARKER));
}

#[test]
fn log_policy_and_bodies_are_local_versioned_and_owner_only_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let service = Endpoint::scripted(
        "fixture",
        vec![],
        vec![
            json!({"choice":"silence"}),
            // Malformed optional hints are discarded by the planner. They exist
            // only in the actual provider payload, never the committed decision.
            json!({"choice":"reply","text":"confirmed","learn":[{"invalid":MARKER,"token":"synthetic-private-key"}]}),
            json!({"choice":"silence"}),
        ],
    );
    service.install(&h, "fixture");
    activate_initial(&h, room, "fixture");
    let initial = read(&h);
    assert_eq!(initial["level"], "info");
    assert_eq!(initial["max_mib"], 64);
    assert_eq!(initial["days"], 7);
    assert_eq!(initial["version"], 0);
    assert_eq!(initial["can_change"], true);
    assert_eq!(initial["can_read_bodies"], false);
    assert_eq!(
        h.client
            .get(format!("{}{LOGS}", h.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    h.send(room, "ordinary", "metadata-only note", None);
    let info = read(&h);
    assert_eq!(info["entries"][0]["has_bodies"], false);
    assert!(!info.to_string().contains("metadata-only note"));
    let old = path(&info, 0);
    hidden(&h, &old);
    for (mib, days) in [(0, 1), (1025, 1), (1, 0), (1, 366)] {
        let mut bad = changes(&info, "developer");
        bad["max_mib"] = json!(mib);
        bad["days"] = json!(days);
        assert!(h.post(LOGS, bad).status().is_client_error());
    }
    let mut foreign = changes(&info, "developer");
    foreign["life"] = json!(uuid::Uuid::new_v4());
    assert_eq!(h.post(LOGS, foreign).status(), 409);
    let grant = changes(&info, "developer");
    let policy = accepted(h.post(LOGS, grant.clone()));
    assert_eq!(policy["version"], 1);
    assert_eq!(policy["can_read_bodies"], true);
    assert_eq!(h.post(LOGS, grant).status(), 409);
    hidden(&h, &old);
    let answer = h.send(room, "admin", "visible diagnostic sample", None);
    assert_eq!(answer["decision"]["reply"], "confirmed");
    assert!(!answer.to_string().contains(MARKER));
    let entries = read(&h);
    assert_eq!(service.count(), 2);
    assert!(!entries.to_string().contains("visible diagnostic sample"));
    assert!(!entries.to_string().contains(MARKER));
    let latest = &entries["entries"][0];
    assert!(
        latest["role"] == "planner"
            && latest["provider"] == "openai_compatible"
            && latest["model"] == "fixture"
    );
    assert!(latest["ok"] == true && latest["status"] == 200 && latest["duration_ms"].is_u64());
    let body_path = path(&entries, 0);
    let body = detail(&h, &entries, 0);
    let request = decoded(&body, "request");
    let response = decoded(&body, "response");
    assert_eq!(
        request["max_output_tokens"]
            .as_u64()
            .or_else(|| request["max_tokens"].as_u64()),
        Some(768)
    );
    assert!(request["messages"][0] == service.request(1)["messages"][0]);
    let input: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert!(input["question"]["text"] == "visible diagnostic sample");
    assert!(
        response["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .contains(MARKER)
    );
    assert_eq!(response["usage"]["total_tokens"], 16);
    let wrong = format!("{LOGS}/{}?life={}", latest["id"], uuid::Uuid::new_v4());
    hidden(&h, &wrong);
    let issued = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args(["admin", "add", "diagnostic-reviewer"])
        .output()
        .unwrap();
    assert!(issued.status.success());
    let key = String::from_utf8(issued.stdout).unwrap();
    let cookie = h.login(key.split_whitespace().last().unwrap());
    let viewer = accepted(
        h.client
            .get(format!("{}{LOGS}", h.url))
            .header("cookie", &cookie)
            .send()
            .unwrap(),
    );
    assert_eq!(viewer["can_change"], false);
    assert_eq!(viewer["can_read_bodies"], false);
    assert!(!viewer.to_string().contains(MARKER));
    assert_eq!(
        h.client
            .get(format!("{}{}", h.url, body_path))
            .header("cookie", &cookie)
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        h.client
            .post(format!("{}{LOGS}", h.url))
            .header("cookie", &cookie)
            .header("x-aionema-request", "console")
            .json(&changes(&entries, "off"))
            .send()
            .unwrap()
            .status(),
        403
    );
    let mut selection = json!({"life":entries["life"],"version":entries["version"],
        "ids":[latest["id"]],"role":"planner","kind":"info"});
    let download = |cookie: &str, request: &Value| {
        h.client
            .post(format!("{}{EXPORT}", h.url))
            .header("cookie", cookie)
            .header("x-aionema-request", "console")
            .json(request)
            .send()
            .unwrap()
    };
    let meta = download(&cookie, &selection);
    assert_eq!(meta.status(), 200);
    assert_eq!(meta.headers()["cache-control"], "no-store");
    assert!(
        meta.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .ends_with(".jsonl\"")
    );
    assert_eq!(meta.headers()["x-aionema-log-count"], "1");
    assert_eq!(accepted(meta), *latest);
    selection["include_bodies"] = json!(true);
    assert_eq!(download(&cookie, &selection).status(), 403);
    assert_eq!(
        h.client
            .post(format!("{}{EXPORT}", h.url))
            .header("cookie", &h.cookie)
            .json(&selection)
            .send()
            .unwrap()
            .status(),
        403
    );
    let exported = accepted(h.post(EXPORT, selection.clone()));
    assert!(exported["request"] == body["request"] && exported["response"] == body["response"]);
    assert!(exported.get("permit").is_none());
    selection["format"] = json!("text");
    let plain = h.post(EXPORT, selection.clone());
    assert!(
        plain.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    let plain = plain.text().unwrap();
    assert!(
        plain.contains("role=planner")
            && plain.contains(MARKER)
            && plain.contains("Request:")
            && plain.contains("Response:")
            && !plain.contains("synthetic-private-key")
    );
    selection["kind"] = json!("error");
    assert_eq!(h.post(EXPORT, selection.clone()).status(), 204);
    selection["life"] = json!(uuid::Uuid::new_v4());
    assert_eq!(h.post(EXPORT, selection).status(), 409);
    let archive = h
        .get("/api/life-archive/export")
        .error_for_status()
        .unwrap()
        .bytes()
        .unwrap();
    aionema_migration::lifebundle::inspect_bytes(&archive).unwrap();
    assert!(
        !archive
            .windows(MARKER.len())
            .any(|window| window == MARKER.as_bytes())
    );
    let db = aionema_runtime::store::Ledger::open_read_only(aionema_gateway::life_path(dir.path()))
        .unwrap();
    assert!(
        !serde_json::to_string(&db.export_life_archive().unwrap())
            .unwrap()
            .contains(MARKER)
    );
    assert!(
        !serde_json::to_string(&db.snapshot().unwrap())
            .unwrap()
            .contains(MARKER)
    );
    drop(db);
    drop(h);
    let h = Host::start(dir.path());
    let reopened = read(&h);
    assert_eq!(reopened["level"], "developer");
    assert_eq!(reopened["used_bytes"], entries["used_bytes"]);
    assert!(detail(&h, &reopened, 0) == body);
    level(&h, "info");
    hidden(&h, &body_path);
    level(&h, "developer");
    hidden(&h, &body_path);
    let off = level(&h, "off");
    assert_eq!(off["used_bytes"], 0);
    h.send(room, "disabled", "not logged", None);
    assert_eq!(service.count(), 3);
    assert_eq!(read(&h)["entries"], json!([]));
}

#[test]
fn separate_rooms_and_roles_preserve_call_order_until_confidentiality_or_erasure() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other = accepted(h.post("/api/rooms", json!({"conversation":"Other","direct":true})));
    let second = other["id"].as_str().unwrap();
    let planner = Endpoint::scripted(
        "plan",
        vec![],
        vec![
            json!({"choice":"reply","text":"outline"}),
            json!({"choice":"silence"}),
            json!({"choice":"silence","meaning":{"privacy":"hold"}}),
            json!({"choice":"silence"}),
        ],
    );
    let writer = Endpoint::scripted(
        "write",
        vec![],
        vec![
            json!({"choice":"reply","text":"Ready"}),
            json!({"choice":"reply","text":"polished"}),
        ],
    );
    planner.install(&h, "plan");
    writer.install_protocol(&h, "write", "gemini");
    activate_initial(&h, room, "plan");
    chat_roles::set(&h, "replyer", "write");
    level(&h, "developer");
    let answer = h.send(room, "a", "group origin", None);
    assert_eq!(answer["decision"]["reply"], "polished");
    let pair = read(&h);
    let rows = pair["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0]["role"] == "planner" && rows[0]["model"] == "plan");
    assert!(rows[1]["role"] == "replyer" && rows[1]["model"] == "write");
    assert_eq!(rows[0]["group"], rows[1]["group"]);
    let planner_path = path(&pair, 0);
    let writer_path = path(&pair, 1);
    assert!(
        detail(&h, &pair, 0)["response"]
            .as_str()
            .unwrap()
            .contains("outline")
    );
    let final_step = detail(&h, &pair, 1);
    assert!(final_step["request"].as_str().unwrap().contains("outline"));
    assert!(
        final_step["response"]
            .as_str()
            .unwrap()
            .contains("polished")
    );
    h.send(second, "b", "direct origin", None);
    let next = read(&h);
    assert_ne!(next["entries"][0]["group"], rows[0]["group"]);
    let direct = detail(&h, &next, 0);
    assert!(
        direct["request"]
            .as_str()
            .unwrap()
            .contains("direct origin")
    );
    assert!(!direct.to_string().contains("group origin"));
    h.send(second, "held", "confidential diagnostic", None);
    let cleared = read(&h);
    assert!(
        cleared["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["has_bodies"] == false)
    );
    hidden(&h, &planner_path);
    hidden(&h, &writer_path);
    let export = json!({"life":pair["life"],"version":pair["version"],
        "include_bodies":true,"kind":"developer"});
    assert_eq!(h.post(EXPORT, export).status(), 204);
    h.send(room, "erase", "withdraw this diagnostic", None);
    let after = read(&h);
    assert!(
        detail(&h, &after, 0)["request"]
            .as_str()
            .unwrap()
            .contains("withdraw this diagnostic")
    );
    let erase = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            room,
            &format!("chat/{room}/erase"),
            info["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(erase.status.success());
    hidden(&h, &path(&after, 0));
    assert!(
        read(&h)["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["has_bodies"] == false)
    );
}

#[test]
fn native_search_uses_one_planner_tool_planner_chain() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let endpoint = Endpoint::scripted(
        "memory",
        vec![],
        vec![
            json!({"choice":"memory","operation":"memory.search","arguments":{"query":"synthetic amber notebook","limit":2}}),
            json!({"choice":"silence"}),
        ],
    );
    endpoint.install(&h, "memory");
    activate_initial(&h, room, "memory");
    level(&h, "developer");
    h.send(room, "lookup", "consult approved history", None);
    let calls = read(&h);
    let entries = calls["entries"].as_array().unwrap();
    assert_eq!(endpoint.count(), 2);
    assert_eq!(entries.len(), 3);
    assert!(
        entries[0]["role"] == "planner"
            && entries[1]["role"] == "tool"
            && entries[2]["role"] == "planner"
    );
    assert!(entries.iter().all(|v| v["group"] == entries[0]["group"]));
    assert_eq!(entries[1]["model"], "memory.search");
    let tool = detail(&h, &calls, 1);
    assert!(
        tool["request"]
            .as_str()
            .unwrap()
            .contains("synthetic amber notebook")
    );
    assert_eq!(decoded(&tool, "response")["status"], "empty");
    assert!(
        detail(&h, &calls, 2)["request"]
            .as_str()
            .unwrap()
            .contains("memory.search")
    );
}
