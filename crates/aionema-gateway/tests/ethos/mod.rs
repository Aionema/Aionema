use super::*;
fn source_planner(h: &Host, room: &str, term: &str) -> bindings::Endpoint {
    let model = bindings::Endpoint::scripted(
        "ethos-fixture",
        vec![],
        vec![
            json!({"choice":"silence","learn":[{"kind":"memory","label":term,"quote":term,"detail":term}]}),
        ],
    );
    model.install(h, "ethos-fixture");
    bindings::activate_initial(h, room, "ethos-fixture");
    model
}
use aionema_life::ethos::{PARAMETER_COUNT, PARAMETERS};
use sha2::{Digest, Sha256};

// Deterministic format fixture. The action bias makes reply rank ahead of wait.
fn bundle(root: &Path) {
    let mut params = serde_json::Map::new();
    let mut data = vec![0u8; PARAMETER_COUNT * 4];
    let mut cursor = 0;
    for spec in PARAMETERS {
        let n = spec.shape.iter().product::<usize>() * 4;
        params.insert(
            spec.name.into(),
            json!({"dtype":"F32","shape":spec.shape,"data_offsets":[cursor,cursor+n]}),
        );
        if spec.name == "action_type.bias" {
            data[cursor + 8..cursor + 12].copy_from_slice(&1f32.to_le_bytes());
        }
        cursor += n;
    }
    let mut header = serde_json::to_vec(&params).unwrap();
    header.resize(header.len().next_multiple_of(8), b' ');
    let mut bytes = Vec::with_capacity(8 + header.len() + data.len());
    bytes.extend_from_slice(&(header.len() as u64).to_le_bytes());
    bytes.extend(header);
    bytes.extend(data);
    let digest = format!("{:x}", Sha256::digest(&bytes));
    std::fs::write(root.join("model.safetensors"), bytes).unwrap();
    std::fs::write(root.join("manifest.json"),serde_json::to_vec(&json!({
        "model_id":"synthetic-gateway-test","architecture":"GRU-multiscale-delta-plasticity","parameter_count":PARAMETER_COUNT,
        "state_schema":"ethos-state-v1","feature_schema":"ethos-event-v1","action_schema":"ethos-action-v1",
        "dtype":{"weights":"float32","state":"float32"},"state_shapes":{"f":[384],"a":[128],"p":[320],"i":[192],"P":[128,128]},
        "artifacts":{"model.safetensors":digest}
    })).unwrap()).unwrap();
}

fn sample(steps: usize) -> Value {
    let events: Vec<_> = (1..=steps)
        .map(|i| {
            json!({"id":format!("synthetic-{i}"),"sequence":i,"mode":"active","dt_seconds":1.0,
        "x":vec![0.;512],"caps":[0.03,0.,1.0]})
        })
        .collect();
    let candidates: Vec<_> = [1, 2]
        .into_iter()
        .map(|type_id| {
            let mut features = vec![0.; 416];
            features[384 + type_id] = 1.;
            json!({"features":features,"type_id":type_id,"valid":true})
        })
        .collect();
    json!({"events":events,"candidates":candidates})
}
fn text_sample() -> Value {
    json!({
        "events":[
            {"sequence":1,"id":"first","kind":"observation","text":"北坡是集合地点。","dt_seconds":0,"remember":true},
            {"sequence":2,"id":"second","kind":"observation","text":"我们在哪儿见？","dt_seconds":60}
        ],
        "candidates":[{"type_id":1},{"type_id":2,"text":"北坡见。"}]
    })
}
fn post_probe(host: &Host, url: &str, branch: &str, body: &Value) -> Response {
    host.client
        .post(url)
        .header("cookie", &host.cookie)
        .header("x-aionema-request", "console")
        .header("x-aionema-branch", branch)
        .json(body)
        .send()
        .unwrap()
}

#[test]
fn configured_probe_requires_current_branch_and_returns_local_scores_without_a_mainline_write() {
    let dir = tempfile::tempdir().unwrap();
    let model = tempfile::tempdir().unwrap();
    bundle(model.path());
    let host = Host::with_env(
        dir.path(),
        &[("AIONEMA_ETHOS_BUNDLE", model.path().display().to_string())],
    );
    let state = host.info();
    assert_eq!(state["ethos_probe"], "ready");
    assert_eq!(state["ethos_text_probe"], "unconfigured");
    let health = host
        .client
        .get(format!("{}/health", host.url))
        .send()
        .unwrap()
        .text()
        .unwrap();
    assert!(
        !health.contains("synthetic-gateway-test")
            && !health.contains("ethos")
            && !health.contains("manifest")
    );
    let room = &state["rooms"][0];
    let id = room["id"].as_str().unwrap();
    let path = format!("/api/rooms/{id}/research");
    let url = format!("{}{path}/ethos", host.url);
    let mut body = json!({"life":state["life"],"scope":room["scope"],"experiment":"test-probe","sample":sample(1)});
    assert_eq!(
        host.client
            .post(&url)
            .header("x-aionema-request", "console")
            .json(&body)
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(post_probe(&host, &url, "unknown", &body).status(), 403);
    let _model = source_planner(&host, id, "蓝色星图");
    host.send(id, "basis", "我会把蓝色星图带到集合点", None);
    let started: Value = host
        .post(&format!("{path}/start"), json!({"experiment":"test-probe"}))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let branch = started["session"]["branch"].as_str().unwrap();
    let text_url = format!("{url}/text");
    let mut text = body.clone();
    text["sample"] = text_sample();
    assert_eq!(post_probe(&host, &text_url, "stale", &text).status(), 403);
    assert_eq!(post_probe(&host, &text_url, branch, &text).status(), 503);
    text["sample"]["events"][0]["kind"] = json!("sensitive-synthetic-input");
    let rejected = post_probe(&host, &text_url, branch, &text);
    assert_eq!(rejected.status(), 422);
    assert!(
        !rejected
            .text()
            .unwrap()
            .contains("sensitive-synthetic-input")
    );
    let db = aionema_runtime::store::Ledger::open_read_only(aionema_gateway::life_path(dir.path()))
        .unwrap();
    let before = db.snapshot().unwrap();
    let r: Value = post_probe(&host, &url, branch, &body)
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(
        r["final_ranking"][0],
        json!({"candidate_index":1,"type_id":2,"score":1.0})
    );
    assert_eq!(r["ranks"][0]["type_id"], 2);
    assert_eq!(r["ranks"][0]["ranking"], r["final_ranking"]);
    assert!(r.get("traces").is_none());
    assert_eq!(r["state_sha256"].as_str().unwrap().len(), 64);
    assert_eq!(r["branch"], branch);
    assert_eq!(db.snapshot().unwrap(), before);
    for field in [
        "sample",
        "heads",
        "z",
        "state",
        "checkpoint",
        "events_payload",
    ] {
        assert!(r.get(field).is_none());
    }
    let mut id_mismatch = body.clone();
    id_mismatch["life"] = json!(uuid::Uuid::new_v4());
    assert_eq!(post_probe(&host, &url, branch, &id_mismatch).status(), 403);
    id_mismatch = body.clone();
    id_mismatch["scope"]["account"] = json!("other");
    assert_eq!(post_probe(&host, &url, branch, &id_mismatch).status(), 403);
    id_mismatch = body.clone();
    id_mismatch["experiment"] = json!("changed");
    assert_eq!(post_probe(&host, &url, branch, &id_mismatch).status(), 403);
    assert_eq!(post_probe(&host, &url, "stale", &body).status(), 403);
    let mut unsupported = body.clone();
    unsupported["sample"]["model_path"] = json!("not accepted");
    assert!(
        post_probe(&host, &url, branch, &unsupported)
            .status()
            .is_client_error()
    );
    unsupported = body.clone();
    unsupported["sample"]["events"][0]["caps"][1] = json!(0.001);
    assert_eq!(post_probe(&host, &url, branch, &unsupported).status(), 400);
    unsupported = body.clone();
    unsupported["sample"]["events"][0]["mode"] = json!("self_reflection");
    assert_eq!(post_probe(&host, &url, branch, &unsupported).status(), 400);
    unsupported = body.clone();
    unsupported["sample"] = sample(9);
    assert_eq!(post_probe(&host, &url, branch, &unsupported).status(), 400);
    unsupported = body.clone();
    unsupported["sample"]["events"][0]["id"] = json!("x".repeat(262144));
    assert_eq!(post_probe(&host, &url, branch, &unsupported).status(), 413);
    host.post(&format!("{path}/close"), json!({}))
        .error_for_status()
        .unwrap();
    body["sample"] = sample(1);
    assert_eq!(post_probe(&host, &url, branch, &body).status(), 403);
}

#[test]
fn rejected_encoder_keeps_preencoded_ranking_available_and_separates_input_types() {
    let dir = tempfile::tempdir().unwrap();
    let model = tempfile::tempdir().unwrap();
    let invalid = tempfile::tempdir().unwrap();
    bundle(model.path());
    let host = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_ETHOS_BUNDLE", model.path().display().to_string()),
            ("AIONEMA_ETHOS_E5", invalid.path().display().to_string()),
        ],
    );
    let state = host.info();
    assert_eq!(state["ethos_probe"], "ready");
    assert_eq!(state["ethos_text_probe"], "invalid");
    let room = &state["rooms"][0];
    let id = room["id"].as_str().unwrap();
    let _model = source_planner(&host, id, "蓝色星图");
    host.send(id, "basis", "我会把蓝色星图带到集合点", None);
    let path = format!("/api/rooms/{id}/research");
    let started: Value = host
        .post(&format!("{path}/start"), json!({"experiment":"fallback"}))
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let branch = started["session"]["branch"].as_str().unwrap();
    let encoded = format!("{}{path}/ethos", host.url);
    let text = format!("{encoded}/text");
    let mut body = json!({"life":state["life"],"scope":room["scope"],"experiment":"fallback","sample":text_sample()});
    let failure = post_probe(&host, &text, branch, &body);
    assert_eq!(failure.status(), 503);
    let diagnostic = failure.text().unwrap();
    assert!(!diagnostic.contains("北坡") && !diagnostic.contains(invalid.path().to_str().unwrap()));
    assert_eq!(post_probe(&host, &encoded, branch, &body).status(), 422);
    body["sample"] = sample(2);
    assert_eq!(post_probe(&host, &text, branch, &body).status(), 422);
    body["sample"]["events"][0]["candidates"] = json!([body["sample"]["candidates"][0]]);
    let result: Value = post_probe(&host, &encoded, branch, &body)
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(result["ranks"][0]["ranking"].as_array().unwrap().len(), 1);
    assert_eq!(result["ranks"][0]["type_id"], 1);
    assert_eq!(result["ranks"][1]["ranking"], result["final_ranking"]);
    assert_eq!(result["ranks"][1]["type_id"], 2);
    assert!(result.get("encoder_revision").is_none());
}

#[test]
fn missing_or_damaged_optional_model_keeps_the_ordinary_console_working() {
    let bad = tempfile::tempdir().unwrap();
    std::fs::write(bad.path().join("manifest.json"), b"{}").unwrap();
    let path = bad.path().display().to_string();
    for (status, env) in [
        ("unconfigured", vec![]),
        ("invalid", vec![("AIONEMA_ETHOS_BUNDLE", path.clone())]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::with_env(dir.path(), &env);
        let state = host.info();
        assert_eq!(state["ethos_probe"], status);
        let room = &state["rooms"][0];
        let id = room["id"].as_str().unwrap();
        let _model = source_planner(&host, id, "蓝色星图");
        host.send(id, "fallback", "我会把蓝色星图带到集合点", None);
        assert!(!host.catalog(id).is_empty());
        let base = format!("/api/rooms/{id}/research");
        let s: Value = host
            .post(
                &format!("{base}/start"),
                json!({"experiment":"availability"}),
            )
            .json()
            .unwrap();
        let r = post_probe(
            &host,
            &format!("{}{base}/ethos", host.url),
            s["session"]["branch"].as_str().unwrap(),
            &json!({"life":state["life"],"scope":room["scope"],"experiment":"availability","sample":sample(1)}),
        );
        assert_eq!(r.status(), 503);
    }
}

#[test]
fn first_use_is_explicit_scoped_and_never_uses_an_arbitrary_url() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let state = host.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let path = format!("/api/rooms/{room}/personality");
    let inspect = || {
        host.get(&path)
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()
    };
    let info = inspect();
    assert_eq!(info["download"]["status"], "not_installed");
    assert_eq!(info["download"]["supported"], true);
    assert_eq!(info["download"]["repo"], "Kohaku2580/ethos-5m-open-v0.1.0");
    assert_eq!(
        info["download"]["e5_repo"],
        "intfloat/multilingual-e5-small"
    );
    assert_eq!(info["download"]["bytes"], 0);
    assert!(info["download"]["total"].as_u64().unwrap() > 470_000_000);
    let mut request =
        json!({"life":state["life"],"version":0,"model_version":0,"enabled":true,"download":true});
    assert_eq!(host.post(&path, request.clone()).status(), 400);
    let mock = source_planner(&host, room, "telescope");
    host.send(room, "source", "I promised to bring the telescope", None);
    assert_eq!(mock.count(), 1);
    assert_eq!(host.post(&path, request.clone()).status(), 409);
    request["model_version"] = json!(1);
    let mut no_install = request.clone();
    no_install.as_object_mut().unwrap().remove("download");
    assert_eq!(host.post(&path, no_install).status(), 400);
    for (field, bad, status) in [
        ("url", json!("http://127.0.0.1:1/untrusted"), 422),
        ("enabled", json!(false), 400),
        ("version", json!(1), 409),
        ("life", json!("00000000-0000-4000-8000-000000000022"), 409),
    ] {
        let mut changed = request.clone();
        changed[field] = bad;
        assert_eq!(host.post(&path, changed).status(), status, "{field}");
    }
    let raw = format!("{}{path}", host.url);
    assert_eq!(
        host.client
            .post(&raw)
            .bearer_auth(BRIDGE)
            .header("x-aionema-request", "console")
            .json(&request)
            .send()
            .unwrap()
            .status(),
        401
    );
    host.post(
        &format!("/api/rooms/{room}/research/start"),
        json!({"experiment":"no-install"}),
    )
    .error_for_status()
    .unwrap();
    assert_eq!(host.post(&path, request).status(), 409);
    assert_eq!(inspect()["enabled"], false);
    assert_eq!(mock.count(), 1);
    assert!(!dir.path().join("models").exists());
}

#[test]
fn manual_configuration_is_never_replaced_by_a_download() {
    let dir = tempfile::tempdir().unwrap();
    let manually_configured = dir.path().join("my-weights");
    std::fs::create_dir(&manually_configured).unwrap();
    let file = manually_configured.join("manifest.json");
    std::fs::write(&file, b"broken but user-owned").unwrap();
    let h = Host::with_env(
        dir.path(),
        &[(
            "AIONEMA_ETHOS_BUNDLE",
            manually_configured.display().to_string(),
        )],
    );
    let state = h.info();
    let room = state["rooms"][0]["id"].as_str().unwrap();
    let mock = super::bindings::Endpoint::with_learning("fixture", vec![]);
    mock.install(&h, "fixture");
    super::bindings::activate_initial(&h, room, "fixture");
    let path = format!("/api/rooms/{room}/personality");
    let status = h.get(&path).json::<Value>().unwrap();
    assert_eq!(status["download"]["supported"], false);
    assert_eq!(status["download"]["status"], "manual");
    assert_eq!(h.post(&path,json!({"life":state["life"],"version":0,"model_version":1,"enabled":true,"download":true})).status(),400);
    assert_eq!(mock.count(), 0);
    assert!(!dir.path().join("models").exists());
    assert_eq!(std::fs::read(file).unwrap(), b"broken but user-owned");
}
