//! One local console, synthetic evidence and loopback provider fixtures only.
use super::*;
use aionema_runtime::store::Ledger;
use model_library::{exchange, listen, remote};
use sources::accepted;

const NOTE: &str = "Explicit service summary 2af9";
const SECRET: &str = "synthetic-key-for-turn-tests";

fn install(h: &Host, name: &str, protocol: &str) -> TcpListener {
    let (listener, base) = listen();
    accepted(h.post(
        "/api/profiles",
        json!({
            "name":name,"config":{"provider":protocol,"model":name,"base_url":base},"key":SECRET
        }),
    ));
    listener
}

fn trace(room: &str, id: &str) -> String {
    format!("/api/rooms/{room}/turn-trace?event=chat/{room}/{id}")
}

fn notes(dir: &Path) -> i64 {
    rusqlite::Connection::open(aionema_gateway::life_path(dir))
        .unwrap()
        .query_row("SELECT count(*) FROM operator_turns", [], |r| r.get(0))
        .unwrap()
}

fn chat_reply(text: &str) -> Value {
    let mut reply = remote(text);
    reply["choices"][0]["message"]["reasoning_content"] = json!(NOTE);
    reply
}

#[test]
fn operator_notes_are_local_to_the_room_and_do_not_survive_erasure() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other = accepted(h.post("/api/rooms", json!({"conversation":"Other"})));
    let listener = install(&h, "fixture", "openai_compatible");
    bindings::activate_initial(&h, room, "fixture");
    let (result, _, _) = exchange(&listener, "200 OK", "", chat_reply("Answer"), || {
        h.send(room, "ask", "Please answer", None)
    });
    assert_eq!(result["decision"]["reply"], "Answer");
    assert!(!result.to_string().contains(NOTE));
    let path = trace(room, "ask");
    assert_eq!(
        h.client
            .get(format!("{}{path}", h.url))
            .send()
            .unwrap()
            .status(),
        401
    );
    let response = h.get(&path);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let report = accepted(response);
    assert_eq!(report["life"], info["life"]);
    assert_eq!(report["room"], room);
    assert_eq!(report["state"], "available");
    assert_eq!(report["steps"][0]["kind"], "model");
    assert_eq!(report["steps"][0]["usage"]["total"], 6);
    assert_eq!(
        report["steps"][0]["reasoning"],
        json!({
            "state":"available","kind":"content","text":NOTE,"truncated":false
        })
    );
    assert_eq!(
        report["steps"].as_array().unwrap().last().unwrap()["status"],
        "delivered"
    );
    assert!(!report.to_string().contains(SECRET));
    assert!(!report.to_string().contains("Please answer"));
    assert_eq!(
        h.get(&format!(
            "/api/rooms/{}/turn-trace?event=chat/{room}/ask",
            other["id"].as_str().unwrap()
        ))
        .status(),
        404
    );
    for route in ["messages", "participation", "reply-sources?event=other"] {
        assert!(
            !h.get(&format!("/api/rooms/{room}/{route}"))
                .text()
                .unwrap()
                .contains(NOTE)
        );
    }
    let (second, _, body) = exchange(&listener, "200 OK", "", chat_reply("Again"), || {
        h.send(room, "again", "Once more", None)
    });
    assert!(!second.to_string().contains(NOTE));
    assert!(!body.to_string().contains(NOTE));
    let db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
    assert!(
        !serde_json::to_string(&db.snapshot().unwrap())
            .unwrap()
            .contains(NOTE)
    );
    assert!(
        !serde_json::to_string(&db.export_life_archive().unwrap())
            .unwrap()
            .contains(NOTE)
    );
    drop(db);
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(
        accepted(h.get(&path))["steps"][0]["reasoning"]["text"],
        NOTE
    );
    assert_eq!(notes(dir.path()), 2);
    let erase = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir.path())
        .args([
            "erase-event",
            room,
            &format!("chat/{room}/ask"),
            info["life"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(erase.status.success());
    let erased = accepted(h.get(&path));
    assert_eq!(erased["state"], "erased");
    assert_eq!(erased["steps"], json!([]));
    assert!(
        !accepted(h.get(&trace(room, "again")))
            .to_string()
            .contains(NOTE)
    );
    assert_eq!(notes(dir.path()), 0);
}

#[test]
fn silence_without_a_public_summary_and_a_revoked_source_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let listener = install(&h, "fixture", "openai_compatible");
    bindings::activate_initial(&h, room, "fixture");
    let mut silent = remote("unused");
    silent["choices"][0]["message"]["content"] = json!(json!({"choice":"silence"}).to_string());
    exchange(&listener, "200 OK", "", silent, || {
        h.send(room, "quiet", "A quiet moment", None)
    });
    let trace_quiet = accepted(h.get(&trace(room, "quiet")));
    assert_eq!(
        trace_quiet["steps"][0]["reasoning"]["state"],
        "not_provided"
    );
    assert_eq!(trace_quiet["steps"][1]["status"], "silence");
    exchange(&listener, "200 OK", "", chat_reply("Visible"), || {
        h.send(room, "answer", "Another question", None)
    });
    let path = trace(room, "answer");
    assert_eq!(
        accepted(h.get(&path))["steps"][0]["reasoning"]["text"],
        NOTE
    );
    sources::set_mode(&h, &accepted(h.get("/api/sources")), room, "receive_only");
    assert_eq!(h.get(&path).status(), 403);
    assert_eq!(notes(dir.path()), 0);
    sources::set_mode(&h, &accepted(h.get("/api/sources")), room, "active");
    let old = accepted(h.get(&path));
    assert_eq!(old["steps"][0]["reasoning"]["state"], "not_retained");
    assert!(!old.to_string().contains(NOTE));
}

fn responses(choice: Value) -> Value {
    json!({"status":"completed","model":"plan","output":[
        {"type":"reasoning","encrypted_content":"opaque-detail","summary":[{"type":"summary_text","text":NOTE}]},
        {"type":"message","role":"assistant","content":[{"type":"output_text","text":choice.to_string()}]}
    ],"usage":{"input_tokens":11,"output_tokens":5,"total_tokens":16}})
}
fn gemini(text: &str) -> Value {
    let final_text = json!({"choice":"reply","text":text}).to_string();
    json!({"modelVersion":"writer","candidates":[{"finishReason":"STOP","content":{"role":"model","parts":[
        {"thought":true,"text":"Public Gemini summary","thoughtSignature":"opaque-signature"},
        {"text":final_text}
    ]}}],"usageMetadata":{"promptTokenCount":15,"candidatesTokenCount":5,"totalTokenCount":20}})
}

#[test]
fn an_authorized_tool_turn_shows_two_models_and_an_argument_shape_only() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    if accepted(h.get("/api/plugins"))["python"] != true {
        return;
    }
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let planner = install(&h, "plan", "openai");
    let writer = install(&h, "writer", "gemini");
    let tune = accepted(h.get("/api/model-tuning"));
    accepted(h.post(
        "/api/model-tuning",
        json!({
            "life":info["life"],"version":tune["version"],"task":"chat",
            "values":{"reasoning_summary":true}
        }),
    ));
    bindings::activate_initial(&h, room, "plan");
    let roles = accepted(h.get("/api/model-tasks/chat"));
    let profile = roles["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "writer")
        .unwrap();
    let (probe, _, probe_body) = exchange(&writer, "200 OK", "", gemini("Ready"), || {
        accepted(h.post(
            "/api/model-tasks/chat/probe",
            json!({
                "role":"replyer","life":info["life"],"version":0,
                "name":"writer","generation":profile["generation"]
            }),
        ))
    });
    assert_eq!(
        probe_body["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );
    assert!(!probe.to_string().contains("Public Gemini summary"));
    accepted(h.post(
        "/api/model-tasks/chat/bind",
        json!({
            "role":"replyer","life":info["life"],"version":0,"probe_id":probe["probe_id"]
        }),
    ));
    let item = || accepted(h.get("/api/plugins?source=registry&q=demo.units"))["items"][0].clone();
    let manage = |op| {
        let v = item();
        assert_eq!(h.post("/api/plugins/manage",json!({"key":v["key"],"version_token":v["version_token"],"action":op,"confirm":true})).status(),204);
    };
    manage("install");
    manage("enable");
    let request = responses(json!({"choice":"tool","tool":1,"arguments":{"value":5,"unit":"km"}}));
    let (result, first, second) = std::thread::scope(|s| {
        let decisions = s.spawn(|| {
            let (_, first) = model_library::respond(&planner, "200 OK", "", &request);
            let (_, after) = model_library::respond(
                &planner,
                "200 OK",
                "",
                &responses(json!({"choice":"reply","text":"Three miles."})),
            );
            assert!(after["input"].as_str().unwrap().contains("3.11 mi"));
            first
        });
        let (result, _, second) =
            exchange(&writer, "200 OK", "", gemini("About three miles."), || {
                h.send(room, "convert", "Convert five kilometres", None)
            });
        (result, decisions.join().unwrap(), second)
    });
    assert_eq!(result["decision"]["reply"], "About three miles.");
    assert_eq!(first["reasoning"]["summary"], "auto");
    assert_eq!(
        second["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );
    assert!(!result.to_string().contains("Public Gemini summary"));
    assert!(!second.to_string().contains(NOTE));
    let path = trace(room, "convert");
    let report = accepted(h.get(&path));
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps[0]["role"], "planner");
    assert_eq!(steps[0]["reasoning"]["text"], NOTE);
    assert_eq!(steps[1]["kind"], "tool");
    assert_eq!(steps[1]["plugin"], "demo.units");
    assert_eq!(steps[1]["component"], "convert_distance");
    assert_eq!(steps[1]["status"], "completed");
    assert_eq!(
        steps[1]["arguments"],
        json!([{"name":"unit","type":"text"},{"name":"value","type":"integer"}])
    );
    assert_eq!(steps[1]["result"]["bytes"], 7);
    assert_eq!(steps[2]["role"], "planner");
    assert_eq!(steps[2]["usage"]["total"], 16);
    assert_eq!(steps[3]["role"], "replyer");
    assert_eq!(steps[3]["usage"]["total"], 20);
    assert_eq!(steps[3]["reasoning"]["text"], "Public Gemini summary");
    for fragment in ["3.11 mi", "opaque-signature", "opaque-detail", SECRET] {
        assert!(!report.to_string().contains(fragment));
    }
    manage("disable");
    assert_eq!(notes(dir.path()), 0);
    assert!(!accepted(h.get(&path)).to_string().contains(NOTE));
}

#[test]
fn withdrawal_and_hold_remove_details_even_when_the_operator_keeps_the_tab() {
    use aionema_runtime::{Event, EventKind};
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let listener = install(&h, "fixture", "openai_compatible");
    bindings::activate_initial(&h, room, "fixture");
    let mut observation = chat_reply("Answer");
    observation["choices"][0]["message"]["content"]=json!(json!({"choice":"reply","text":"Answer",
        "learn":[{"kind":"jargon","label":"Moonbell","detail":"the end of a shift","quote":"Moonbell means the end of a shift."}]
    }).to_string());
    exchange(&listener, "200 OK", "", observation, || {
        h.send(room, "initial", "Moonbell means the end of a shift.", None)
    });
    let path = trace(room, "initial");
    let research = format!("/api/rooms/{room}/research");
    h.post(
        &format!("{research}/start"),
        json!({"experiment":"operator-trace-scope"}),
    )
    .error_for_status()
    .unwrap();
    assert_eq!(h.get(&path).status(), 409);
    h.post(&format!("{research}/close"), json!({}))
        .error_for_status()
        .unwrap();
    assert_eq!(
        accepted(h.get(&path))["steps"][0]["reasoning"]["text"],
        NOTE
    );
    let mut db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
    let id = format!("chat/{room}/initial");
    let event = db.snapshot().unwrap().event(&id).unwrap().clone();
    assert!(
        db.recall_chat(
            Event {
                id: "test-recall".into(),
                text: "Synthetic withdrawal".into(),
                kind: EventKind::Withdraw { question: id },
                ..event
            },
            &aionema_gateway::WallClock
        )
        .unwrap()
    );
    assert_eq!(accepted(h.get(&path))["state"], "withdrawn");
    assert_eq!(notes(dir.path()), 0);
    exchange(&listener, "200 OK", "", chat_reply("Reply"), || {
        h.send(room, "next", "Please ask again", None)
    });
    assert_eq!(notes(dir.path()), 1);
    h.send(
        room,
        "hold",
        &format!("/knowledge hold chat/{room}/next"),
        None,
    );
    let held = accepted(h.get(&trace(room, "next")));
    assert_eq!(held["state"], "revoked");
    assert_eq!(notes(dir.path()), 0);
}

#[test]
fn credentials_are_never_kept_in_the_public_field_and_reassignment_retires_notes() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let listener = install(&h, "fixture", "openai_compatible");
    bindings::activate_initial(&h, room, "fixture");
    let mut echoed = chat_reply("Safe reply");
    echoed["choices"][0]["message"]["reasoning_content"] = json!(format!("Bearer {SECRET}"));
    exchange(&listener, "200 OK", "", echoed, || {
        h.send(room, "echoed", "Hi", None)
    });
    let first = accepted(h.get(&trace(room, "echoed")));
    assert_eq!(first["steps"][0]["reasoning"]["state"], "not_retained");
    assert!(!first.to_string().contains(SECRET));
    exchange(
        &listener,
        "200 OK",
        "",
        chat_reply("Another answer"),
        || h.send(room, "next", "Hello", None),
    );
    let path = trace(room, "next");
    assert_eq!(
        accepted(h.get(&path))["steps"][0]["reasoning"]["text"],
        NOTE
    );
    accepted(h.post(
        "/api/profiles/active",
        json!({"room":room,"name":null,"version":1}),
    ));
    assert_eq!(notes(dir.path()), 0);
    assert!(!accepted(h.get(&path)).to_string().contains(NOTE));
}

#[test]
fn active_memory_reads_show_approved_results_and_only_acknowledged_tickets() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let other = accepted(h.post("/api/rooms", json!({"conversation":"Other","direct":true})));
    h.send(
        room,
        "old",
        "The observatory stores the amber notebook in the east cabinet.",
        None,
    );
    h.send(
        other["id"].as_str().unwrap(),
        "other",
        "Only this private room uses the amber notebook for private recipes.",
        None,
    );
    let svc = bindings::Endpoint::scripted(
        "memory",
        vec![],
        vec![
            json!({"choice":"memory","operation":"memory.search","arguments":{"query":"amber notebook","limit":2}}),
            json!(format!(
                "```json\n{}\n```",
                json!({"choice":"reply","text":"The east cabinet.","memory_citations":[1,99]})
            )),
        ],
    );
    svc.install(&h, "memory");
    bindings::activate_initial(&h, room, "memory");
    let path = format!("/api/rooms/{room}/options");
    let opts = accepted(h.get(&path));
    accepted(h.post(&path,json!({"life":info["life"],"version":opts["version"],"source_version":opts["source_version"],
        "options":{"history_limit":0}})));
    let response = h.send(room, "lookup", "Could you check our earlier notes?", None);
    assert_eq!(svc.count(), 2, "{response}");
    let payload = svc.last_chat_context();
    let body = payload["chat"].to_string();
    assert!(body.contains("east cabinet"), "{body}");
    for forbidden in [
        "private recipes",
        "index_generation",
        "native/",
        "memory_tools",
        "@memory",
        "personality_delta",
    ] {
        assert!(!body.contains(forbidden), "{forbidden}: {body}");
    }
    assert_eq!(response["decision"]["reply"], "The east cabinet.");
    let details = accepted(h.get(&trace(room, "lookup")));
    let reads = details["recall"].as_array().unwrap();
    assert_eq!(reads.len(), 2, "{details}");
    let selected = reads[1]["candidates"].as_array().unwrap();
    assert_eq!(
        selected
            .iter()
            .filter(|v| v["cited"] == true && v["injected"] == true)
            .count(),
        1
    );
    assert!(
        details["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["component"] == "memory.search")
    );
    assert!(!details.to_string().contains("private recipes"));
}

#[test]
fn automatic_recall_crosses_only_the_approved_room_and_survives_a_silent_choice() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    h.send(room, "profile", "我住在乌得勒支", None);
    h.send(
        room,
        "flight",
        "The night crew puts the amber notebook in the east cabinet.",
        None,
    );
    let path = format!("/api/rooms/{room}/options");
    let opts = accepted(h.get(&path));
    accepted(h.post(&path,json!({"life":info["life"],"version":opts["version"],"source_version":opts["source_version"],
        "options":{"history_limit":0}})));
    let svc = bindings::Endpoint::scripted(
        "memory",
        vec![],
        vec![
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"Hello"}),
            json!({"choice":"silence","meaning":{"privacy":"hold"}}),
        ],
    );
    svc.install(&h, "memory");
    bindings::activate_initial(&h, room, "memory");
    h.send(
        room,
        "recall",
        "Do you remember where the night crew puts the amber notebook?",
        None,
    );
    let body = svc.last_chat_context();
    let recalled = &body["chat"]["recollections"];
    assert!(recalled.to_string().contains("east cabinet"), "{body}");
    for key in [
        "record",
        "key",
        "id",
        "scope",
        "actor",
        "partition",
        "generation",
        "evidence",
        "claimant",
    ] {
        assert!(recalled[0].get(key).is_none());
    }
    assert!(body["chat"]["history"].as_array().unwrap().is_empty());
    let details = accepted(h.get(&trace(room, "recall")));
    assert_eq!(details["recall"][0]["mode"], "automatic");
    assert!(
        details["recall"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["injected"] == true)
    );
    assert!(!details["recall"].to_string().contains("east cabinet"));
    h.send(room, "greeting", "Hello!", None);
    assert_eq!(svc.count(), 2);
    assert!(
        svc.last_chat_context()["chat"]["learned"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        svc.last_chat_context()["chat"]
            .get("recollections")
            .is_none()
    );
    h.send(room, "refuse", "别再提我的住址了", None);
    let declined = svc.last_chat_context();
    assert!(!declined.to_string().contains("乌得勒支"));
    // The host offers the same read menu. Only the planner can interpret
    // this as a refusal and withhold the resulting source.
    assert!(declined["chat"]["memory_tools"].is_array());
    assert_eq!(accepted(h.get(&trace(room, "refuse")))["state"], "revoked");
    assert_eq!(svc.count(), 3);
}
