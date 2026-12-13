use super::*;
use aionema_life::Audience;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::Duration;

fn service(provider: &str, model: &str, address: &str, secret: &str) -> ApiModel {
    let profile = serde_json::from_value(json!({
        "provider":provider, "model":model, "api_key_env":"SAMPLE_KEY",
        "base_url":format!("http://{address}/tenant/v1/"), "timeout_seconds":3,
    }))
    .unwrap();
    ApiModel::connect("sample", profile, vec![], |_| Some(secret.into())).unwrap()
}

#[test]
fn native_protocols_keep_inline_images_and_model_paths_distinct() {
    use ModelTask::*;
    let png = sample_png().unwrap();
    let fixture = |provider, id| service(provider, id, "127.0.0.1:1", "fixture");
    let openai = fixture("openai", "vision");
    let body = openai
        .profile
        .task_request(TaskInput::Vision(&png))
        .unwrap();
    assert_eq!(body["store"], false);
    assert_eq!(body["input"][0]["content"][1]["type"], "input_image");
    assert_eq!(
        openai.profile.task_endpoint(TextEmbedding).unwrap().path(),
        "/tenant/v1/embeddings"
    );
    assert!(openai.task_fingerprint(ImageEmbedding).is_err());
    let text = openai
        .profile
        .task_request(TaskInput::TextEmbedding("fixture"))
        .unwrap();
    assert_eq!(
        text,
        json!({"model":"vision","input":"fixture","encoding_format":"float"})
    );
    assert!(
        openai
            .profile
            .task_request(TaskInput::TextEmbedding(&"a".repeat(8193)))
            .is_err()
    );
    assert!(
        openai
            .profile
            .task_request(TaskInput::Vision(b"fake PNG"))
            .is_err()
    );
    let gemini = fixture("gemini", "models/gemini-embedding-2");
    assert_eq!(
        gemini.profile.task_endpoint(ImageEmbedding).unwrap().path(),
        "/tenant/v1/models/gemini-embedding-2:embedContent"
    );
    let body = gemini
        .profile
        .task_request(TaskInput::ImageEmbedding(&png))
        .unwrap();
    assert_eq!(body["model"], "models/gemini-embedding-2");
    let image = &body["content"]["parts"][0]["inlineData"];
    assert_eq!(image["mimeType"], "image/png");
    assert_eq!(image["data"], STANDARD.encode(&png));
    let vision = fixture("gemini", "vision");
    let body = vision
        .profile
        .task_request(TaskInput::Vision(&png))
        .unwrap();
    assert_eq!(body["contents"][0]["parts"][0]["inlineData"], *image);
    assert_eq!(body["generationConfig"]["responseMimeType"], "text/plain");
    assert!(
        fixture("gemini", "gemini-embedding-001")
            .profile
            .task_endpoint(ImageEmbedding)
            .is_err()
    );
    assert!(
        fixture("qwen", "text-embedding-v4")
            .profile
            .task_endpoint(ImageEmbedding)
            .is_err()
    );
    let flash = fixture("deepseek", "deepseek-flash");
    assert!(flash.profile.task_endpoint(TextEmbedding).is_err());
    assert_eq!(
        flash.profile.task_endpoint(Vision).unwrap().path(),
        "/tenant/v1/chat/completions"
    );
}

#[test]
fn task_fingerprints_track_timeout_and_only_relevant_generation_parameters() {
    use ModelTask::*;
    let base = service("openai_compatible", "local", "127.0.0.1:1", "fixture").profile;
    let mut tuned = base.clone();
    tuned.max_output_tokens = 4096.try_into().unwrap();
    tuned.top_p = Some(serde_json::Number::from_f64(0.75).unwrap());
    let png = sample_png().unwrap();
    let original = base.task_request(TaskInput::Vision(&png)).unwrap();
    assert_eq!(original["max_tokens"], 1024);
    assert!(original.get("top_p").is_none());
    let custom = tuned.task_request(TaskInput::Vision(&png)).unwrap();
    assert_eq!(custom["max_tokens"], 4096);
    assert_eq!(custom["top_p"], 0.75);
    assert_ne!(
        base.task_fingerprint(Vision).unwrap(),
        tuned.task_fingerprint(Vision).unwrap()
    );
    for input in [
        TaskInput::TextEmbedding("example"),
        TaskInput::ImageEmbedding(&png),
    ] {
        let task = input.task();
        assert_eq!(
            base.task_fingerprint(task).unwrap(),
            tuned.task_fingerprint(task).unwrap()
        );
        let body = tuned.task_request(input).unwrap();
        assert!(body.get("top_p").is_none() && body.get("max_tokens").is_none());
    }
    tuned = base.clone();
    tuned.timeout_seconds = 42.try_into().unwrap();
    for task in ModelTask::ALL {
        assert_ne!(
            base.task_fingerprint(task).unwrap(),
            tuned.task_fingerprint(task).unwrap()
        );
    }
}

#[test]
fn probes_use_vllm_messages_and_do_not_grant_evidence_access() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap().to_string();
    let model = service("openai_compatible", "clip", &address, "test-secret");
    let worker = std::thread::spawn(move || {
        let (mut socket, _) = server.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        assert_eq!(first, "POST /tenant/v1/embeddings HTTP/1.1\r\n");
        let headers: Vec<_> = reader
            .by_ref()
            .lines()
            .map(Result::unwrap)
            .take_while(|line| !line.is_empty())
            .collect();
        assert!(
            headers
                .iter()
                .any(|h| h.eq_ignore_ascii_case("authorization: Bearer test-secret"))
        );
        let length = headers
            .iter()
            .filter_map(|h| h.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .unwrap()
            .1;
        let mut bytes = vec![0; length.trim().parse().unwrap()];
        reader.read_exact(&mut bytes).unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body.get("input").is_none());
        assert!(!body.to_string().contains("test-secret"));
        let url = &body["messages"][0]["content"][0]["image_url"]["url"];
        assert_eq!(
            *url,
            format!(
                "data:image/png;base64,{}",
                STANDARD.encode(sample_png().unwrap())
            )
        );
        let reply = json!({"model":"clip-r2","data":[{"index":0,"embedding":[0.5,-0.5]}],
            "usage":{"prompt_tokens":42,"total_tokens":42}})
        .to_string();
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
    });
    let pin = model.probe_task(ModelTask::ImageEmbedding).unwrap();
    worker.join().unwrap();
    assert_eq!(pin.dimensions, Some(2));
    assert_eq!(pin.usage.input, Some(42));
    assert_eq!(pin.usage.output, None);
    assert!(pin.preview.is_none());
    let mut rotated = service("openai_compatible", "clip", &address, "rotated");
    assert_eq!(pin.fingerprint, rotated.task_fingerprint(pin.task).unwrap());
    assert_ne!(
        pin.fingerprint,
        rotated.task_fingerprint(ModelTask::TextEmbedding).unwrap()
    );
    let scope = Scope {
        platform: "sample".into(),
        account: "test".into(),
        conversation: "test".into(),
        audience: Audience::Direct,
        topic: None,
    };
    assert!(matches!(
        model.run_task(&scope, &pin, TaskInput::ImageEmbedding(b"")),
        Err(ProviderError::Scope)
    ));
    rotated.scopes.push(scope.clone());
    assert!(matches!(
        rotated.run_task(&scope, &pin, TaskInput::TextEmbedding("fixture")),
        Err(ProviderError::Config(_))
    ));
}

#[test]
fn reject_bad_vectors_and_preserve_missing_usage() {
    for bad in [
        json!([]),
        json!([0, 0]),
        json!([null]),
        json!(["1"]),
        json!([1e100]),
        json!([1e-100]),
        json!(vec![1; MAX_DIMENSIONS + 1]),
    ] {
        let body = json!({"data":[{"embedding":bad}]});
        assert!(decode_embedding(Provider::OpenaiCompatible, &body).is_err());
    }
    let body = json!({"embedding":{"values":[0.25,0.5]},"usageMetadata":{"promptTokenCount":9}});
    let (values, usage, _) = decode_embedding(Provider::Gemini, &body).unwrap();
    assert_eq!(values, vec![0.25, 0.5]);
    assert_eq!(usage.input, Some(9));
    assert_eq!(usage.total, None);
}
