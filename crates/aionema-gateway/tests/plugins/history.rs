//! Verify an explicit two-service command with the bundled Catch up example.
use super::*;
use crate::{
    bindings::{Endpoint, activate_initial},
    sources::accepted,
};

#[test]
fn preview_uses_only_samples_and_live_recap_keeps_text_within_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other = accepted(host.post("/api/rooms", json!({"conversation":"Mira","direct":true})));
    host.send(other["id"].as_str().unwrap(), "other", "other-chat", None);
    let model = Endpoint::scripted(
        "sky",
        vec![],
        vec![
            json!({"choice":"reply","text":"Hello from the planner."}),
            json!({"choice":"silence","meaning":{"privacy":"hold"}}),
            json!("An exchange of greetings."),
        ],
    );
    model.install(&host, "sky");
    activate_initial(&host, room, "sky");
    let initial = host.send(room, "opening", "Hello", None);
    let greeting = initial["decision"]["reply"].as_str().unwrap();
    host.send(room, "private", "hidden-marker", None);
    assert_eq!(
        model.last_chat_context()["question"]["text"],
        "hidden-marker"
    );
    host.send(room, "control", "/source", None);
    let package = native_example("catchup");
    let item = || accepted(host.get("/api/plugins?q=demo.catchup"))["items"][0].clone();
    assert_eq!(host.post("/api/plugins/import", package).status(), 204);
    for op in ["install", "enable"] {
        assert_eq!(host.post(MANAGE, action(&item(), op)).status(), 204);
    }

    let mut trial = count(&item());
    trial["name"] = json!("catchup");
    trial["kind"] = json!("command");
    trial["model_response"] = json!("A synthetic meeting.");
    assert_eq!(accepted(host.post(INVOKE, trial.clone()))["text"], "");
    trial["history"] = json!([{"role":"user","text":"Seven on the bridge?"}]);
    assert_eq!(
        accepted(host.post(INVOKE, trial.clone()))["text"],
        "A synthetic meeting."
    );
    trial["history"][0]["role"] = json!("system");
    assert_eq!(host.post(INVOKE, trial).status(), 400);
    assert_eq!(model.count(), 2);
    for _ in 0..2 {
        let reply = host.send(room, "summary", "/catchup", None);
        assert_eq!(reply["decision"]["reply"], "An exchange of greetings.");
    }
    assert_eq!(model.count(), 3);
    assert_eq!(
        model.request(2)["messages"][1]["content"],
        format!("user: Hello\nassistant: {greeting}")
    );
    let report = accepted(host.get(&format!("/api/rooms/{room}/participation")));
    assert_eq!(
        report["records"][0]["plugin_history"],
        json!({"plugin":"demo.catchup","messages":2,"replies":1})
    );
    assert!(!report.to_string().contains("Hello"));
    let erase = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            room,
            &format!("chat/{room}/opening"),
            info["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(erase.status.success());
    let after = host.send(room, "empty", "/catchup", None);
    // Removing an earlier observation must not release a later held line.
    assert_eq!(model.count(), 3);
    assert_eq!(after["decision"], "silence");
    assert!(
        !after["messages"]
            .to_string()
            .contains("An exchange of greetings.")
    );
    assert_eq!(model.count(), 3);
}
