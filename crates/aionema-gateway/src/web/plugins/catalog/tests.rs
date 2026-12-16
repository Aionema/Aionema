use super::*;
use serde_json::json;

const REPO: &str = "https://github.com/example/orbit";

fn release(v: &str) -> Value {
    json!({
        "version":v, "commit":"c".repeat(40), "yanked":false, "prerelease":false,
        "manifest":{"manifest_version":2, "id":"example.orbit", "version":v,
            "name":"轨道提醒", "author":{"name":"Orbit"}, "license":"MIT",
            "host_application":{"min_version":"1.4.4","max_version":"1.4.10"},
            "sdk":{"min_version":"2.21.0","max_version":"2.24.99"},
            "capabilities":["send.text"], "keywords":["提醒"]}
    })
}

fn fixture(versions: Vec<Value>, blocked: Value, archived: Value) -> Result<Snapshot, String> {
    assemble(
        &"a".repeat(40),
        serde_json::from_value(
            json!([{"id":"Orbit","repositoryUrl":REPO,"aliases":["old.orbit"]}]),
        )
        .unwrap(),
        serde_json::from_value(
            json!([{"id":"Orbit","manifest":{"name":"unreleased","version":"9.9.9"}}]),
        )
        .unwrap(),
        serde_json::from_value(json!({"schema_version":1,"plugins":[{
            "id":"old.orbit","manifest_id":"example.orbit","repositoryUrl":REPO,
            "mode":"releases","versions":versions
        }]}))
        .unwrap(),
        serde_json::from_value(archived).unwrap(),
        serde_json::from_value(blocked).unwrap(),
    )
}

#[test]
fn release_metadata_and_aliases_follow_the_newest_eligible_stable_version() {
    let mut withdrawn = release("1.11.0");
    withdrawn["yanked"] = json!(true);
    let mut preview = release("2.0.0");
    preview["prerelease"] = json!(true);
    let snapshot = fixture(
        vec![release("1.9.0"), release("1.12.0"), preview, withdrawn, release("1.10.0")],
        json!([{"id":"old.orbit","repositoryUrl":"https://github.com/example/former","version":"1.12.0"}]),
        json!([]),
    ).unwrap();
    let item = &snapshot.items[0];
    assert_eq!(item.id, "Orbit");
    assert_eq!(item.aliases, ["old.orbit", "example.orbit"]);
    assert_eq!(item.version, "1.10.0");
    assert_eq!(item.manifest["version"], item.version);
    assert_eq!(item.name, "轨道提醒");
    assert_eq!(item.tags, ["提醒", "send.text"]);
    assert_eq!(item.commit, "c".repeat(40));
    assert_eq!(item.status, "unverified");
}

#[test]
fn withdrawal_and_archive_have_no_installable_commit() {
    let blocked = fixture(
        vec![release("1.0.0")],
        json!([{"id":"renamed","repositoryUrl":REPO,"version":"1.0.0"}]),
        json!([]),
    )
    .unwrap();
    assert_eq!(blocked.items[0].status, "withdrawn");
    assert!(blocked.items[0].commit.is_empty());
    let archived = fixture(
        vec![release("1.0.0")],
        json!([]),
        json!([
            {"id":"Orbit","repositoryUrl":REPO},
            {"id":"retired","repositoryUrl":"https://github.com/example/retired",
             "detail_snapshot":{"id":"retired","manifest":{"name":"Old timer"}}}
        ]),
    )
    .unwrap();
    assert_eq!(archived.items.len(), 2);
    assert_eq!(archived.items[1].name, "Old timer");
    assert!(
        archived
            .items
            .iter()
            .all(|e| e.status == "withdrawn" && e.commit.is_empty())
    );
}

#[test]
fn no_release_or_invalid_release_cannot_borrow_the_branch_version() {
    let mut wrong_host = release("1.0.0");
    wrong_host["manifest"]["host_application"]["min_version"] = json!("1.4.12");
    let mut wrong_id = release("1.0.0");
    wrong_id["manifest"]["id"] = json!("other.orbit");
    let mut bad_commit = release("1.0.0");
    bad_commit["commit"] = json!("main");
    for versions in [vec![], vec![wrong_host], vec![wrong_id], vec![bad_commit]] {
        let snapshot = fixture(versions, json!([]), json!([])).unwrap();
        assert_eq!(snapshot.items[0].status, "incompatible");
        assert!(snapshot.items[0].commit.is_empty());
    }
}

#[test]
fn refresh_only_accepts_a_full_commit_and_public_github_repositories() {
    let sha = "a".repeat(40);
    assert_eq!(parse_head(format!("{sha}\n").as_bytes()).unwrap(), sha);
    assert_eq!(
        parse_head(json!({"sha":sha}).to_string().as_bytes()).unwrap(),
        sha
    );
    assert!(parse_head(b"main/other").is_err());
    for url in [
        "https://github.com/owner/../target",
        "https://user@github.com/user/repo",
        "https://github.com.evil.invalid/org/repo",
        "https://github.com/org/repo?token=bad",
    ] {
        assert!(repository(url).is_err());
    }
}

#[test]
fn the_compatibility_layer_distinguishes_python_packages_from_plugin_dependencies() {
    let mut entry = release("1.0.0");
    entry["manifest"]["dependencies"] =
        json!([{"type":"python_package","name":"example-bearing","version_spec":"~=1.1"}]);
    let eligible = |record| {
        let list = fixture(vec![record], json!([]), json!([])).unwrap();
        super::super::compat::eligible(&list.items[0])
    };
    assert!(eligible(entry.clone()));
    entry["manifest"]["dependencies"] =
        json!([{"type":"plugin","id":"example.other","version_spec":">=1.0"}]);
    assert!(!eligible(entry));
}

#[test]
fn the_catalog_resolves_a_matching_host_and_sdk_before_the_plugin_is_read() {
    let mut old = release("1.0.0");
    old["manifest"]["host_application"] = json!({"min_version":"1.3.0","max_version":"1.3.99"});
    old["manifest"]["sdk"] = json!({"min_version":"2.8.2","max_version":"2.20.99"});
    let mut wrong = release("2.0.0");
    wrong["manifest"]["sdk"] = json!({"min_version":"2.25.0","max_version":"2.25.99"});
    let snapshot = fixture(vec![old.clone(), wrong], json!([]), json!([])).unwrap();
    let item = &snapshot.items[0];
    assert_eq!(item.version, "1.0.0");
    assert!(super::super::compat::eligible(item));
    for field in ["sdk", "host_application"] {
        let mut malformed = old.clone();
        malformed["manifest"][field] = json!({"min_version":"1.3.0"});
        let rejected = fixture(vec![malformed], json!([]), json!([])).unwrap();
        assert_eq!(rejected.items[0].status, "incompatible");
        assert!(rejected.items[0].commit.is_empty());
    }
}

// This first-party fixture has no external files or real platform.
pub(in crate::web::plugins) const ORBIT: &str = r#"from maibot_sdk import Command, MaiBotPlugin, __version__
class Orbit(MaiBotPlugin):
    @Command("target", pattern=r"^/target$")
    async def reveal(self, stream_id):
        await self.ctx.send.text(__version__, stream_id)
def create_plugin():
    return Orbit()
"#;

fn orbit_release(v: &str, first: &str, last: &str) -> Value {
    let mut entry = release(v);
    entry["manifest"]["host_application"] = json!({"min_version":first,"max_version":last});
    entry["manifest"]["sdk"] = json!({"min_version":"2.8.2","max_version":"2.24.99"});
    entry
}

pub(in crate::web::plugins) fn orbit_catalog(updated: bool) -> Snapshot {
    let mut versions = vec![orbit_release("1.0.0", "1.3.0", "1.3.99")];
    if updated {
        let mut next = orbit_release("2.0.0", "1.4.0", "1.4.99");
        next["commit"] = json!("d".repeat(40));
        versions.push(next);
    }
    let mut board = fixture(versions, json!([]), json!([])).unwrap();
    if updated {
        board.revision = "b".repeat(40);
    }
    board
}

#[test]
fn same_synthetic_command_runs_with_the_profile_used_for_inspection() {
    use super::super::{compat, runner};
    let Some(python) = runner::detect() else {
        return;
    };
    for (first, last, sdk) in [("1.3.0", "1.3.99", "2.20.0"), ("1.4.0", "1.4.99", "2.24.0")] {
        let release = orbit_release("1.0.0", first, last);
        let snap = fixture(vec![release], json!([]), json!([])).unwrap();
        let item = &snap.items[0];
        let mut package = compat::inspect_release(item, &python, |name, _| {
            Ok(match name {
                "_manifest.json" => serde_json::to_vec(&item.manifest).unwrap(),
                "plugin.py" => ORBIT.as_bytes().to_vec(),
                _ => panic!("unexpected fixture file"),
            })
        })
        .unwrap();
        assert_eq!(package.upstream.as_ref().unwrap().contract.sdk, sdk);
        let invoke = |p: &super::super::package::Package| {
            runner::run(
                &python,
                None,
                p,
                &p.manifest.defaults(),
                &Default::default(),
                runner::Invocation {
                    services: None,
                    candidates: None,
                    kind: "command",
                    name: "target",
                    text: "",
                    arguments: None,
                    roles: &[],
                    group_id: None,
                    event: None,
                },
            )
        };
        let result = invoke(&package).unwrap();
        assert_eq!(result.text, sdk);
        package.upstream.as_mut().unwrap().contract.sdk = "2.99.0".into();
        assert!(invoke(&package).is_err());
    }
}

#[test]
fn one_rpc_invocation_can_read_history_then_ask_the_assigned_planner() {
    use super::super::{compat, runner};
    let Some(python) = runner::detect() else {
        return;
    };
    let code = r#"from maibot_sdk import Command, MaiBotPlugin, HookHandler
class Orbit(MaiBotPlugin):
    @Command("brief", pattern=r"^/brief$")
    async def brief(self, chat_id):
        rows = await self.ctx.message.get_recent(chat_id, limit=4)
        answer = await self.ctx.llm.generate(rows[0]["processed_plain_text"], max_tokens=50)
        return answer["response"]

    @HookHandler("send_service.before_send", name="filter")
    async def guard(self, message):
        return {"action": "abort"}

def create_plugin():
    return Orbit()
"#;
    let mut entry = release("1.0.0");
    entry["manifest"]["capabilities"] = json!(["send.text", "llm.generate", "message.get_recent"]);
    let snapshot = fixture(vec![entry], json!([]), json!([])).unwrap();
    let item = &snapshot.items[0];
    let package = compat::inspect_release(item, &python, |name, _| {
        Ok(match name {
            "_manifest.json" => serde_json::to_vec(&item.manifest).unwrap(),
            "plugin.py" => code.as_bytes().to_vec(),
            _ => panic!("unexpected module"),
        })
    })
    .unwrap();
    let mut calls = Vec::new();
    let mut dispatch = |req| match req {
        runner::Service::Recent(query) => {
            assert_eq!(query.limit, 4);
            calls.push("history");
            Ok(runner::ServiceResult::History(vec![
                super::super::commands::Message {
                    role: "user",
                    at_ms: 1000,
                    text: "Bridge at seven?".into(),
                },
            ]))
        }
        runner::Service::Generate(params) => {
            assert!(params.valid_for("sky"));
            calls.push("generate");
            Ok(runner::ServiceResult::Text(
                "A meeting was suggested.".into(),
            ))
        }
    };
    let config = package.manifest.defaults();
    let run = |kind, name, services| {
        runner::run(
            &python,
            None,
            &package,
            &config,
            &Default::default(),
            runner::Invocation {
                services,
                candidates: None,
                kind,
                name,
                text: "",
                arguments: None,
                roles: &[],
                group_id: None,
                event: None,
            },
        )
    };
    let outcome = run(
        "command",
        "brief",
        Some(runner::Services {
            model: Some("sky"),
            call: &mut dispatch,
        }),
    )
    .unwrap();
    assert_eq!(outcome.text, "A meeting was suggested.");
    assert!(run("before_send", "filter", None).unwrap().blocked);
    assert_eq!(calls, ["history", "generate"]);
}

fn branch_fixture(blocked: bool, withdrawn: bool) -> Snapshot {
    let mut row = release("1.0.0");
    row["yanked"] = json!(withdrawn);
    assemble(
        &"a".repeat(40),
        serde_json::from_value(json!([{"id":"Orbit","repositoryUrl":REPO,"aliases":["old.orbit"]}])).unwrap(),
        serde_json::from_value(json!([{"id":"Orbit","manifest":row["manifest"]}])).unwrap(),
        serde_json::from_value(json!({"schema_version":1,"plugins":[{
            "id":"old.orbit","manifest_id":"example.orbit","repositoryUrl":REPO,
            "mode":"branch","versions":if withdrawn{vec![row]}else{vec![]}
        }]})).unwrap(),
        vec![],
        if blocked {serde_json::from_value(json!([{"id":"example.orbit","repositoryUrl":"https://github.com/example/former","version":"1.0.0"}])).unwrap()}else{vec![]}
    ).unwrap()
}

#[test]
fn branch_preview_pins_are_per_life_and_never_grant_execution() {
    use super::super::{Host, catalog, compat, config, market};
    let dir = tempfile::tempdir().unwrap();
    let path = config::Settings::path(dir.path());
    config::Settings::open(&path).unwrap();
    let c = rusqlite::Connection::open(&path).unwrap();
    let host = Host::new(dir.path());
    let board = branch_fixture(false, false);
    market::refresh(&c, &board).unwrap();
    let search = |life: &str| {
        let q =
            serde_json::from_value(json!({"source":"maibot","status":"development","q":"Orbit"}))
                .unwrap();
        market::search(
            &c,
            life,
            q,
            true,
            &host.observers,
            host.environments.source(),
            &Default::default(),
        )
        .unwrap()["items"][0]
            .clone()
    };
    let act = |item: &Value, op: &str| -> market::Manage {
        serde_json::from_value(json!({"key":item["key"],"version_token":item["version_token"],"action":op,"confirm":true})).unwrap()
    };
    let item = search("first");
    assert_eq!(item["status"], "preview");
    assert_eq!(item["catalog_commit"], "");
    assert!(market::requested_release(&c, "first", &act(&item, "install")).is_err());
    assert!(market::pin(&c, "first", &act(&item, "pin"), "main").is_err());
    let pin = act(&item, "pin");
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    market::pin(&c, "first", &pin, &a).unwrap();
    assert!(market::pin(&c, "first", &pin, &b).is_err());
    assert_eq!(search("second")["status"], "preview");
    let pinned = search("first");
    assert_eq!(pinned["status"], "candidate");
    assert_eq!(pinned["installed"], false);
    assert_eq!(pinned["catalog_commit"], a);
    let install = act(&pinned, "install");
    let market::Fetch::Mai(exact) = market::requested_release(&c, "first", &install)
        .unwrap()
        .unwrap()
    else {
        panic!("expected a MaiBot request")
    };
    assert_eq!(exact.commit, a);
    let Some(python) = host.python() else { return };
    let code = r#"from maibot_sdk import Command, MaiBotPlugin
class Orbit(MaiBotPlugin):
    @Command("orbit", pattern=r"^/orbit$")
    async def reply(self):
        return "example"
def create_plugin():
    return Orbit()
"#;
    let read = |entry: &catalog::Entry, metadata: &Value| {
        compat::inspect_release(entry, python, |name, _| {
            Ok(match name {
                "_manifest.json" => serde_json::to_vec(metadata).unwrap(),
                "plugin.py" => code.as_bytes().to_vec(),
                _ => panic!("unexpected sample"),
            })
        })
    };
    let mut changed = exact.manifest.clone();
    changed["name"] = json!("Changed");
    assert!(read(&exact, &changed).is_err());
    let package = read(&exact, &exact.manifest).unwrap();
    market::manage(
        &c,
        "first",
        install,
        Some(package),
        &host,
        None,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(search("first")["enabled"], false);
    market::manage(
        &c,
        "first",
        act(&search("first"), "enable"),
        None,
        &host,
        None,
        &Default::default(),
    )
    .unwrap();
    market::pin(&c, "first", &act(&search("first"), "pin"), &b).unwrap();
    let proposed = search("first");
    assert_eq!(proposed["upstream_commit"], a);
    assert_eq!(proposed["catalog_commit"], b);
    assert_eq!(proposed["update"], true);
    assert_eq!(proposed["enabled"], true);
    let update = act(&proposed, "update");
    let market::Fetch::Mai(next) = market::requested_release(&c, "first", &update)
        .unwrap()
        .unwrap()
    else {
        panic!("expected a MaiBot request")
    };
    assert_eq!(next.commit, b);
    let new_package = read(&next, &next.manifest).unwrap();
    let (checked, review) =
        market::checked_change(&c, "first", &update, Some(new_package), &Default::default())
            .unwrap();
    assert_eq!(review["from"]["commit"], a);
    assert_eq!(review["to"]["commit"], b);
    assert_eq!(
        review["changes"]["permissions"],
        json!({"added":[],"removed":[]})
    );
    assert_eq!(search("first")["enabled"], true);
    market::manage(
        &c,
        "first",
        update,
        Some(checked),
        &host,
        None,
        &Default::default(),
    )
    .unwrap();
    let current = search("first");
    assert_eq!(current["enabled"], false);
    assert_eq!(current["upstream_commit"], b);
    assert_eq!(current["rollback_commit"], a);
    let restore = act(&current, "rollback");
    let (prior, review) =
        market::checked_change(&c, "first", &restore, None, &Default::default()).unwrap();
    assert_eq!(review["from"]["commit"], b);
    assert_eq!(review["to"]["commit"], a);
    market::manage(
        &c,
        "first",
        restore,
        Some(prior),
        &host,
        None,
        &Default::default(),
    )
    .unwrap();
    let current = search("first");
    assert_eq!(current["upstream_commit"], a);
    assert_eq!(current["enabled"], false);
    assert!(current["rollback_version"].is_null());
    market::manage(
        &c,
        "first",
        act(&current, "enable"),
        None,
        &host,
        None,
        &Default::default(),
    )
    .unwrap();
    market::refresh(&c, &branch_fixture(true, false)).unwrap();
    assert!(
        !market::installed(&c, "first", "Orbit")
            .unwrap()
            .unwrap()
            .enabled
    );
    assert!(search("first").is_null());
    assert_eq!(branch_fixture(false, true).items[0].status, "withdrawn");
    market::refresh(&c, &board).unwrap();
    assert_eq!(search("first")["catalog_commit"], "");
}

// Pure catalog fixtures. No plugin code, interpreter or network is involved.
fn inspected(item: &Entry) -> compat::Proof {
    let mut proof = compat::Proof {
        contract: Contract::select(&item.manifest).unwrap(),
        development: item.development.then(|| compat::identity(item)),
        repository: item.repository.clone(),
        catalog_sha256: String::new(),
        original_sha256: sha(serde_json::to_vec(&item.manifest).unwrap()),
        modules: Default::default(),
        commit: item.commit.clone(),
        code_sha256: sha("synthetic entry"),
        manifest_sha256: sha("synthetic host manifest"),
        limitations: vec![],
    };
    proof.bind(item);
    proof
}

#[test]
fn old_stable_release_survives_reload_without_becoming_a_second_listing() {
    let mut old = release("1.0.0");
    old["manifest"]["host_application"] = json!({"min_version":"1.3.0","max_version":"1.3.99"});
    let first = fixture(vec![old.clone()], json!([]), json!([])).unwrap();
    let proof = inspected(&first.items[0]);
    assert!(first.permits("Orbit", "1.0.0", &proof));

    let mut new = release("2.0.0");
    new["commit"] = json!("d".repeat(40));
    let snapshot = fixture(vec![old, new], json!([]), json!([])).unwrap();
    let mut saved = serde_json::to_value(&snapshot).unwrap();
    let reopened: Snapshot = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(reopened.items.len(), 1);
    let current = &reopened.items[0];
    assert_eq!(current.version, "2.0.0");
    assert!(reopened.permits("Orbit", "2.0.0", &inspected(current)));
    assert!(reopened.permits("Orbit", "1.0.0", &proof));
    assert!(!reopened.permits("Orbit", "2.0.0", &proof));
    assert!(!reopened.permits("old.orbit", "1.0.0", &proof));
    assert!(!reopened.permits("Orbit", "1.0.1", &proof));

    saved.as_object_mut().unwrap().remove("earlier");
    let missing: Snapshot = serde_json::from_value(saved).unwrap();
    assert!(!missing.permits("Orbit", "1.0.0", &proof));
    let mut other = proof.clone();
    other.repository = "https://github.com/example/replacement".into();
    assert!(!reopened.permits("Orbit", "1.0.0", &other));
    other = proof.clone();
    other.contract = inspected(current).contract;
    assert!(!reopened.permits("Orbit", "1.0.0", &other));
    other = proof;
    other.catalog_sha256.clear();
    assert!(!reopened.permits("Orbit", "1.0.0", &other));
}

#[test]
fn stable_rollback_needs_an_unchanged_eligible_release_in_the_new_snapshot() {
    let old = release("1.0.0");
    let first = fixture(vec![old.clone()], json!([]), json!([])).unwrap();
    let proof = inspected(&first.items[0]);
    let latest = release("2.0.0");
    let allowed = |versions, blocked, archived| {
        fixture(versions, blocked, archived)
            .unwrap()
            .permits("Orbit", "1.0.0", &proof)
    };
    assert!(!allowed(vec![latest.clone()], json!([]), json!([])));
    for (field, replacement) in [
        ("yanked", json!(true)),
        ("prerelease", json!(true)),
        ("commit", json!("f".repeat(40))),
    ] {
        let mut changed = old.clone();
        changed[field] = replacement;
        assert!(!allowed(
            vec![latest.clone(), changed],
            json!([]),
            json!([])
        ));
    }
    for (field, replacement) in [
        ("name", json!("relabelled")),
        ("capabilities", json!(["send.image"])),
        ("id", json!("other.orbit")),
        (
            "dependencies",
            json!([{"type":"plugin","id":"other.orbit"}]),
        ),
        (
            "sdk",
            json!({"min_version":"2.21.1","max_version":"2.24.99"}),
        ),
    ] {
        let mut changed = old.clone();
        changed["manifest"][field] = replacement;
        assert!(!allowed(vec![changed.clone()], json!([]), json!([])));
        assert!(!allowed(
            vec![latest.clone(), changed],
            json!([]),
            json!([])
        ));
    }
    let versions = vec![old, latest];
    for (id, repo) in [
        ("Orbit", REPO),
        ("old.orbit", "https://github.com/example/other"),
        ("example.orbit", "https://github.com/example/other"),
        ("renamed", REPO),
    ] {
        let denies = json!([{"id":id,"repositoryUrl":repo,"version":"1.0.0"}]);
        assert!(!allowed(versions.clone(), denies, json!([])));
    }
    assert!(!allowed(
        versions,
        json!([]),
        json!([{"id":"Orbit","repositoryUrl":REPO}])
    ));
}

#[test]
fn branch_rollback_checks_the_original_pin_and_current_catalog_identity() {
    let mut board = branch_fixture(false, false);
    let mut pin = board.items[0].clone();
    pin.commit = "a".repeat(40);
    let proof = inspected(&pin);
    assert!(board.permits("Orbit", "1.0.0", &proof));
    pin.commit = "b".repeat(40);
    assert!(proof.available(&pin));
    assert!(!proof.matches(&pin));
    assert!(board.permits("Orbit", "1.0.0", &inspected(&pin)));
    let mut changed = proof.clone();
    changed.commit = pin.commit;
    assert!(!board.permits("Orbit", "1.0.0", &changed));
    let stable = fixture(vec![release("1.0.0")], json!([]), json!([])).unwrap();
    assert!(!stable.permits("Orbit", "1.0.0", &proof));
    assert!(!board.permits("Orbit", "1.0.0", &inspected(&stable.items[0])));
    assert!(!branch_fixture(true, false).permits("Orbit", "1.0.0", &proof));
    assert!(!branch_fixture(false, true).permits("Orbit", "1.0.0", &proof));
    board.items[0].manifest["name"] = json!("different");
    assert!(!board.permits("Orbit", "1.0.0", &proof));
}

#[test]
fn legacy_sdk_plugin_with_optional_host_declarations_is_inspected_before_local_use() {
    use super::super::{Host, compat, config, market, runner};
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(root.path());
    let Some(python) = host.python() else { return };
    let path = config::Settings::path(root.path());
    config::Settings::open(&path).unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    let mut entry = release("1.0.0");
    let manifest = &mut entry["manifest"];
    manifest["host_application"] = json!({"min_version":"1.0.0","max_version":"1.2.99"});
    manifest["sdk"] = json!({"min_version":"2.3.0","max_version":"2.5.2"});
    manifest["capabilities"] = json!(["send.text", "api.call"]);
    let board = fixture(vec![entry.clone()], json!([]), json!([])).unwrap();
    let item = &board.items[0];
    let filtered = |status: &str| {
        let q =
            serde_json::from_value(json!({"source":"maibot","q":"Orbit","status":status})).unwrap();
        market::search(
            &db,
            "test",
            q,
            true,
            &host.observers,
            host.environments.source(),
            &Default::default(),
        )
        .unwrap()["items"][0]
            .clone()
    };
    let list = || filtered("all");
    let mut old = serde_json::to_value(&board).unwrap();
    old.as_object_mut().unwrap().remove("sdk_profiles");
    old["items"][0]["status"] = json!("incompatible");
    old["items"][0]["commit"] = json!("");
    market::refresh(&db, &serde_json::from_value(old).unwrap()).unwrap();
    assert_eq!(list()["status"], "refresh");
    assert!(list()["catalog_commit"].is_null());
    assert!(filtered("available").is_null());
    market::refresh(&db, &board).unwrap();
    let before = list();
    assert_eq!(before["key"], filtered("partial")["key"]);
    assert_eq!(before["key"], filtered("available")["key"]);
    assert!(filtered("compatible").is_null());
    assert_eq!(before["status"], "candidate");
    assert_eq!(before["maibot_compatibility"]["sdk_only"], true);
    assert_eq!(before["maibot_compatibility"]["level"], "partial");
    assert_eq!(
        before["maibot_compatibility"]["unsupported_capabilities"],
        json!(["api.call"])
    );
    assert_eq!(before["maibot"]["sdk"], "2.5.2");
    let plugin = r#"from maibot_sdk import Command, MaiBotPlugin, __version__
class Orbit(MaiBotPlugin):
    @Command("target", "SDK version", "^/target$")
    async def reveal(self, stream_id):
        await self.ctx.call_capability("send.text", text=__version__, stream_id=stream_id)
def create_plugin():
    return Orbit()
"#;
    let inspect = |source: &str, manifest: &Value| {
        compat::inspect_release(item, python, |file, _| {
            Ok(match file {
                "_manifest.json" => serde_json::to_vec(manifest).unwrap(),
                "plugin.py" => source.as_bytes().to_vec(),
                _ => panic!("only the synthetic entry is available"),
            })
        })
    };
    let package = inspect(plugin, &item.manifest).unwrap();
    assert_eq!(package.manifest.capabilities, ["reply"]);
    assert!(board.permits(&item.id, &item.version, package.upstream.as_ref().unwrap()));
    assert!(inspect(&plugin.replace("send.text", "api.call"), &item.manifest).is_err());
    assert!(inspect(&plugin.replace("send.text", "send.image"), &item.manifest).is_err());
    assert!(
        inspect(
            &plugin.replace("self.ctx.call_capability", "self.ctx.api.call"),
            &item.manifest
        )
        .is_err()
    );
    let mut changed = item.manifest.clone();
    changed["capabilities"] = json!(["send.text"]);
    assert!(inspect(plugin, &changed).is_err());
    let action=serde_json::from_value(json!({"key":before["key"],"version_token":before["version_token"],"action":"install","confirm":true})).unwrap();
    market::manage(
        &db,
        "test",
        action,
        Some(package.clone()),
        &host,
        None,
        &Default::default(),
    )
    .unwrap();
    let after = list();
    assert_eq!(after["status"], "inspected");
    assert_eq!(after["enabled"], false);
    assert_eq!(after["maibot_compatibility"]["level"], "partial");
    assert_eq!(after["capabilities"], json!(["reply"]));
    let debug = |row: &Value| {
        market::for_debug(
            &db,
            "test",
            row["key"].as_str().unwrap(),
            row["version_token"].as_str().unwrap(),
        )
    };
    assert!(debug(&after).is_err());
    let enable = serde_json::from_value(json!({
        "key":after["key"],"version_token":after["version_token"],"action":"enable","confirm":true
    }))
    .unwrap();
    market::manage(&db, "test", enable, None, &host, None, &Default::default()).unwrap();
    let enabled = list();
    let approved = debug(&enabled).unwrap();
    let outcome = runner::run(
        python,
        None,
        approved.package(),
        &Default::default(),
        &Default::default(),
        runner::Invocation {
            services: None,
            candidates: None,
            kind: "command",
            name: "target",
            text: "",
            arguments: None,
            roles: &[],
            group_id: None,
            event: None,
        },
    )
    .unwrap();
    assert_eq!(outcome.text, "2.5.2");
    entry["yanked"] = json!(true);
    market::refresh(&db, &fixture(vec![entry], json!([]), json!([])).unwrap()).unwrap();
    assert_eq!(list()["maibot_compatibility"]["level"], "unavailable");
    assert!(debug(&enabled).is_err());
    assert!(!list()["enabled"].as_bool().unwrap());
}

#[test]
fn manual_action_result_has_no_message_grant() {
    use super::super::{compat, runner};
    let Some(python) = runner::detect() else {
        return;
    };
    let mut entry = release("1.0.0");
    entry["manifest"]["capabilities"] = json!([]);
    let board = fixture(vec![entry], json!([]), json!([])).unwrap();
    let item = &board.items[0];
    let code = r#"from maibot_sdk import Action, MaiBotPlugin
class Orbit(MaiBotPlugin):
    @Action("format", action_parameters={"word":"A word"})
    def format_word(self, word):
        return {"content":word.upper()}
def create_plugin():
    return Orbit()
"#;
    let package = compat::inspect_release(item, &python, |file, _| {
        Ok(if file == "plugin.py" {
            code.as_bytes().to_owned()
        } else {
            serde_json::to_vec(&item.manifest).unwrap()
        })
    })
    .unwrap();
    assert!(package.manifest.capabilities.is_empty());
    assert!(!package.manifest.component("command", "format"));
    let outcome = runner::run(
        &python,
        None,
        &package,
        &Default::default(),
        &Default::default(),
        runner::Invocation {
            services: None,
            candidates: None,
            kind: "tool",
            name: "format",
            text: "orbit",
            arguments: None,
            roles: &[],
            group_id: None,
            event: None,
        },
    )
    .unwrap();
    assert_eq!(outcome.text, "ORBIT");
}
