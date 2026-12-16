//! Exercise file-only continuity through distinct loopback console processes.
use super::*;
fn reviewed(h: &Host, room: &str, labels: &[&str]) -> bindings::Endpoint {
    let choices = labels
        .iter()
        .map(|value| {
            json!({"choice":"silence",
        "learn":[{"kind":"memory","label":value,"quote":value,"detail":value}]})
        })
        .collect();
    let planner = bindings::Endpoint::scripted("archive-fixture", vec![], choices);
    planner.install(h, "archive-fixture");
    bindings::activate_initial(h, room, "archive-fixture");
    planner
}
use aionema_migration::lifebundle::{Manifest, inspect_bytes};

const EXPORT: &str = "/api/life-archive/export";
const RESTORE: &str = "/api/life-archive/restore";
const PUBLIC: &str = "赤铜星盘";
const PRIVATE: &str = "琥珀月历";

fn download(host: &Host) -> (Manifest, Vec<u8>) {
    let reply = host.get(EXPORT);
    assert_eq!(reply.status(), 200);
    assert_eq!(reply.headers()["content-type"], "application/octet-stream");
    assert_eq!(reply.headers()["cache-control"], "no-store");
    assert_eq!(reply.headers()["x-content-type-options"], "nosniff");
    let name = reply.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .to_owned();
    let data = reply.bytes().unwrap().to_vec();
    let manifest = inspect_bytes(&data).unwrap();
    assert_eq!(manifest.format, "aionema-lifebundle");
    assert_eq!(manifest.version, 1);
    assert_eq!(manifest.profile, "life-continuation");
    assert_eq!(json!(manifest.archive.life), host.info()["life"]);
    assert_eq!(
        name,
        format!(
            "attachment; filename=\"aionema-{}.lifebundle\"",
            manifest.archive.life
        )
    );
    (manifest, data)
}

fn upload(host: &Host, data: &[u8]) -> Response {
    host.client
        .post(format!("{}{RESTORE}", host.url))
        .header("cookie", &host.cookie)
        .header("x-aionema-request", "console")
        .header("content-type", "application/octet-stream")
        .body(data.to_owned())
        .send()
        .unwrap()
}

fn restore(host: &Host, data: &[u8], disposition: &str) -> Value {
    // No preflight call, source address, handoff token or confirmation receipt.
    let response = upload(host, data);
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let result: Value = response.json().unwrap();
    assert_eq!(result["disposition"], disposition);
    result
}

fn summary(life: &str) -> String {
    format!("/api/life-archive/restored/{life}")
}

fn catalog(life: &str, room: &str) -> String {
    format!("{}/rooms/{room}/catalog", summary(life))
}

fn read(host: &Host, path: &str) -> Value {
    let response = host.get(path);
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    response.json().unwrap()
}

#[test]
fn one_download_restores_into_an_independent_directory_and_preserves_room_boundaries() {
    let original = tempfile::tempdir().unwrap();
    let source = Host::start(original.path());
    let state = source.info();
    let group = state["rooms"][0]["id"].as_str().unwrap();
    let direct: Value = source
        .post(
            "/api/rooms",
            json!({
                "conversation":state["rooms"][0]["scope"]["conversation"],"direct":true
            }),
        )
        .json()
        .unwrap();
    let private = direct["id"].as_str().unwrap();
    assert_ne!(private, group);
    let service = reviewed(&source, group, &[PUBLIC, PRIVATE]);
    source.send(
        group,
        "shared",
        &format!("我会把{PUBLIC}带到集合点"),
        Some(PNG),
    );
    source.send(
        private,
        "shared",
        &format!("我会把{PRIVATE}带到集合点"),
        None,
    );
    let public_rows = source.catalog(group);
    let private_rows = source.catalog(private);
    assert!(json!(public_rows).to_string().contains(PUBLIC));
    assert!(json!(private_rows).to_string().contains(PRIVATE));
    let (manifest, data) = download(&source);
    let old_cookie = source.cookie.clone();
    drop(source);
    original.close().unwrap();

    let station = tempfile::tempdir().unwrap();
    let host = Host::start(station.path());
    let local = host.info();
    let life = manifest.archive.life.to_string();
    assert_ne!(local["life"], life);
    let local_only: Value = host
        .post("/api/rooms", json!({"conversation":"Local only"}))
        .json()
        .unwrap();
    let result = restore(&host, &data, "restored");
    assert_eq!(result["life"], life);
    assert_eq!(result["revision"], manifest.archive.revision);
    assert_eq!(result["name"], manifest.archive.name);
    assert_eq!(result["snapshot_at_ms"], manifest.archive.committed_at);
    assert_eq!(result["current"], false);
    assert_eq!(result["shadow"], false);
    let dir = station
        .path()
        .canonicalize()
        .unwrap()
        .join("recovered")
        .join(&life);
    assert_eq!(result["directory"], json!(dir));
    assert!(dir.join("life.db").is_file());
    assert!(!dir.join("console.db").exists());
    assert_eq!(host.info()["life"], local["life"]);
    assert!(host.catalog(group).is_empty());
    assert_eq!(
        host.client
            .get(format!("{}{EXPORT}", host.url))
            .header("cookie", &old_cookie)
            .send()
            .unwrap()
            .status(),
        401
    );

    let info = read(&host, &summary(&life));
    assert_eq!(info["life"], life);
    assert_eq!(info["directory"], result["directory"]);
    assert_eq!(info["current"], false);
    assert_eq!(info["rooms"].as_array().unwrap().len(), 2);
    assert!(!info.to_string().contains(PRIVATE));
    for (id, rows, audience, hidden) in [
        (group, &public_rows, "group", PRIVATE),
        (private, &private_rows, "direct", PUBLIC),
    ] {
        let room = info["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap();
        assert_eq!(room["scope"]["audience"], audience);
        assert_eq!(room["items"], rows.len());
        assert!(room["messages"].as_u64().unwrap() > 0);
        let view = read(&host, &catalog(&life, id));
        assert_eq!(view["items"], json!(rows));
        assert!(!view.to_string().contains(hidden));
    }
    assert_eq!(
        host.get(&catalog(&life, local_only["id"].as_str().unwrap()))
            .status(),
        404
    );
    assert_eq!(
        restore(&host, &data, "preserved")["revision"],
        result["revision"]
    );

    // Start the restored directory itself as the current life of another process.
    let reopened = Host::start(&dir);
    assert_eq!(reopened.info()["life"], life);
    assert_eq!(reopened.catalog(group), public_rows);
    assert_eq!(reopened.catalog(private), private_rows);
    assert_eq!(read(&reopened, &summary(&life))["current"], true);
    let again = restore(&reopened, &data, "preserved");
    assert_eq!(again["current"], true);
    assert_eq!(again["directory"], result["directory"]);
    assert!(!dir.join("recovered").exists());
    let reply = reopened.send(private, "recall", "你记得我答应过什么？", None);
    // A portable archive carries the approved records, never the active model grant.
    assert!(reply["decision"]["reply"].is_null());
    assert_eq!(service.count(), 2);
    assert!(
        reply["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["text"] == "你记得我答应过什么？")
    );
    assert!(
        json!(reopened.catalog(private))
            .to_string()
            .contains(PRIVATE)
    );
    assert!(!reply.to_string().contains(PUBLIC));
}

#[test]
fn newer_file_advances_only_an_untouched_copy_even_after_browsing_and_restarts() {
    let old = tempfile::tempdir().unwrap();
    let source = Host::start(old.path());
    let state = source.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let source_planner = reviewed(
        &source,
        room,
        &["星图", "纸船", "远端金钟", "远端金钟", "远端金钟"],
    );
    source.send(room, "a", "我会把星图带到会场", None);
    let (base, first) = download(&source);
    source.send(room, "b", "我会把纸船带到会场", None);
    let (next, second) = download(&source);
    for id in ["c", "d", "e"] {
        source.send(room, id, "我会把远端金钟带到会场", None);
    }
    let (last, third) = download(&source);
    drop(source);
    old.close().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let life = base.archive.life.to_string();
    let endpoint = catalog(&life, room);
    let initial = restore(&host, &first, "restored");
    assert_eq!(
        read(&host, &summary(&life))["revision"],
        base.archive.revision
    );
    assert!(!read(&host, &endpoint).to_string().contains("纸船"));
    drop(host);
    let host = Host::start(dir.path());
    let advanced = restore(&host, &second, "advanced");
    assert_eq!(advanced["revision"], next.archive.revision);
    assert_eq!(advanced["directory"], initial["directory"]);
    assert!(read(&host, &endpoint).to_string().contains("纸船"));
    assert_eq!(
        restore(&host, &first, "preserved")["revision"],
        advanced["revision"]
    );
    assert_eq!(
        restore(&host, &second, "preserved")["revision"],
        advanced["revision"]
    );

    let local = Host::start(Path::new(advanced["directory"].as_str().unwrap()));
    let raw = local.send(room, "local", "我会把本地银铃带到会场", None);
    assert!(raw["decision"]["reply"].is_null());
    assert_eq!(source_planner.count(), 5);
    assert!(!json!(local.catalog(room)).to_string().contains("本地银铃"));
    let local_state = read(&local, &summary(&life));
    assert!(local_state["revision"].as_i64().unwrap() < last.archive.revision);
    let current = restore(&local, &third, "preserved");
    assert_eq!(current["current"], true);
    assert_eq!(current["revision"], local_state["revision"]);
    drop(local);
    let kept = restore(&host, &third, "preserved");
    assert_eq!(kept["current"], false);
    assert_eq!(kept["revision"], local_state["revision"]);
    let catalog = read(&host, &endpoint).to_string();
    assert!(catalog.contains("纸船"));
    let local = Host::start(Path::new(advanced["directory"].as_str().unwrap()));
    let history = read(&local, &format!("/api/rooms/{room}/messages"));
    assert!(history.to_string().contains("本地银铃"));
    assert!(!history.to_string().contains("远端金钟"));
    assert!(!catalog.contains("远端金钟"));
}

#[test]
fn archive_access_requires_a_current_administrator_session_and_a_valid_file() {
    let old = tempfile::tempdir().unwrap();
    let source = Host::start(old.path());
    let (manifest, data) = download(&source);
    drop(source);
    let station = tempfile::tempdir().unwrap();
    let host = Host::start(station.path());
    let life = manifest.archive.life.to_string();
    let paths = [EXPORT.to_owned(), summary(&life), catalog(&life, "unknown")];
    let unauthorized = || {
        for path in &paths {
            assert_eq!(
                host.client
                    .get(format!("{}{path}", host.url))
                    .bearer_auth(BRIDGE)
                    .send()
                    .unwrap()
                    .status(),
                401
            );
        }
        assert_eq!(
            host.client
                .post(format!("{}{RESTORE}", host.url))
                .bearer_auth(BRIDGE)
                .header("x-aionema-request", "console")
                .body(data.clone())
                .send()
                .unwrap()
                .status(),
            401
        );
    };
    unauthorized();
    assert_eq!(
        host.client
            .post(format!("{}{RESTORE}", host.url))
            .header("cookie", &host.cookie)
            .body(data.clone())
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        host.client
            .post(format!("{}{RESTORE}", host.url))
            .header("cookie", &host.cookie)
            .header("x-aionema-request", "console")
            .header("origin", "https://unrelated.invalid")
            .body(data.clone())
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(upload(&host, &data[..data.len() / 2]).status(), 400);
    assert_eq!(upload(&host, b"invalid archive").status(), 400);
    assert_eq!(host.get(&summary(&life)).status(), 404);
    assert!(!station.path().join("recovered").exists());
    let restored = restore(&host, &data, "restored");
    assert_eq!(upload(&host, &data[..data.len() / 2]).status(), 400);
    assert_eq!(
        read(&host, &summary(&life))["revision"],
        restored["revision"]
    );
    assert_eq!(host.post("/api/logout", json!({})).status(), 204);
    for path in paths {
        assert_eq!(host.get(&path).status(), 401);
    }
    assert_eq!(upload(&host, &data).status(), 401);
}

#[cfg(unix)]
#[test]
fn restored_reads_and_writes_never_follow_directory_ledger_or_sidecar_links() {
    use std::{fs, os::unix::fs::symlink};
    let station = tempfile::tempdir().unwrap();
    let host = Host::start(station.path());
    let source_dir = tempfile::tempdir().unwrap();
    let source = Host::start(source_dir.path());
    let state = source.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let _service = reviewed(&source, room, &["琥珀月历", "金钟"]);
    source.send(room, "m", "我会把琥珀月历带到会场", None);
    let (manifest, data) = download(&source);
    source.send(room, "later", "我会把金钟带到会场", None);
    let (_, newer) = download(&source);
    drop(source);
    let life = manifest.archive.life.to_string();
    restore(&host, &data, "restored");
    let base = station.path().join("recovered");
    let dir = base.join(&life);
    let ledger = dir.join("life.db");
    let previous = fs::read(&ledger).unwrap();
    let refused = || {
        for endpoint in [summary(&life), catalog(&life, room)] {
            let response = host.get(&endpoint);
            assert_eq!(response.status(), 400);
            assert!(!response.text().unwrap().contains(PRIVATE));
        }
        assert_eq!(upload(&host, &newer).status(), 400);
    };
    let other = tempfile::tempdir().unwrap();
    let target = other.path().join("outside");
    for member in [&base, &dir, &ledger] {
        fs::rename(member, &target).unwrap();
        symlink(&target, member).unwrap();
        refused();
        fs::remove_file(member).unwrap();
        fs::rename(&target, member).unwrap();
        assert_eq!(fs::read(&ledger).unwrap(), previous);
    }
    fs::write(&target, b"unrelated file").unwrap();
    for suffix in ["life.db-journal", "life.db-wal", "life.db-shm"] {
        let sidecar = dir.join(suffix);
        symlink(&target, &sidecar).unwrap();
        refused();
        fs::remove_file(sidecar).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"unrelated file");
    }
    let different = uuid::Uuid::new_v4().to_string();
    fs::rename(&dir, base.join(&different)).unwrap();
    for endpoint in [summary(&different), catalog(&different, room)] {
        let response = host.get(&endpoint);
        assert_eq!(response.status(), 403);
        assert!(!response.text().unwrap().contains(PRIVATE));
    }
}

#[test]
fn shadow_download_and_restore_preserve_the_offline_route_boundary() {
    use aionema_life::BirthProfile;
    use aionema_runtime::{
        Gate,
        store::{Ledger, continuity::Registration},
    };
    let original = tempfile::tempdir().unwrap();
    Ledger::create_shadow(
        original.path().join("life.db"),
        BirthProfile {
            name: "Synthetic shadow".into(),
            source: "synthetic-shadow".into(),
            grants: vec![],
        },
        &aionema_gateway::WallClock,
        Gate::Relevant,
        Registration {
            deployment: "synthetic-lab".into(),
            source_id: "synthetic-shadow".into(),
            operator: "test".into(),
            evidence: "synthetic registration".into(),
            initial_sha256: "ab".repeat(32),
        },
    )
    .unwrap();
    let source = Host::start(original.path());
    let (manifest, data) = download(&source);
    assert!(manifest.archive.shadow);
    assert_eq!(upload(&source, &data).status(), 404);
    drop(source);
    original.close().unwrap();
    let station = tempfile::tempdir().unwrap();
    let host = Host::start(station.path());
    let result = restore(&host, &data, "restored");
    let life = manifest.archive.life.to_string();
    assert_eq!(result["life"], life);
    assert_eq!(result["shadow"], true);
    assert_eq!(read(&host, &summary(&life))["shadow"], true);
    let shadow = Host::start(Path::new(result["directory"].as_str().unwrap()));
    assert_eq!(shadow.info()["life"], life);
    assert_eq!(shadow.info()["lifecycle"], "staged");
    assert_eq!(
        shadow.info()["continuity"]["registration"]["source_id"],
        "synthetic-shadow"
    );
    assert_eq!(
        shadow
            .post("/api/lifecycle", json!({"active":true}))
            .status(),
        404
    );
    assert_eq!(
        shadow
            .post("/api/rooms", json!({"conversation":"new"}))
            .status(),
        404
    );
    assert_eq!(upload(&shadow, &data).status(), 404);
    for path in [
        "/api/rooms/example/branches",
        "/api/rooms/example/branches/preview",
        "/api/rooms/example/branches/00000000-0000-4000-8000-000000000001/messages",
    ] {
        assert_eq!(shadow.post(path, json!({})).status(), 404);
    }
    assert!(download(&shadow).0.archive.shadow);
}
