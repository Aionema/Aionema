//! Public first-party packages shipped inside the binary. No external index.
use super::*;
use crate::sources::accepted;

#[test]
fn listed_packages_are_discoverable_offline_and_do_not_replace_local_packages() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let catalog = accepted(host.get("/api/plugins?source=registry"));
    assert_eq!(catalog["registry"]["bundled"], true);
    assert!(catalog["registry"]["refreshed_at"].is_null());
    assert!(catalog["total"].as_u64().unwrap() >= 7);
    let list = |src| accepted(host.get(&format!("/api/plugins?source={src}&q=demo.sparkline")));
    let package = native_example("sparkline");
    assert_eq!(host.post("/api/plugins/import", package).status(), 204);
    let from = |src| list(src)["items"][0].clone();
    assert_eq!(list("aionema")["total"], 2);
    let local = from("local");
    let registered = from("registry");
    assert_eq!(local["channel"], "local");
    assert_eq!(registered["channel"], "registry");
    assert_ne!(local["key"], registered["key"]);
    assert_eq!(registered["publication"]["publisher"], "Aionema");
    assert_eq!(registered["publication"]["bundled"], true);
    assert_eq!(
        registered["publication"]["sha256"].as_str().unwrap().len(),
        64
    );
    assert!(registered.get("code").is_none());
    assert!(registered["runtime"].get("source").is_none());
    assert_eq!(
        host.post(MANAGE, action(&registered, "install")).status(),
        204
    );
    assert_eq!(host.post(MANAGE, action(&local, "install")).status(), 400);
    assert_eq!(from("registry")["enabled"], false);
    if catalog["python"] == true {
        assert_eq!(
            host.post(MANAGE, action(&from("registry"), "enable"))
                .status(),
            204
        );
        let room = host.info()["rooms"][0]["id"].as_str().unwrap().to_string();
        let reply = host.send(&room, "listed", "/sparkline 1 4 5", None);
        assert_eq!(reply["decision"]["reply"], "1 → 5");
        assert_eq!(
            reply["messages"].as_array().unwrap().last().unwrap()["media"]["mime"],
            "image/png"
        );
        assert_eq!(
            host.post(MANAGE, action(&from("registry"), "disable"))
                .status(),
            204
        );
    }
    assert_eq!(
        host.post(MANAGE, action(&from("registry"), "remove"))
            .status(),
        204
    );
    assert_eq!(from("registry")["installed"], false);
    assert_eq!(host.post(MANAGE, action(&local, "install")).status(), 204);
    assert_eq!(from("local")["installed"], true);
}

#[test]
fn update_review_compares_the_verified_package_and_binds_confirmation_to_the_current_login() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start(dir.path());
    let item =
        |h: &Host| accepted(h.get("/api/plugins?source=local&q=demo.compass"))["items"][0].clone();
    let mut sample = native_example("compass");
    sample["manifest"]["settings"] =
        json!([{"key":"units","kind":"text","label":"Unit","default":"km"}]);
    let import =
        |h: &Host, p: &Value| assert_eq!(h.post("/api/plugins/import", p.clone()).status(), 204);
    import(&host, &sample);
    assert_eq!(
        host.post(MANAGE, action(&item(&host), "install")).status(),
        204
    );
    let mut set = action(&item(&host), "configure");
    set["config"] = json!({"units":"session-only-value"});
    assert_eq!(host.post(MANAGE, set.clone()).status(), 204);

    sample["manifest"]["version"] = json!("0.2.0-alpha.1");
    sample["manifest"]["dependencies"][0]["version_spec"] = json!("==2.0");
    sample["manifest"]["settings"][0]["default"] = json!("mi");
    sample["manifest"]["components"][0]["description"] = json!("Calculate the direction");
    sample["manifest"]["capabilities"] = json!(["storage", "message.get_recent"]);
    let code = sample["code"].as_str().unwrap();
    sample["code"] = json!(format!("{code}\n# synthetic change for review\n"));
    import(&host, &sample);
    let pending = item(&host);
    assert_eq!(host.post(MANAGE, action(&pending, "update")).status(), 409);
    let report = review(&host, &pending);
    assert_eq!(report["expires_in_seconds"], 900);
    let delta = &report["changes"];
    assert_eq!(
        delta["permissions"]["added"],
        json!(["message.get_recent", "storage"])
    );
    assert_eq!(delta["permissions"]["removed"], json!(["reply"]));
    assert_eq!(delta["settings"]["changed"][0]["before"]["default"], "km");
    assert_eq!(delta["settings"]["changed"][0]["after"]["default"], "mi");
    assert_eq!(
        delta["components"]["changed"][0]["after"]["name"],
        "compass"
    );
    assert_eq!(
        delta["dependencies"]["changed"][0]["after"]["version_spec"],
        "==2.0"
    );
    assert_eq!(delta["files"]["changed"][0]["before"]["name"], "plugin.py");
    assert_ne!(report["from"]["sha256"], report["to"]["sha256"]);
    for private in [
        "session-only-value",
        "synthetic change for review",
        "\"code\":",
        "\"source\":",
    ] {
        assert!(!report.to_string().contains(private));
    }
    assert_eq!(pending, item(&host));
    let mut update = action(&pending, "update");
    update["review_id"] = report["review_id"].clone();
    let original = host.cookie.clone();
    host.cookie = host.login(ADMIN);
    assert_eq!(host.post(MANAGE, update.clone()).status(), 409);
    host.cookie = original;
    set["version_token"] = pending["version_token"].clone();
    assert_eq!(host.post(MANAGE, set).status(), 204);
    assert_eq!(host.post(MANAGE, update).status(), 409);
    assert_eq!(item(&host)["config"]["units"], "session-only-value");
    let ready = reviewed_update(&host, &item(&host));
    assert_eq!(host.post(MANAGE, ready.clone()).status(), 204);
    assert_eq!(host.post(MANAGE, ready).status(), 409);
    let installed = item(&host);
    assert_eq!(installed["config"]["units"], "mi");
    assert_eq!(installed["enabled"], false);
    assert_eq!(installed["installed_version"], "0.2.0-alpha.1");
    assert_eq!(requests(dir.path()), 0);
}
