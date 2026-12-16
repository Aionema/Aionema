use super::*;
use crate::{
    DialogueLine, EVENT_VERSION, Event, LineRef, SourceKind, Stage, TokenUsage, TopicBasis,
    TopicCandidate, TopicView,
};
use aionema_memory::Fact;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

fn profile(provider: &str) -> Profile {
    serde_json::from_value(json!({"provider":provider,"model":"test-model"})).unwrap()
}

#[test]
fn public_summary_requests_are_opt_in_and_apply_only_to_chat() {
    for (provider, model, field, on) in [
        ("openai", "test-model", "/reasoning/summary", json!("auto")),
        (
            "gemini",
            "gemini-3.1-pro-preview",
            "/generationConfig/thinkingConfig/includeThoughts",
            json!(true),
        ),
    ] {
        for setting in [None, Some(false), Some(true)] {
            for effort in [None, Some(json!({"effort":"low"}))] {
                let profile: Profile=serde_json::from_value(json!({
                    "provider":provider,"model":model,"reasoning_summary":setting,"reasoning":effort,
                })).unwrap();
                profile.endpoint().unwrap();
                let body = profile.turn_request("instructions", "input", true);
                assert_eq!(body.pointer(field), (setting == Some(true)).then_some(&on));
                assert!(
                    profile
                        .turn_request("instructions", "input", false)
                        .pointer(field)
                        .is_none()
                );
                assert!(
                    profile
                        .request("instructions", "input")
                        .pointer(field)
                        .is_none()
                );
                if effort.is_some() {
                    if provider == "openai" {
                        assert_eq!(body["reasoning"]["effort"], "low");
                    } else {
                        assert_eq!(
                            body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
                            "LOW"
                        );
                    }
                }
            }
        }
    }
    for provider in ["openai_compatible", "qwen", "deepseek"] {
        let p: Profile=serde_json::from_value(json!({
            "provider":provider,"model":"test-model","base_url":"https://example.invalid/v1","reasoning_summary":true
        })).unwrap();
        assert!(p.endpoint().is_err());
    }
}

#[test]
fn sampling_and_reasoning_follow_the_selected_wire_protocol() {
    for (provider, model, effort, expected) in [
        (
            "openai",
            "test-model",
            "low",
            json!({"reasoning":{"effort":"low"}}),
        ),
        (
            "openai_compatible",
            "test-model",
            "low",
            json!({"reasoning_effort":"low"}),
        ),
        (
            "openai_compatible",
            "test-model",
            "custom-v1",
            json!({"reasoning_effort":"custom-v1"}),
        ),
        (
            "deepseek",
            "deepseek-flash",
            "none",
            json!({"thinking":{"type":"disabled"}}),
        ),
        (
            "deepseek",
            "deepseek-v4-pro",
            "max",
            json!({"thinking":{"type":"enabled"},"reasoning_effort":"max"}),
        ),
        (
            "qwen",
            "qwen4-max",
            "high",
            json!({"reasoning_effort":"high"}),
        ),
        (
            "qwen",
            "qwen3.8-flash",
            "medium",
            json!({"reasoning_effort":"medium"}),
        ),
        (
            "gemini",
            "models/gemini-3.1-pro-preview",
            "medium",
            json!({"thinkingConfig":{"thinkingLevel":"MEDIUM"}}),
        ),
        (
            "gemini",
            "gemini-4-hydrogen",
            "xhigh",
            json!({"thinkingConfig":{"thinkingLevel":"XHIGH"}}),
        ),
    ] {
        let p: Profile = serde_json::from_value(json!({
            "provider":provider, "model":model, "base_url":"https://example.invalid/v1",
            "reasoning":{"effort":effort}, "temperature":0.5, "top_p":0.97,
        }))
        .unwrap();
        p.endpoint().unwrap();
        let body = p.request("instructions", "input");
        let parameters = if provider == "gemini" {
            assert!(body.get("temperature").is_none() && body.get("top_p").is_none());
            assert!(body.get("reasoning_effort").is_none());
            assert_eq!(body["generationConfig"]["topP"], 0.97);
            &body["generationConfig"]
        } else {
            assert_eq!(body["top_p"], 0.97);
            &body
        };
        assert_eq!(parameters["temperature"], 0.5);
        for key in [
            "thinking",
            "thinkingConfig",
            "reasoning",
            "reasoning_effort",
        ] {
            assert_eq!(parameters.get(key), expected.get(key), "{model} {key}");
        }
    }
}

#[test]
fn invalid_effort_or_sampling_settings_fail_before_credentials_are_resolved() {
    for (provider, model, effort) in [
        ("openai", "test-model", "custom"),
        ("openai", "gpt-4.1-mini", "low"),
        ("openai", "gpt-5.4-2026-03-05", "max"),
        ("openai", "gpt-6-astra", "none"),
        ("openai_compatible", "test-model", ""),
        ("openai_compatible", "test-model", "low high"),
        (
            "openai_compatible",
            "test-model",
            "a12345678901234567890123456789012",
        ),
        ("deepseek", "deepseek-flash", "medium"),
        ("qwen", "qwen-plus", "high"),
        ("qwen", "qwen3.8-2.4t-a95b", "none"),
        ("gemini", "gemini-2.5-flash", "low"),
        ("gemini", "gemini-3-pro-preview", "medium"),
        ("gemini", "gemini-3.1-pro-preview", "minimal"),
    ] {
        let p: Profile = serde_json::from_value(json!({
            "provider":provider, "model":model, "base_url":"https://example.invalid/v1",
            "api_key_env":"TEST_KEY", "reasoning":{"effort":effort}
        }))
        .unwrap();
        assert!(!p.supports_reasoning_effort(effort));
        assert!(matches!(
            ApiModel::connect("fixture", p, vec![], |_| panic!()),
            Err(ProviderError::Config(_))
        ));
    }
    for (top_p, valid) in [(-0.1, false), (0.0, true), (1.0, true), (1.1, false)] {
        let p: Profile =
            serde_json::from_value(json!({"provider":"openai","model":"test-model","top_p":top_p}))
                .unwrap();
        assert_eq!(p.endpoint().is_ok(), valid);
    }
}

#[test]
fn official_endpoints_and_workspace_prefixes_are_preserved() {
    for (provider, expected) in [
        ("openai", "https://api.openai.com/v1/responses"),
        ("deepseek", "https://api.deepseek.com/chat/completions"),
        (
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta/models/test-model:generateContent",
        ),
    ] {
        assert_eq!(profile(provider).endpoint().unwrap().as_str(), expected);
    }
    let mut qwen = profile("qwen");
    assert!(matches!(qwen.endpoint(), Err(ProviderError::Config(_))));
    qwen.base_url = Some("https://example.invalid/compatible-mode/v1/".into());
    assert_eq!(
        qwen.endpoint().unwrap().path(),
        "/compatible-mode/v1/chat/completions"
    );
    let mut g = profile("gemini");
    g.model = "models/test-model".into();
    assert_eq!(
        g.endpoint().unwrap().path(),
        "/v1beta/models/test-model:generateContent"
    );
    g.model = "../other/path".into();
    assert!(g.endpoint().is_err());
    let mut custom = profile("openai_compatible");
    for url in [
        "file:///tmp/test",
        "https://user:pass@example.invalid/v1",
        "https://example.invalid/?key=secret",
        "https://example.invalid/#key",
    ] {
        custom.base_url = Some(url.into());
        assert!(custom.endpoint().is_err());
    }
}

#[test]
fn only_granted_contexts_can_reach_an_http_provider() {
    let group = Scope {
        platform: "synthetic".into(),
        account: "one".into(),
        audience: Audience::Group,
        conversation: "room".into(),
        topic: None,
    };
    let private = Scope {
        audience: Audience::Direct,
        ..group.clone()
    };
    let mut p = profile("openai_compatible");
    p.base_url = Some("http://127.0.0.1:1/v1".into());
    let model = ApiModel::connect("local", p, vec![group.clone()], |_| None).unwrap();
    let mut context = Context {
        persona: None,
        knowledge: vec![],
        chat: None,
        consolidated: Vec::new(),
        question: Event {
            version: EVENT_VERSION,
            id: "ask".into(),
            scope: private.clone(),
            speaker: "mira".into(),
            platform_time: Some(1),
            text: "Who?".into(),
            kind: EventKind::Question {
                key: None,
                addressed: true,
                deadline: 2,
            },
        },
        fact: None,
        dispositions: Vec::new(),
        related: Vec::new(),
    };
    assert!(matches!(model.infer(&context), Err(ProviderError::Scope)));
    context.question.scope = group;
    context.fact = Some(Fact {
        scope: private,
        key: "private".into(),
        value: "private text".into(),
        event: "ev".into(),
        speaker: "mira".into(),
        source: SourceKind::SelfReport,
        valid_from: Some(1),
        recorded_at: 1,
        version: 1,
    });
    assert!(matches!(model.infer(&context), Err(ProviderError::Scope)));
}

#[test]
fn response_parts_usage_and_legacy_decisions_remain_distinct() {
    let openai = profile("openai");
    let body = json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[
        {"type":"output_text","text":"{\"choice\":"},{"type":"output_text","text":"\"silence\"}"}]}]});
    let (choice, meta) = openai.decode("test", wire::TEMPLATE, &body).unwrap();
    assert_eq!(wire::candidate(&choice).unwrap(), Choice::Silence);
    assert_eq!(meta.usage, TokenUsage::default());
    let mut refusal = body;
    refusal["output"][0]["content"] =
        json!([{"type":"refusal","refusal":"fixture provider refusal"}]);
    assert!(matches!(
        openai.decode("test", wire::TEMPLATE, &refusal),
        Err(ProviderError::Refused)
    ));
    let old = json!({"stage":"decision","detail":{"choice":"decline","input_bytes":16}});
    let parsed: Stage = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), old);
}

fn serve_once(server: &TcpListener, path: &str, response: Value) -> Value {
    let (mut socket, _) = server.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, format!("POST {path} HTTP/1.1\r\n"));
    let mut length = 0;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse::<usize>().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = serde_json::from_slice(&body).unwrap();
    let response = response.to_string();
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
    body
}

#[test]
fn budget_quotes_count_the_authorized_full_payload_with_the_selected_protocol() {
    for (provider, path, field) in [
        ("openai", "/v1/responses/input_tokens", "input_tokens"),
        ("gemini", "/v1/models/test-model:countTokens", "totalTokens"),
    ] {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", server.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let body = serve_once(&server, path, json!({field:42}));
            if provider == "openai" {
                assert!(body["instructions"].is_string());
                assert_eq!(body["model"], "test-model");
                assert!(body["input"].as_str().unwrap().contains("Will you sing?"));
                assert!(body.get("store").is_none());
                assert!(body.get("top_p").is_none());
            } else {
                let b = &body["generateContentRequest"];
                assert_eq!(b["generationConfig"]["topP"], 0.42);
                assert_eq!(b["model"], "models/test-model");
                assert!(b["systemInstruction"]["parts"][0]["text"].is_string());
                assert!(
                    b["contents"][0]["parts"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("Will you sing?")
                );
            }
        });
        let mut p = profile(provider);
        p.base_url = Some(base);
        p.top_p = Some(serde_json::Number::from_f64(0.42).unwrap());
        p.api_key_env = Some("TEST_TOKEN".into());
        let scope = Scope {
            platform: "fixture".into(),
            account: "one".into(),
            audience: Audience::Group,
            conversation: "room".into(),
            topic: None,
        };
        let model = ApiModel::connect("fixture", p, vec![scope.clone()], |_| {
            Some("test-key".into())
        })
        .unwrap();
        let ctx = Context {
            persona: None,
            knowledge: vec![],
            chat: None,
            consolidated: Vec::new(),
            question: Event {
                version: 1,
                id: "ask".into(),
                scope,
                speaker: "mira".into(),
                platform_time: Some(1),
                text: "Will you sing?".into(),
                kind: EventKind::Question {
                    key: None,
                    addressed: true,
                    deadline: 10,
                },
            },
            fact: None,
            dispositions: Vec::new(),
            related: Vec::new(),
        };
        assert_eq!(
            model.token_quote(&ctx).unwrap(),
            TokenQuote {
                input: 42,
                max_output: 1024
            }
        );
        worker.join().unwrap();
    }
}

fn chat_scope() -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "qa".into(),
        audience: Audience::Group,
        conversation: "club".into(),
        topic: None,
    }
}

fn chat_context(scope: &Scope) -> Context {
    Context {
        persona: None,
        knowledge: vec![],
        consolidated: vec![],
        fact: None,
        dispositions: vec![],
        related: vec![],
        question: Event {
            version: 1,
            id: "question".into(),
            scope: scope.clone(),
            speaker: "Pat".into(),
            text: "Hello".into(),
            platform_time: None,
            kind: EventKind::Message {
                interaction: None,
                reply_to: None,
                display: "Pat".into(),
                addressed: false,
                deadline: 600,
                media: None,
            },
        },
        chat: Some(crate::ChatView {
            required_retry: false,
            instructions: Default::default(),
            aliases: vec![],
            group_mode: None,
            observed_at_ms: None,
            offset_minutes: None,
            subject_name: "Orbit".into(),
            room_prompt: String::new(),
            tools: vec![],
            tool_result: None,
            recall: None,
            commitments: None,
            pictures: Vec::new(),
            plugin_hints: Vec::new(),
            history: vec![],
            learned: vec![],
            referenced: None,
            thread: None,
            topic: None,
            recall_target: None,
            follow_up_seconds: None,
        }),
    }
}

fn topic_context(scope: &Scope) -> Context {
    let mut c = chat_context(scope);
    c.question.text = "Can we do that tomorrow?".into();
    let chat = c.chat.as_mut().unwrap();
    let mut candidates = Vec::new();
    for (from_subject, speaker, text, basis) in [
        (false, "guest", "Shall we hike?", TopicBasis::Terms),
        (
            true,
            "subject",
            "I could book a campsite.",
            TopicBasis::Recent,
        ),
    ] {
        let event = "earlier".to_owned();
        chat.history.push(DialogueLine {
            interaction: None,
            event: event.clone(),
            scope: scope.clone(),
            speaker: speaker.into(),
            display: "Pat".into(),
            at: 1,
            from_subject,
            text: text.into(),
            media: None,
            initiative: None,
            reply_to: None,
            quote_unavailable: false,
            topic: None,
        });
        candidates.push(TopicCandidate {
            anchor: LineRef {
                event,
                from_subject,
            },
            basis,
        });
    }
    chat.topic = Some(TopicView {
        resolution: TopicResolution::Ambiguous,
        candidates,
    });
    c
}

#[test]
fn topic_input_requires_visible_lines_in_an_unquoted_group_turn() {
    let scope = chat_scope();
    let mut p = profile("openai_compatible");
    p.base_url = Some("http://127.0.0.1:1/v1".into());
    let direct = Scope {
        audience: Audience::Direct,
        ..scope.clone()
    };
    let model =
        ApiModel::connect("fixture", p, vec![scope.clone(), direct.clone()], |_| None).unwrap();
    let c = topic_context(&scope);
    assert!(model.chat_payload(&c).is_ok());
    let rejected =
        |c: &Context| assert!(matches!(model.chat_payload(c), Err(ProviderError::Scope)));
    rejected(&topic_context(&direct));
    let change = |f: fn(&mut crate::ChatView)| {
        let mut bad = c.clone();
        f(bad.chat.as_mut().unwrap());
        rejected(&bad);
    };
    change(|chat| {
        chat.history.pop();
    });
    change(|chat| chat.topic.as_mut().unwrap().candidates[0].anchor.event = "hidden".into());
    change(|chat| {
        let topic = chat.topic.as_mut().unwrap();
        topic.candidates.truncate(1);
        topic.resolution = TopicResolution::Selected;
    });
    change(|chat| chat.history[0].quote_unavailable = true);
    change(|chat| chat.history[0].topic = chat.topic.take());
    change(|chat| {
        let mut line = chat.history[0].clone();
        line.topic = chat.topic.take();
        chat.referenced = Some(line);
    });
    change(|chat| chat.recall_target = Some(crate::RecallTarget::Unknown));
    change(|chat| {
        chat.thread = Some(crate::ThreadView {
            resolution: "unavailable".into(),
            truncated: true,
        })
    });
    let mut bad = c;
    if let EventKind::Message { reply_to, .. } = &mut bad.question.kind {
        *reply_to = Some(crate::ReplyRef {
            event: None,
            platform_message: "gone".into(),
            to_subject: false,
        });
    }
    rejected(&bad);
    bad.question.text.clear();
    bad.question.kind = EventKind::Initiative {
        anchor: "earlier".into(),
        reason: crate::InitiativeKind::FollowUp,
        deadline: 120,
    };
    rejected(&bad);
}

#[test]
fn only_integer_positions_can_confirm_a_host_topic() {
    let mut offered = topic_context(&chat_scope()).chat.unwrap().topic.unwrap();
    let missing = r#"{"choice":"silence"}"#;
    let first = r#"{"choice":"silence","topic":1}"#;
    let selection =
        |answer: &str, hints: Option<&TopicView>| wire::chat_candidate(answer, hints).unwrap().3;
    assert!(selection(first, None).is_none());
    assert!(selection(missing, Some(&offered)).is_none());
    let selected = selection(first, Some(&offered)).unwrap();
    assert_eq!(selected.resolution, TopicResolution::Selected);
    assert_eq!(selected.candidates, offered.candidates[..1]);
    for value in [
        json!("new"),
        json!(null),
        json!(false),
        json!(0),
        json!(-1),
        json!(3),
        json!(u64::MAX),
        json!(1.0),
        json!("1"),
        json!([1]),
        json!("selected"),
        json!({"event":"hidden","speaker":"other","text":"guess","authorized":true}),
    ] {
        let answer = json!({
            "choice":"reply","text":"Hello","topic":value,
            "knowledge":{"topic":"campsite","content":"open","quote":"campsite open"},
            "learn":[{"kind":"jargon","label":"HQ","detail":"campsite","quote":"HQ means campsite"}]
        })
        .to_string();
        let (choice, learning, knowledge, topic, _, _, _, _) =
            wire::chat_candidate(&answer, Some(&offered)).unwrap();
        assert_eq!(choice, Choice::Reply("Hello".into()));
        assert_eq!(learning[0].label, "HQ");
        assert_eq!(knowledge.unwrap().topic, "campsite");
        assert_eq!(topic, None, "{answer}");
    }
    offered.candidates.truncate(1);
    offered.resolution = TopicResolution::Suggested;
    assert!(selection(missing, Some(&offered)).is_none());
    let unclear = r#"{"choice":"sticker","digest":"sample","topic":"unclear"}"#;
    let (choice, _, _, topic, _, _, _, _) = wire::chat_candidate(unclear, Some(&offered)).unwrap();
    assert!(matches!(choice, Choice::Sticker { .. }));
    offered.resolution = TopicResolution::Ambiguous;
    assert_eq!(topic, Some(offered));
}

fn check_topic_planner(scope: &Scope, template: &str, bind: impl Fn(ApiModel) -> ApiModel) {
    let c = topic_context(scope);
    let offered = c.chat.as_ref().unwrap().topic.as_ref().unwrap();
    for selection in [
        json!(2),
        json!({"anchor":{"event":"other","from_subject":true}}),
    ] {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut p = profile("openai");
        p.base_url = Some(format!("http://{}/v1", server.local_addr().unwrap()));
        p.api_key_env = Some("TEST_TOKEN".into());
        let mut model = bind(
            ApiModel::connect("fixture", p, vec![scope.clone()], |_| {
                Some("test-key".into())
            })
            .unwrap(),
        );
        let answer = json!({"choice":"reply","text":"Sure.","topic":selection}).to_string();
        let worker = std::thread::spawn(move || {
            let quote = serve_once(
                &server,
                "/v1/responses/input_tokens",
                json!({"input_tokens":42}),
            );
            let request = serve_once(
                &server,
                "/v1/responses",
                json!({
                    "status":"completed",
                    "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":answer}]}],
                    "usage":{"input_tokens":42,"output_tokens":5,"total_tokens":47}
                }),
            );
            assert_eq!(quote["instructions"], request["instructions"]);
            assert_eq!(quote["input"], request["input"]);
            assert!(
                request["instructions"]
                    .as_str()
                    .unwrap()
                    .contains(wire::TOPIC_RULES)
            );
            serde_json::from_str::<Value>(request["input"].as_str().unwrap()).unwrap()
        });
        assert_eq!(model.token_quote(&c).unwrap().input, 42);
        let plan = model.plan(&c).unwrap();
        let input = worker.join().unwrap();
        assert_eq!(input["chat"]["topic"], json!(offered));
        assert_eq!(input["personality"].is_object(), template.contains("ethos"));
        assert_eq!(plan.choice, Choice::Reply("Sure.".into()));
        let call = plan.model.unwrap();
        assert_eq!(call.template, template);
        assert_eq!(call.usage.total, Some(47));
        assert_eq!(
            plan.topic,
            (selection == 2).then(|| TopicView {
                resolution: TopicResolution::Selected,
                candidates: vec![offered.candidates[1].clone()],
            })
        );
    }
}

#[test]
fn topic_selection_and_reply_share_the_quoted_request_and_usage() {
    check_topic_planner(&chat_scope(), "conversation-topic-v1", |model| model);
}

#[test]
fn timers_have_dedicated_prompts_and_ordinary_wait_guidance_is_opt_in() {
    use crate::InitiativeKind::{FollowUp, Opening};
    let scope = chat_scope();
    let mut profile = profile("openai_compatible");
    profile.base_url = Some("http://127.0.0.1:1/v1".into());
    let model = ApiModel::connect("service", profile, vec![scope.clone()], |_| None).unwrap();
    let mut c = chat_context(&scope);
    let (tag, system, data) = model.chat_payload(&c).unwrap();
    assert_eq!(tag, "conversation-v4");
    assert!(!data.contains("follow_up_seconds"));
    assert!(!system.contains("follow-up planning opportunity"));
    c.chat.as_mut().unwrap().follow_up_seconds = Some(120);
    let (_, system, data) = model.chat_payload(&c).unwrap();
    assert!(data.contains(r#""follow_up_seconds":120"#));
    assert!(system.contains("follow-up planning opportunity after 120 seconds"));
    c.chat.as_mut().unwrap().follow_up_seconds = None;
    c.chat.as_mut().unwrap().thread = Some(crate::ThreadView {
        resolution: "linked".into(),
        truncated: false,
    });
    c.question.speaker = "00000000-0000-4000-8000-000000000001".into();
    c.question.text.clear();
    for (reason, expected_tag, guidance) in [
        (
            FollowUp,
            "initiative-follow-up-v1",
            "previously chose to wait",
        ),
        (
            Opening,
            "initiative-opening-v1",
            "conversation has been quiet",
        ),
    ] {
        c.question.kind = EventKind::Initiative {
            anchor: "earlier".into(),
            reason,
            deadline: 120,
        };
        let (tag, system, data) = model.chat_payload(&c).unwrap();
        assert_eq!(tag, expected_tag);
        assert!(system.contains(guidance));
        assert!(
            system.contains("internal host timer") && system.contains("Do not invent messages")
        );
        assert!(system.contains("The other choices end this opportunity"));
        assert!(!system.contains("The incoming message is a reply"));
        let payload: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(payload["question"]["text"], "");
    }
}

#[cfg(feature = "ethos5m")]
#[test]
fn every_provider_gets_only_the_personality_summary_for_its_own_chat_turn() {
    use crate::{ethos::daily::Readout, store::personality::PersonalityBasis};
    let scope = chat_scope();
    let basis = PersonalityBasis {
        life: serde_json::from_str("\"00000000-0000-4000-8000-000000000001\"").unwrap(),
        scope: scope.clone(),
        event: "question".into(),
        version: 1,
        revision: 7,
        binding_sha256: "secret-asset-pin".into(),
    };
    let signal = Readout {
        affect: [0.5, -0.5, 0.2, 0., 0.1, -0.2, 0.8, -0.3],
        change: [0.25; 8],
        observations: 3,
        recalled: 2,
        state_sha256: "secret-state-hash".into(),
    };
    check_topic_planner(&scope, "conversation-topic-ethos-v1", |model| {
        model.with_personality(basis.clone(), &signal).unwrap()
    });
    let c = chat_context(&scope);
    for provider in ["openai", "openai_compatible", "deepseek", "qwen", "gemini"] {
        let mut p = profile(provider);
        p.api_key_env = Some("TEST_TOKEN".into());
        p.base_url = Some("http://127.0.0.1:1/v1".into());
        let model = ApiModel::connect("service", p, vec![scope.clone()], |_| {
            Some("test-key".into())
        })
        .unwrap()
        .with_personality(basis.clone(), &signal)
        .unwrap();
        let (tag, system, data) = model.chat_payload(&c).unwrap();
        assert_eq!(tag, "conversation-ethos-v1");
        assert!(system.contains("external planner") && system.contains("You make the decision"));
        let doc: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(doc["personality"]["affect"]["positive_affect"], 0.5);
        assert_eq!(doc["personality"]["change"]["stress"], 0.25);
        assert_eq!(doc["personality"].as_object().unwrap().len(), 3);
        assert_eq!(doc["personality"]["affect"].as_object().unwrap().len(), 8);
        let body = model.profile.request(&system, &data).to_string();
        assert!(body.contains("ethos5m"));
        for internal in [
            "secret-state-hash",
            "secret-asset-pin",
            "attention_logit",
            "state_sha256",
            "plastic_matrix",
            "candidate_scores",
        ] {
            assert!(!body.contains(internal));
        }
        let mut other = c.clone();
        other.question.id = "later".into();
        assert!(matches!(
            model.chat_payload(&other),
            Err(ProviderError::Scope)
        ));
        let mut scheduled = c.clone();
        scheduled.question.speaker = basis.life.to_string();
        scheduled.question.text.clear();
        scheduled.question.kind = EventKind::Initiative {
            anchor: "earlier".into(),
            reason: crate::InitiativeKind::FollowUp,
            deadline: 120,
        };
        let (tag, system, data) = model.chat_payload(&scheduled).unwrap();
        assert_eq!(tag, "initiative-follow-up-ethos-v1");
        assert!(system.contains("previously chose to wait"));
        let doc: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(doc["personality"]["affect"]["positive_affect"], 0.5);
        assert!(!data.contains("secret-state-hash") && !data.contains("secret-asset-pin"));
        other.question.id = "question".into();
        other.question.scope.audience = Audience::Direct;
        assert!(matches!(
            model.chat_payload(&other),
            Err(ProviderError::Scope)
        ));
    }
}

mod group_review_tests;
mod memory_tools;
