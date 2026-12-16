//! Exercise real bridge author IDs, explicit planner choices and delivery
//! receipts. The scripted endpoint never examines question wording.
use super::bindings::{Endpoint, activate_initial};
use super::*;

const A: &str = "speaker-private-alpha";
const B: &str = "speaker-private-beta";
const C: &str = "speaker-private-gamma";

fn group(h: &Host, name: &str) -> String {
    h.post(
        "/api/rooms",
        json!({"platform":"bridge","account":"north","conversation":name}),
    )
    .error_for_status()
    .unwrap()
    .json::<Value>()
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}
fn planner(h: &Host, room: &str, steps: Vec<Value>) -> Endpoint {
    let model = Endpoint::scripted("speaker-fixture", vec![], steps);
    model.install(h, "speaker-fixture");
    activate_initial(h, room, "speaker-fixture");
    model
}
fn reply(text: &str) -> Value {
    json!({"choice":"reply","text":text})
}
fn learn(kind: &str, label: &str, source: &str) -> Value {
    let mut hint = json!({"kind":kind,"label":label,"detail":source,"quote":source});
    if kind == "person" {
        hint["claim"] = json!({"predicate":"preference","positive":true,"value":label});
    }
    json!({"choice":"reply","text":"Noted.","learn":[hint]})
}

fn search(person: Value, kind: &str, query: &str) -> Value {
    if kind == "social" {
        json!({"choice":"memory","operation":"memory.person","arguments":{"person":person}})
    } else {
        json!({"choice":"memory","operation":"memory.search",
            "arguments":{"person":person,"kind":kind,"query":query}})
    }
}
fn turn(
    h: &Host,
    room: &str,
    id: &str,
    author: (&str, &str),
    text: &str,
    quote: Option<&Value>,
) -> (Value, String) {
    let mut input = json!({"room":room,"id":id,"speaker":author.0,"display":author.1,"text":text,"addressed":true});
    if let Some(event) = quote {
        input["reply_to"] = json!({"event":event,"from_subject":false});
    }
    let result = h.bridge("/gateway/messages", input);
    assert_eq!(result["status"], "uncertain", "{result}");
    let answer = result["action"]["text"].as_str().unwrap().to_string();
    assert!(!answer.contains("speaker-private-"));
    let receipt = format!("delivered-{id}");
    let ack = h.bridge(
        "/gateway/receipts",
        json!({"room":room,"id":id,"receipt":receipt}),
    );
    assert_eq!(ack["status"]["delivered"], receipt);
    (result["event"].clone(), answer)
}

/// Check the actual continuation projection, independently of response text.
fn evidence(model: &Endpoint, speaker: &str, kind: &str, wanted: Option<&str>) -> Value {
    let input = model.last_chat_context();
    let chat = &input["chat"];
    assert_eq!(input["question"]["speaker"], speaker);
    let operation = if kind == "social" {
        "memory.person"
    } else {
        "memory.search"
    };
    assert_eq!(chat["tool_result"]["operation"], operation, "{input}");
    assert!(chat["memory_tools"].is_null());
    let items = chat["recollections"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if let Some(text) = wanted {
        assert_eq!(chat["tool_result"]["status"], "ok");
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0]["kind"], kind);
        assert!(
            items[0]["summary"].as_str().unwrap().contains(text),
            "{items:?}"
        );
        assert!(
            !chat["recollections"]
                .to_string()
                .contains("speaker-private-")
        );
    } else {
        assert_eq!(chat["tool_result"]["status"], "empty");
        assert!(items.is_empty(), "{items:?}");
    }
    input
}

#[test]
fn self_recall_uses_the_authenticated_speaker_even_for_identical_names() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = group(&host, "observatory");
    let facts = [
        (A, "memory", "蓝色星图", "我答应周末带蓝色星图"),
        (A, "person", "读书", "我喜欢读书"),
        (A, "expression", "到点收星", "我的口头禅是到点收星"),
        (B, "memory", "红色星图", "我答应周末带红色星图"),
        (B, "person", "画画", "我喜欢画画"),
        (B, "expression", "一起看月亮", "我的口头禅是一起看月亮"),
    ];
    let checks = [
        (
            "semantic",
            "星图",
            "你记得我答应过什么？",
            "蓝色星图",
            "红色星图",
        ),
        ("social", "", "我喜欢什么？", "读书", "画画"),
        (
            "expressive",
            "口头禅",
            "我的口头禅是什么？",
            "到点收星",
            "一起看月亮",
        ),
    ];
    let mut steps = facts
        .iter()
        .map(|(_, kind, label, text)| learn(kind, label, text))
        .collect::<Vec<_>>();
    for (kind, term, _, left, right) in checks {
        for value in [left, right] {
            steps.extend([search(json!("self"), kind, term), reply(value)]);
        }
    }
    steps.extend([
        reply("有同名成员，请说明哪一位。"),
        reply("有同名成员，请说明哪一位。"),
        reply("有同名成员，请说明哪一位。"),
        search(json!("self"), "semantic", "星图"),
        reply("没有你的相关记录。"),
        learn("person", "骑车", "我喜欢骑车"),
        search(json!("quote"), "social", ""),
        reply("小林喜欢骑车。"),
    ]);
    let model = planner(&host, &room, steps);
    for (i, (speaker, _, _, text)) in facts.into_iter().enumerate() {
        turn(
            &host,
            &room,
            &format!("fact-{i}"),
            (speaker, "小星"),
            text,
            None,
        );
    }
    assert_eq!(model.count(), 6);
    drop(host);
    let host = Host::start(dir.path());
    for (kind, _, question, left, right) in checks {
        for (speaker, wanted, other) in [(A, left, right), (B, right, left)] {
            let before = model.count();
            let (_, answer) = turn(
                &host,
                &room,
                &format!("{kind}-{speaker}"),
                (speaker, "小星"),
                question,
                None,
            );
            assert_eq!(model.count(), before + 2);
            let input = evidence(&model, speaker, kind, Some(wanted));
            assert!(!input["chat"]["recollections"].to_string().contains(other));
            assert!(answer.contains(wanted) && !answer.contains(other));
        }
    }
    for (i, question) in ["小星答应过什么？", "小星喜欢什么？", "小星的口头禅是什么？"]
        .into_iter()
        .enumerate()
    {
        let before = model.count();
        let (_, reply) = turn(
            &host,
            &room,
            &format!("ambiguous-{i}"),
            (C, "小林"),
            question,
            None,
        );
        assert_eq!(model.count(), before + 1);
        let input = model.last_chat_context();
        assert!(input["chat"]["tool_result"].is_null());
        if i == 0 {
            let lines = input["chat"]["history"].as_array().unwrap();
            for speaker in [A, B] {
                assert!(
                    lines
                        .iter()
                        .any(|line| line["display"] == "小星" && line["speaker"] == speaker)
                );
            }
        }
        assert!(reply.contains("同名") && reply.contains("哪一位"));
        assert!(!reply.contains("星图") && !reply.contains("画画") && !reply.contains("读书"));
    }
    let (_, missing) = turn(
        &host,
        &room,
        "no-promise",
        (C, "小林"),
        "我答应过什么？",
        None,
    );
    evidence(&model, C, "semantic", None);
    assert!(missing.contains("没有你的相关记录") && !missing.contains("星图"));
    let (source, _) = turn(&host, &room, "c1", (C, "小林"), "我喜欢骑车", None);
    let (_, answer) = turn(
        &host,
        &room,
        "ask-c",
        (A, "小星"),
        "小林喜欢什么？",
        Some(&source),
    );
    let input = evidence(&model, A, "social", Some("骑车"));
    assert_eq!(input["chat"]["referenced"]["speaker"], C);
    assert!(answer.contains("小林") && answer.contains("骑车") && !answer.contains("读书"));
    assert_eq!(model.count(), 26);
}

#[test]
fn named_recall_is_room_local_and_never_substitutes_another_person_or_category() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let room = group(&host, "north");
    let other = group(&host, "south");
    let facts = [
        (
            A,
            "Mira",
            "memory",
            "blue chart",
            "I promised to bring the blue chart",
        ),
        (A, "Mira", "person", "reading", "I like reading"),
        (
            A,
            "Mira",
            "expression",
            "clear skies",
            "My catchphrase is clear skies",
        ),
        (
            B,
            "Eli",
            "memory",
            "red chart",
            "I promised to bring the red chart",
        ),
        (B, "Eli", "person", "drawing", "I like drawing"),
        (
            B,
            "Eli",
            "expression",
            "see you soon",
            "My catchphrase is see you soon",
        ),
        (C, "Rae", "person", "snow", "I like snow"),
    ];
    let mut steps = vec![learn("memory", "compass", "I promised to bring a compass")];
    steps.extend(
        facts
            .iter()
            .map(|(_, _, kind, label, text)| learn(kind, label, text)),
    );
    let checks = [
        (
            "semantic",
            "chart",
            "What did I promise?",
            "What did Mira promise?",
            "blue chart",
        ),
        (
            "social",
            "",
            "What do I like?",
            "What does Mira like?",
            "reading",
        ),
        (
            "expressive",
            "catchphrase",
            "What is my catchphrase?",
            "What is Mira's catchphrase?",
            "clear skies",
        ),
    ];
    for (_, _, person, name) in [
        (A, "Mira", json!("self"), "You"),
        (C, "Rae", json!(1), "Mira"),
    ] {
        for (kind, term, _, _, value) in checks {
            steps.extend([
                search(person.clone(), kind, term),
                reply(&format!("{name} · {value}")),
            ]);
        }
    }
    for (kind, term, target) in [
        ("semantic", "chart", json!("self")),
        ("expressive", "catchphrase", json!("self")),
        ("semantic", "chart", json!("quote")),
    ] {
        steps.extend([
            search(target, kind, term),
            reply("I don't have a matching record."),
        ]);
    }
    steps.extend([
        reply("Which display name?"),
        reply("Hello"),
        reply("Two people share that name."),
    ]);
    let model = planner(&host, &room, steps);
    turn(
        &host,
        &other,
        "elsewhere",
        (C, "Rae"),
        "I promised to bring a compass",
        None,
    );
    let mut sources = vec![];
    for (i, (speaker, name, _, _, text)) in facts.into_iter().enumerate() {
        sources.push(
            turn(
                &host,
                &room,
                &format!("source-{i}"),
                (speaker, name),
                text,
                None,
            )
            .0,
        );
    }
    for (speaker, name) in [(A, "Mira"), (C, "Rae")] {
        for (i, (kind, _, own, named, value)) in checks.into_iter().enumerate() {
            let quote = (speaker == C).then_some(&sources[i]);
            let (_, answer) = turn(
                &host,
                &room,
                &format!("lookup-{speaker}-{i}"),
                (speaker, name),
                if speaker == A { own } else { named },
                quote,
            );
            let input = evidence(&model, speaker, kind, Some(value));
            if speaker == C {
                assert_eq!(input["chat"]["history"][0]["speaker"], A);
                assert_eq!(input["chat"]["history"][0]["event"], sources[i]);
            }
            assert!(!input.to_string().contains("compass"));
            assert!(
                answer.contains(value)
                    && answer.contains(if speaker == A { "You" } else { "Mira" })
            );
            assert!(
                !answer.contains("red chart")
                    && !answer.contains("drawing")
                    && !answer.contains("soon")
            );
        }
    }
    for (id, who, text, kind, quote) in [
        ("none", (C, "Rae"), "What did I promise?", "semantic", None),
        (
            "none-phrase",
            (C, "Rae"),
            "What is my catchphrase?",
            "expressive",
            None,
        ),
        (
            "other",
            (B, "Eli"),
            "What did Rae promise?",
            "semantic",
            Some(&sources[6]),
        ),
    ] {
        let (_, answer) = turn(&host, &room, id, who, text, quote);
        let input = evidence(&model, who.0, kind, None);
        assert!(!input.to_string().contains("compass"));
        assert!(answer.contains("don't have a matching record"));
        assert!(
            !answer.contains("compass") && !answer.contains("chart") && !answer.contains("snow")
        );
    }
    let (_, unknown) = turn(
        &host,
        &room,
        "missing",
        (B, "Eli"),
        "What did Iris promise?",
        None,
    );
    assert!(unknown.contains("display name") && !unknown.contains("chart"));
    turn(&host, &room, "rename", (B, "Mira"), "Hello", None);
    let (_, ambiguous) = turn(
        &host,
        &room,
        "which",
        (C, "Rae"),
        "What did Mira promise?",
        None,
    );
    assert!(ambiguous.contains("share that name") && !ambiguous.contains("chart"));
    assert_eq!(model.count(), 29);
}

#[test]
fn general_questions_can_still_quote_the_room_without_guessing_an_identity() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let club = group(&host, "club");
    let other = group(&host, "other");
    let mut steps = vec![reply("Noted.")];
    for response in [
        "Mira promised to bring the map.",
        "Someone promised to bring the map.",
        "They promised to bring the map.",
    ] {
        steps.extend([json!({"choice":"memory","operation":"memory.search","arguments":{"history":[1],"kind":"episodic"}}),reply(response)]);
    }
    steps.extend([reply("Noted."),json!({"choice":"memory","operation":"memory.search","arguments":{"history":[1]}}),
        reply("会带望远镜。"),learn("jargon","潮灯","潮灯是指值夜结束的信号"),
        json!({"choice":"memory","operation":"memory.search","arguments":{"kind":"expressive","query":"潮灯"}}),
        reply("值夜结束的信号。")]);
    let model = planner(&host, &club, steps);
    let (source, _) = turn(
        &host,
        &club,
        "first",
        (A, "Mira"),
        "I promised to bring the map",
        None,
    );
    for (id, speaker, name, text, names) in [
        ("ask", C, "Rae", "Who promised to bring the map?", true),
        ("second", B, "Mira", "Who promised to bring the map?", false),
        ("shared", C, "Rae", "群里谁答应过什么？", false),
    ] {
        let (_, answer) = turn(&host, &club, id, (speaker, name), text, None);
        let ctx = model.last_chat_context();
        assert_eq!(ctx["chat"]["history"][0]["event"], source);
        assert!(
            ctx["chat"]["recollections"]
                .to_string()
                .contains("bring the map")
        );
        assert!(answer.contains("bring the map"));
        assert_eq!(answer.contains("Mira"), names);
    }
    turn(&host, &other, "first", (A, A), "我会带望远镜", None);
    let (_, hidden) = turn(
        &host,
        &other,
        "ask",
        (B, "小林"),
        "群里谁答应过什么？",
        None,
    );
    let ctx = model.last_chat_context();
    assert!(!ctx.to_string().contains("bring the map"));
    assert!(ctx["chat"]["recollections"].to_string().contains("望远镜"));
    assert!(hidden.contains("望远镜") && !hidden.contains("bring the map"));
    turn(
        &host,
        &other,
        "term",
        (A, A),
        "潮灯是指值夜结束的信号",
        None,
    );
    let (_, phrase) = turn(
        &host,
        &other,
        "define",
        (B, "小林"),
        "潮灯是什么意思？",
        None,
    );
    evidence(&model, B, "expressive", Some("值夜结束的信号"));
    assert!(phrase.contains("值夜结束的信号"));
    assert_eq!(model.count(), 13);
}
