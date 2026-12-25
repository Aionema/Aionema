//! Public API, local endpoints, no live conversations.
use super::*;

const CONTROLS: &str = "/api/learning-settings";
const TERM: &str = "星港";
const STYLE: &str = "慢慢来呀";
fn examples() -> Value {
    json!([
        {"kind":"jargon","label":TERM,"quote":TERM,"detail":TERM},
        {"kind":"expression","label":STYLE,"quote":STYLE,"detail":STYLE}
    ])
}
fn definition() -> Value {
    json!({"learn":[
        {"kind":"jargon","label":TERM,"quote":TERM,"detail":"大家常去的天文馆"},
        {"kind":"expression","label":STYLE,"quote":STYLE,"detail":"用轻缓的句尾安慰对方"}
    ]})
}
fn interpreted(h: &Host, room: &str, count: u64) -> bool {
    let rows = h.catalog(room);
    rows.len() == 2
        && rows
            .iter()
            .all(|v| v["usage_count"] == count && v["interpretation"].is_string())
}

#[test]
fn language_counts_use_distinct_inputs_and_review_their_context_in_the_background() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let settings = read(h.get(CONTROLS));
    assert_eq!(settings["settings"]["planning_round_limit"], 8);
    assert_eq!(settings["settings"]["interpretation_threshold"], 3);
    let intent = || json!({"choice":"silence","learn":examples()});
    let planner = console_planner(
        &h,
        room,
        vec![intent(), intent(), intent(), definition(), intent()],
    );
    for (id, text) in [
        ("one", "星港，星港！慢慢来呀，在入口等你。"),
        ("two", "在星港看星图，慢慢来呀。"),
    ] {
        h.send(room, id, text, None);
    }
    assert_eq!(planner.count(), 2);
    let before = h.catalog(room);
    assert_eq!(before.len(), 2, "{before:?}");
    assert!(
        before
            .iter()
            .all(|v| v["usage_count"] == 2 && v["interpretation"].is_null())
    );
    h.send(room, "two", "在星港看星图，慢慢来呀。", None);
    assert_eq!(planner.count(), 2);
    assert_eq!(h.catalog(room), before);
    h.send(room, "three", "慢慢来呀，星港的新望远镜还没到。", None);
    initiative::until(|| planner.count() >= 4);
    let input = input_at(&planner, 3);
    assert_eq!(
        input["language_review"].as_array().unwrap().len(),
        2,
        "{input:?}"
    );
    assert_eq!(input["language_review"][0]["usage_count"], 3);
    assert_eq!(input["language_review"][0]["examples"], json!([1, 2]));
    assert_eq!(input["history"][1]["text"], "在星港看星图，慢慢来呀。");
    initiative::until(|| interpreted(&h, room, 3));
    let found = read(h.get(&format!("/api/rooms/{room}/catalog?q=天文馆")));
    let entry = &found["items"][0];
    assert_eq!(entry["interpretation"], "大家常去的天文馆");
    let id = entry["id"].as_str().unwrap();
    let detail = read(h.get(&format!("/api/rooms/{room}/catalog/{id}")));
    assert_eq!(detail["current"]["usage_count"], 3);
    assert_eq!(detail["current"]["interpretation"], "大家常去的天文馆");
    assert_eq!(detail["versions"].as_array().unwrap().len(), 4);
    assert_eq!(detail["evidence"].as_array().unwrap().len(), 3);
    let trace = read(h.get(&format!(
        "/api/rooms/{room}/turn-trace?event=chat/{room}/three"
    )));
    assert!(
        trace["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["role"] == "learner"
                && a["operation"] == "language.review"
                && a["saved"] == 2)
    );
    h.send(room, "four", "星港见，慢慢来呀", None);
    assert!(interpreted(&h, room, 4));
    assert_eq!(planner.count(), 5);
    assert!(
        input_at(&planner, 4)["chat"]["learned"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["label"] == TERM && v["detail"] == "大家常去的天文馆")
    );
    drop(h);
    let restarted = Host::start(dir.path());
    assert!(interpreted(&restarted, room, 4));
}

#[test]
fn language_organizer_and_review_are_metered_and_restricted_to_confirmed_uses() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let planner = console_planner(&h, room, vec![json!({"choice":"silence"}); 3]);
    let learner = Endpoint::scripted(
        "organizer",
        vec![],
        vec![
            json!({"learn":[]}),
            json!({"learn":examples()}),
            json!({"learn":[]}),
            json!({"learn":examples()}),
            definition(),
        ],
    );
    learner.install(&h, "organizer");
    set(&h, "learner", "organizer");
    let mut policy = read(h.get(CONTROLS));
    for (field, val) in [
        ("interpretation_threshold", 0),
        ("interpretation_threshold", 101),
        ("planning_round_limit", 0),
        ("planning_round_limit", 33),
    ] {
        let mut settings = policy["settings"].clone();
        settings[field] = json!(val);
        assert!(
            h.post(
                CONTROLS,
                json!({"version":policy["version"],"settings":settings})
            )
            .status()
            .is_client_error()
        );
    }
    policy["settings"]["interpretation_threshold"] = json!(2);
    policy["settings"]["planning_round_limit"] = json!(5);
    read(h.post(
        CONTROLS,
        json!({"version":policy["version"],"settings":policy["settings"]}),
    ));
    let saved = read(h.get(CONTROLS));
    assert_eq!(saved["settings"]["planning_round_limit"], 5);
    assert_eq!(saved["settings"]["interpretation_threshold"], 2);
    h.send(room, "a", "星港有很多星图，慢慢来呀。", None);
    initiative::until(|| h.catalog(room).len() == 2);
    h.send(room, "b", "Unrelated message.", None);
    initiative::until(|| read(h.get(CHAT))["learner"]["today"]["calls"] == 2);
    h.send(room, "c", "星港的观测台开了，慢慢来呀。", None);
    initiative::until(|| learner.count() >= 5);
    let review = input_at(&learner, 4);
    assert_eq!(review["history"].as_array().unwrap().len(), 1, "{review:?}");
    assert!(!review.to_string().contains("Unrelated message"));
    initiative::until(|| interpreted(&h, room, 2));
    assert_eq!(read(h.get(CHAT))["learner"]["today"]["tokens"], 64);
    assert_eq!(planner.count(), 3);
    let trace = read(h.get(&format!("/api/rooms/{room}/turn-trace?event=chat/{room}/c")));
    let steps = trace["steps"].as_array().unwrap();
    assert_eq!(steps.iter().filter(|s| s["role"] == "learner").count(), 2);
    assert_eq!(steps.last().unwrap()["operation"], "language.review");
}

#[test]
fn language_review_cannot_block_delivery_or_publish_after_learning_is_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let mut settings = read(h.get(CONTROLS));
    settings["settings"]["interpretation_threshold"] = json!(2);
    let next = read(h.post(
        CONTROLS,
        json!({"version":settings["version"],"settings":settings["settings"]}),
    ));
    let planner = console_planner(
        &h,
        room,
        vec![
            json!({"choice":"silence","learn":examples()}),
            json!({"choice":"reply","text":"Sure.","learn":examples()}),
            definition(),
        ],
    );
    planner.hold_request(2);
    h.send(room, "a", "星港看星图，慢慢来呀", None);
    let delivered = h.send(room, "b", "到星港了，慢慢来呀", None);
    assert_eq!(
        delivered["messages"].as_array().unwrap().last().unwrap()["text"],
        "Sure."
    );
    initiative::until(|| planner.count() == 3);
    let log = format!("/api/rooms/{room}/turn-trace?event=chat/{room}/b");
    let started = read(h.get(&log));
    assert!(
        started["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["operation"] == "language.review" && s["status"] == "requested")
    );
    let mut disabled = next["settings"].clone();
    disabled["jargon"]["learn"] = json!(false);
    read(h.post(
        CONTROLS,
        json!({"version":next["version"],"settings":disabled}),
    ));
    planner.set_hold(false);
    initiative::until(|| read(h.get(CHAT))["learner"]["today"]["failed"] == 1);
    let items = h.catalog(room);
    assert!(
        items
            .iter()
            .all(|v| v["usage_count"] == 2 && v["interpretation"].is_null())
    );
    assert_eq!(planner.count(), 3);
}

#[test]
fn language_review_does_not_invent_entries_or_retry_on_each_later_occurrence() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let propose = || json!({"choice":"silence","learn":examples()});
    let planner = console_planner(
        &h,
        room,
        vec![
            propose(),
            propose(),
            propose(),
            json!({"learn":[{"kind":"jargon","label":"不存在","detail":"bad","quote":"不存在"}]}),
            propose(),
            propose(),
            propose(),
            definition(),
        ],
    );
    for n in 1..=6 {
        h.send(
            room,
            &format!("line-{n}"),
            &format!("星港，慢慢来呀 {n}"),
            None,
        );
        if n == 3 {
            initiative::until(|| read(h.get(CHAT))["learner"]["today"]["tokens"] == 16);
        }
        if n == 5 {
            assert_eq!(planner.count(), 6);
            assert!(
                h.catalog(room)
                    .iter()
                    .all(|v| v["usage_count"] == 5 && v["interpretation"].is_null())
            );
        }
    }
    initiative::until(|| interpreted(&h, room, 6));
    assert_eq!(planner.count(), 8);
}
