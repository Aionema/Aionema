//! Synthetic bridge conversations. A planner selects a visible participant
//! or searches inherited material by topic, never by a supplied source ID.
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

fn imported_host(dir: &Path) -> Host {
    let h = Host::with_env(dir, &[("AIONEMA_LIFE_NAME", String::new())]);
    let review = get(h
        .client
        .post(format!("{}/api/setup/maibot/inspect", h.url))
        .header("cookie", &h.cookie)
        .header("x-aionema-request", "console")
        .header("Content-Type", "application/octet-stream")
        .body(&include_bytes!("../../../aionema-migration/tests/fixtures/instance-v149.zip")[..])
        .send()
        .unwrap());
    assert_eq!(
        h.post(
            "/api/setup/maibot/create",
            json!({"name":"Iris","ticket":review["ticket"],"confirm":true})
        )
        .status(),
        204
    );
    h
}

fn imported(query: &str) -> Value {
    json!({"choice":"memory","operation":"memory.search",
        "arguments":{"across_chats":true,"query":query}})
}

#[test]
fn an_imported_definition_is_available_across_chats_only_while_authorized() {
    let dir = tempfile::tempdir().unwrap();
    let h = imported_host(dir.path());
    let studio = aionema_gateway::room_id(&aionema_gateway::default_scope());
    let group = add(&h, "garden", false);
    let private = add(&h, "private", true);
    let lookup = || imported("two-room word");
    let planner = bind(
        &h,
        &group,
        vec![
            lookup(),
            json!({"choice":"reply","text":"It had more than one origin."}),
            imported("two room word"),
            quiet(),
            lookup(),
            quiet(),
            imported("Same name"),
            quiet(),
            lookup(),
            quiet(),
        ],
    );
    let reply = say(&h, &group, "first", "101", "What did the term mean?");
    assert_eq!(
        reply["action"]["text"], "It had more than one origin.",
        "{reply}"
    );
    assert!(
        planner.request(0)["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("without person")
    );
    assert!(!input_at(&planner, 0).to_string().contains("a mixed origin"));
    let read = input_at(&planner, 1);
    let result = &read["chat"]["tool_result"];
    assert_eq!(result["basis"], "inherited");
    assert!(result.get("person_is_requester").is_none());
    assert_eq!(result["excerpts"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["excerpts"][0]["kind"], "definition");
    let text = result["excerpts"][0]["text"].as_str().unwrap();
    assert!(text.contains("two-room word") && text.contains("a mixed origin"));
    assert!(!read.to_string().contains(&studio));
    let trace = get(h.get(&format!(
        "/api/rooms/{group}/turn-trace?event=chat/{group}/first"
    )));
    assert_eq!(trace["cross_chat"], true);
    assert!(!trace.to_string().contains("a mixed origin"));

    say(&h, &private, "private", "202", "Look it up again.");
    assert_eq!(input_at(&planner, 3)["chat"]["tool_result"], *result);
    category(&h, "jargon", "use", false);
    say(&h, &private, "category", "202", "Check the term.");
    assert_eq!(
        input_at(&planner, 5)["chat"]["tool_result"]["excerpts"],
        json!([])
    );
    category(&h, "jargon", "use", true);
    say(
        &h,
        &private,
        "name",
        "202",
        "Is there a note about this name?",
    );
    let profile = &input_at(&planner, 7)["chat"]["tool_result"];
    assert!(profile.get("person_is_requester").is_none());
    let notes = profile["excerpts"].as_array().unwrap();
    assert!(!notes.is_empty());
    assert!(notes.iter().all(|note| note["kind"] == "profile_note"));
    assert!(!profile.to_string().contains("visitor-"));
    sources::set_mode(&h, &get(h.get("/api/sources")), &studio, "disabled");
    say(&h, &private, "source", "202", "And now?");
    assert_eq!(
        input_at(&planner, 9)["chat"]["tool_result"]["excerpts"],
        json!([])
    );
    assert!(!input_at(&planner, 9).to_string().contains("a mixed origin"));
}

#[test]
fn an_imported_private_message_stays_with_the_planner_and_revocation_stops_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let h = imported_host(dir.path());
    let sources = get(h.get("/api/sources"));
    let private = sources["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["scope"]["audience"] == "direct")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let group = add(&h, "garden", false);
    let mut wrong_origin = imported("violet-cove");
    wrong_origin["arguments"]["origin"] = json!("group");
    let planner = bind(
        &h,
        &group,
        vec![
            wrong_origin,
            quiet(),
            imported("violet-cove"),
            json!({"choice":"reply","text":"A limited answer."}),
            imported("violet-cove"),
            quiet(),
        ],
    );
    say(&h, &group, "wrong", "101", "Anything in the group?");
    assert_eq!(
        input_at(&planner, 1)["chat"]["tool_result"]["excerpts"],
        json!([])
    );
    let author = writer(&h);
    author.set_hold(true);
    let reply = std::thread::scope(|s| {
        let pending = s.spawn(|| say(&h, &group, "check", "101", "What about other sources?"));
        initiative::until(|| author.count() == 1);
        let changed = sources::set_mode(&h, &sources, private, "receive_only");
        sources::set_mode(&h, &changed, private, "active");
        author.set_hold(false);
        pending.join().unwrap()
    });
    let read = input_at(&planner, 3);
    let excerpts = &read["chat"]["tool_result"]["excerpts"];
    assert_eq!(excerpts.as_array().unwrap().len(), 1);
    assert_eq!(excerpts[0]["kind"], "message");
    assert_eq!(excerpts[0]["source"], "direct");
    assert!(
        excerpts[0]["text"]
            .as_str()
            .unwrap()
            .contains("violet-cove")
    );
    assert!(!read.to_string().contains("visitor-a"));
    let written = input_at(&author, 0);
    assert_eq!(written["reply_draft"], "A limited answer.");
    assert!(!written.to_string().contains("violet-cove"));
    assert!(reply["action"].is_null(), "{reply}");
    sources::set_mode(&h, &get(h.get("/api/sources")), private, "receive_only");
    say(&h, &group, "off", "101", "Check again.");
    assert_eq!(
        input_at(&planner, 5)["chat"]["tool_result"]["excerpts"],
        json!([])
    );
}

#[test]
fn erasing_a_supporting_message_retires_its_imported_definition_across_chats() {
    use aionema_runtime::{social::Mode, store::Ledger};
    let dir = tempfile::tempdir().unwrap();
    let h = imported_host(dir.path());
    let private = add(&h, "garden", true);
    let mut db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
    let state = db.snapshot().unwrap();
    let group = &state
        .grants()
        .iter()
        .find(|g| g.scope.conversation == "room-a")
        .unwrap()
        .scope;
    let catalog = state.catalog(group);
    let term = catalog
        .iter()
        .find(|item| item.label == "starward")
        .unwrap();
    let source = &catalog
        .iter()
        .find(|item| item.detail.contains("quiet-orbit"))
        .unwrap()
        .evidence[0];
    assert!(term.evidence.contains(source));
    let mut before_import = imported("starward");
    before_import["arguments"]["known_at_ms"] = json!(0);
    let planner = bind(
        &h,
        &private,
        vec![
            before_import,
            quiet(),
            imported("starward"),
            quiet(),
            imported("STARWARD"),
            json!({"choice":"reply","text":"I remember the term."}),
            imported("starward"),
            quiet(),
            imported("quiet-orbit"),
            quiet(),
        ],
    );
    let ask = |id| {
        let n = planner.count();
        say(&h, &private, id, "101", "Check my sources.");
        assert_eq!(planner.count(), n + 2);
        input_at(&planner, n + 1)["chat"]["tool_result"]["excerpts"].clone()
    };
    assert_eq!(ask("past"), json!([]));
    db.sharing_mode(group, Mode::StrictConsent, &aionema_gateway::WallClock)
        .unwrap();
    assert_eq!(ask("strict"), json!([]));
    db.sharing_mode(group, Mode::Autonomous, &aionema_gateway::WallClock)
        .unwrap();
    let result = ask("active");
    assert!(
        result[0]["text"]
            .as_str()
            .unwrap()
            .contains("a synthetic course")
    );
    assert!(!result.to_string().contains("quiet-orbit"));
    let used = db.snapshot().unwrap();
    let uses = used.social_view(group).unwrap().uses;
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0].evidence, term.evidence);
    db.erase_evidence(
        state.birth().life_id,
        group,
        source,
        &aionema_gateway::WallClock,
    )
    .unwrap();
    assert_eq!(ask("retired"), json!([]));
    assert_eq!(ask("erased"), json!([]));
    assert!(
        db.snapshot()
            .unwrap()
            .social_view(group)
            .unwrap()
            .uses
            .is_empty()
    );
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

fn read_self_name() -> Value {
    json!({"choice":"memory","operation":"memory.person",
        "arguments":{"across_chats":true,"person":"self","predicate":"name"}})
}

#[test]
fn a_rejected_writer_keeps_the_reviewed_intro_but_cross_chat_recall_still_needs_permission() {
    use aionema_runtime::{social::Mode, store::Ledger};
    let dir = tempfile::tempdir().unwrap();
    let sends = platforms::with_onebot(dir.path(), |h| {
        let intro = |id| {
            get(platforms::signed_qq(
                h,
                platforms::qq(id, json!("[CQ:at,qq=42]大家好，我叫星砂。")),
            ))
        };
        let inbox = intro(1);
        let rooms = get(h.get("/api/qq/rooms"));
        let group = rooms["rooms"][0]["id"].as_str().unwrap();
        assert_eq!(rooms["rooms"][0]["mode"], "receive_only");
        crate::sources::set_mode(h, &get(h.get("/api/sources")), group, "active");
        let trace = |msg: &Value| {
            get(h.get(&format!(
                "/api/rooms/{group}/turn-trace?event={}",
                msg["event"].as_str().unwrap()
            )))
        };
        assert_eq!(trace(&inbox)["steps"][0]["reason"], "receive_only");
        get(h.post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"9","direct":true}),
        ));
        let ask = |id| {
            let mut dm = platforms::qq(id, json!("记得我的名字吗？"));
            dm["message_type"] = json!("private");
            get(platforms::signed_qq(h, dm))
        };
        let planner = bind(
            h,
            group,
            vec![
                json!({"choice":"reply","text":"Private outline","meaning":{"source":"self_report"}}),
                read_self_name(),
                json!({"choice":"reply","text":"星砂"}),
                read_self_name(),
                quiet(),
            ],
        );
        let writer = bindings::Endpoint::scripted(
            "scribe",
            vec![],
            vec![
                json!({"choice":"reply","text":"Ready"}),
                json!({"choice":"reply","text":"   "}),
                json!({"choice":"reply","text":"星砂","memory_citations":[]}),
            ],
        );
        writer.install(h, "scribe");
        crate::chat_roles::set(h, "replyer", "scribe");
        let learner = bindings::Endpoint::scripted(
            "organizer",
            vec![],
            vec![
                json!({"learn":[]}),
                json!({"learn":[fact("name","星砂",false)]}),
            ],
        );
        learner.install(h, "organizer");
        crate::chat_roles::set(h, "learner", "organizer");
        let hello = intro(2);
        assert!(hello["status"].is_null());
        let trace = trace(&hello);
        assert_eq!(trace["steps"][1]["reason"], "reply_empty");
        assert_eq!(trace["steps"][2]["status"], "stopped");
        assert!(!trace.to_string().contains("Private outline"));
        crate::initiative::until(|| {
            h.catalog(group)
                .iter()
                .any(|e| e["kind"] == "person" && e["detail"] == "星砂")
        });
        assert!(ask(3)["status"]["delivered"].is_string());
        let written = writer.last_chat_context();
        assert_eq!(written["reply_draft"], "星砂");
        assert!(!written.to_string().contains("大家好"));
        assert!(!written.to_string().contains("name ="));
        let result = &input_at(&planner, 2)["chat"]["tool_result"]["excerpts"];
        assert_eq!(result[0]["text"], "name = 星砂");

        let mut db = Ledger::open(aionema_gateway::life_path(dir.path())).unwrap();
        let scope = aionema_gateway::resolve(&db, group).unwrap();
        db.sharing_mode(&scope, Mode::StrictConsent, &aionema_gateway::WallClock)
            .unwrap();
        assert!(ask(4)["status"].is_null());
        assert_eq!(
            input_at(&planner, 4)["chat"]["tool_result"]["excerpts"],
            json!([])
        );
    });
    assert_eq!(sends, 0);
}

#[test]
fn typed_name_reads_only_the_requesters_live_name_in_groups_and_direct_chats() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = add(&h, "club", false);
    let other = add(&h, "garden", false);
    let private = add(&h, "one", true);
    let planner = bind(
        &h,
        &group,
        vec![
            json!({"choice":"silence","meaning":{"source":"self_report"},
                "learn":[fact("name","Mira",false),fact("skill","origami",false)]}),
            quiet(),
            read_self_name(),
            json!({"choice":"reply","text":"Mira"}),
            read_self_name(),
            json!({"choice":"reply","text":"Mira"}),
            read_self_name(),
            quiet(),
            read_self_name(),
            quiet(),
        ],
    );
    say(
        &h,
        &group,
        "intro",
        "101",
        "Hello, my name is Mira. I do origami.",
    );
    say(&h, &group, "other", "101", "Unrelated moonlight.");
    let reply = say(&h, &private, "ask", "101", "我叫什么呀？");
    let request = input_at(&planner, 3);
    let excerpts = &request["chat"]["tool_result"]["excerpts"];
    assert_eq!(excerpts.as_array().unwrap().len(), 1);
    assert_eq!(excerpts[0]["text"], "name = Mira");
    assert!(!request.to_string().contains("origami"));
    assert!(!request.to_string().contains("moonlight"));
    assert_eq!(reply["action"]["text"], "Mira");

    let group_reply = say(&h, &other, "ask-group", "101", "What should you call me?");
    assert_eq!(group_reply["action"]["text"], "Mira");
    let group_input = input_at(&planner, 5);
    assert_eq!(
        group_input["chat"]["tool_result"]["excerpts"][0]["text"],
        "name = Mira"
    );
    assert!(!group_input.to_string().contains("origami"));

    // Same display label, different participant.
    say(&h, &private, "stranger", "202", "What's my name?");
    assert_eq!(
        input_at(&planner, 7)["chat"]["tool_result"]["excerpts"],
        json!([])
    );
    category(&h, "person", "use", false);
    say(&h, &private, "off", "101", "What's my name?");
    assert_eq!(
        input_at(&planner, 9)["chat"]["tool_result"]["excerpts"],
        json!([])
    );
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
