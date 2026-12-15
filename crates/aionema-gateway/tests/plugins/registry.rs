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
