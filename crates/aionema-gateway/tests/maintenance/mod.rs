//! Exercise the live editor through the same login and routes as the console.
use super::*;

#[test]
fn maintenance_saves_immediately_without_a_branch_or_pausing_chat() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let info = h.info();
    let room = info["rooms"][0]["id"].as_str().unwrap();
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
