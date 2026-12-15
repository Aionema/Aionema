use super::*;
use serde_json::json;

const REPO: &str = "https://github.com/example/orbit";

fn release(v: &str) -> Value {
    json!({
        "version":v, "commit":"c".repeat(40), "yanked":false, "prerelease":false,
        "manifest":{"manifest_version":2, "id":"example.orbit", "version":v,
            "name":"轨道提醒", "author":{"name":"Orbit"}, "license":"MIT",
            "host_application":{"min_version":"1.4.4","max_version":"1.4.10"},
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
    wrong_host["manifest"]["host_application"]["min_version"] = json!("1.4.10");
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
