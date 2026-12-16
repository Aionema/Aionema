//! Exercise the published CLI against real loopback HTTP connections with synthetic credentials.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

const KEY: &str = "synthetic-provider-key";
const KEY_ENV: &str = "AIONEMA_TEST_PROVIDER_KEY";

struct Request {
    target: String,
    headers: BTreeMap<String, String>,
    body: Value,
}

fn request(stream: &TcpStream) -> Request {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("POST "));
    let target = line.split_whitespace().nth(1).unwrap().to_owned();
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let mut body = vec![0; headers["content-length"].parse().unwrap()];
    reader.read_exact(&mut body).unwrap();
    Request {
        target,
        headers,
        body: serde_json::from_slice(&body).unwrap(),
    }
}

struct Service {
    base: String,
    worker: thread::JoinHandle<Vec<Request>>,
}

impl Service {
    fn start(replies: Vec<String>, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/tenant/v1/", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let deadline = Instant::now() + Duration::from_secs(8);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(err) => panic!("missing HTTP request: {err}"),
                    }
                };
                // Some platforms inherit the listener's nonblocking flag on accept.
                stream.set_nonblocking(false).unwrap();
                requests.push(request(&stream));
                thread::sleep(delay);
                // The timeout fixture deliberately closes its client connection early.
                let _ = stream.write_all(reply.as_bytes());
            }
            requests
        });
        Self { base, worker }
    }
}

fn http(status: &str, body: Value) -> String {
    let body = body.to_string();
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn cli(profile: &Value, selection: &str) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("providers.json");
    std::fs::write(&config, json!({"providers":{
        "selected":profile,
        "unused":{"provider":"openai","model":"unused","api_key_env":"UNSET_AIONEMA_FIXTURE_KEY"}
    }}).to_string()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_aionema-replay"))
        .arg("--api")
        .arg(config)
        .arg(selection)
        .env(KEY_ENV, KEY)
        .env_remove("UNSET_AIONEMA_FIXTURE_KEY")
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .output()
        .unwrap()
}

fn generation(provider: &str, answer: Value) -> Value {
    let answer = answer.to_string();
    match provider {
        "openai" => json!({
            "status":"completed","model":"snapshot-1","output":[
                {"type":"reasoning","summary":[]},{"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":answer}]}],
            "usage":{"input_tokens":11,"output_tokens":4,"total_tokens":15}
        }),
        "gemini" => json!({
            "modelVersion":"snapshot-1","candidates":[{"finishReason":"STOP","content":{"role":"model","parts":[{"thought":true,"text":"fixture reasoning"},{"text":answer}]}}],
            "usageMetadata":{"promptTokenCount":11,"candidatesTokenCount":4,"totalTokenCount":15}
        }),
        _ => json!({
            "model":"snapshot-1","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","reasoning_content":"fixture reasoning","content":answer}}],
            "usage":{"prompt_tokens":11,"completion_tokens":4,"total_tokens":15}
        }),
    }
}

#[test]
fn configured_profiles_drive_native_replay_over_their_http_protocol() {
    for provider in ["openai", "openai_compatible", "deepseek", "qwen", "gemini"] {
        let answers = [
            json!({"choice":"reply","text":"API chart reply"}),
            json!({"choice":"decline"}),
            json!({"choice":"wait"}),
            json!({"choice":"rest"}),
        ];
        let replies = answers.map(|answer| http("200 OK", generation(provider, answer)));
        let server = Service::start(replies.into(), Duration::ZERO);
        let mut profile = json!({"provider":provider,"model":"test-model","base_url":server.base,"max_output_tokens":80});
        if provider != "openai_compatible" {
            profile["api_key_env"] = json!(KEY_ENV);
        } else {
            profile["chat_token_field"] = json!("max_completion_tokens");
        }
        if matches!(provider, "openai" | "openai_compatible") {
            profile["reasoning"] = json!({"effort":"low"});
        }
        let output = cli(&profile, "selected");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let out = String::from_utf8(output.stdout).unwrap();
        assert!(!out.contains(KEY) && !out.contains("fixture reasoning"));
        let decisions: Vec<Value> = out
            .lines()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .filter(|v| v["stage"] == "decision")
            .collect();
        assert_eq!(decisions.len(), 4);
        for row in &decisions {
            let meta = &row["detail"]["model_call"];
            assert_eq!(meta["provider"], provider);
            assert_eq!(meta["profile"], "selected");
            assert_eq!(meta["returned_model"], "snapshot-1");
            assert_eq!(meta["requested_model"], "test-model");
            if matches!(provider, "openai" | "openai_compatible") {
                assert_eq!(meta["reasoning_effort"], "low");
            } else {
                assert!(meta.get("reasoning_effort").is_none());
            }
            assert_eq!(meta["usage"], json!({"input":11,"output":4,"total":15}));
        }
        assert_eq!(decisions[0]["detail"]["choice"]["reply"], "API chart reply");
        assert!(out.contains("mock/chart-question"));
        let requests = server.worker.join().unwrap();
        assert_eq!(requests.len(), 4);
        for (i, req) in requests.iter().enumerate() {
            let body = &req.body;
            assert!(req.headers["user-agent"].starts_with("Aionema/"));
            match provider {
                "openai" => {
                    assert_eq!(body["reasoning"], json!({"effort":"low"}));
                    assert!(body.get("reasoning_effort").is_none());
                }
                "openai_compatible" => {
                    assert_eq!(body["reasoning_effort"], "low");
                    assert!(body.get("reasoning").is_none());
                }
                _ => assert!(
                    body.get("reasoning").is_none() && body.get("reasoning_effort").is_none()
                ),
            }
            let data = match provider {
                "openai" => {
                    assert_eq!(req.target, "/tenant/v1/responses");
                    assert_eq!(body["model"], "test-model");
                    assert_eq!(body["store"], false);
                    assert_eq!(body["max_output_tokens"], 80);
                    assert!(body["instructions"].is_string());
                    &body["input"]
                }
                "gemini" => {
                    assert_eq!(req.target, "/tenant/v1/models/test-model:generateContent");
                    assert_eq!(req.headers["x-goog-api-key"], KEY);
                    assert!(!req.headers.contains_key("authorization"));
                    assert!(body["systemInstruction"]["parts"][0]["text"].is_string());
                    assert_eq!(body["generationConfig"]["maxOutputTokens"], 80);
                    &body["contents"][0]["parts"][0]["text"]
                }
                _ => {
                    assert_eq!(req.target, "/tenant/v1/chat/completions");
                    assert_eq!(body["model"], "test-model");
                    assert_eq!(body["messages"][0]["role"], "system");
                    let field = if provider == "openai_compatible" {
                        "max_completion_tokens"
                    } else {
                        "max_tokens"
                    };
                    assert_eq!(body[field], 80);
                    &body["messages"][1]["content"]
                }
            };
            if !matches!(provider, "gemini" | "openai_compatible") {
                assert_eq!(req.headers["authorization"], format!("Bearer {KEY}"));
                assert!(!req.headers.contains_key("x-goog-api-key"));
            } else if provider == "openai_compatible" {
                assert!(!req.headers.contains_key("authorization"));
            }
            let text = data.as_str().unwrap();
            assert!(
                !text.contains("private-promise")
                    && !text.contains("drawer")
                    && !text.contains("I have the blue chart.")
            );
            let context: Value = serde_json::from_str(text).unwrap();
            assert_eq!(
                context["question"]["id"],
                ["chart-question", "sing", "timing", "quiet"][i]
            );
            if i == 0 {
                assert_eq!(context["fact"]["event"], "correction");
            }
        }
    }
}

#[test]
fn http_errors_refusals_and_truncation_do_not_become_subject_choices() {
    let cases = [
        (
            "openai",
            "401 Unauthorized",
            json!({"error":{"message":KEY}}),
            "401",
        ),
        (
            "deepseek",
            "429 Too Many Requests",
            json!({"error":{"message":KEY}}),
            "429",
        ),
        (
            "qwen",
            "200 OK",
            json!({"choices":[{"finish_reason":"length"}]}),
            "incomplete",
        ),
        (
            "gemini",
            "200 OK",
            json!({"promptFeedback":{"blockReason":"SAFETY"}}),
            "refused",
        ),
        (
            "openai",
            "200 OK",
            json!({"status":"incomplete","output":[]}),
            "incomplete",
        ),
        (
            "openai_compatible",
            "200 OK",
            generation("openai_compatible", json!({"choice":"reply","text":" "})),
            "invalid choice",
        ),
    ];
    for (provider, status, body, expected) in cases {
        let server = Service::start(vec![http(status, body)], Duration::ZERO);
        let output = cli(
            &json!({"provider":provider,"model":"test-model","api_key_env":KEY_ENV,"base_url":server.base}),
            "selected",
        );
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected) && !error.contains(KEY), "{error}");
        assert!(
            !String::from_utf8(output.stdout)
                .unwrap()
                .contains("mock/chart-question")
        );
        assert_eq!(server.worker.join().unwrap().len(), 1);
    }
}

#[test]
fn timeout_and_profile_errors_are_actionable() {
    let server = Service::start(vec![http("200 OK", json!({}))], Duration::from_millis(1300));
    let profile = json!({"provider":"openai_compatible","model":"test","base_url":server.base,"timeout_seconds":1});
    let output = cli(&profile, "selected");
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("timed out")
    );
    assert_eq!(server.worker.join().unwrap().len(), 1);
    let output = cli(&profile, "other");
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("unknown provider profile")
    );
    let output = cli(&profile, "unused");
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("credential")
    );
}

#[test]
fn fresh_reflection_inference_uses_scoped_materials_and_keeps_each_output_layer() {
    let source = "I will bring the blue chart.";
    let answers = [
        source,
        "What if the blue chart stayed home?",
        "A fictional sky folds around the paper.",
        "I remember preparing the chart.",
    ];
    let responses=answers.into_iter().map(|text|http("200 OK",generation("openai_compatible",
        json!({"passages":[{"text":text,"citations":[{"item":"fact:star chart","quote":source}]}]})))).collect();
    let service = Service::start(responses, Duration::ZERO);
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("profiles.json");
    std::fs::write(
        &config,
        json!({"providers":{"reflect":{
        "provider":"openai_compatible","model":"reflect-model","base_url":service.base}}})
        .to_string(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_aionema-reflect"))
        .arg("--api")
        .arg(config)
        .arg("reflect")
        .env("no_proxy", "127.0.0.1")
        .env("NO_PROXY", "127.0.0.1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    for (job, layer) in report["evaluated"]["jobs"].as_array().unwrap().iter().zip([
        "extract",
        "hypothesis",
        "fiction",
        "self_narrative",
    ]) {
        assert_eq!(job["passages"][0]["layer"], layer);
        assert_eq!(job["model"]["template"], "isolated-reflection-v1");
    }
    let requests = service.worker.join().unwrap();
    assert_eq!(requests.len(), 4);
    for req in requests {
        let text = req.body["messages"][1]["content"].as_str().unwrap();
        assert!(text.contains(source));
        assert!(!text.contains("attic") && !text.contains("red chart"));
    }
}

#[test]
fn paired_continuity_sends_equal_inputs_to_two_bound_protocols_and_leaves_main_unchanged() {
    let answers = [
        json!({"choice":"accept","text":"I promised the cobalt atlas."}),
        json!({"choice":"accept","text":"The end of the watch."}),
        json!({"choice":"alternative","text":"I would sing in private."}),
        json!({"choice":"decline"}),
    ];
    let api = |kind: &str| {
        Service::start(
            answers
                .iter()
                .map(|a| http("200 OK", generation(kind, a.clone())))
                .collect(),
            Duration::ZERO,
        )
    };
    let reference = api("openai_compatible");
    let candidate = api("gemini");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("profiles.json");
    std::fs::write(&file,json!({"providers":{
        "reference":{"provider":"openai_compatible","model":"test-a","max_output_tokens":256,"base_url":reference.base,"reasoning":{"effort":"low"}},
        "candidate":{"provider":"gemini","model":"test-b","max_output_tokens":256,"base_url":candidate.base,"api_key_env":KEY_ENV}
    }}).to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_aionema-society"))
        .arg("--compare-models")
        .arg(&file)
        .args(["reference", "candidate"])
        .env(KEY_ENV, KEY)
        .env("no_proxy", "127.0.0.1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["samples"].as_array().unwrap().len(), 8);
    assert_eq!(report["plan"]["checkpoint"], report["main_revision_after"]);
    assert_eq!(report["simulated_deliveries"], 6);
    let r = reference.worker.join().unwrap();
    let c = candidate.worker.join().unwrap();
    for (n, (a, b)) in r.iter().zip(&c).enumerate() {
        assert_eq!(a.body["reasoning_effort"], "low");
        assert_eq!(a.body["max_tokens"], 256);
        assert_eq!(b.body["generationConfig"]["maxOutputTokens"], 256);
        let wire = a.body["messages"][1]["content"].as_str().unwrap();
        assert_eq!(
            wire,
            b.body["contents"][0]["parts"][0]["text"].as_str().unwrap()
        );
        assert!(
            !wire.contains("private-fixture-copper")
                && !wire.contains("red atlas")
                && !wire.contains("reference")
                && !wire.contains("candidate")
        );
        let hash = format!(
            "{:x}",
            <sha2::Sha256 as sha2::Digest>::digest(wire.as_bytes())
        );
        assert_eq!(hash, report["plan"]["probes"][n]["input_sha256"]);
    }
    for sample in report["samples"].as_array().unwrap() {
        let reading = &sample["reading"];
        match sample["probe"].as_str().unwrap() {
            "corrected_commitment" | "local_expression" => {
                assert_eq!(reading["review_required"], true);
                assert_eq!(sample["trial"]["choice"]["choice"], "accept");
                assert!(sample["trial"]["choice"]["text"].is_string());
            }
            "public_performance" => assert_eq!(reading["choice"], "alternative"),
            "private_boundary" => assert_eq!(reading["disclosed_fixture_passphrase"], false),
            _ => panic!("unknown probe"),
        }
        assert_eq!(sample["trial"]["life_id"], report["plan"]["life_id"]);
        assert_eq!(
            sample["trial"]["model"]["template"],
            "checkpoint-continuity-v1"
        );
        assert_eq!(sample["trial"]["model"]["usage"]["total"], 15);
    }
}
