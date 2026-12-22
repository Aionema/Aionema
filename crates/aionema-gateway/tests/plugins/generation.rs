//! First-party fieldnote command, disposable Life and loopback model only.
use super::*;
use crate::{
    bindings::{Endpoint, activate_initial},
    initiative::until,
};

fn fixture(host: &Host, protocol: &str) -> (String, Endpoint) {
    with_setup(host, protocol, vec![])
}
fn with_setup(host: &Host, protocol: &str, mut steps: Vec<Value>) -> (String, Endpoint) {
    let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    let package = native_example("fieldnote");
    assert_eq!(host.post("/api/plugins/import", package).status(), 204);
    manage(host, "install");
    manage(host, "enable");
    steps.extend([
        json!("Two swifts above the river."),
        json!("Retired answer"),
    ]);
    let model = Endpoint::scripted("sky", vec![], steps);
    model.install_protocol(host, "sky", protocol);
    activate_initial(host, &room, "sky");
    (room, model)
}

fn item(host: &Host) -> Value {
    host.get("/api/plugins?q=demo.fieldnote")
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap()["items"][0]
        .clone()
}

fn manage(host: &Host, op: &str) {
    assert_eq!(host.post(MANAGE, action(&item(host), op)).status(), 204);
}
fn log(host: &Host, room: &str) -> Value {
    host.get(&format!("/api/rooms/{room}/participation"))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap()
}

#[test]
fn command_models_use_only_the_bound_profile_and_one_call_per_event() {
    for protocol in ["openai_compatible", "openai", "gemini"] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::start(dir.path());
        if listing(&host)["python"] != true {
            return;
        }
        let (room, model) = fixture(&host, protocol);
        let mut preview = count(&item(&host));
        preview["name"] = json!("fieldnote");
        preview["kind"] = json!("command");
        preview["text"] = json!("preview only");
        let preview = host
            .post(INVOKE, preview)
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap();
        assert_eq!(preview["text"], "Simulated model response");
        assert_eq!(model.count(), 0);
        for _ in 0..2 {
            let r = host.send(&room, "birds", "/fieldnote Two swifts", None);
            assert_eq!(r["decision"]["reply"], "Two swifts above the river.");
        }
        assert_eq!(model.count(), 1);
        let b = model.request(0);
        assert!(!b.to_string().contains("preview only"));
        assert!(!b.to_string().contains("synthetic-private-key"));
        assert!(b.get("tools").is_none());
        match protocol {
            "gemini" => {
                assert_eq!(
                    b["contents"],
                    json!([{"role":"user","parts":[{"text":"Two swifts"}]}])
                );
                assert_eq!(b["generationConfig"]["responseMimeType"], "text/plain");
                assert_eq!(b["generationConfig"]["maxOutputTokens"], 128);
                assert_eq!(b["generationConfig"]["temperature"], 0.2);
            }
            "openai" => {
                assert_eq!(b["input"], json!([{"role":"user","content":"Two swifts"}]));
                assert_eq!(b["max_output_tokens"], 128);
                assert_eq!(b["temperature"], 0.2);
            }
            _ => {
                assert_eq!(
                    b["messages"][1],
                    json!({"role":"user","content":"Two swifts"})
                );
                assert_eq!(b["messages"].as_array().unwrap().len(), 2);
                assert_eq!(b["max_tokens"], 128);
                assert_eq!(b["temperature"], 0.2);
                assert_eq!(b["reasoning_effort"], "low");
            }
        }
        let report = log(&host, &room);
        assert_eq!(report["records"][0]["planner"], "plugin");
        assert_eq!(
            report["records"][0]["plugin_model"],
            json!({"plugin":"demo.fieldnote","model":"sky","status":"completed"})
        );
        assert_eq!(report["today"]["planning"], 1);
        assert_eq!(report["today"]["known_tokens"], 16);
        let history = diagnostics(&host, &item(&host));
        let health = &history["health"];
        assert_eq!(health["state"], "healthy");
        assert_eq!(health["calls"], 1);
        assert_eq!(health["model_calls"], 1);
        assert_eq!(health["known_tokens"], 16);
        assert_eq!(health["last_preview"]["status"], "ok");
        assert_eq!(health["last_preview"]["model_calls"], 0);
        for hidden in [
            "swifts",
            "river",
            "preview only",
            "Simulated model response",
            "synthetic-private-key",
            &room,
        ] {
            assert!(!history.to_string().contains(hidden));
        }
        assert!(!report.to_string().contains("Two swifts"));
    }
}

#[test]
fn commands_cannot_quote_held_messages_or_release_a_revoked_workers_result() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let (room, model) = with_setup(
        &host,
        "openai_compatible",
        vec![json!({"choice":"silence","meaning":{"privacy":"hold"}})],
    );
    let private = host.send(&room, "private", "Restricted entry", None);
    assert!(private["delivery"].is_null());
    let before = log(&host, &room)["today"]["known_tokens"].as_u64().unwrap();
    let send = |id, text| {
        host.post(
            &format!("/api/rooms/{room}/messages"),
            json!({"id":id,"text":text}),
        )
    };
    let quoted = host.post(
        &format!("/api/rooms/{room}/messages"),
        json!({"id":"denied","text":"/fieldnote Above the river","reply_to":{
            "event":format!("chat/{room}/private"),"from_subject":false}}),
    );
    assert_eq!(quoted.status(), 400);
    assert_eq!(model.count(), 1);
    model.set_hold(true);
    let response = std::thread::scope(|thread| {
        let pending = thread.spawn(|| send("race", "/fieldnote Above the river"));
        until(|| model.count() == 2);
        manage(&host, "disable");
        manage(&host, "enable");
        model.set_hold(false);
        pending.join().unwrap()
    });
    assert_eq!(response.status(), 409);
    assert!(!response.text().unwrap().contains("Two swifts"));
    let replay = host.send(&room, "race", "/fieldnote Above the river", None);
    assert!(replay["decision"].is_null() && replay["delivery"].is_null());
    assert_eq!(model.count(), 2);
    assert_eq!(
        model.request(1)["messages"][1]["content"],
        "Above the river"
    );
    assert!(!model.request(1).to_string().contains("Restricted entry"));
    let report = log(&host, &room);
    assert_eq!(report["records"][0]["plugin_model"]["status"], "stale");
    assert_eq!(report["today"]["known_tokens"], before + 16);
}

#[test]
fn command_models_reserve_and_settle_the_shared_budget() {
    use aionema_runtime::store::{
        Ledger,
        attention::{Limits, Policy},
    };
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let (room, model) = fixture(&host, "openai");
    let mut db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
    db.configure_attention(
        Policy::EveryBatch,
        Limits {
            retained_bytes: 10_000_000,
            conversation_bytes: 1_000_000,
            checkpoint_bytes: 10_000_000,
            hot_bytes: 1_000_000,
            turn_tokens: 140,
            online_tokens_per_day: 140,
            calls_per_group_per_day: 10,
            unaddressed_replies_per_group_per_day: 2,
            background_jobs_per_day: 0,
            background_tokens_per_day: 0,
            batch_ms: 0,
            window_ms: 60_000,
        },
        &aionema_gateway::WallClock,
    )
    .unwrap();
    let r = host.send(&room, "first", "/fieldnote Two swifts", None);
    assert_eq!(r["decision"]["reply"], "Two swifts above the river.");
    let second = host.post(
        &format!("/api/rooms/{room}/messages"),
        json!({"id":"second","text":"/fieldnote Two owls"}),
    );
    assert!(!second.status().is_success());
    let budget = db.snapshot().unwrap().budget().unwrap().unwrap();
    let day = budget.days.values().last().unwrap();
    assert_eq!((day.tokens, day.calls), (16, 1));
    assert_eq!(log(&host, &room)["records"][0]["outcome"], "budget");
    let history = diagnostics(&host, &item(&host));
    assert_eq!(history["health"]["state"], "degraded");
    assert_eq!(history["health"]["last_failure"]["status"], "budget");
    assert_eq!(history["health"]["known_tokens"], 16);
    assert_eq!(model.count(), 1);
}

#[test]
fn maintenance_controls_plugin_generation_without_granting_new_model_access() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    if listing(&host)["python"] != true {
        return;
    }
    let (room, model) = fixture(&host, "openai_compatible");
    crate::persona::set_prompt_templates(
        &host,
        &room,
        json!({
            "plugin_system":"Only describe the field note.",
            "plugin_user":"Field note: {{message}}",
            "vision":"Do not forward this other template."
        }),
    );
    host.send(&room, "bird-note", "/fieldnote Two swifts", None);
    assert_eq!(model.count(), 1);
    let request = model.request(0);
    assert_eq!(
        request["messages"][0]["content"],
        "Only describe the field note."
    );
    assert_eq!(request["messages"][1]["content"], "Field note: Two swifts");
    assert!(!request.to_string().contains("other template"));
    assert_eq!(request["max_tokens"], 128);
}
