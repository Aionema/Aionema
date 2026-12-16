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
