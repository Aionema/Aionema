//! Owner-managed providers, real console routes and fixed loopback replies.
use super::*;
use std::thread;
use std::time::Instant;

const LIB: &str = "/api/model-library";
const PROVIDER: &str = "/api/model-library/provider";
const MODEL: &str = "/api/model-library/model";
const DISCOVER: &str = "/api/model-library/discover";
const KEY: &str = "local-library-synthetic-key";

fn accepted(response: Response) -> Value {
    let code = response.status();
    let data: Value = response.json().unwrap();
    assert!(code.is_success(), "{code}: {data}");
    assert!(!data.to_string().contains(KEY));
    data
}
pub(super) fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    (listener, url)
}
pub(super) fn exchange<T>(
    listener: &TcpListener,
    status: &str,
    headers: &str,
    body: Value,
    work: impl FnOnce() -> T,
) -> (T, String, Value) {
    thread::scope(|s| {
        let worker = s.spawn(|| respond(listener, status, headers, &body));
        let result = work();
        let (headers, request) = worker.join().unwrap();
        (result, headers, request)
    })
}
pub(super) fn respond(
    listener: &TcpListener,
    status: &str,
    headers: &str,
    body: &Value,
) -> (String, Value) {
    let until = Instant::now() + Duration::from_secs(5);
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                thread::sleep(Duration::from_millis(5))
            }
            _ => panic!("missing loopback request"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&socket);
    let mut raw = String::new();
    let mut n = 0;
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some((header, value)) = line.split_once(':') {
            if header.eq_ignore_ascii_case("content-length") {
                n = value.trim().parse().unwrap();
            }
        }
        raw.push_str(&line);
        raw.push('\n');
    }
    let mut bytes = vec![0; n];
    reader.read_exact(&mut bytes).unwrap();
    let request = if n == 0 {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    let reply = body.to_string();
    write!(socket,"HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",reply.len()).unwrap();
    (raw, request)
}
fn provider(h: &Host, url: &str, kind: &str) -> Value {
    let view=accepted(h.post(PROVIDER,json!({"life":h.info()["life"],"name":kind,"provider":kind,
        "base_url":url,"key":KEY,"defaults":{"temperature":0.65,"top_p":0.9,"max_output_tokens":2048,
        "reasoning_effort":"low","timeout_seconds":10}})));
    view["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["provider"] == kind)
        .unwrap()
        .clone()
}
fn add(h: &Host, p: &Value, name: &str, model: &str, overrides: Value) -> Value {
    accepted(h.post(
        MODEL,
        json!({"life":h.info()["life"],"provider_id":p["id"],
        "provider_generation":p["generation"],"name":name,"model":model,"overrides":overrides}),
    ))
}
fn discover(h: &Host, p: &Value) -> Response {
    h.post(
        DISCOVER,
        json!({"life":h.info()["life"],"id":p["id"],"generation":p["generation"]}),
    )
}
pub(super) fn remote(text: &str) -> Value {
    json!({"model":"fixture","choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":json!({"choice":"reply","text":text}).to_string()}}],
        "usage":{"prompt_tokens":4,"completion_tokens":2,"total_tokens":6}})
}

#[test]
fn summary_preferences_are_inherited_per_role_and_never_used_for_media() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let life = h.info()["life"].clone();
    let (_socket, base) = listen();
    let provider = |kind: &str| {
        h.post(
            PROVIDER,
            json!({"life":life,"name":kind,"provider":kind,
        "base_url":base,"key":KEY,"defaults":{"reasoning_summary":true,"reasoning_effort":"low"}}),
        )
    };
    assert_eq!(provider("openai_compatible").status(), 400);
    let account = accepted(provider("openai"))["providers"][0].clone();
    let registry = add(&h, &account, "plan", "test-model", json!({}));
    let generation = registry["models"][0]["generation"].clone();
    add(
        &h,
        &account,
        "no-summary",
        "test-model",
        json!({"reasoning_summary":false}),
    );
    let tuning = accepted(h.get("/api/model-tuning"));
    let row = |v: &Value, name: &str| {
        v["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()["effective"]
            .clone()
    };
    for task in ["chat", "replyer"] {
        assert_eq!(row(&tuning, "plan")[task]["reasoning_summary"], true);
        assert_eq!(row(&tuning, "no-summary")[task]["reasoning_summary"], false);
    }
    for task in ["vision", "text_embedding", "image_embedding"] {
        assert!(
            row(&tuning, "plan")[task]
                .get("reasoning_summary")
                .is_none()
        );
        assert_eq!(h.post("/api/model-tuning",json!({
            "life":life,"version":tuning["version"],"task":task,"values":{"reasoning_summary":true}
        })).status(),400);
    }
    let change = |version: &Value, values: Value| {
        accepted(h.post("/api/model-tuning",json!({
        "life":life,"version":version,"task":"replyer","name":"plan","generation":generation,"values":values
    })))
    };
    let updated = change(&tuning["version"], json!({"reasoning_summary":false}));
    assert_eq!(row(&updated, "plan")["chat"]["reasoning_summary"], true);
    assert_eq!(row(&updated, "plan")["replyer"]["reasoning_summary"], false);
    let restored = change(&updated["version"], json!({}));
    assert_eq!(row(&restored, "plan")["replyer"]["reasoning_summary"], true);
}

#[test]
fn shared_credentials_feed_chat_and_embeddings_and_rotation_retires_both() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let (listen, base) = listen();
    let p = provider(&h, &base, "openai_compatible");
    assert_eq!(p["has_key"], true);
    let first = add(
        &h,
        &p,
        "a",
        "model-chat",
        json!({"temperature":0.2,"max_output_tokens":512}),
    );
    let second = add(&h, &p, "b", "model-embed", json!({}));
    assert_eq!(second["providers"][0]["model_count"], 2);
    assert_eq!(
        first["models"][0]["generation"],
        second["models"][0]["generation"]
    );
    assert!(listen.accept().is_err());
    let tune = accepted(h.get("/api/model-tuning"));
    assert_eq!(tune["profiles"][0]["effective"]["chat"]["temperature"], 0.2);
    assert_eq!(
        tune["profiles"][1]["effective"]["chat"]["temperature"],
        0.65
    );
    assert_eq!(
        tune["profiles"][1]["effective"]["text_embedding"],
        json!({"timeout_seconds":10})
    );
    let override_role = accepted(h.post(
        "/api/model-tuning",
        json!({
            "life":state["life"],"name":"a","generation":first["models"][0]["generation"],
            "version":tune["version"],"task":"replyer","values":{"temperature":0.92}
        }),
    ));
    assert_eq!(
        override_role["profiles"][0]["effective"]["replyer"]["temperature"],
        0.92
    );
    bindings::activate_initial(&h, room, "a");
    let (turn, raw, payload) = exchange(&listen, "200 OK", "", remote("Sent"), || {
        h.send(room, "one", "Hello", None)
    });
    assert_eq!(turn["decision"]["reply"], "Sent");
    assert!(raw.contains(&format!("authorization: Bearer {KEY}")));
    assert_eq!(payload["model"], "model-chat");
    assert_eq!(payload["temperature"], 0.2);
    assert_eq!(payload["top_p"], 0.9);
    assert_eq!(payload["max_tokens"], 512);
    assert_eq!(payload["reasoning_effort"], "low");

    let target = &second["models"][1];
    let (response, raw, payload) = exchange(
        &listen,
        "200 OK",
        "",
        json!({"data":[{"embedding":[1,2]}]}),
        || {
            h.post(
                "/api/model-tasks/probe",
                json!({"life":state["life"],"task":"text_embedding","name":"b",
            "generation":target["generation"],"version":0}),
            )
        },
    );
    let tested = accepted(response);
    assert!(raw.starts_with("POST /v1/embeddings "));
    assert!(raw.contains(&format!("authorization: Bearer {KEY}")));
    assert_eq!(payload["model"], "model-embed");
    assert!(payload.get("temperature").is_none());
    let row = tested["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["task"] == "text_embedding")
        .unwrap();
    accepted(h.post("/api/model-tasks/bind", json!({
        "life":state["life"],"task":"text_embedding","version":row["version"],"probe_id":row["last"]["id"]
    })));
    let (response, raw, payload) = exchange(&listen, "200 OK", "", remote("Ready"), || {
        h.post(
            "/api/model-tasks/chat/probe",
            json!({
                "role":"replyer","life":state["life"],"name":"a",
                "generation":first["models"][0]["generation"],"version":0
            }),
        )
    });
    let writer = accepted(response);
    assert!(raw.contains(&format!("authorization: Bearer {KEY}")));
    assert_eq!(payload["temperature"], 0.92);
    accepted(h.post(
        "/api/model-tasks/chat/bind",
        json!({
            "role":"replyer","life":state["life"],"version":0,"probe_id":writer["probe_id"]
        }),
    ));
    let linked = accepted(h.get(LIB));
    assert_eq!(
        linked["models"][0]["assigned"],
        json!(["planner", "replyer"])
    );
    assert_eq!(linked["models"][1]["assigned"], json!(["text_embedding"]));
    assert!(!h.info().to_string().contains(KEY));
    let db = rusqlite::Connection::open(dir.path().join("console.db")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM profiles WHERE secret IS NOT NULL",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    drop(db);
    drop(h);
    let h = Host::start(dir.path());
    assert_eq!(accepted(h.get(LIB)), linked);
    let request = json!({"life":state["life"],"id":p["id"],"generation":p["generation"],"name":"renamed",
        "provider":p["provider"],"base_url":p["base_url"],"defaults":p["defaults"],"key":"rotated-test-secret"});
    let updated = accepted(h.post(PROVIDER, request.clone()));
    assert_eq!(h.post(PROVIDER, request).status(), 409);
    for i in 0..2 {
        assert_ne!(
            linked["models"][i]["generation"],
            updated["models"][i]["generation"]
        );
        assert_eq!(updated["models"][i]["assigned"], json!([]));
    }
    assert!(h.info()["profiles"]["global_model"].is_null());
    let roles = accepted(h.get("/api/model-tasks/chat"));
    assert_eq!(roles["replyer"]["valid"], false);
    assert_eq!(roles["replyer"]["mode"], "explicit");
    let tasks = accepted(h.get("/api/model-tasks"));
    let stale = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["task"] == "text_embedding")
        .unwrap();
    assert_eq!(stale["binding"]["valid"], false);
    assert!(!updated.to_string().contains("rotated-test-secret"));
    assert_eq!(discover(&h, &p).status(), 409);
}

#[test]
fn discovery_uses_only_the_saved_service_and_never_follows_a_redirect() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::start(dir.path());
    let (listener, base) = listen();
    let (other, elsewhere) = listen();
    let p = provider(&h, &base, "openai_compatible");
    let g = provider(&h, &base, "gemini");
    assert!(listener.accept().is_err());
    let (first, raw, _) = exchange(
        &listener,
        "200 OK",
        "",
        json!({"data":[{"id":"u"},{"id":KEY},{"id":"u"},{"id":"v"}]}),
        || discover(&h, &p),
    );
    assert_eq!(accepted(first)["models"], json!(["u", "v"]));
    assert!(raw.starts_with("GET /v1/models "));
    assert!(raw.contains(&format!("authorization: Bearer {KEY}")));
    let (second, raw, _) = exchange(
        &listener,
        "200 OK",
        "",
        json!({"models":[{"name":"models/demo-gemini"}],"nextPageToken":"next"}),
        || discover(&h, &g),
    );
    let choices = accepted(second);
    assert_eq!(choices["models"], json!(["demo-gemini"]));
    assert_eq!(choices["truncated"], true);
    assert!(raw.contains(&format!("x-goog-api-key: {KEY}")));
    assert!(!raw.contains("authorization:"));
    let (blocked, _, _) = exchange(
        &listener,
        "307 Temporary Redirect",
        &format!("Location: {elsewhere}/models\r\n"),
        json!({"detail":KEY}),
        || discover(&h, &p),
    );
    assert_eq!(blocked.status(), 400);
    assert!(!blocked.text().unwrap().contains(KEY));
    assert!(other.accept().is_err());
    let who = aionema_gateway::config::Settings::open(&dir.path().join("console.db"))
        .unwrap()
        .add_admin("reviewer")
        .unwrap();
    h.cookie = h.login(&who);
    assert_eq!(h.get(LIB).status(), 403);
    assert_eq!(discover(&h, &p).status(), 403);
    assert!(listener.accept().is_err());
}

#[test]
fn library_edits_preserve_unmanaged_profiles_and_fence_other_owners() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let life = &state["life"];
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let standalone = bindings::Endpoint::scripted(
        "legacy",
        vec![],
        vec![json!({"choice":"reply","text":"old route"})],
    );
    standalone.install(&h, "legacy");
    bindings::activate_initial(&h, room, "legacy");
    let (listener, base) = listen();
    let (other, redirect) = listen();
    let provider_a = provider(&h, &base, "openai_compatible");
    let provider_b = provider(&h, &redirect, "qwen");
    let setup = json!({"life":life,"id":provider_a["id"],"generation":provider_a["generation"],"name":"group",
        "provider":"openai_compatible","base_url":base,"defaults":{}});
    let mut changed = setup.clone();
    changed["base_url"] = json!(redirect);
    assert_eq!(h.post(PROVIDER, changed).status(), 400);
    let mut protocol = setup.clone();
    protocol["provider"] = json!("deepseek");
    assert_eq!(h.post(PROVIDER, protocol).status(), 400);
    let view = add(&h, &provider_a, "my model", "old-id", json!({}));
    let previous = &view["models"][1];
    assert_eq!(previous["name"], "my model");
    let mut edit = json!({"life":life,"previous_name":previous["name"],"generation":previous["generation"],
        "provider_id":provider_b["id"],"provider_generation":provider_b["generation"],"name":"next","model":"new-id",
        "chat_token_field":"max_completion_tokens","overrides":{"timeout_seconds":30}});
    assert_eq!(h.post(MODEL, edit.clone()).status(), 409);
    edit["provider_id"] = provider_a["id"].clone();
    edit["provider_generation"] = provider_a["generation"].clone();
    let renamed = accepted(h.post(MODEL, edit.clone()));
    assert_eq!(renamed["models"][1]["name"], "next");
    assert_eq!(
        renamed["models"][1]["chat_token_field"],
        "max_completion_tokens"
    );
    assert_eq!(h.post(MODEL, edit).status(), 409);
    let legacy_body = json!({"name":"next","config":{"provider":"openai_compatible","model":"new","base_url":redirect}});
    assert_eq!(h.post("/api/profiles", legacy_body).status(), 400);
    let remove = json!({"life":life,"id":provider_a["id"],"generation":provider_a["generation"],"confirm":true});
    assert_eq!(
        h.post(&format!("{PROVIDER}/remove"), remove.clone())
            .status(),
        400
    );
    let model = &renamed["models"][1];
    accepted(h.post(
        &format!("{MODEL}/remove"),
        json!({"life":life,"name":"next","generation":model["generation"],"confirm":true}),
    ));
    let remaining = accepted(h.post(&format!("{PROVIDER}/remove"), remove));
    assert_eq!(remaining["models"].as_array().unwrap().len(), 1);
    assert!(remaining["models"][0]["provider_id"].is_null());
    assert_eq!(
        h.send(room, "unchanged", "Hi", None)["decision"]["reply"],
        "old route"
    );
    assert!(listener.accept().is_err() && other.accept().is_err());
}

#[test]
fn explicit_key_replacement_and_removal_apply_only_to_the_chosen_account() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let (a, old) = listen();
    let (b, new) = listen();
    let life = h.info()["life"].clone();
    let first = provider(&h, &old, "openai_compatible");
    let other = provider(&h, &old, "openai");
    let mut request = json!({
        "life":life,"id":first["id"],"generation":first["generation"],"name":"custom",
        "provider":"openai_compatible","base_url":old,"defaults":{"timeout_seconds":59}
    });
    let get = |view: Value| {
        view["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == first["id"])
            .unwrap()
            .clone()
    };
    let saved = get(accepted(h.post(PROVIDER, request.clone())));
    let (r, header, _) = exchange(&a, "200 OK", "", json!({"data":[]}), || {
        discover(&h, &saved)
    });
    accepted(r);
    assert!(header.contains(&format!("authorization: Bearer {KEY}")));
    request["generation"] = saved["generation"].clone();
    request["base_url"] = json!(new);
    request["key"] = json!("fresh-synthetic-key");
    let changed = get(accepted(h.post(PROVIDER, request.clone())));
    let (r, header, _) = exchange(&b, "200 OK", "", json!({"data":[]}), || {
        discover(&h, &changed)
    });
    accepted(r);
    assert!(header.contains("authorization: Bearer fresh-synthetic-key"));
    assert!(!header.contains(KEY));
    request["generation"] = changed["generation"].clone();
    request["key"] = Value::Null;
    request["clear_key"] = json!(true);
    let public = get(accepted(h.post(PROVIDER, request)));
    assert_eq!(public["has_key"], false);
    let (r, header, _) = exchange(&b, "200 OK", "", json!({"data":[]}), || {
        discover(&h, &public)
    });
    accepted(r);
    assert!(!header.contains("authorization:"));
    let (r, header, _) = exchange(&a, "200 OK", "", json!({"data":[]}), || {
        discover(&h, &other)
    });
    accepted(r);
    assert!(header.contains(&format!("authorization: Bearer {KEY}")));
}
