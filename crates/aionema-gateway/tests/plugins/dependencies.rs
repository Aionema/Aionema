//! Offline, first-party wheels in a disposable host. No package index is contacted.
use super::*;

const COMPASS: &str = "demo.compass";
const OTHER: &str = "demo.second-compass";

fn package(id: &str, spec: &str) -> Value {
    let mut sample = native_example("compass");
    sample["manifest"]["id"] = json!(id);
    sample["manifest"]["dependencies"][0]["version_spec"] = json!(spec);
    sample
}

fn shown(h: &Host, id: &str) -> Value {
    let list = h
        .get(&format!("/api/plugins?q={id}"))
        .json::<Value>()
        .unwrap();
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap()
        .clone()
}

fn setup(item: &Value) -> Value {
    let mut cmd = action(item, "prepare");
    cmd["dependency_source"] = json!("local");
    cmd
}

fn manage(h: &Host, id: &str, op: &str) -> Value {
    let item = shown(h, id);
    let response = h.post(
        MANAGE,
        if op == "prepare" {
            setup(&item)
        } else if op == "update" {
            reviewed_update(h, &item)
        } else if op == "rollback" {
            reviewed_rollback(h, &item)
        } else {
            action(&item, op)
        },
    );
    let status = response.status();
    assert_eq!(status, 204, "{op}: {}", response.text().unwrap());
    shown(h, id)
}

fn python() -> Option<&'static str> {
    let program = if cfg!(windows) { "python" } else { "python3" };
    Command::new(program)
        .args([
            "-I",
            "-B",
            "-c",
            "import pip; assert tuple(map(int,pip.__version__.split('.')[:2])) >= (22,2)",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| program)
}

#[test]
fn independent_wheels_recheck_the_release_and_survive_restart_and_rollback() {
    let Some(python) = python() else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("life");
    let wheels = temp.path().join("wheels");
    assert!(
        Command::new(python)
            .args([
                "-I",
                "-B",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/plugins/fixtures/build_wheels.py"
                )
            ])
            .arg(&wheels)
            .status()
            .unwrap()
            .success()
    );
    let start = || {
        Host::with_env(
            &data,
            &[(
                "AIONEMA_PLUGIN_WHEELHOUSE",
                wheels.to_string_lossy().to_string(),
            )],
        )
    };
    let h = start();
    let room = h.info()["rooms"][0]["id"].as_str().unwrap().to_owned();
    for (id, spec, version) in [(COMPASS, ">=1.0,<2", "1.0"), (OTHER, "~=2.0", "2.0")] {
        assert_eq!(
            h.post("/api/plugins/import", package(id, spec)).status(),
            204
        );
        let installed = manage(&h, id, "install");
        assert_eq!(installed["dependency_source"], "local");
        assert!(installed["environment"].is_null());
        assert_eq!(h.post(MANAGE, action(&installed, "enable")).status(), 400);
        let old = setup(&installed);
        let mut no = old.clone();
        no["confirm"] = json!(false);
        assert_eq!(h.post(MANAGE, no).status(), 403);
        let mut wrong = old.clone();
        wrong["dependency_source"] = json!("pypi");
        assert_eq!(h.post(MANAGE, wrong).status(), 403);
        let ready = manage(&h, id, "prepare");
        assert_eq!(ready["enabled"], false);
        assert_eq!(
            ready["environment"]["packages"].as_array().unwrap().len(),
            2
        );
        assert_eq!(
            ready["environment"]["packages"][1]["name"],
            "aionema-example-sector"
        );
        assert_eq!(ready["environment"]["packages"][0]["version"], version);
        assert_eq!(
            ready["environment"]["packages"][0]["sha256"]
                .as_str()
                .unwrap()
                .len(),
            64
        );
        assert!(!ready.to_string().contains(&wheels.display().to_string()));
        assert_eq!(h.post(MANAGE, old).status(), 409);
        let enabled = manage(&h, id, "enable");
        assert!(h.post(MANAGE, setup(&enabled)).status().is_client_error());
    }
    drop(h);
    let h = start();
    let read = |id: &str, receipt: &str| {
        h.send(&room, receipt, &format!("/{id}:compass 45"), None)["decision"]["reply"].clone()
    };
    assert_eq!(read(COMPASS, "one"), "NE");
    assert_eq!(read(OTHER, "two"), "Northeast");
    let mut next = package(COMPASS, "==2.0");
    next["manifest"]["version"] = json!("0.2.0-alpha.1");
    assert_eq!(h.post("/api/plugins/import", next).status(), 204);
    let changed = manage(&h, COMPASS, "update");
    assert_eq!(changed["enabled"], false);
    assert!(changed["environment"].is_null());
    manage(&h, COMPASS, "prepare");
    manage(&h, COMPASS, "enable");
    assert_eq!(read(COMPASS, "new-version"), "Northeast");
    let back = manage(&h, COMPASS, "rollback");
    assert_eq!(back["environment"]["packages"][0]["version"], "1.0");
    manage(&h, COMPASS, "enable");
    assert_eq!(read(COMPASS, "old-version"), "NE");
    manage(&h, OTHER, "remove");
    let ready = manage(&h, COMPASS, "disable");
    let hidden = temp.path().join("unavailable");
    std::fs::rename(&wheels, &hidden).unwrap();
    assert_eq!(h.post(MANAGE, setup(&ready)).status(), 400);
    assert_eq!(shown(&h, COMPASS)["environment"], ready["environment"]);
    std::fs::rename(&hidden, &wheels).unwrap();
    manage(&h, COMPASS, "enable");
    assert_eq!(read(COMPASS, "after-failed-rebuild"), "NE");
    let root = data.join("plugin-environments");
    let mut dirs = root.read_dir().unwrap();
    let site = dirs.next().unwrap().unwrap().path().join("site");
    assert!(dirs.next().is_none());
    std::fs::write(site.join("unexpected.txt"), "synthetic extra").unwrap();
    let enabled = shown(&h, COMPASS);
    let invoke = json!({"key":enabled["key"],"version_token":enabled["version_token"],"kind":"command","name":"compass","text":"45"});
    assert_eq!(h.post(INVOKE, invoke).status(), 400);
    assert_eq!(h.post(MANAGE, action(&enabled, "reload")).status(), 400);
    let history = diagnostics(&h, &enabled);
    assert_eq!(history["entries"][0]["kind"], "reload");
    assert_eq!(history["entries"][0]["status"], "environment");
    assert_eq!(history["health"]["last_preview"]["status"], "environment");
    assert_eq!(history["health"]["failures"], 0);
    assert!(!history.to_string().contains("unexpected.txt"));
    manage(&h, COMPASS, "disable");
    manage(&h, COMPASS, "prepare");
    manage(&h, COMPASS, "enable");
    assert_eq!(read(COMPASS, "repaired"), "NE");
    manage(&h, COMPASS, "remove");
    assert_eq!(root.read_dir().unwrap().count(), 0);
    assert_eq!(wheels.read_dir().unwrap().count(), 3);
}

#[test]
fn imports_reject_duplicate_and_unstructured_python_requirements() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    for spec in [
        "-r file",
        ">=1 --extra-index-url",
        " @ file:///tmp",
        "1.0",
        "<",
        "==1\n--help",
    ] {
        assert_eq!(
            h.post("/api/plugins/import", package(COMPASS, spec))
                .status(),
            400
        );
    }
    let mut duplicate = package(COMPASS, "==1.0");
    duplicate["manifest"]["dependencies"]
        .as_array_mut()
        .unwrap()
        .push(json!({
        "name":"Aionema_EXAMPLE.Bearing","type":"python_package","version_spec":"==2.0"}));
    assert_eq!(h.post("/api/plugins/import", duplicate).status(), 400);
}
