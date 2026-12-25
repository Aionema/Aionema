//! Real console processes, synthetic local accounts and explicitly selected observations.
use super::bindings::{Endpoint, activate_initial};
use super::*;
use std::net::TcpStream;

const NAME: &str = "望远镜";
const SOURCE: &str = "青铜星盘";
const CHILD: &str = "白银月历";

fn plan(h: &Host, room: &str, choices: Vec<Value>) -> Endpoint {
    let endpoint = Endpoint::scripted("branch-planner", vec![], choices);
    endpoint.install(h, "branch-planner");
    activate_initial(h, room, "branch-planner");
    endpoint
}
fn learn(kind: &str, text: &str) -> Value {
    json!({"choice":"silence","learn":[{"kind":kind,"label":text,"quote":text,"detail":text}]})
}

#[track_caller]
fn accepted(response: Response) -> Value {
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body = response.text().unwrap();
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn source<'a>(list: &'a Value, kind: &str) -> &'a Value {
    list["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == kind)
        .unwrap()
}

fn prepare(h: &Host, path: &str, items: Value) -> Value {
    let spec = json!({"name":NAME,"items":items});
    let preview = accepted(h.post(&format!("{path}/preview"), spec.clone()));
    assert_eq!(preview["name"], NAME);
    assert_eq!(
        preview["items"].as_array().unwrap().len(),
        items.as_array().unwrap().len()
    );
    assert!(preview["receipt"].is_string());
    json!({"name":NAME,"items":items,"receipt":preview["receipt"]})
}

fn submit(h: &Host, child: &str, id: &str, text: &str) -> Value {
    accepted(h.post(&format!("{child}/messages"), json!({"id":id,"text":text})))
}

fn admin(dir: &Path, op: &str, name: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir)
        .args(["admin", op, name])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .into()
}

fn erase(dir: &Path, room: &str, event: &str, life: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_aionema"))
        .env("AIONEMA_DATA", dir)
        .args(["erase-event", room, event, life])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn selected_history_and_local_turns_survive_restart_and_respect_parent_erasure() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    assert_eq!(state["rooms"][0]["can_send"], true);
    let base = format!("/api/rooms/{room}");
    let path = format!("{base}/branches");
    let script = host.get("/life-branches.js");
    assert_eq!(script.status(), 200);
    assert!(
        script.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    // The picture predates the observation erased first, so its reply cannot depend on it.
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let picture = format!(
        "{:x}",
        Sha256::digest(
            base64::engine::general_purpose::STANDARD
                .decode(PNG)
                .unwrap()
        )
    );
    let service = plan(
        &host,
        room,
        vec![
            json!({"choice":"silence","learn":[{"kind":"sticker","label":"晚安","detail":"晚安","quote":picture}]}),
            learn("memory", SOURCE),
            learn("expression", "到点收星"),
        ],
    );
    host.send(room, "picture", "晚安", Some(PNG));
    host.send(room, "origin", &format!("我会把{SOURCE}带到集合点"), None);
    host.send(room, "other", "我的口头禅是到点收星", None);
    let parent_catalog = host.catalog(room);
    let messages = accepted(host.get(&format!("{base}/messages")));
    let calls = service.count();
    assert_eq!(calls, 3);
    let list = accepted(host.get(&path));
    assert_eq!(list["parent"], state["life"]);
    assert_eq!(list["branches"], json!([]));
    let memory = source(&list, "memory");
    let sticker = source(&list, "sticker");
    let digest = sticker["media"]["digest"].as_str().unwrap();
    let spec = json!({"name":NAME,"items":[memory["id"],sticker["id"]]});
    let preview = accepted(host.post(&format!("{path}/preview"), spec.clone()));
    assert_eq!(preview["parent"], state["life"]);
    assert_eq!(preview["checkpoint"], list["revision"]);
    assert_eq!(preview["operator"], "deployer");
    assert_eq!(preview["scope"], state["rooms"][0]["scope"]);
    assert_eq!(preview["items"].as_array().unwrap().len(), 2);
    assert!(!preview.to_string().contains("到点收星"));
    assert_eq!(accepted(host.get(&path)), list);
    assert!(host.post(&path, spec.clone()).status().is_client_error());
    let mut commit = spec;
    commit["receipt"] = preview["receipt"].clone();
    let view = accepted(host.post(&path, commit));
    let info = &view["branch"];
    let life = info["life"].as_str().unwrap();
    assert_ne!(life, state["life"].as_str().unwrap());
    for key in [
        "name",
        "operator",
        "parent",
        "scope",
        "checkpoint",
        "checkpoint_hash",
        "sources_hash",
    ] {
        assert_eq!(info[key], preview[key], "{key}");
    }
    assert_eq!(view["messages"], json!([]));
    assert_eq!(view["catalog"], json!([]));
    assert_eq!(view["inherited"], preview["items"]);
    let child = format!("{path}/{life}");
    assert_eq!(accepted(host.get(&child)), view);
    let image = format!("{child}/media/{digest}");
    let media = host.get(&image);
    assert_eq!(media.status(), 200);
    assert_eq!(media.headers()["content-type"], "image/png");
    assert!(media.bytes().unwrap().starts_with(b"\x89PNG"));
    let recall = submit(&host, &child, "ask", "你记得我答应过什么？");
    assert_eq!(recall["messages"].as_array().unwrap().len(), 1);
    assert_eq!(recall["messages"][0]["from_subject"], false);
    assert_eq!(
        recall["inherited"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["detail"] == SOURCE)
            .count(),
        1
    );
    assert!(!recall["messages"].to_string().contains(SOURCE));
    let local = submit(&host, &child, "note", &format!("我会把{CHILD}带到集合点"));
    assert!(local["messages"].to_string().contains(CHILD));
    assert_eq!(local["catalog"], json!([]));
    assert_eq!(
        submit(&host, &child, "note", &format!("我会把{CHILD}带到集合点")),
        local
    );
    assert!(
        host.post(
            &format!("{child}/messages"),
            json!({"id":"note","text":"other"})
        )
        .status()
        .is_client_error()
    );
    assert_eq!(host.catalog(room), parent_catalog);
    assert_eq!(accepted(host.get(&format!("{base}/messages"))), messages);
    assert_eq!(service.count(), calls);
    drop(host);

    let host = Host::start(dir.path());
    assert_eq!(accepted(host.get(&child)), local);
    assert_eq!(
        accepted(host.get(&path))["branches"],
        json!([local["branch"]])
    );
    let after = submit(&host, &child, "after", "你好");
    assert!(after["branch"]["revision"].as_i64() > local["branch"]["revision"].as_i64());
    assert_eq!(after["branch"]["name"], NAME);
    assert_eq!(
        after["messages"].as_array().unwrap().last().unwrap()["text"],
        "你好"
    );
    assert!(
        after["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["from_subject"] == false)
    );
    assert_eq!(service.count(), calls);
    let parent = state["life"].as_str().unwrap();
    erase(
        dir.path(),
        room,
        memory["evidence"][0].as_str().unwrap(),
        parent,
    );
    let cleaned = accepted(host.get(&child));
    assert!(!cleaned.to_string().contains(SOURCE));
    assert!(cleaned["messages"].to_string().contains(CHILD));
    assert_eq!(cleaned["catalog"], json!([]));
    assert_eq!(cleaned["branch"]["removed"], 1);
    assert_eq!(host.get(&image).status(), 200);
    erase(
        dir.path(),
        room,
        sticker["evidence"][0].as_str().unwrap(),
        parent,
    );
    assert_eq!(host.get(&image).status(), 404);
    assert_eq!(accepted(host.get(&child))["inherited"], json!([]));
    assert!(
        !submit(&host, &child, "again", "你记得我答应过什么？")
            .to_string()
            .contains(SOURCE)
    );
    assert_eq!(service.count(), calls);
}

#[test]
fn source_and_child_access_are_scoped_to_the_originating_local_account_generation() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/branches");
    let second = accepted(host.post(
        "/api/rooms",
        json!({
            "conversation":state["rooms"][0]["scope"]["conversation"],"topic":"Another topic"
        }),
    ));
    let other = second["id"].as_str().unwrap();
    let another = format!("/api/rooms/{other}/branches");
    let _service = plan(
        &host,
        room,
        vec![
            learn("expression", "午夜观星"),
            learn("memory", SOURCE),
            json!({"choice":"silence","meaning":{"privacy":"hold"}}),
            learn("memory", "月球仪"),
        ],
    );
    host.send(room, "deployer", "我的口头禅是午夜观星", None);
    let owner = host.cookie.clone();
    let token = admin(dir.path(), "add", "observer");
    host.cookie = host.login(&token);
    host.send(room, "observation", "我会把青铜星盘带到集合点", None);
    host.send(room, "confidential", "我的口头禅是赤玉，请保密", None);
    host.send(other, "observation", "我会把远处的月球仪带来", None);
    let available = accepted(host.get(&path));
    assert!(!available.to_string().contains("赤玉"));
    assert!(!available.to_string().contains("午夜观星"));
    assert!(!available.to_string().contains("月球仪"));
    let id = &source(&available, "memory")["id"];
    let spec = json!({"name":NAME,"items":[id]});
    assert!(
        host.post(&format!("{another}/preview"), spec.clone())
            .status()
            .is_client_error()
    );
    let mut request = prepare(&host, &path, spec["items"].clone());
    let child = accepted(host.post(&path, request.clone()));
    let life = child["branch"]["life"].as_str().unwrap();
    let item = format!("{path}/{life}");
    assert!(
        host.get(&format!("{another}/{life}"))
            .status()
            .is_client_error()
    );
    let prior = host.cookie.clone();
    host.cookie = owner;
    assert!(json!(host.catalog(room)).to_string().contains(SOURCE));
    assert!(!accepted(host.get(&path)).to_string().contains(SOURCE));
    // Another account's private branch name must not be discoverable through name collisions.
    prepare(&host, &path, json!([]));
    assert!(
        host.post(&format!("{path}/preview"), spec.clone())
            .status()
            .is_client_error()
    );
    assert!(host.get(&item).status().is_client_error());
    assert!(
        host.post(
            &format!("{item}/messages"),
            json!({"id":"one","text":"hello"})
        )
        .status()
        .is_client_error()
    );
    request["name"] = json!("altered");
    assert!(host.post(&path, request).status().is_client_error());
    admin(dir.path(), "revoke", "observer");
    host.cookie = prior;
    assert_eq!(host.get(&item).status(), 401);
    host.cookie = host.login(&admin(dir.path(), "add", "observer"));
    let recreated = accepted(host.get(&path));
    assert_eq!(recreated["branches"], json!([]));
    assert_eq!(recreated["sources"], json!([]));
    assert!(host.get(&item).status().is_client_error());
    // Reusing the same user-supplied message ID cannot claim somebody else's observation.
    let _ = host.post(
        &format!("/api/rooms/{room}/messages"),
        json!({"id":"observation","text":"我会把青铜星盘带到集合点"}),
    );
    assert_eq!(accepted(host.get(&path))["sources"], json!([]));
    assert!(
        host.post(&format!("{path}/preview"), spec)
            .status()
            .is_client_error()
    );
}

#[test]
fn disabled_recommendations_and_withdrawn_consent_affect_child_chat_differently() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/branches");
    let policy = format!("/api/rooms/{room}/learning-settings");
    let configure = |enabled| {
        let current = accepted(host.get(&policy));
        let mut settings = current["settings"].clone();
        settings["expression"]["use"] = json!(enabled);
        accepted(host.post(
            &policy,
            json!({"version":current["version"],"settings":settings}),
        ));
    };
    let service = plan(
        &host,
        room,
        vec![
            learn("expression", "北岸听风"),
            json!({"choice":"silence","meaning":{"privacy":"hold_previous"}}),
        ],
    );
    host.send(room, "expression", "我的口头禅是北岸听风", None);
    let list = accepted(host.get(&path));
    let id = &source(&list, "expression")["id"];
    let commit = prepare(&host, &path, json!([id]));
    let child = accepted(host.post(&path, commit));
    let item = format!("{path}/{}", child["branch"]["life"].as_str().unwrap());
    let inherited = |turn| {
        let view = submit(&host, &item, turn, "你的口头禅是什么？");
        assert!(
            view["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["from_subject"] == false)
        );
        assert_eq!(view["catalog"], json!([]));
        view["inherited"].to_string().contains("北岸听风")
    };
    assert!(inherited("before"));
    configure(false);
    assert!(inherited("paused"));
    assert_eq!(accepted(host.get(&item))["inherited"], child["inherited"]);
    assert_eq!(accepted(host.get(&path))["sources"], json!([]));
    assert_eq!(
        host.post(
            &format!("{path}/preview"),
            json!({"name":"Other","items":[id]})
        )
        .status(),
        403
    );
    configure(true);
    assert!(inherited("resumed"));
    assert_eq!(source(&accepted(host.get(&path)), "expression")["id"], *id);
    host.send(room, "hold", "请保密", None);
    let after = accepted(host.get(&item));
    assert_eq!(after["branch"]["removed"], 1);
    assert!(!after.to_string().contains("北岸听风"));
    assert!(!inherited("withdrawn"));
    assert_eq!(service.count(), 2);
}

#[test]
fn receipts_require_the_original_login_selection_and_current_parent_revision() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/branches");
    let _service = plan(&host, room, vec![learn("expression", "一起看星")]);
    host.send(room, "source", "我的口头禅是一起看星", None);
    let available = accepted(host.get(&path));
    let items = json!([source(&available, "expression")["id"]]);
    let earlier = prepare(&host, &path, items.clone());
    for (field, wrong) in [
        ("receipt", json!("unissued")),
        ("name", json!("Different child")),
        ("items", json!([])),
    ] {
        let mut changed = earlier.clone();
        changed[field] = wrong;
        assert_eq!(host.post(&path, changed).status(), 409);
    }
    let cookie = host.cookie.clone();
    host.cookie = host.login(ADMIN);
    assert_eq!(host.post(&path, earlier.clone()).status(), 409);
    host.cookie = cookie;
    host.send(room, "updates", "你好", None);
    assert_eq!(host.post(&path, earlier).status(), 409);
    assert_eq!(accepted(host.get(&path))["branches"], json!([]));

    // Two OS processes share the same installation. Both see a single immutable fork.
    let mut second = Host::start(dir.path());
    second.cookie = host.cookie.clone();
    let commit = prepare(&host, &path, items);
    let [a, b] = std::thread::scope(|scope| {
        let first = scope.spawn(|| accepted(host.post(&path, commit.clone())));
        let other = scope.spawn(|| accepted(second.post(&path, commit.clone())));
        [first.join().unwrap(), other.join().unwrap()]
    });
    assert_eq!(a, b);
    assert_eq!(accepted(host.get(&path))["branches"], json!([a["branch"]]));
    let child = format!("{path}/{}", a["branch"]["life"].as_str().unwrap());
    let [one, two] = std::thread::scope(|scope| {
        let first = scope.spawn(|| submit(&host, &child, "one", "你好"));
        let other = scope.spawn(|| submit(&second, &child, "one", "你好"));
        [first.join().unwrap(), other.join().unwrap()]
    });
    assert_eq!(one, two);
    assert_eq!(one["branch"]["turns"], 1);
    assert_eq!(one["messages"].as_array().unwrap().len(), 1);
    assert_eq!(one["messages"][0]["from_subject"], false);
}

#[test]
fn bridge_csrf_and_research_requests_cannot_create_or_mutate_a_local_child() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let base = format!("/api/rooms/{room}");
    let path = format!("{base}/branches");
    let bridge = accepted(host.post(
        "/api/rooms",
        json!({"platform":"bridge","conversation":"linked"}),
    ));
    let foreign = format!("/api/rooms/{}/branches", bridge["id"].as_str().unwrap());
    assert_eq!(host.get(&foreign).status(), 403);
    let _service = plan(&host, room, vec![learn("expression", "到点收星")]);
    host.send(room, "catalog", "我的口头禅是到点收星", None);
    let body = json!({"name":"Other hour","items":[]});
    assert_eq!(
        host.post(&format!("{foreign}/preview"), body.clone())
            .status(),
        403
    );
    let submit = prepare(&host, &path, json!([]));
    let view = accepted(host.post(&path, submit));
    let item = format!("{path}/{}", view["branch"]["life"].as_str().unwrap());
    for endpoint in [path.clone(), item.clone(), format!("{item}/media/unknown")] {
        let url = format!("{}{endpoint}", host.url);
        assert_eq!(host.client.get(&url).send().unwrap().status(), 401);
        assert_eq!(
            host.client
                .get(&url)
                .bearer_auth(BRIDGE)
                .send()
                .unwrap()
                .status(),
            401
        );
    }
    for endpoint in [
        path.clone(),
        format!("{path}/preview"),
        format!("{item}/messages"),
    ] {
        let url = format!("{}{endpoint}", host.url);
        assert_eq!(
            host.client
                .post(&url)
                .bearer_auth(BRIDGE)
                .header("x-aionema-request", "console")
                .json(&body)
                .send()
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            host.client
                .post(&url)
                .header("cookie", &host.cookie)
                .json(&body)
                .send()
                .unwrap()
                .status(),
            403
        );
        assert_eq!(
            host.client
                .post(&url)
                .header("cookie", &host.cookie)
                .header("x-aionema-request", "console")
                .header("origin", "https://other.invalid")
                .json(&body)
                .send()
                .unwrap()
                .status(),
            403
        );
    }
    let turn = json!({"id":"one","text":"hello"});
    let send = format!("{item}/messages");
    for key in ["attachment", "provider", "operator", "gateway_token"] {
        let mut attempt = turn.clone();
        attempt[key] = json!("unsupported");
        assert_eq!(host.post(&send, attempt).status(), 422);
    }
    assert_eq!(
        host.post(
            &format!("{base}/research/start"),
            json!({"experiment":"independent-child"})
        )
        .status(),
        200
    );
    assert_eq!(host.post(&format!("{path}/preview"), body).status(), 409);
    assert_eq!(host.post(&send, turn.clone()).status(), 409);
    assert_eq!(
        host.post(&format!("{base}/research/close"), json!({}))
            .status(),
        204
    );
    assert_eq!(accepted(host.get(&item)), view);
    assert_eq!(
        host.post("/api/lifecycle", json!({"active":false}))
            .status(),
        200
    );
    assert_eq!(host.post(&send, turn).status(), 409);
    assert_eq!(
        host.post("/api/lifecycle", json!({"active":true})).status(),
        200
    );
    assert_eq!(accepted(host.get(&item)), view);
}

#[test]
fn logout_after_http_authorization_fences_an_inflight_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start(dir.path());
    let info = host.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/branches");
    let commit = prepare(&host, &path, json!([]));
    let body = serde_json::to_vec(&commit).unwrap();
    let address = host.url.strip_prefix("http://").unwrap();
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    // Hyper sends Continue as the authenticated handler begins to read the JSON body.
    write!(stream,"POST {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nExpect: 100-continue\r\nCookie: {}\r\nX-Aionema-Request: console\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",host.cookie,body.len()).unwrap();
    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 100 "), "{status}");
    loop {
        let mut header = String::new();
        assert!(reader.read_line(&mut header).unwrap() > 0);
        if header == "\r\n" {
            break;
        }
    }
    assert_eq!(host.post("/api/logout", json!({})).status(), 204);
    reader.get_mut().write_all(&body).unwrap();
    status.clear();
    reader.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 401 "), "{status}");
    host.cookie = host.login(ADMIN);
    assert_eq!(host.post(&path, commit).status(), 409);
    assert_eq!(accepted(host.get(&path))["branches"], json!([]));
}

#[test]
fn reviewer_session_survives_restart_but_authorship_stays_local_to_the_original_account() {
    let dir = tempfile::tempdir().unwrap();
    let original = Host::start(dir.path());
    let before = original.info();
    let room = before["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/branches");
    let _service = plan(
        &original,
        room,
        vec![
            learn("memory", "星图"),
            learn("expression", "雨后见星"),
            learn("expression", "北岸听风"),
        ],
    );
    original.send(room, "deployer-note", "我会把星图带到集合点", None);
    let rows = original.catalog(room);
    assert!(!rows.is_empty());
    let owner_sources = accepted(original.get(&path));
    assert_eq!(owner_sources["sources"].as_array().unwrap().len(), 1);
    let reviewer = admin(dir.path(), "add", "reviewer");
    let login = original.login(&reviewer);
    drop(original);
    let mut host = Host::start(dir.path());
    assert_eq!(
        accepted(host.get(&path))["sources"],
        owner_sources["sources"]
    );
    host.cookie = login;
    let state = host.info();
    assert_eq!(state["operator"], json!({"name":"reviewer","owner":false}));
    assert_eq!(state["life"], before["life"]);
    assert_eq!(host.catalog(room), rows);
    assert_eq!(accepted(host.get(&path))["sources"], json!([]));
    host.send(room, "evidence", "我的口头禅是雨后见星", None);
    let items = accepted(host.get(&path));
    assert_eq!(items["sources"].as_array().unwrap().len(), 1);
    assert_ne!(items["sources"][0]["id"], owner_sources["sources"][0]["id"]);
    host.cookie =
        Host::auth_cookie(host.sign_in(json!({"name":"reviewer","password":WEB_PASSWORD})));
    assert_eq!(accepted(host.get(&path)), items);
    let selected = prepare(&host, &path, json!([items["sources"][0]["id"]]));
    let branch = accepted(host.post(&path, selected));
    let child = format!("{path}/{}", branch["branch"]["life"].as_str().unwrap());
    submit(&host, &child, "private-child", "我的口头禅是晴夜天狼");
    let bytes = host
        .get("/api/life-archive/export")
        .error_for_status()
        .unwrap()
        .bytes()
        .unwrap();
    let restored = dir.path().join("restored");
    aionema_migration::lifebundle::restore_bytes(&bytes, &restored).unwrap();
    let mut destination = Host::start(&restored);
    destination.cookie = destination.login(&admin(&restored, "add", "reviewer"));
    assert_eq!(host.catalog(room), destination.catalog(room));
    let available = accepted(destination.get(&path));
    assert_eq!(available["sources"], json!([]));
    assert_eq!(available["branches"], json!([]));
    assert_eq!(destination.get(&child).status(), 403);
    assert_eq!(
        destination
            .post(
                &format!("{path}/preview"),
                json!({"name":NAME,"items":[items["sources"][0]["id"]]})
            )
            .status(),
        403
    );

    // A branch created after recovery is local state even if the parent's revision is unchanged.
    let fork = prepare(&destination, &path, json!([]));
    let local = accepted(destination.post(&path, fork));
    let local_path = format!("{path}/{}", local["branch"]["life"].as_str().unwrap());
    let local = submit(&destination, &local_path, "new", "我的口头禅是海边看月");
    host.send(room, "successor", "我的口头禅是北岸听风", None);
    let newer = host
        .get("/api/life-archive/export")
        .error_for_status()
        .unwrap()
        .bytes()
        .unwrap();
    let result = accepted(
        destination
            .client
            .post(format!("{}/api/life-archive/restore", destination.url))
            .header("cookie", &destination.cookie)
            .header("x-aionema-request", "console")
            .header("content-type", "application/octet-stream")
            .body(newer)
            .send()
            .unwrap(),
    );
    assert_eq!(result["disposition"], "preserved");
    assert_eq!(accepted(destination.get(&local_path)), local);
    assert!(
        !json!(destination.catalog(room))
            .to_string()
            .contains("北岸听风")
    );
}
