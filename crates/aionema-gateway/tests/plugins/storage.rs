//! Plugin storage is managed for one Life and read in the original conversation only.
use super::*;
use crate::sources::accepted;

const CLEAR: &str = "/api/plugins/data/clear";

fn item(host: &Host) -> Value {
    listing(host)["items"][0].clone()
}

fn stars(host: &Host, room: &str, event: &str, n: usize) {
    let v = host.send(room, event, "/starlight Mira", None);
    assert_eq!(v["decision"]["reply"], format!("你好，Mira！ ✦ {n}"));
}

fn policy(mut command: Value, choice: &str) -> Value {
    command["data_policy"] = json!(choice);
    command
}

fn apply(host: &Host, change: Value) {
    let applied = host.post(MANAGE, change);
    assert_eq!(applied.status(), 204, "{}", applied.text().unwrap());
}

fn restore(item: &Value, token: &Value) -> Value {
    let mut request = policy(action(item, "install"), "restore");
    request["restore_token"] = token.clone();
    request
}

#[test]
fn explicit_restore_survives_restart_and_withdrawn_evidence_stays_erased() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let other = accepted(host.post("/api/rooms", json!({"conversation":"Pass","direct":true})));
    let direct = other["id"].as_str().unwrap();
    change(&host, &item(&host), "install");
    change(&host, &item(&host), "enable");
    stars(&host, room, "first", 1);
    stars(&host, direct, "first", 1);
    stars(&host, room, "second", 2);
    let active = item(&host);
    assert_eq!(active["storage"]["rooms"], 2);
    assert_eq!(active["storage"]["history"], false);
    assert!(active["storage"]["bytes"].as_u64().unwrap() > 0);
    assert_eq!(host.post(MANAGE, action(&active, "remove")).status(), 400);
    apply(&host, policy(action(&active, "remove"), "keep"));
    let archive = listing(&host)["retained"][0].clone();
    assert_eq!(archive["rooms"], 2);
    assert_eq!(archive["channel"], "builtin");
    assert_eq!(item(&host)["restorable"][0], archive);
    for secret in ["Mira", "first", room, direct, "storage_id", "count\""] {
        assert!(!archive.to_string().contains(secret));
    }
    drop(host);
    let erased = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            direct,
            &format!("chat/{direct}/first"),
            state["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        erased.status.success(),
        "{}",
        String::from_utf8_lossy(&erased.stderr)
    );
    let host = Host::start(dir.path());
    let saved = listing(&host)["retained"][0].clone();
    assert_eq!(saved["rooms"], 1);
    assert_eq!(saved["token"], archive["token"]);
    let token = &saved["token"];
    let fresh = change(&host, &item(&host), "install");
    assert!(fresh["storage"].is_null());
    change(&host, &fresh, "enable");
    stars(&host, room, "fresh", 1);
    apply(&host, policy(action(&item(&host), "remove"), "clear"));
    assert_eq!(listing(&host)["retained"][0], saved);
    apply(&host, restore(&item(&host), token));
    assert_eq!(listing(&host)["retained"], json!([]));
    let back = item(&host);
    assert_eq!(back["enabled"], false);
    change(&host, &back, "enable");
    stars(&host, room, "restored", 3);
    stars(&host, direct, "after-erase", 1);
    assert_eq!(
        host.post(CLEAR, json!({"token":token,"confirm":true}))
            .status(),
        409
    );
    let enabled = item(&host);
    apply(&host, action(&enabled, "clear_data"));
    assert_eq!(item(&host)["enabled"], false);
    assert!(item(&host)["storage"].is_null());
    change(&host, &item(&host), "enable");
    stars(&host, room, "after-clear", 1);
    apply(&host, policy(action(&item(&host), "remove"), "keep"));
    let last = listing(&host)["retained"][0]["token"].clone();
    assert_eq!(
        host.post(CLEAR, json!({"token":last,"confirm":false}))
            .status(),
        403
    );
    assert_eq!(
        host.post(CLEAR, json!({"token":last,"confirm":true}))
            .status(),
        204
    );
    assert_eq!(item(&host)["restorable"], json!([]));
    assert_eq!(
        host.post(MANAGE, restore(&item(&host), &last)).status(),
        409
    );
}

#[test]
fn version_changes_retain_live_values_only_when_the_target_can_read_them() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let get =
        || accepted(host.get("/api/plugins?source=local&q=demo.sparkline"))["items"][0].clone();
    let mut sample = native_example("starlight");
    sample["manifest"]["id"] = json!("demo.sparkline");
    let import = |v: &Value| assert_eq!(host.post("/api/plugins/import", v.clone()).status(), 204);
    import(&sample);
    apply(&host, action(&get(), "install"));
    apply(&host, action(&get(), "enable"));
    stars(&host, room, "old", 1);
    sample["manifest"]["version"] = json!("0.2.0-alpha.1");
    sample["manifest"]["settings"][1]["default"] = json!(2);
    import(&sample);
    assert_eq!(review(&host, &get())["storage"]["can_keep"], true);
    apply(&host, policy(reviewed_update(&host, &get()), "keep"));
    assert_eq!(get()["enabled"], false);
    apply(&host, action(&get(), "enable"));
    stars(&host, room, "new", 3);
    apply(&host, policy(reviewed_rollback(&host, &get()), "keep"));
    apply(&host, action(&get(), "enable"));
    stars(&host, room, "again", 4);
    sample["manifest"]["version"] = json!("0.3.0-alpha.1");
    sample["manifest"]["capabilities"] = json!(["planner_tool", "log", "reply"]);
    import(&sample);
    assert_eq!(review(&host, &get())["storage"]["can_keep"], false);
    let denied = policy(reviewed_update(&host, &get()), "keep");
    assert_eq!(host.post(MANAGE, denied).status(), 400);
    stars(&host, room, "untouched", 5);
    apply(&host, policy(action(&get(), "remove"), "keep"));
    let archived = accepted(host.get("/api/plugins?view=installed"))["retained"][0].clone();
    assert_eq!(archived["channel"], "local");
    assert_eq!(get()["restorable"], json!([]));
    assert_eq!(
        host.post(MANAGE, restore(&get(), &archived["token"]))
            .status(),
        400
    );
    // A package published in the first-party catalog can share an ID with a
    // local import. The shared label confers no right to its old source data.
    let published =
        accepted(host.get("/api/plugins?source=registry&q=demo.sparkline"))["items"][0].clone();
    assert_eq!(published["restorable"], json!([]));
    assert_eq!(
        host.post(MANAGE, restore(&published, &archived["token"]))
            .status(),
        400
    );
    assert_eq!(
        accepted(host.get("/api/plugins?view=installed"))["retained"][0],
        archived
    );
}

#[test]
fn restarting_finishes_a_detached_storage_clear_without_touching_the_new_install() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    change(&host, &item(&host), "install");
    change(&host, &item(&host), "enable");
    stars(&host, room, "before", 1);
    apply(&host, policy(action(&item(&host), "remove"), "keep"));
    change(&host, &item(&host), "install");
    change(&host, &item(&host), "enable");
    stars(&host, room, "after", 1);
    drop(host);
    let database = aionema_gateway::config::Settings::path(dir.path());
    let c = rusqlite::Connection::open(database).unwrap();
    // Simulate process exit after the detaching settings transaction.
    c.execute_batch("BEGIN IMMEDIATE;
      INSERT INTO plugin_storage_cleanup SELECT life,json_extract(record,'$.id'),json_extract(record,'$.storage_id') FROM plugin_retained;
      DELETE FROM plugin_retained; COMMIT;").unwrap();
    let slots = || {
        aionema_runtime::store::Ledger::open_read_only(aionema_gateway::life_path(dir.path()))
            .unwrap()
            .plugin_storage_summary()
            .unwrap()
            .len()
    };
    assert_eq!(slots(), 2);
    let host = Host::start(dir.path());
    assert_eq!(slots(), 1);
    assert_eq!(
        c.query_row("SELECT count(*) FROM plugin_storage_cleanup", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    stars(&host, room, "post-recovery", 2);
}
