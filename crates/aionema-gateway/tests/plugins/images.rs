//! The PNG is produced by a bundled, dependency-free example command.
use super::*;
use aionema_runtime::store::Ledger;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

fn item(host: &Host) -> Value {
    host.get("/api/plugins?q=demo.sparkline")
        .json::<Value>()
        .unwrap()["items"][0]
        .clone()
}
pub(crate) fn install(host: &Host) -> bool {
    if listing(host)["python"] != true {
        return false;
    }
    let package = json!({
        "manifest":serde_json::from_str::<Value>(include_str!("../../../../sdk/python/examples/sparkline/manifest.json")).unwrap(),
        "code":include_str!("../../../../sdk/python/examples/sparkline/plugin.py")
    });
    assert_eq!(host.post("/api/plugins/import", package).status(), 204);
    for op in ["install", "enable"] {
        assert_eq!(host.post(MANAGE, action(&item(host), op)).status(), 204);
    }
    true
}

#[test]
fn command_picture_is_a_scoped_reply_and_does_not_enter_the_sticker_library() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if !install(&host) {
        return;
    }
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other = host
        .post("/api/rooms", json!({"conversation":"Mira","direct":true}))
        .json::<Value>()
        .unwrap();
    let mut trial = count(&item(&host));
    trial["name"] = json!("sparkline");
    trial["kind"] = json!("command");
    trial["text"] = json!("4 7 6 12 10 16");
    let preview = host
        .post(INVOKE, trial)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    let bytes = STANDARD
        .decode(preview["image"]["data"].as_str().unwrap())
        .unwrap();
    assert_eq!(preview["image"]["mime"], "image/png");
    assert_eq!(preview["text"], "4 → 16");
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let path = |id: &str| format!("/api/rooms/{id}/media/{hash}");
    assert_eq!(host.get(&path(room)).status(), 404);
    for _ in 0..2 {
        let sent = host.send(room, "chart", "/sparkline 4 7 6 12 10 16", None);
        let last = sent["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["media"]["digest"], hash);
        assert_eq!(last["text"], "4 → 16");
        assert_eq!(last["from_subject"], true);
    }
    assert_eq!(requests(dir.path()), 1);
    assert_eq!(host.get(&path(room)).bytes().unwrap().as_ref(), bytes);
    assert_eq!(host.get(&path(other["id"].as_str().unwrap())).status(), 404);
    assert!(
        !host
            .catalog(room)
            .iter()
            .any(|e| e["media"]["digest"] == hash)
    );
    let db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
    let (_, bundle) = db.export_life_archive().unwrap().validated().unwrap();
    let copy = dir.path().join("restored.db");
    bundle.restore(&copy).unwrap();
    let restored = Ledger::open_read_only(&copy).unwrap();
    assert_eq!(
        restored
            .chat_media(&aionema_gateway::default_scope(), &hash)
            .unwrap()
            .unwrap()
            .1,
        bytes
    );
    drop(db);
    let erase = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            room,
            &format!("chat/{room}/chart"),
            info["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(erase.status.success());
    assert_eq!(host.get(&path(room)).status(), 404);
}
