use super::*;
use aionema_life::ethos::{PARAMETER_COUNT, assets::load_projection};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, sync::OnceLock};

// Identity on the first 64 axes and a known null space on the remaining axes.
pub(in crate::ethos) fn projection() -> &'static MemoryProjection {
    static PROJECTION: OnceLock<MemoryProjection> = OnceLock::new();
    PROJECTION.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let mut header = serde_json::to_vec(&json!({
            "projection":{"dtype":"F32","shape":[384,64],"data_offsets":[0,384*64*4]}
        }))
        .unwrap();
        header.resize(header.len().next_multiple_of(8), b' ');
        let mut data = (header.len() as u64).to_le_bytes().to_vec();
        data.extend(header);
        for i in 0..384 * 64 {
            data.extend(f32::from(i / 64 == i % 64).to_le_bytes());
        }
        let hash = format!("{:x}", Sha256::digest(&data));
        fs::write(dir.path().join("memory_projection.safetensors"), data).unwrap();
        let manifest = json!({
            "model_id":"fixture", "architecture":"GRU-multiscale-delta-plasticity",
            "parameter_count":PARAMETER_COUNT, "state_schema":"ethos-state-v1",
            "feature_schema":"ethos-event-v1", "action_schema":"ethos-action-v1",
            "dtype":{"state":"float32","weights":"float32"},
            "state_shapes":{"f":[384],"a":[128],"p":[320],"i":[192],"P":[128,128]},
            "artifacts":{"memory_projection.safetensors":hash}
        });
        fs::write(dir.path().join("manifest.json"), manifest.to_string()).unwrap();
        load_projection(dir.path()).unwrap()
    })
}

fn request(texts: &[&str]) -> TextRequest {
    let events: Vec<_> = texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            json!({
                "id":format!("frame-{i}"), "sequence":i+1, "kind":"observation", "text":text,
                "dt_seconds":i*30,"remember":true, "metadata":{"private_chat":1}
            })
        })
        .collect();
    serde_json::from_value(json!({
        "life":"0203ff0c-32a2-4c28-91de-fb8bca535401", "branch":"test",
        "scope":{"platform":"replay","account":"local","audience":"direct","conversation":"a"},
        "events":events
    }))
    .unwrap()
}

fn axis(text: &str) -> ethos::Result<Vec<f32>> {
    let mut row = vec![0.; SEMANTIC];
    match text {
        "zero" => (),
        "inverse" => row[0] = -1.,
        _ => row[text.parse::<usize>().unwrap()] = 3.,
    }
    Ok(row)
}

fn run(input: TextRequest) -> Prepared {
    prepare(input, projection(), &InferenceConfig::default(), axis).unwrap()
}

#[test]
fn causal_selection_switches_only_after_four_prior_commits_and_breaks_ties_by_sequence() {
    let out = run(request(&["0", "1", "2", "3", "4", "4", "2"]));
    for (i, trace) in out.traces.iter().enumerate() {
        assert!(trace.selected.iter().all(|&seq| seq < trace.sequence));
        assert_eq!(trace.available, i);
        assert!(trace.committed);
        let x = &out.request.events[i].x;
        assert_eq!(x[408], 1.);
        assert_eq!(x[409], f32::from(i > 0));
        for index in 0..32 {
            assert_eq!(
                x[416 + index],
                f32::from(matches!(index, 0..=8 | 14 | 24 | 25))
            );
        }
        if i == 0 {
            assert_eq!(trace.strategy, Strategy::None);
            assert!(x[448..].iter().all(|&v| v == 0.));
        } else if i <= 4 {
            assert_eq!(trace.strategy, Strategy::Mean);
            assert_eq!(trace.selected, (1..=i as u64).collect::<Vec<_>>());
            for &v in &x[448..448 + i] {
                assert!((v - 1. / (i as f32).sqrt()).abs() < 1e-6);
            }
        } else {
            assert_eq!(trace.strategy, Strategy::CenteredTop4);
        }
    }
    assert_eq!(out.traces[5].selected, [5, 1, 2, 3]);
    // At frame six the residual is proportional to [1,1,1,-4,1].
    for (value, wanted) in out.request.events[5].x[448..453]
        .iter()
        .zip([1., 1., 1., -4., 1.])
    {
        assert!((value - wanted / 20_f32.sqrt()).abs() < 1e-6);
    }
    let prefix = run(request(&["0", "1", "2", "3", "4", "4"]));
    assert_eq!(prefix.traces, out.traces[..6]);
    assert_eq!(prefix.request.events[5].x, out.request.events[5].x);
}

#[test]
fn degenerate_queries_means_and_null_projections_use_the_training_fallbacks() {
    let out = run(request(&["1", "1", "1", "1", "1", "1", "2"]));
    let tie = &out.traces[5];
    assert_eq!(tie.strategy, Strategy::CosineTop4);
    assert_eq!(tie.selected, [1, 2, 3, 4]);
    assert!(tie.residual_fallback && tie.memory_valid);
    assert_eq!(out.request.events[5].x[449], 1.);
    assert_eq!(out.traces[6].strategy, Strategy::CenteredTop4);
    assert!(out.traces[6].residual_fallback);
    for texts in [vec!["0", "inverse", "2"], vec!["120", "2"]] {
        let out = run(request(&texts));
        assert!(!out.traces.last().unwrap().memory_valid);
        assert!(
            out.request.events.last().unwrap().x[448..]
                .iter()
                .all(|&v| v == 0.)
        );
    }
}

#[test]
fn only_authorized_active_nonempty_vectors_enter_the_request_local_index() {
    let mut input = request(&[" 0 ", "1", "  ", "zero", "2", "3", "4", "5"]);
    input.events[0].remember = false;
    for (event, kind) in input.events.iter_mut().zip([
        TextKind::Observation,
        TextKind::ActionExecuted,
        TextKind::IdleAdvance,
        TextKind::Outcome,
        TextKind::SelfReport,
        TextKind::SelfTick,
        TextKind::ResearchIntervention,
        TextKind::OtherEvent,
    ]) {
        event.kind = kind;
    }
    input.events[3].metadata = EventMetadata {
        observed_outcome_success: Some(0.),
        observed_social_feedback: Some(-0.25),
        ..Default::default()
    };
    input.candidates = serde_json::from_value(json!([
        {"type_id":2, "text":"6", "metadata":{"cost":0,"goal_relevance":0.5,"estimated_latency":1}},
        {"type_id":15, "text":"excluded", "valid":false}
    ]))
    .unwrap();
    let mut config = InferenceConfig::default();
    config.caps_max.slow = 0.01;
    config.caps_max.plastic = 0.5;
    let out = prepare(input, projection(), &config, axis).unwrap();
    assert!(out.request.initial_state.is_none());
    for (i, frame) in out.request.events.iter().enumerate() {
        assert_eq!(frame.caps, if i == 2 { [0.; 3] } else { [0.01, 0., 0.5] });
        assert!(frame.evidence.is_none() && frame.candidates.is_none());
    }
    assert!(!out.traces[0].committed);
    assert_eq!(out.traces[1].available, 0);
    assert_eq!(out.request.events[2].mode, Mode::Idle);
    for index in [2, 3] {
        assert!(!out.traces[index].committed);
        assert_eq!(out.traces[index].available, 1);
        assert_eq!(out.traces[index].strategy, Strategy::None);
    }
    assert_eq!(out.traces[4].selected, [2]);
    assert_eq!(out.traces[7].selected, [2, 5, 6, 7]);
    let outcome = &out.request.events[3].x;
    assert_eq!(&outcome[406..410], &[-0.25, 0., 0., 0.]);
    assert_eq!(&outcome[438..442], &[1.; 4]);
    let features = &out.request.candidates[0].features;
    assert_eq!(features.len(), 416);
    assert_eq!((features[6], features[386]), (1., 1.));
    assert_eq!(&features[400..408], &[0., 0., 0., 0.5, 0., 0., 0., 1.]);
    assert_eq!(&features[408..416], &[1., 0., 0., 1., 0., 0., 0., 1.]);
    assert_eq!(out.request.candidates[1].features, vec![0.; 416]);
    let mut isolated = request(&["1"]);
    isolated.scope.conversation = "b".into();
    assert_eq!(run(isolated).traces[0].available, 0);
}

#[test]
fn visible_metadata_preserves_observed_zeros_signed_ranges_and_exact_v1_coordinates() {
    let mut input = request(&["", "0"]);
    input.events[0].kind = TextKind::Outcome;
    input.events[0].dt_seconds = 3_000_000.;
    input.events[0].metadata = serde_json::from_value(json!({
        "time_phase_sin":-2, "time_phase_cos":0.2, "direct_mention":1, "reply_to_self":0,
        "group_chat":0, "private_chat":1, "self_initiated":0, "observable_novelty":2,
        "goal_relevance":0.3, "partner_reliability_est":-0.4, "observable_action_cost":-1,
        "observed_resource_delta":-0.5, "observed_goal_progress":-0.6,
        "observed_social_feedback":-0.7, "observed_outcome_success":1,
        "past_event_repetition":0.8, "past_failure_rate_est":0.9,
        "observed_resource_sufficiency":0.1, "observed_available_goals_norm":0.2,
        "permitted_candidates_norm":0.4
    }))
    .unwrap();
    input.candidates = serde_json::from_value(json!([{
        "type_id":15, "text":"0", "metadata":{
            "cost":-2, "complexity":0.1, "urgency":0.2, "goal_relevance":0.3,
            "requires_llm":0, "requires_external_effect":1, "relationship_relevance":0.4,
            "estimated_latency":2
        }
    }]))
    .unwrap();
    let out = run(input);
    let x = &out.request.events[0].x;
    assert_eq!(
        &x[384..416],
        &[
            0., 0., 1., 0., 0., 0., 0., 0., 1., -1., 0.2, 1., 0., 0., 1., 0., 1., 0.3, -0.4, 0.,
            -0.5, -0.6, -0.7, 1., 0., 0., 0.8, 0.9, 0.1, 0.2, 0.4, 0.
        ]
    );
    assert_eq!(&x[416..447], &[1.; 31]);
    assert_eq!(x[447], 0.);
    assert_eq!(out.request.events[1].x[384 + 11], 0.);
    assert_eq!(out.request.events[1].x[416 + 11], 0.);
    let c = &out.request.candidates[0].features;
    assert_eq!(c[399], 1.);
    assert_eq!(&c[400..408], &[0., 0.1, 0.2, 0.3, 0., 1., 0.4, 1.]);
    assert_eq!(&c[408..416], &[1.; 8]);
}

#[test]
fn repeated_text_is_new_evidence_only_with_a_new_id_and_explicit_permission() {
    let mut input = request(&["1", "1", "1", "2"]);
    input.events[1].remember = false;
    let out = run(input.clone());
    assert_eq!(out.traces[1].selected, [1]);
    assert_eq!(out.traces[2].selected, [1]);
    assert_eq!(out.traces[3].selected, [1, 3]);
    let again = run(input.clone());
    assert_eq!(again.traces, out.traces);
    let mut repeated = input.events[0].clone();
    repeated.sequence = 5;
    input.events.push(repeated);
    assert!(prepare(input, projection(), &InferenceConfig::default(), axis).is_err());
}

#[test]
fn closed_input_grammar_rejects_spoofed_identity_hidden_state_and_future_labels() {
    let mut base = serde_json::to_value(request(&["1"])).unwrap();
    base["candidates"] = json!([{"type_id":1,"metadata":{}}]);
    for (path, name) in [
        ("", "initial_state"),
        ("/scope", "branch"),
        ("/events/0", "caps"),
        ("/events/0", "active"),
        ("/events/0/metadata", "actor_id"),
        ("/events/0/metadata", "semantic_vec_valid"),
        ("/events/0/metadata", "reserved_v1"),
        ("/candidates/0", "future_outcome"),
        ("/candidates/0/metadata", "training_label"),
    ] {
        let mut value = base.clone();
        value.pointer_mut(path).unwrap()[name] = json!(1);
        assert!(
            serde_json::from_value::<TextRequest>(value).is_err(),
            "{name}"
        );
    }
    base["events"][0]["kind"] = json!("OBSERVATION");
    base["events"][0]
        .as_object_mut()
        .unwrap()
        .remove("remember");
    let req: TextRequest = serde_json::from_value(base).unwrap();
    assert!(!req.events[0].remember);
    assert!(req.candidates[0].valid);
}

#[test]
fn preflight_rejects_invalid_late_fields_and_work_limits_before_encoding() {
    fn rejected(input: TextRequest) {
        assert!(
            prepare(input, projection(), &InferenceConfig::default(), |_| {
                panic!("encoder called before preflight completed")
            })
            .is_err()
        );
    }
    for (key, value) in [
        ("sequence", json!(1)),
        ("id", json!("frame-0")),
        ("dt_seconds", json!(-1)),
        ("kind", json!("idle_advance")),
        ("metadata", json!({"group_chat":1})),
        ("metadata", json!({"direct_mention":0.4})),
        ("metadata", json!({"observed_outcome_success":1})),
    ] {
        let mut input = serde_json::to_value(request(&["1", "2"])).unwrap();
        input["events"][1][key] = value;
        rejected(serde_json::from_value(input).unwrap());
    }
    for values in [
        json!([{"type_id":16}]),
        json!([{"type_id":5,"valid":false}]),
        Value::Array(vec![json!({"type_id":2}); MAX_CANDIDATES + 1]),
    ] {
        let mut input = request(&["1"]);
        input.candidates = serde_json::from_value(values).unwrap();
        rejected(input);
    }
    rejected(request(&[]));
    rejected(request(&["1"; MAX_EVENTS + 1]));
    let mut loss = request(&["1", "1"]);
    loss.events[0].dt_seconds = f32::MAX;
    loss.events[1].dt_seconds = 1.;
    rejected(loss);
    rejected(request(&[&"x".repeat(MAX_TEXT_BYTES + 1)]));
    let text = "x".repeat(MAX_TEXT_BYTES);
    rejected(request(&[text.as_str(); 5]));
}

#[test]
fn malformed_embeddings_or_cancellation_abort_without_a_partial_result() {
    let config = InferenceConfig::default();
    for bad in [vec![0.; 383], vec![f32::NAN; 384], vec![f32::INFINITY; 384]] {
        assert!(prepare(request(&["1"]), projection(), &config, |_| Ok(bad.clone())).is_err());
    }
    let mut calls = 0;
    let result = try_prepare(request(&["1", "2", "3"]), projection(), &config, |text| {
        calls += 1;
        if text == "2" {
            return Err(super::super::Error::Invalid("cancelled"));
        }
        Ok(axis(text)?)
    });
    assert_eq!(calls, 2);
    assert_eq!(result.unwrap_err().to_string(), "cancelled");
    assert_eq!(run(request(&["1"])).traces[0].available, 0);
}
