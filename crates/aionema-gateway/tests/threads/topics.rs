//! Test interleaved discussions through normal authenticated chat endpoints.
use super::*;

fn bind(host: &Host, room: &str, choices: Vec<Value>) -> Endpoint {
    host.fixed_group_planning(1);
    let model = Endpoint::scripted(MODEL, vec![], choices);
    model.install(host, MODEL);
    activate_initial(host, room, MODEL);
    model
}

fn send(host: &Host, room: &str, id: &str, member: &str, text: &str) -> Value {
    // All participants have the same display name, including a third observer.
    let mut body = bridge_body(room, id, member, text);
    body["addressed"] = json!(false);
    let response = host.bridge("/gateway/messages", body);
    if response["action"].is_object() {
        confirm(host, room, id);
    }
    response["event"].clone()
}

#[test]
fn the_planner_can_follow_an_older_answer_without_creating_a_platform_quote() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let chat = room(&host, "bridge", "club", "mountain");
    let mut script = vec![json!({"choice":"reply","text":"沿松林小径走。"})];
    script.push(json!({"choice":"silence"}));
    script.push(json!({"choice":"reply","topic":2,"text":"建议穿防滑鞋。",
        "meaning":{"link":"continuation"}}));
    script.push(json!({"choice":"silence","topic":1}));
    let model = bind(&host, &chat, script);
    let root = send(&host, &chat, "gate", "101", "北坡观测站的入口在哪里？");
    let original = anchor(&root, false);
    let answer = anchor(&root, true);
    let music = send(&host, &chat, "music", "202", "乐队排练改到礼堂。");
    let question = send(&host, &chat, "ice", "303", "松林小径会结冰吗？");
    let ctx = model.last_chat_context();
    let c = &ctx["chat"];
    assert_eq!(ctx["question"]["speaker"], "303");
    assert_eq!(ctx["question"]["kind"]["addressed"], false);
    assert!(ctx["question"]["kind"].get("reply_to").is_none());
    assert!(c.get("thread").is_none() && c.get("referenced").is_none());
    assert_eq!(c["topic"]["resolution"], "ambiguous");
    assert_eq!(c["topic"]["candidates"][0]["anchor"], anchor(&music, false));
    assert_eq!(c["topic"]["candidates"][1]["anchor"], answer);
    assert_eq!(c["history"].as_array().unwrap().len(), 3);
    assert_eq!(line(&c["history"], &original)["speaker"], "101");
    assert_eq!(line(&c["history"], &answer)["text"], "沿松林小径走。");
    assert!(has_line(&c["history"], &anchor(&music, false)));
    let sources = accepted(
        host.client
            .get(format!("{}/api/rooms/{chat}/reply-sources", host.url))
            .header("cookie", &host.cookie)
            .query(&[("event", question.as_str().unwrap())])
            .send()
            .unwrap(),
    );
    assert!(
        sources["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"] == root)
    );
    // The full approved short history remains visible. The explicit choice
    // above sets the topic without creating a platform reply or a new grant.
    assert_ne!(
        line(&messages(&host, &chat), &anchor(&question, false))["topic"]["candidates"][0]["anchor"],
        anchor(&music, false)
    );
    let target = anchor(&question, false);
    let transcript = messages(&host, &chat);
    let member = line(&transcript, &target);
    assert!(member.get("reply_to").is_none());
    assert_eq!(member["topic"]["resolution"], "selected");
    assert_eq!(member["topic"]["candidates"][0]["anchor"], answer);
    // Inferred edges do not alter explicit thread membership.
    let thread = accepted(thread_request(&host, &chat, &target));
    assert!(!has_line(&thread["lines"], &answer));
    assert_eq!(model.count(), 3);
    drop(host);
    let host = Host::start(dir.path());
    assert_eq!(messages(&host, &chat), transcript);
    send(&host, &chat, "shoes", "303", "防滑鞋有什么推荐？");
    let next = model.last_chat_context();
    let history = &next["chat"]["history"];
    assert!(
        has_line(history, &answer) && has_line(history, &target),
        "{history}"
    );
    assert!(
        history
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("topic").is_none())
    );
    assert_eq!(model.count(), 4);
    send(&host, &chat, "shoes", "303", "防滑鞋有什么推荐？");
    assert_eq!(model.count(), 4);
}

#[test]
fn ambiguous_clues_can_be_declined_and_explicit_replies_always_win() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let chat = room(&host, "bridge", "club", "public");
    let other = room(&host, "bridge", "club", "separate");
    let model = bind(
        &host,
        &chat,
        vec![
            json!({"choice":"silence"}),
            json!({"choice":"silence"}),
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"Which site do you mean?","topic":"unclear"}),
            json!({"choice":"reply","text":"The other subject.","topic":"new"}),
            json!({"choice":"silence","topic":1}),
        ],
    );
    let n = send(
        &host,
        &chat,
        "north",
        "101",
        "The North Ridge observatory opens on Tuesday.",
    );
    let s = send(
        &host,
        &chat,
        "south",
        "202",
        "The waterfront observatory opens on Friday.",
    );
    send(
        &host,
        &other,
        "hidden",
        "101",
        "The offsite observatory is named Cedar Lodge.",
    );
    let q = send(&host, &chat, "which", "303", "Which observatory is open?");
    let prompt = model.last_chat_context();
    assert!(!prompt.to_string().contains("Cedar Lodge"));
    let candidate = &prompt["chat"]["topic"];
    assert_eq!(candidate["resolution"], "ambiguous", "{prompt}");
    for event in [&n, &s] {
        assert!(
            candidate["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["anchor"] == anchor(event, false))
        );
    }
    let timeline = messages(&host, &chat);
    assert_eq!(line(&timeline, &anchor(&q, false))["topic"], *candidate);
    assert_eq!(
        line(&timeline, &anchor(&q, true))["text"],
        "Which site do you mean?"
    );
    let new = send(&host, &chat, "separate", "303", "That one?");
    assert!(model.last_chat_context()["chat"]["topic"].is_object());
    assert!(
        line(&messages(&host, &chat), &anchor(&new, false))
            .get("topic")
            .is_none()
    );
    let mut explicit = bridge_body(
        &chat,
        "explicit",
        "303",
        "What about the waterfront observatory?",
    );
    explicit["reply_to"] = anchor(&n, false);
    let result = host.bridge("/gateway/messages", explicit);
    let last = model.last_chat_context();
    assert!(last["chat"].get("topic").is_none());
    assert_eq!(last["chat"]["referenced"]["event"], n);
    assert!(!has_line(&last["chat"]["history"], &anchor(&s, false)));
    let timeline = messages(&host, &chat);
    let member = line(&timeline, &anchor(&result["event"], false));
    assert_eq!(member["reply_to"], anchor(&n, false));
    assert!(member.get("topic").is_none());
    assert_eq!(model.count(), 6);
}

#[test]
fn a_signed_recall_removes_the_hint_but_keeps_the_independent_follow_up() {
    let dir = tempfile::tempdir().unwrap();
    with_onebot(dir.path(), |host| {
        let chat = room(host, "onebot", "42", "77");
        let model = bind(
            host,
            &chat,
            vec![
                json!({"choice":"silence"}),
                json!({"choice":"silence"}),
                json!({"choice":"reply","text":"At dusk.","topic":2,"meaning":{"link":"continuation"}}),
                json!({"choice":"silence"}),
            ],
        );
        let send = |id, speaker, text: &str| {
            let mut raw = qq(id, json!(text));
            raw["user_id"] = json!(speaker);
            accepted(signed_qq(host, raw))["event"].clone()
        };
        let root = send(1, 9, "The violet telescope is at pier eleven.");
        send(2, 10, "Rehearsal moved to the auditorium.");
        let next = send(3, 9, "Is the violet telescope available?");
        let offered = model.last_chat_context();
        assert_eq!(
            offered["chat"]["topic"]["candidates"][1]["anchor"],
            anchor(&root, false)
        );
        let target = anchor(&next, false);
        assert_eq!(
            line(&messages(host, &chat), &target)["topic"]["candidates"][0]["anchor"],
            anchor(&root, false)
        );
        let recalled = accepted(signed_qq(
            host,
            json!({"post_type":"notice","notice_type":"group_recall",
            "self_id":42,"group_id":77,"user_id":9,"operator_id":9,"message_id":1,"time":111}),
        ));
        assert_eq!(recalled["recalled"], true);
        let visible = messages(host, &chat);
        assert!(!has_line(&visible, &anchor(&root, false)));
        assert!(line(&visible, &target).get("topic").is_none());
        assert_eq!(
            line(&visible, &anchor(&next, true))["quote_unavailable"],
            true
        );
        send(4, 11, "Where is the violet telescope?");
        let last = model.last_chat_context();
        assert!(
            !last.to_string().contains("pier eleven") && !last.to_string().contains("At dusk.")
        );
        assert_eq!(model.count(), 4);
    });
}

#[test]
fn older_delivered_reply_requires_a_planner_lookup_beyond_the_short_window() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let chat = room(&host, "bridge", "club", "mountain");
    let mut script = vec![json!({"choice":"reply","text":"沿松林小径走。"})];
    script.extend(vec![json!({"choice":"silence"}); 13]);
    script.extend([
        json!({"choice":"memory","operation":"memory.self_history","arguments":{"query":"松林小径","limit":1}}),
        json!({"choice":"reply","text":"建议穿防滑鞋。","memory_citations":[1]})
    ]);
    let model = bind(&host, &chat, script);
    let root = send(&host, &chat, "gate", "101", "北坡观测站的入口在哪里？");
    let answer = anchor(&root, true);
    for index in 0..13 {
        send(
            &host,
            &chat,
            &format!("music-{index}"),
            "202",
            &format!("乐队第{index}场排练"),
        );
    }
    let next = send(&host, &chat, "ice", "303", "还走那条路吗？");
    assert_eq!(model.count(), 16);
    let first: Value = serde_json::from_str(
        model.request(14)["messages"][1]["content"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(first["chat"]["history"].as_array().unwrap().len(), 12);
    assert!(!has_line(&first["chat"]["history"], &answer));
    assert!(!first.to_string().contains("沿松林小径走"));
    let last = model.last_chat_context();
    let evidence = &last["chat"]["recollections"];
    assert_eq!(
        last["chat"]["tool_result"]["operation"],
        "memory.self_history"
    );
    assert_eq!(evidence.as_array().unwrap().len(), 1);
    assert!(
        evidence[0]["summary"]
            .as_str()
            .unwrap()
            .contains("沿松林小径走")
    );
    assert!(!evidence.to_string().contains("乐队"));
    assert!(last["chat"]["referenced"].is_null());
    let records = messages(&host, &chat);
    assert_eq!(
        line(&records, &anchor(&next, true))["text"],
        "建议穿防滑鞋。"
    );
    assert!(line(&records, &anchor(&next, false))["reply_to"].is_null());
    let thread = accepted(thread_request(&host, &chat, &anchor(&next, false)));
    assert!(!has_line(&thread["lines"], &answer));
    let sources = accepted(
        host.client
            .get(format!("{}/api/rooms/{chat}/reply-sources", host.url))
            .header("cookie", &host.cookie)
            .query(&[("event", next.as_str().unwrap())])
            .send()
            .unwrap(),
    );
    assert!(
        sources["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"] == root)
    );
    send(&host, &chat, "ice", "303", "还走那条路吗？");
    assert_eq!(model.count(), 16);
}
