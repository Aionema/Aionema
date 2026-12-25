use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const SAMPLE: &[u8] = include_bytes!("../../../aionema-migration/tests/fixtures/instance-v149.zip");
const MARKER: &str = "Unverified group marker: quiet-orbit.";

fn get_detail(host: &Host, path: &str, event: &str) -> Response {
    host.client
        .get(format!("{}{}/item", host.url, path))
        .header("cookie", &host.cookie)
        .query(&[("event", event)])
        .send()
        .unwrap()
}

#[test]
fn legacy_review_is_room_scoped_and_bound_to_the_admin_who_inspected_the_original() {
    let temp = tempfile::tempdir().unwrap();
    let mut host = Host::start(temp.path());
    let state = host.info();
    let group = &state["rooms"][0];
    let room = group["id"].as_str().unwrap();
    let direct: Value = host
        .post(
            "/api/rooms",
            json!({"conversation":"Private archive fixture","direct":true}),
        )
        .json()
        .unwrap();
    let other = direct["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/archive-reviews");
    let other_path = format!("/api/rooms/{other}/archive-reviews");
    assert_eq!(
        host.client
            .get(format!("{}{path}", host.url))
            .bearer_auth(BRIDGE)
            .send()
            .unwrap()
            .status(),
        401
    );

    let file = json!({"name":"archive.zip","data":STANDARD.encode(SAMPLE)});
    let report: Value = host
        .post("/api/intake/inspect", file.clone())
        .json()
        .unwrap();
    assert!(!report.to_string().contains(MARKER));
    let entry = report["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "instance/mai_messages/2")
        .unwrap();
    let key = entry["origins"][0]["key"].as_str().unwrap();
    let mapping = json!({"life":state["life"],"namespace":"test-origin","routes":{key:{"source_audience":"group","to":group["scope"]}},
        "only":[entry["key"]]});
    // Construct an old sealed receipt row to keep revocation coverage. New
    // imports never enter this queue.
    let source = aionema_migration::inspect_upload("archive.zip", SAMPLE).unwrap();
    let mut batch =
        aionema_migration::transfer::prepare(&source, &serde_json::from_value(mapping).unwrap())
            .unwrap()
            .batch;
    batch.items[0].item.status = serde_json::from_value(json!("pending_review")).unwrap();
    batch.items[0]
        .item
        .metadata
        .as_object_mut()
        .unwrap()
        .remove("imported_history");
    let mut db = aionema_runtime::store::Ledger::open(temp.path().join("life.db")).unwrap();
    let plan = db.preview_import(&batch).unwrap();
    db.apply_import(
        &batch,
        &Default::default(),
        &plan.receipt,
        &aionema_gateway::WallClock,
    )
    .unwrap();
    let list: Value = host
        .get(&format!("{path}?status=pending_review"))
        .json()
        .unwrap();
    assert!(!list.to_string().contains(MARKER));
    let event = list["items"][0]["event"].as_str().unwrap();
    let branches = format!("/api/rooms/{room}/branches");
    let pending = host
        .get(&branches)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(pending["sources"], json!([]));
    assert!(!pending.to_string().contains(MARKER));
    let cross = get_detail(&host, &other_path, event);
    assert_eq!(cross.status(), 404);
    assert!(!cross.text().unwrap().contains(MARKER));
    assert!(host.catalog(room).is_empty());
    assert!(host.catalog(other).is_empty());
    let original: Value = get_detail(&host, &path, event).json().unwrap();
    assert_eq!(original["source"]["text"], MARKER);
    let commit = |d: &Value, act: &str| json!({"event":event,"version":d["review"]["version"],"ticket":d["ticket"],"action":act,"reason":"Verified against the synthetic platform trace."});
    let old = commit(&original, "verify");
    host.cookie = host.login(ADMIN);
    assert_eq!(
        host.post(&format!("{path}/item"), old.clone()).status(),
        403
    );
    let valid: Value = get_detail(&host, &path, event).json().unwrap();
    let apply = commit(&valid, "verify");
    assert_eq!(
        host.post(&format!("{other_path}/item"), apply.clone())
            .status(),
        404
    );
    assert_eq!(
        host.post(&format!("{path}/item"), apply.clone()).status(),
        200
    );
    assert_eq!(host.post(&format!("{path}/item"), apply).status(), 409);
    let item = host
        .catalog(room)
        .into_iter()
        .find(|v| v["detail"] == MARKER)
        .unwrap();
    assert_eq!(item["basis"], "inherited");
    // Reviewing another speaker's material never creates a local authorship record.
    let reviewed = host
        .get(&branches)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(reviewed["sources"], json!([]));
    assert!(
        host.post(
            &format!("{branches}/preview"),
            json!({"name":"reviewed","items":[item["id"]]})
        )
        .status()
        .is_client_error()
    );
    assert!(host.catalog(other).is_empty());
    let latest: Value = get_detail(&host, &path, event).json().unwrap();
    assert_eq!(latest["history"][0]["action"], "verify");
    assert_eq!(
        host.post(&format!("{path}/item"), commit(&latest, "revoke"))
            .status(),
        200
    );
    assert!(host.catalog(room).is_empty());
    assert!(host.catalog(other).is_empty());
    let archived: Value = get_detail(&host, &path, event).json().unwrap();
    assert_eq!(archived["source"]["text"], MARKER);
    assert_eq!(archived["review"]["status"], "revoked");
    assert_eq!(archived["history"].as_array().unwrap().len(), 2);
    assert_eq!(
        db.import_pending_chat_history(&aionema_gateway::WallClock)
            .unwrap(),
        0
    );
    assert!(host.catalog(room).is_empty());
}

#[test]
fn streamed_backup_makes_history_available_on_import_within_the_selected_chat() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let group = &state["rooms"][0];
    let room = group["id"].as_str().unwrap();
    let progress = "e49f973df55d4bfeb722b875e2e8b583";
    let report: Value = host
        .client
        .post(format!("{}/api/intake/backup", host.url))
        .header("cookie", &host.cookie)
        .header("x-aionema-request", "console")
        .header("x-aionema-progress", progress)
        .header("content-type", "application/octet-stream")
        .body(SAMPLE)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert!(!report.to_string().contains(MARKER));
    let upload = json!({"upload":report["upload"]});
    let origins = report["origins"].as_object().unwrap();
    let key = origins
        .iter()
        .find(|(k, v)| k.starts_with("chat/") && *v == "group")
        .unwrap()
        .0;
    let mapping = json!({"life":state["life"],"namespace":"streamed",
        "routes":{key:{"source_audience":"group","to":group["scope"]}},
        "only":["instance/mai_messages/2"]});
    let body = json!({"file":upload,"mapping":mapping});
    let other = host.login(ADMIN);
    let res = host
        .client
        .post(format!("{}/api/intake/preview", host.url))
        .header("cookie", other)
        .header("x-aionema-request", "console")
        .json(&body)
        .send()
        .unwrap();
    assert_eq!(res.status(), 403);
    let preview: Value = host
        .post("/api/intake/preview", body.clone())
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let commit = json!({"file":upload,"mapping":mapping,"receipt":preview["review"]["impact"]["receipt"],"ticket":preview["ticket"]});
    host.post("/api/intake/apply", commit)
        .error_for_status()
        .unwrap();
    assert_eq!(host.post("/api/intake/preview", body).status(), 409);
    let history = format!("/api/rooms/{room}/archive-history");
    let rows: Value = host
        .get(&history)
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(rows["items"][0]["text"], MARKER);
    assert!(rows["items"][0]["review"].is_null());
    assert_eq!(rows["has_more"], false);
    assert!(
        host.catalog(room)
            .iter()
            .any(|r| r["detail"] == MARKER && r["basis"] == "inherited")
    );
    assert_eq!(
        host.client
            .get(format!("{}{history}", host.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        host.client
            .get(format!("{}/api/intake/progress", host.url))
            .header("cookie", &host.cookie)
            .header("x-aionema-progress", progress)
            .send()
            .unwrap()
            .status(),
        204
    );
}
