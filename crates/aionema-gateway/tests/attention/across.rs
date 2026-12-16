//! Synthetic, versioned bridge conversations. The provider chooses the
//! participant with a visible input position, never a caller-supplied ID.
use super::*;

fn say(h: &Host, room: &str, id: &str, who: &str, text: &str) -> Value {
    h.bridge(
        "/gateway/messages",
        json!({"id":id,"text":text,"room":room,
        "addressed":true,"speaker":who,"display":"Sky"}),
    )
}
fn cross(person: Value, origin: &str) -> Value {
    json!({"choice":"memory","operation":"memory.search",
        "arguments":{"across_chats":true,"person":person,"origin":origin}})
}
fn quiet() -> Value {
    json!({"choice":"silence"})
}

fn category(h: &Host, name: &str, key: &str, value: bool) {
    let endpoint = "/api/learning-settings";
    let mut current = get(h.get(endpoint));
    current["settings"][name][key] = json!(value);
    get(h.post(
        endpoint,
        json!({"version":current["version"],"settings":current["settings"]}),
    ));
}

#[test]
fn an_empty_member_read_still_reaches_the_planner_with_other_knowledge_available() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = add(&h, "club", false);
    let private = add(&h, "one", true);
    let planner = bind(
        &h,
        &group,
        vec![
            json!({"choice":"silence","meaning":{"privacy":"general","link":"independent","source":"claim"},
            "knowledge":{"topic":"Moonbell","content":"the tide goes uphill","quote":"Moonbell means the tide goes uphill."}}),
            quiet(),
            cross(json!("self"), "group"),
            json!({"choice":"reply","text":"No matching statement."}),
        ],
    );
    say(
        &h,
        &group,
        "public",
        "202",
        "Moonbell means the tide goes uphill.",
    );
    category(&h, "memory", "learn", false);
    say(&h, &group, "paused", "101", "Confidential Moonbell plan");
    category(&h, "memory", "learn", true);
    let reply = say(
        &h,
        &private,
        "ask",
        "101",
        "What did I say in the group about Moonbell?",
    );
    assert_eq!(reply["action"]["text"], "No matching statement.");
    assert_eq!(planner.count(), 4);
    let request = input_at(&planner, 3);
    assert_eq!(request["chat"]["tool_result"]["excerpts"], json!([]));
    assert!(!request.to_string().contains("Confidential"));
}

fn fact(predicate: &str, value: &str, correction: bool) -> Value {
    json!({"kind":"person","label":value,"quote":value,"detail":value,
        "claim":{"predicate":predicate,"value":value,"positive":true,"correction":correction}})
}

#[test]
fn corrected_personal_clauses_do_not_resurface_after_withdrawal_or_erasure() {
    use aionema_runtime::{Event, EventKind, store::Ledger};
    for erase in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let h = Host::start(dir.path());
        let group = add(&h, "club", false);
        let private = add(&h, "one", true);
        let planner = bind(
            &h,
            &group,
            vec![
                json!({"choice":"silence","learn":[fact("preference","Friday",false),fact("skill","painting",false)]}),
                json!({"choice":"silence","meaning":{"link":"correction","source":"self_report"},
                "learn":[fact("preference","Sunday",true)]}),
                quiet(),
                cross(json!("self"), "group"),
                quiet(),
                cross(json!("self"), "group"),
                quiet(),
                cross(json!("self"), "group"),
                quiet(),
            ],
        );
        let old = say(&h, &group, "old", "101", "Friday and painting");
        let updated = h.bridge(
            "/gateway/messages",
            json!({
                "id":"updated","room":group,"speaker":"101","display":"Sky",
                "text":"Correction, Sunday","addressed":true,
                "reply_to":{"event":old["event"],"from_subject":false}
            }),
        );
        say(&h, &group, "ordinary", "101", "Bring the telescope.");
        let ask = |id: &str| {
            let n = planner.count();
            say(
                &h,
                &private,
                id,
                "101",
                "What did I say recently in the group?",
            );
            assert_eq!(planner.count(), n + 2);
            input_at(&planner, n + 1)["chat"]["tool_result"]["excerpts"].to_string()
        };
        let first = ask("first");
        assert!(
            first.contains("Sunday") && first.contains("painting") && !first.contains("Friday"),
            "{first}"
        );
        assert!(first.contains("Bring the telescope."));
        category(&h, "person", "use", false);
        let disabled = ask("second");
        assert!(
            disabled.contains("Bring the telescope.")
                && !disabled.contains("Sunday")
                && !disabled.contains("painting"),
            "{disabled}"
        );
        category(&h, "person", "use", true);
        let mut db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
        let scope = aionema_gateway::resolve(&db, &group).unwrap();
        let source = updated["event"].as_str().unwrap();
        if erase {
            let life = db.snapshot().unwrap().birth().life_id;
            db.erase_evidence(life, &scope, source, &aionema_gateway::WallClock)
                .unwrap();
        } else {
            db.recall_chat(
                Event {
                    version: 1,
                    id: "withdraw-correction".into(),
                    scope,
                    speaker: "101".into(),
                    text: "withdrawn".into(),
                    kind: EventKind::Withdraw {
                        question: source.into(),
                    },
                    platform_time: None,
                },
                &aionema_gateway::WallClock,
            )
            .unwrap();
        }
        drop(db);
        let last = ask("third");
        assert!(
            last.contains("painting") && !last.contains("Friday") && !last.contains("Sunday"),
            "{last}"
        );
    }
}
fn writer(h: &Host) -> bindings::Endpoint {
    let model = bindings::Endpoint::scripted(
        "scribe",
        vec![],
        vec![json!({"choice":"reply","text":"Approved response"})],
    );
    model.install(h, "scribe");
    let chat = get(h.get("/api/model-tasks/chat"));
    let profile = chat["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "scribe")
        .unwrap();
    get(h.post(
        "/api/model-tasks/chat/bind",
        json!({"life":chat["life"],"role":"replyer",
        "version":chat["replyer"]["version"],"name":"scribe","generation":profile["generation"],
        "planner_version":chat["planner"]["version"],"tuning_version":chat["tuning_version"]}),
    ));
    model
}
#[test]
fn the_speaker_can_recall_their_own_group_words_in_a_private_turn() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let private = add(&h, "private", true);
    let group = add(&h, "friends", false);
    let foreign = get(h.post(
        "/api/rooms",
        json!({"platform":"bridge","account":"second","conversation":"other","direct":false}),
    ));
    let planner = bind(
        &h,
        &group,
        vec![
            quiet(),
            quiet(),
            quiet(),
            cross(json!("self"), "group"),
            json!({"choice":"reply","text":"One public fact."}),
        ],
    );
    say(&h, &group, "one", "101", "Own source in a group");
    say(&h, &group, "two", "202", "Different speaker, same name");
    say(
        &h,
        foreign["id"].as_str().unwrap(),
        "three",
        "101",
        "Different account",
    );
    let answer = say(&h, &private, "ask", "101", "A question from the speaker");
    assert_eq!(planner.count(), 5, "{answer}");
    let request = input_at(&planner, 4);
    let results = &request["chat"]["tool_result"];
    assert_eq!(results["person_is_requester"], true);
    assert_eq!(results["excerpts"][0]["text"], "Own source in a group");
    assert_eq!(results["excerpts"].as_array().unwrap().len(), 1);
    assert!(!request.to_string().contains(&group));
    assert!(
        !input_at(&planner, 3)
            .to_string()
            .contains("Own source in a group")
    );
    assert_eq!(answer["action"]["text"], "One public fact.");
    let view = get(h.get(&format!(
        "/api/rooms/{private}/turn-trace?event=chat/{private}/ask"
    )));
    assert_eq!(view["state"], "available");
    assert_eq!(view["cross_chat"], true);
    assert!(!view.to_string().contains("Own source in a group"));
}

#[test]
fn a_question_about_another_member_is_decided_by_the_planner_and_only_the_draft_goes_to_the_writer()
{
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = add(&h, "friends", false);
    let private = add(&h, "private", true);
    let planner = bind(
        &h,
        &group,
        vec![
            quiet(),
            quiet(),
            quiet(),
            cross(json!(1), "direct"),
            json!({"choice":"reply","text":"A limited public answer."}),
        ],
    );
    let author = writer(&h);
    say(&h, &private, "source", "101", "Private supporting detail");
    say(
        &h,
        &private,
        "not-this-one",
        "202",
        "Other supporting detail",
    );
    say(&h, &group, "member", "101", "Visible group message");
    let answer = say(
        &h,
        &group,
        "ask",
        "202",
        "What do you know about this participant?",
    );
    assert_eq!(planner.count(), 5);
    let results = &input_at(&planner, 4)["chat"]["tool_result"];
    assert_eq!(results["person_is_requester"], false);
    assert_eq!(results["excerpts"].as_array().unwrap().len(), 1);
    assert_eq!(results["excerpts"][0]["text"], "Private supporting detail");
    assert_eq!(author.count(), 1, "{answer}");
    let written = input_at(&author, 0);
    assert!(written["chat"].get("tool_result").is_none());
    assert_eq!(written["reply_draft"], "A limited public answer.");
    assert!(!written.to_string().contains("supporting detail"));
    assert_eq!(answer["action"]["text"], "Approved response");
}

#[test]
fn a_hold_and_a_strict_source_cannot_be_bypassed_by_a_cross_chat_request() {
    use aionema_runtime::{social::Mode, store::Ledger};
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = add(&h, "friends", false);
    let private = add(&h, "private", true);
    let planner = bind(
        &h,
        &group,
        vec![
            json!({"choice":"silence","meaning":{"privacy":"hold"}}),
            cross(json!("self"), "direct"),
            quiet(),
            quiet(),
            cross(json!("self"), "direct"),
            quiet(),
        ],
    );
    say(&h, &private, "held", "101", "Keep this private");
    say(&h, &group, "ask1", "101", "First question");
    say(&h, &private, "sensitive", "101", "Needs consent");
    let mut db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
    let scope = aionema_gateway::resolve(&db, &private).unwrap();
    db.sharing_mode(&scope, Mode::StrictConsent, &aionema_gateway::WallClock)
        .unwrap();
    say(&h, &group, "ask2", "101", "Second question");
    assert_eq!(planner.count(), 6);
    for n in [2, 5] {
        assert_eq!(
            input_at(&planner, n)["chat"]["tool_result"]["excerpts"],
            json!([])
        );
    }
}
