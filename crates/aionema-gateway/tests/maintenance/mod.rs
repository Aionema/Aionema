//! Exercise the live editor through the same login and routes as the console.
use super::*;
fn planner(h: &Host, room: &str) -> bindings::Endpoint {
    let model = bindings::Endpoint::scripted(
        "maintenance",
        vec![],
        vec![
            json!({"choice":"silence","learn":[{"kind":"jargon","label":"Skyglass",
            "quote":"Skyglass means violet tide.","detail":"Skyglass means violet tide."}]}),
            json!({"choice":"reply","text":"silver light"}),
        ],
    );
    model.install(h, "maintenance");
    bindings::activate_initial(h, room, "maintenance");
    model
}

#[test]
fn maintenance_saves_immediately_without_a_branch_or_pausing_chat() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let service = planner(&h, room);
    let base = format!("/api/rooms/{room}/research");
    let start = format!("{base}/start");
    let session = h
        .post(&start, json!({}))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(session["session"]["mode"], "maintenance");
    let token = session["session"]["branch"].as_str().unwrap();
    assert_eq!(
        h.post(
            &start,
            json!({"mode":"experiment","experiment":"collision"})
        )
        .status(),
        409
    );
    h.send(room, "source", "Skyglass means violet tide.", None);
    let list = h
        .get(&format!("{base}/catalog"))
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    let old = &list["items"][0];
    let id = old["id"].as_str().unwrap();
    let update = |cookie: &str, token: &str| {
        h.client
            .patch(format!("{}{base}/catalog/{id}", h.url))
            .header("cookie", cookie)
            .header("x-aionema-request", "console")
            .header("x-aionema-branch", token)
            .json(
                &json!({"expected_version":old["version"],"label":old["label"],
            "detail":"silver light","reason":"verified correction"}),
            )
            .send()
            .unwrap()
    };
    assert_eq!(update(&h.login(ADMIN), token).status(), 409);
    assert_eq!(update(&h.cookie, "maintenance/expired").status(), 409);
    let value = update(&h.cookie, token)
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(value["item"]["detail"], "silver light");
    assert_eq!(value["item"]["usage_count"], 1);
    assert!(value["item"]["interpretation"].is_null());
    assert_eq!(h.catalog(room)[0], value["item"]);
    assert_eq!(update(&h.cookie, token).status(), 409);
    assert_eq!(
        h.post(&format!("{base}/repair/{id}/preview"), json!({}))
            .status(),
        409
    );
    let after = h.send(room, "after", "What does Skyglass mean?", None);
    assert!(
        after["decision"]["reply"]
            .as_str()
            .is_some_and(|s| s.contains("silver light")),
        "{after}"
    );
    assert!(
        service.last_chat_context()["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == id && v["detail"] == "silver light")
    );
    let db = rusqlite::Connection::open(aionema_gateway::life_path(dir.path())).unwrap();
    let counts=db.query_row("SELECT (SELECT count(*) FROM research_branches),(SELECT count(*) FROM research_sessions),(SELECT count(*) FROM maintenance_sessions)",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?))).unwrap();
    assert_eq!(counts, (0, 0, 1));
    drop(db);
    assert_eq!(h.post(&format!("{base}/close"), json!({})).status(), 204);
    assert_eq!(update(&h.cookie, token).status(), 409);
    drop(h);
    let h = Host::start(dir.path());
    assert!(
        h.catalog(room)
            .iter()
            .any(|item| item["id"] == id && item["detail"] == "silver light")
    );
}

#[test]
fn memory_workspace_scopes_versions_graph_rebuild_and_owner_erasure() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
    let service = planner(&h, room);
    let root = format!("/api/rooms/{room}");
    let base = format!("{root}/long-term");
    let list = |query: &str| {
        h.get(&format!("{base}{query}"))
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()
    };
    h.send(room, "swan", "Skyglass means violet tide.", None);
    assert_eq!(service.count(), 1);
    let initial = list("?q=violet&history=false&limit=30");
    assert_eq!(initial["room"], room);
    assert_eq!(initial["life"], info["life"]);
    let doc = initial["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["origin"]["type"] == "catalog")
        .unwrap();
    let key = &doc["record"]["key"];
    let event = &doc["record"]["evidence"][0]["event"];
    let graph = list(&format!(
        "/graph?id={}&version={}",
        key["id"].as_str().unwrap(),
        key["version"]
    ));
    assert!(!graph["nodes"].as_array().unwrap().is_empty());
    assert!(
        graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["record"]["record"]["key"] == *key)
    );
    let rebuild = format!("{base}/rebuild");
    assert_eq!(
        h.post(
            &rebuild,
            json!({"life":info["life"],"revision":initial["revision"]})
        )
        .status(),
        204
    );
    let erase = |token: &str, who: &str, revision: &Value, name: &Value| {
        h.client.post(format!("{}{base}/erase",h.url))
        .header("cookie",who).header("x-aionema-request","console").header("x-aionema-branch",token)
        .json(&json!({"life":info["life"],"revision":revision,"id":key["id"],"version":key["version"],
                      "event":event,"confirm_name":name,"reason":"synthetic cleanup"})).send().unwrap().status()
    };
    assert!(
        !erase(
            "maintenance/nonexistent",
            &h.cookie,
            &initial["revision"],
            &info["name"]
        )
        .is_success()
    );
    let opened = h
        .post(
            &format!("{root}/research/start"),
            json!({"mode":"maintenance"}),
        )
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .unwrap();
    let session = opened["session"]["branch"].as_str().unwrap();
    let current = list("?kind=timeline");
    assert!(
        !erase(
            session,
            &h.login(ADMIN),
            &current["revision"],
            &info["name"]
        )
        .is_success()
    );
    assert!(!erase(session, &h.cookie, &current["revision"], &json!("wrong")).is_success());
    assert!(!erase(session, &h.cookie, &json!(0), &info["name"]).is_success());
    assert_eq!(
        erase(session, &h.cookie, &current["revision"], &info["name"]),
        204
    );
    assert_eq!(list("?q=violet&history=true")["total"], 0);
    assert_eq!(list("/graph?q=violet")["edges"], json!([]));
}
