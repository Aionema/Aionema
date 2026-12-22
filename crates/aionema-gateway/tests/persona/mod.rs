//! Exercise operator settings and the actual outgoing HTTP envelopes using
//! isolated native Lives and synthetic loopback services.
use super::*;

fn read(response: Response) -> Value {
    let code = response.status();
    let value = response.json::<Value>().unwrap();
    assert!(code.is_success(), "{code} {value}");
    value
}

pub(super) fn set_prompt_templates(host: &Host, room: &str, templates: Value) {
    let path = format!("/api/rooms/{room}/research");
    let session = read(host.post(&format!("{path}/start"), json!({"mode":"maintenance"})));
    let url = format!("{path}/prompts");
    let view = read(
        host.client
            .get(format!("{}{url}", host.url))
            .header("cookie", &host.cookie)
            .header(
                "x-aionema-branch",
                session["session"]["branch"].as_str().unwrap(),
            )
            .send()
            .unwrap(),
    );
    read(host.post(
        &url,
        json!({"life":view["life"],"version":view["version"],
        "planner":view["planner"],"replyer":view["replyer"],"templates":templates}),
    ));
    assert!(
        host.post(&format!("{path}/close"), json!({}))
            .status()
            .is_success()
    );
}

fn new_profile() -> Value {
    json!({"aliases":["小星","Nova"],"description":"A curious night owl.","behavior":"Listen first.","style":"Compact answers.",
        "group_guidance":"Group guidance only","direct_guidance":"Private guidance only",
        "likes":["星图","tide pools"],"dislikes":["alarms"],"evolve_preferences":true})
}

#[test]
fn birth_edits_and_restarts_keep_one_preset_and_no_fictitious_observations() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::with_env(dir.path(), &[("AIONEMA_LIFE_NAME", String::new())]);
    let incoming = "/api/setup/life";
    let p = new_profile();
    for invalid in [
        json!({"likes":["rain","RAIN"]}),
        json!({"likes":["rain"],"dislikes":[" rain "]}),
        json!({"likes":["x\ny"]}),
        json!({"description":"x".repeat(4001)}),
        json!({"style":"x".repeat(2001)}),
    ] {
        assert_eq!(
            h.post(incoming, json!({"name":"Ari","persona":invalid}))
                .status(),
            400
        );
        assert!(h.info()["life"].is_null());
    }
    assert_eq!(
        h.post(incoming, json!({"name":"Ari","persona":p})).status(),
        204
    );
    let status = h.info();
    let room = status["rooms"][0]["id"].as_str().unwrap();
    let v = read(h.get("/api/persona"));
    assert_eq!(v["profile"], p);
    assert_eq!(v["ethos_seeded"], true);
    assert_eq!(v["current"][0]["score"], 40);
    assert_eq!(v["current"][2]["score"], -40);
    assert!(h.catalog(room).is_empty());
    assert_eq!(
        read(h.get(&format!("/api/rooms/{room}/messages")))["messages"],
        json!([])
    );
    let model = console_planner(
        &h,
        room,
        vec![
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"Later"}),
        ],
    );
    h.send(room, "a", "Same message", None);
    let first = model.last_chat_context();
    assert_eq!(first["persona"]["name"], "Ari");
    assert_eq!(first["persona"]["description"], p["description"]);
    assert_eq!(first["persona"]["style"], p["style"]);
    assert_eq!(first["persona"]["audience_guidance"], p["group_guidance"]);
    assert_eq!(first["persona"]["preferences"][2]["score"], -40);
    assert!(!first.to_string().contains("Private guidance only"));
    assert!(first["chat"]["history"].as_array().unwrap().is_empty());
    let mut next = p.clone();
    next["style"] = json!("Use a clear example.");
    let save = json!({"life":status["life"],"version":v["version"],"profile":next});
    let changed = read(h.post("/api/persona", save.clone()));
    assert_eq!(changed["profile"], next);
    assert_eq!(h.post("/api/persona", save).status(), 409);
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(read(h.get("/api/persona"))["profile"], next);
    h.send(room, "b", "Same message", None);
    assert_eq!(model.last_chat_context()["persona"]["style"], next["style"]);
    assert_eq!(model.count(), 2);
}

#[test]
fn prompt_editing_requires_live_maintenance_and_changes_only_the_assigned_system_role() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/research");
    let prompts = format!("{path}/prompts");
    let planner = bindings::Endpoint::scripted(
        "planner",
        vec![],
        vec![
            json!({"choice":"reply","text":"Ready"}),
            json!({"choice":"reply","text":"draft"}),
            json!({"choice":"silence"}),
            json!({"choice":"silence"}),
        ],
    );
    let writer = bindings::Endpoint::scripted(
        "writer",
        vec![],
        vec![
            json!({"choice":"reply","text":"Ready"}),
            json!({"choice":"reply","text":"from writer"}),
        ],
    );
    planner.install_protocol(&h, "planner", "openai");
    writer.install_protocol(&h, "writer", "gemini");
    chat_roles::set(&h, "planner", "planner");
    chat_roles::set(&h, "replyer", "writer");
    assert_eq!(info["system_prompts_custom"], false);
    assert!(!h.get(&prompts).status().is_success());
    let session = read(h.post(&format!("{path}/start"), json!({"mode":"maintenance"})));
    let token = session["session"]["branch"].as_str().unwrap();
    let get = |h: &Host, t: &str| {
        h.client
            .get(format!("{}{prompts}", h.url))
            .header("cookie", &h.cookie)
            .header("x-aionema-branch", t)
            .send()
            .unwrap()
    };
    assert!(!get(&h, "maintenance/stale").status().is_success());
    let original = read(get(&h, token));
    assert_eq!(original["planner"], original["defaults"]["planner"]);
    let p = "Plan in a measured way. Sample-π";
    let w = "Write in two sentences. Sample-ζ";
    let mut update =
        json!({"life":info["life"],"version":original["version"],"planner":p,"replyer":w});
    let mut bad = update.clone();
    bad["planner"] = json!("   ");
    assert!(!h.post(&prompts, bad).status().is_success());
    update["templates"] = json!({
        "interpretation":"Check the context. Intent-42", "planner_protocol":"Plan in JSON. Schema-42",
        "replyer_protocol":"Write in JSON. Writer-42", "search":"Search-42",
        "group_review":"Short-read-42", "vision":"Image-42"
    });
    let current = read(h.post(&prompts, update.clone()));
    assert_eq!(current["planner"], p);
    assert_eq!(current["replyer"], w);
    assert_eq!(current["split"], true);
    assert_eq!(h.post(&prompts, update.clone()).status(), 409);
    assert!(
        h.post(&format!("{path}/close"), json!({}))
            .status()
            .is_success()
    );
    assert!(!get(&h, token).status().is_success());
    let state = h.info();
    assert_eq!(state["system_prompts_custom"], true);
    assert!(!state.to_string().contains(p) && !state.to_string().contains(w));
    let result = h.send(room, "start", "test", None);
    assert_eq!(result["decision"]["reply"], "from writer");
    let a = planner.request(1);
    assert!(a["instructions"].as_str().unwrap().contains("Intent-42"));
    assert!(a["instructions"].as_str().unwrap().contains("Schema-42"));
    assert!(!a.to_string().contains("Image-42") && !a.to_string().contains("Short-read-42"));
    let b = writer.request(1);
    let full = |role: &str| {
        format!(
            "{}\n\n{}",
            current[role].as_str().unwrap(),
            current["protocol"][role].as_str().unwrap()
        )
    };
    assert!(
        a["instructions"]
            .as_str()
            .unwrap()
            .starts_with(&full("planner"))
    );
    assert_eq!(b["systemInstruction"]["parts"][0]["text"], full("replyer"));
    assert!(!a.to_string().contains(w) && !b.to_string().contains(p));
    assert!(!a["input"].as_str().unwrap().contains(p));
    assert!(!b["contents"].to_string().contains(w));
    assert!(!result.to_string().contains(w));
    drop(h);
    let h = Host::start(dir.path());
    h.send(room, "silent", "test", None);
    assert!(
        planner.request(2)["instructions"]
            .as_str()
            .unwrap()
            .starts_with(p)
    );
    assert_eq!(writer.count(), 2);
    read(h.post(&format!("{path}/start"), json!({})));
    update["version"] = current["version"].clone();
    assert_eq!(current["protocol"]["replyer"], "Write in JSON. Writer-42");
    let keys = update["templates"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    for key in keys {
        update["templates"][&key] = original["defaults"][&key].clone();
    }
    update["planner"] = original["defaults"]["planner"].clone();
    update["replyer"] = original["defaults"]["replyer"].clone();
    read(h.post(&prompts, update));
    assert_eq!(h.info()["system_prompts_custom"], false);
    h.send(room, "reset", "test", None);
    assert!(!planner.request(3).to_string().contains(p));
}
