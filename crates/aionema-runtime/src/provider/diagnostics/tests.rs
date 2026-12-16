//! All values are synthetic. Do not print captured strings on failure.
use super::*;
use crate::provider::{
    Audience, Profile, Scope,
    group_review::{Input, ReviewModel},
    tasks::ModelTask,
};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;

fn key() -> String {
    ["fixture", "sensitive", "value"].join("-")
}

fn host(server: &TcpListener, provider: &str) -> ApiModel {
    let profile: Profile = serde_json::from_value(json!({
        "provider":provider,"model":"synthetic-model","api_key_env":"TEST_ONLY",
        "base_url":format!("http://{}/v1",server.local_addr().unwrap()),"timeout_seconds":3
    }))
    .unwrap();
    ApiModel::connect("fixture", profile, vec![scope()], |_| Some(key())).unwrap()
}

fn scope() -> Scope {
    Scope {
        audience: Audience::Group,
        platform: "synthetic".into(),
        account: "one".into(),
        conversation: "garden".into(),
        topic: None,
    }
}

fn serve(server: &TcpListener, status: u16, response: &str, short: bool) {
    let (mut client, _) = server.accept().unwrap();
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&client);
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((field, v)) = line.split_once(':') {
            if field.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let size = response.len() + usize::from(short);
    write!(client,"HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{response}").unwrap();
}

fn no_echo(calls: &[Call], needles: &[&str]) {
    let serialized = serde_json::to_string(calls).unwrap();
    for needle in needles {
        assert!(!serialized.contains(needle), "private value was retained");
    }
}

#[test]
fn nested_text_and_tool_echoes_are_filtered_but_public_summaries_and_metering_remain() {
    let private = key();
    let raw = "synthetic-withheld";
    let quoted =
        json!({"safe":"visible","api_key":private,"access_token":"sample-credential"}).to_string();
    let input = json!({"model":"fixture","messages":[{"content":quoted}],"max_output_tokens":512,
        "reasoning":{"effort":"high","summary":"auto"},
        "header":{"proxyAuthorization":"Bearer secondary-credential","X-Goog-API-KEY":"other-credential"},
        "thinking":{"other":raw},"proxy_url":"http://never.local","headers":{"Authorization":"Basic secondary-credential"}});
    let result = json!({"echo":[private, "sample-credential", "secondary-credential","other-credential"],
        "usage":{"input_tokens":11,"output_tokens":5,"total_tokens":16,"input_tokens_details":{"cached_tokens":3}},
        "output":[{"type":"reasoning","encrypted_content":raw,"content":[{"type":"reasoning_text","text":raw}],
            "summary":[{"type":"summary_text","text":"visible summary"}]}],
        "thought":true,"text":"visible thought summary","thoughtSignature":raw,
        "reasoning_content":raw,"answer":"public answer"});
    let (_, calls) = capture(true, 8192, || {
        record_tool("memory.search", 4, true, &input, &result.to_string())
    });
    assert_eq!(calls.len(), 1);
    no_echo(
        &calls,
        &[
            &private,
            raw,
            "never.local",
            "sample-credential",
            "secondary-credential",
            "other-credential",
            "thoughtSignature",
            "encrypted_content",
            "api_key",
            "Authorization",
        ],
    );
    let call = &calls[0];
    assert!(
        call.ok && call.role == "tool" && call.model == "memory.search" && call.duration_ms == 4
    );
    let request: Value = serde_json::from_str(call.request.as_deref().unwrap()).unwrap();
    let response: Value = serde_json::from_str(call.response.as_deref().unwrap()).unwrap();
    assert!(
        request["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("visible")
    );
    assert!(request["max_output_tokens"] == 512 && request["reasoning"]["effort"] == "high");
    assert!(response["usage"] == result["usage"]);
    assert!(response["output"][0]["summary"] == result["output"][0]["summary"]);
    assert!(response["text"] == result["text"] && response["answer"] == result["answer"]);
}

#[test]
fn collections_are_bounded_and_inactive_scopes_do_not_inherit_the_next_life() {
    let inactive = collector();
    let input = json!({"n":1});
    let output = "雪";
    let call = || record_tool("read", 1, true, &input, output);
    let limit = input.to_string().len() + output.len();
    let (old, calls) = capture(true, limit, || {
        inactive.run(call);
        call();
        call();
        collector()
    });
    assert_eq!(calls.len(), 2);
    assert!(calls[0].request.is_some() && calls[0].response.as_deref() == Some(output));
    assert!(calls[1].request.is_none() && calls[1].response.is_none());
    assert_eq!(calls[1].reason.as_deref(), Some("body_limit"));
    let (_, metadata) = capture(false, limit, || {
        old.run(call);
        for _ in 0..MAX_CALLS + 8 {
            call();
        }
    });
    assert_eq!(metadata.len(), MAX_CALLS);
    assert!(
        metadata
            .iter()
            .all(|c| c.request.is_none() && c.response.is_none())
    );
    assert_eq!(
        metadata.last().unwrap().reason.as_deref(),
        Some("call_limit")
    );
    let (_, empty) = capture(true, 0, || old.run(call));
    assert!(empty.is_empty());
    let (_, zero) = capture(true, 0, call);
    assert_eq!(zero[0].reason.as_deref(), Some("body_limit"));
}

#[test]
fn nested_scopes_and_explicit_worker_transfer_are_isolated() {
    let workers: Vec<_> = (0..4)
        .map(|id| {
            thread::spawn(move || {
                let name = format!("owner-{id}");
                let record = || record_tool(&name, 1, true, &json!({}), "ok");
                let (nested, outer) = capture(true, 1024, || {
                    record();
                    let ticket = collector();
                    thread::scope(|scope| {
                        scope
                            .spawn(|| {
                                record();
                                ticket.run(record);
                                record();
                            })
                            .join()
                            .unwrap();
                    });
                    let (_, nested) = capture(false, 100, || {
                        record_tool("nested", 0, false, &json!({}), "unavailable")
                    });
                    record();
                    nested
                });
                assert_eq!(nested.len(), 1);
                assert!(nested[0].model == "nested" && !nested[0].ok);
                assert_eq!(outer.len(), 3);
                assert!(outer.iter().all(|c| c.model == name));
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
}

#[test]
fn http_errors_truncated_bodies_and_transport_failures_keep_their_original_result() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let model = host(&server, "openai_compatible");
    let worker = thread::spawn(move || {
        serve(&server, 401, &format!("upstream rejected {}", key()), false);
        serve(&server, 429, "service busy", false);
        serve(&server, 200, "invalid document", false);
        serve(&server, 200, "not a complete response", true);
        serve(
            &server,
            200,
            &json!({"choices":[{"finish_reason":"length"}],"usage":{"total_tokens":10}})
                .to_string(),
            false,
        );
    });
    let (_, calls) = capture(true, 4096, || {
        let send = || {
            model.post(
                "other",
                model.endpoint.clone(),
                &json!({"task":"synthetic"}),
            )
        };
        assert!(matches!(send(), Err(ProviderError::Http(401))));
        assert!(matches!(send(), Err(ProviderError::Http(429))));
        assert!(matches!(send(), Err(ProviderError::Response(_))));
        assert!(matches!(send(), Err(ProviderError::Transport)));
        assert!(send().is_ok());
        worker.join().unwrap();
        assert!(matches!(send(), Err(ProviderError::Transport)));
    });
    no_echo(&calls, &[&key(), "127.0.0.1", "not a complete response"]);
    assert_eq!(calls.len(), 6);
    assert!(calls.iter().all(|v| !v.ok && v.request.is_some()));
    assert_eq!(calls[0].status, Some(401));
    assert!(calls[1].response.as_deref() == Some("service busy"));
    assert!(calls[2].response.as_deref() == Some("invalid document"));
    assert_eq!(calls[3].reason.as_deref(), Some("response_incomplete"));
    assert_eq!(calls[4].reason.as_deref(), Some("incomplete"));
    assert_eq!(calls[5].status, None);
    assert_eq!(calls[5].reason.as_deref(), Some("transport"));
}

#[test]
fn real_count_review_planner_and_writer_use_the_same_redacted_capture() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut model = host(&server, "openai");
    let worker = thread::spawn(move || {
        serve(&server, 200, r#"{"input_tokens":22}"#, false);
        for answer in [
            r#"{"choice":"focus","messages":[2]}"#,
            r#"{"choice":"reply","text":"Ready"}"#,
            r#"{"choice":"reply","text":"Ready"}"#,
        ] {
            let reply = json!({"status":"completed","model":"fixture",
                "output":[{"type":"reasoning","encrypted_content":"opaque-internal","summary":[{"type":"summary_text","text":"shown"}]},
                    {"type":"message","role":"assistant","content":[{"type":"output_text","text":answer}]}],
                "echo":key(),"escaped":format!(r#"{{"echo":"{}"}}"#,key().replace('f',r#"\u0066"#)),
                "usage":{"input_tokens":22,"output_tokens":6,"total_tokens":28}});
            serve(&server, 200, &reply.to_string(), false);
        }
    });
    let input = Input {
        scope: scope(),
        planner: None,
        payload: json!({"name":"Vega","recent":[],
        "messages":[{"n":1,"by":1,"text":"First"},{"n":2,"by":2,"text":"Second"}]}),
    };
    let (result, calls) = capture(true, 16 * 1024, || {
        assert_eq!(model.review_quote(&input).unwrap().input, 22);
        let (reply, meter) = model.review(&input).unwrap();
        assert_eq!(meter.usage.total, Some(28));
        assert_eq!(reply.unwrap().focus, vec![2]);
        assert!(model.probe_chat(false).is_ok());
        assert!(model.probe_chat(true).is_ok());
        42
    });
    assert_eq!(result, 42);
    worker.join().unwrap();
    assert_eq!(
        calls.iter().map(|c| c.role.as_str()).collect::<Vec<_>>(),
        ["token_count", "group_review", "planner", "replyer"]
    );
    assert!(
        calls.iter().all(|c| c.ok
            && c.status == Some(200)
            && c.provider == "openai"
            && c.request.is_some())
    );
    assert!(calls[1].response.as_deref().unwrap().contains("shown"));
    no_echo(
        &calls,
        &[
            &key(),
            "sensitive-value",
            "opaque-internal",
            "127.0.0.1",
            "Bearer ",
        ],
    );
}

#[test]
fn vision_and_embedding_observations_require_explicit_thread_transfer() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let model = host(&server, "openai_compatible");
    let worker = thread::spawn(move || {
        serve(&server, 500, "synthetic", false);
        serve(&server, 500, "synthetic", false);
    });
    let (_, calls) = capture(false, 1024, || {
        let handle = collector();
        thread::spawn(move || {
            handle.run(|| {
                assert!(model.probe_task(ModelTask::Vision).is_err());
                assert!(model.probe_task(ModelTask::TextEmbedding).is_err());
            })
        })
        .join()
        .unwrap();
    });
    worker.join().unwrap();
    assert_eq!(
        calls.iter().map(|c| c.role.as_str()).collect::<Vec<_>>(),
        ["vision", "embedding"]
    );
    assert!(
        calls
            .iter()
            .all(|c| c.status == Some(500) && c.request.is_none() && c.response.is_none())
    );
}
