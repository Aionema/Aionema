//! Loopback services and a recording tokenizer compare the actual request
//! with its budget quote. Only synthetic group data crosses the socket.
use super::*;
use crate::{
    meaning::Privacy,
    provider::group_review::{Hold, Input, ReviewModel, Verdict},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn batch() -> Input {
    Input {
        scope: chat_scope(),
        planner: None,
        payload: json!({
            "name":"Vega",
            "persona":{"description":"curious","behavior":"quiet","style":"plain",
                "preferences":[{"label":"maps","score":-20}]},
            "room_prompt":"Use this room's discussion style.",
            "recent":[{"n":-1,"by":0,"text":"Welcome"}],
            "messages":[
                {"n":1,"by":1,"display":"Sky","text":"?!","addressed":true},
                {"n":2,"by":2,"display":"Sky","text":"?!","reply_to":-1,"reply_self":true},
                {"n":3,"by":1,"text":"◇","reply_to":1},
                {"n":4,"by":3,"text":"","reply_to":0,"reply_self":true,"media":true,"truncated":true}
            ]
        }),
    }
}

fn local(server: &TcpListener, provider: &str, limit: u32, scopes: Vec<Scope>) -> ApiModel {
    let mut profile = profile(provider);
    profile.base_url = Some(format!("http://{}/v1", server.local_addr().unwrap()));
    profile.api_key_env = Some("TEST_TOKEN".to_string());
    profile.max_output_tokens = limit.try_into().unwrap();
    profile.temperature = serde_json::Number::from_f64(0.7);
    profile.top_p = serde_json::Number::from_f64(0.3);
    if provider == "openai_compatible" {
        profile.chat_token_field = Some(ChatTokenField::MaxCompletionTokens);
        profile.reasoning = Some(Reasoning {
            effort: "low".into(),
        });
    }
    ApiModel::connect("planner", profile, scopes, |_| {
        Some("synthetic-key".to_string())
    })
    .unwrap()
}

fn chat_reply(answer: &str) -> Value {
    json!({"model":"fixture","choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":answer}}],
        "usage":{"prompt_tokens":77,"completion_tokens":12,"total_tokens":89,"prompt_cache_hit_tokens":5}})
}

struct Count(Arc<Mutex<Vec<Value>>>);
impl RequestTokenizer for Count {
    fn count(&self, model: &str, request: &Value) -> Result<u64, String> {
        assert_eq!(model, "test-model");
        self.0.lock().unwrap().push(request.clone());
        Ok(77)
    }
}

#[test]
fn one_bound_planner_can_choose_differently_for_the_identical_input() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut input = batch();
    input.planner = Some("Original planner instructions.\n第二行".into());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut model = local(
        &server,
        "openai_compatible",
        2048,
        vec![input.scope.clone()],
    )
    .with_tokenizer(Count(seen.clone()));
    let writer_server = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut writer = local(
        &writer_server,
        "openai_compatible",
        128,
        vec![input.scope.clone()],
    );
    writer.label = "writer".into();
    let binding = crate::store::chat_roles::Replyer {
        version: 1,
        target: Some(crate::store::binding::ModelRef {
            name: "writer".into(),
            provider: "openai_compatible".into(),
            model: "test-model".into(),
            generation: "one".into(),
        }),
        invalidated: false,
    };
    model = model.with_replyer(binding, writer).unwrap();
    let worker = std::thread::spawn(move || {
        let path = "/v1/chat/completions";
        let a = serve_once(&server, path, chat_reply(r#"{"choice":"silence"}"#));
        let b = serve_once(
            &server,
            path,
            chat_reply(
                r#"{"choice":"focus","messages":[4,2],"holds":[{"message":3,"privacy":"hold_quoted"}]}"#,
            ),
        );
        assert_eq!(a, b);
        a
    });
    let quote = model.review_quote(&input).unwrap();
    assert_eq!(
        quote,
        TokenQuote {
            input: 77,
            max_output: 512
        }
    );
    let (a, usage) = model.review(&input).unwrap();
    let (b, second) = model.review(&input).unwrap();
    assert_eq!(
        a,
        Some(Verdict {
            focus: vec![],
            holds: vec![]
        })
    );
    assert_eq!(
        b,
        Some(Verdict {
            focus: vec![2, 4],
            holds: vec![Hold {
                message: 3,
                privacy: Privacy::HoldQuoted
            }]
        })
    );
    assert_eq!(usage, second);
    assert_eq!(usage.profile, "planner");
    assert_eq!(usage.template, "conversation-review-v1");
    assert_eq!(usage.max_output_tokens, 512);
    assert_eq!(usage.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(
        usage.usage,
        TokenUsage {
            input: Some(77),
            output: Some(12),
            total: Some(89),
            cached_input: Some(5)
        }
    );
    let sent = worker.join().unwrap();
    assert_eq!(seen.lock().unwrap().as_slice(), std::slice::from_ref(&sent));
    assert_eq!(sent["max_completion_tokens"], 512);
    assert_eq!(sent["temperature"], 0.7);
    assert_eq!(sent["top_p"], 0.3);
    assert_eq!(sent["reasoning_effort"], "low");
    assert_eq!(sent["messages"].as_array().unwrap().len(), 2);
    assert!(
        sent["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with(input.planner.as_deref().unwrap())
    );
    assert_eq!(
        serde_json::from_str::<Value>(sent["messages"][1]["content"].as_str().unwrap()).unwrap(),
        input.payload
    );
    assert!(sent.get("tools").is_none());
    assert_eq!(model.profile.max_output_tokens.get(), 2048);
    model.begin_reply(Some("draft")).unwrap();
    assert!(model.review_quote(&input).is_err());
    assert!(model.review(&input).is_err());
    writer_server.set_nonblocking(true).unwrap();
    assert_eq!(
        writer_server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn malformed_truncated_and_refused_generations_keep_only_usage() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let input = batch();
    let mut model = local(&server, "openai_compatible", 80, vec![input.scope.clone()]);
    let worker = std::thread::spawn(move || {
        for i in 0..4 {
            let mut answer = chat_reply(r#"{"choice":"focus","messages":[1]}"#);
            match i {
                0 => answer["choices"][0]["message"]["content"] = json!("not JSON"),
                1 => answer["choices"][0]["finish_reason"] = json!("length"),
                2 => answer["choices"][0]["message"]["refusal"] = json!("blocked"),
                _ => answer["choices"][0]["message"]["tool_calls"] = json!([{}]),
            }
            serve_once(&server, "/v1/chat/completions", answer);
        }
    });
    for _ in 0..4 {
        let (decision, usage) = model.review(&input).unwrap();
        assert!(decision.is_none());
        assert_eq!(usage.max_output_tokens, 80);
        assert_eq!(usage.usage.total, Some(89));
    }
    worker.join().unwrap();
}

#[test]
fn provider_counters_receive_the_exact_short_prompt_and_no_writer_or_tools() {
    for (provider, counter, endpoint) in [
        ("openai", "/v1/responses/input_tokens", "/v1/responses"),
        (
            "gemini",
            "/v1/models/test-model:countTokens",
            "/v1/models/test-model:generateContent",
        ),
    ] {
        let input = batch();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut model = local(&server, provider, 96, vec![input.scope.clone()]);
        let worker = std::thread::spawn(move || {
            let silence = r#"{"choice":"silence"}"#;
            let response = if provider == "openai" {
                json!({"status":"completed","output":[{"type":"message","role":"assistant",
                        "content":[{"type":"output_text","text":silence}]}],
                    "usage":{"input_tokens":42,"output_tokens":5,"total_tokens":47}})
            } else {
                json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"text":silence}]}}],
                    "usageMetadata":{"promptTokenCount":42,"candidatesTokenCount":5,"totalTokenCount":47}})
            };
            let counted = serve_once(
                &server,
                counter,
                json!({"input_tokens":42,"totalTokens":42}),
            );
            let mut sent = serve_once(&server, endpoint, response);
            if provider == "openai" {
                assert_eq!(sent["max_output_tokens"], 96);
                for field in ["max_output_tokens", "store", "temperature", "top_p"] {
                    sent.as_object_mut().unwrap().remove(field);
                }
                assert_eq!(counted, sent);
            } else {
                assert_eq!(sent["generationConfig"]["maxOutputTokens"], 96);
                sent["model"] = json!("models/test-model");
                assert_eq!(counted["generateContentRequest"], sent);
            }
        });
        assert_eq!(
            model.review_quote(&input).unwrap(),
            TokenQuote {
                input: 42,
                max_output: 96
            }
        );
        let (verdict, usage) = model.review(&input).unwrap();
        assert_eq!(verdict.unwrap().focus, Vec::<usize>::new());
        assert_eq!(usage.usage.total, Some(47));
        worker.join().unwrap();
    }
}

#[test]
fn malformed_or_ungranted_inputs_never_reach_a_tokenizer_or_service() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let input = batch();
    let mut private = input.clone();
    private.scope.audience = Audience::Direct;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut model = local(
        &server,
        "openai_compatible",
        80,
        vec![input.scope.clone(), private.scope.clone()],
    )
    .with_tokenizer(Count(seen.clone()));
    let mut other = input.clone();
    other.scope.account = "not authorized".into();
    let mut denied = vec![private, other];
    for i in 0..12 {
        let mut bad = input.clone();
        let p = &mut bad.payload;
        match i {
            0 => p["messages"] = json!([]),
            1 => p["messages"][1]["n"] = json!(1),
            2 => p["messages"][1]["reply_to"] = json!(3),
            3 => p["recent"][0]["n"] = json!(1),
            4 => p["messages"][1]["sender_id"] = json!("account"),
            5 => p["messages"][1]["media"] = json!({"source":"raw image"}),
            6 => p["persona"]["source"] = json!("raw evidence"),
            7 => p["tools"] = json!([]),
            8 => p["messages"] = json!([{"n":1,"by":1,"text":"single"}]),
            9 => {
                p["recent"] = Value::Array(
                    (-129..0)
                        .map(|i| json!({"n":i,"by":2,"text":"◇"}))
                        .collect(),
                )
            }
            10 => {
                p["persona"]["preferences"] = Value::Array(
                    (0..13)
                        .map(|i| json!({"label":i.to_string(),"score":25}))
                        .collect(),
                )
            }
            _ => {
                p["messages"] =
                    Value::Array((1..=17).map(|n| json!({"n":n,"by":1,"text":"-"})).collect())
            }
        }
        denied.push(bad);
    }
    for bad in denied {
        assert!(model.review_quote(&bad).is_err());
        assert!(model.review(&bad).is_err());
    }
    let mut blocked = model.with_chat_guard(|| false);
    assert!(!blocked.review_current());
    assert!(blocked.review_quote(&input).is_err());
    assert!(blocked.review(&input).is_err());
    assert!(seen.lock().unwrap().is_empty());
    server.set_nonblocking(true).unwrap();
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn changed_assignment_while_waiting_discards_selection_but_preserves_the_meter() {
    let input = batch();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let calls = AtomicUsize::new(0);
    let mut model = local(&server, "openai_compatible", 128, vec![input.scope.clone()])
        .with_chat_guard(move || calls.fetch_add(1, Ordering::SeqCst) == 0);
    let worker = std::thread::spawn(move || {
        serve_once(
            &server,
            "/v1/chat/completions",
            chat_reply(r#"{"choice":"focus","messages":[2]}"#),
        )
    });
    let (verdict, usage) = model.review(&input).unwrap();
    assert!(verdict.is_none());
    assert_eq!(usage.usage.total, Some(89));
    worker.join().unwrap();
}

#[test]
fn the_host_controls_preview_length_and_can_omit_recent_context() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut input = batch();
    let model = local(&server, "openai_compatible", 512, vec![input.scope.clone()])
        .with_tokenizer(Count(seen.clone()));
    let text = "界".repeat(4097);
    for size in [0, 128] {
        let recent: Vec<_> = (-size..0)
            .map(|i| json!({"n":i,"by":2,"text":"◇"}))
            .collect();
        input.payload = json!({"name":"Vega","recent":recent,"messages":[
            {"n":1,"text":text,"by":1},{"n":2,"text":"?","by":2,"reply_to":1}]});
        model.review_quote(&input).unwrap();
        let body = seen.lock().unwrap().pop().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(body["messages"][1]["content"].as_str().unwrap())
                .unwrap(),
            input.payload
        );
    }
}
