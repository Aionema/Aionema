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

#[test]
fn same_synthetic_command_runs_with_the_profile_used_for_inspection() {
    use super::super::{compat, runner};
    let Some(python) = runner::detect() else {
        return;
    };
    // This first-party fixture has no external files or real platform.
    let code = r#"from maibot_sdk import Command, MaiBotPlugin, __version__
class Orbit(MaiBotPlugin):
    @Command("target", pattern=r"^/target$")
    async def reveal(self, stream_id):
        await self.ctx.send.text(__version__, stream_id)
def create_plugin():
    return Orbit()
"#;
    for (first, last, sdk) in [("1.3.0", "1.3.99", "2.20.0"), ("1.4.0", "1.4.99", "2.24.0")] {
        let mut release = release("1.0.0");
        release["manifest"]["host_application"] = json!({"min_version":first,"max_version":last});
        release["manifest"]["sdk"] = json!({"min_version":"2.8.2","max_version":"2.24.99"});
        let snap = fixture(vec![release], json!([]), json!([])).unwrap();
        let item = &snap.items[0];
        let mut package = compat::inspect_release(item, &python, |name, _| {
            Ok(match name {
                "_manifest.json" => serde_json::to_vec(&item.manifest).unwrap(),
                "plugin.py" => code.as_bytes().to_vec(),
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
