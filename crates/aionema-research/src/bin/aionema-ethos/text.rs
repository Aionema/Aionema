//! Private, bounded raw-text experiments. No persistent cache, adapter, or model service.
use super::{Result, read};
use aionema_life::ethos::e5::Bundle;
use aionema_runtime::ethos::{
    replay,
    text::{Strategy, TextRequest, prepare},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::path::Path;

pub(super) fn example() -> Value {
    json!({
        "life":"00000000-0000-4000-8000-000000000001",
        "scope":{"platform":"replay","account":"local","audience":"group","conversation":"Observatory","topic":null},
        "branch":"text-demo",
        "events":[
            {"id":"shift","sequence":1,"kind":"observation","text":"The next shift begins at sunrise.",
                "dt_seconds":0,"metadata":{"group_chat":1},"remember":true},
            {"id":"question","sequence":2,"kind":"observation","text":"When does the next shift start?",
                "dt_seconds":45,"metadata":{"group_chat":1,"direct_mention":1}}
        ],
        "candidates":[
            {"type_id":0,"text":"Stay silent."},
            {"type_id":1,"text":"Wait for more information."},
            {"type_id":2,"text":"Tell them when the shift begins."},
            {"type_id":15,"text":"Open an external tool.","valid":false}
        ]
    })
}

pub(super) fn inspect(core: &OsStr, handoff: &OsStr) -> Result<Value> {
    let bundle = Bundle::open(Path::new(core), Path::new(handoff))?;
    Ok(
        json!({"model":bundle.core.descriptor(),"text_frontend":bundle.descriptor,"operators":bundle.core.model().config()}),
    )
}

pub(super) fn run(core: &OsStr, handoff: &OsStr, input: &OsStr, features: bool) -> Result<Value> {
    let req: TextRequest = read(Path::new(input), 1024 * 1024)?;
    let bundle = Bundle::open(Path::new(core), Path::new(handoff))?;
    let prepared = prepare(req, &bundle.projection, bundle.core.model().config(), |t| {
        Ok(bundle.encoder.encode(t)?.embedding)
    })?;
    let mut report = json!({"text_frontend":bundle.descriptor,"retrieval":prepared.traces});
    if features {
        report["features"] = serde_json::to_value(&prepared.request)?;
    }
    let result = replay(&bundle.core, prepared.request, None)?;
    report["model"] = serde_json::to_value(&result.model)?;
    report["checkpoint_sha256"] = json!(result.checkpoint.checksum);
    report["ranks"] = serde_json::to_value(result.ranks)?;
    report["heads"] = serde_json::to_value(result.heads)?;
    Ok(report)
}

#[derive(Deserialize)]
struct Reference {
    revision: String,
    events: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    seq: usize,
    raw_text: String,
    model_input: String,
    input_ids: Vec<u32>,
    semantic_384: Vec<f32>,
    event_512: Vec<f32>,
    eligible_memory_count: usize,
    retrieval_branch: String,
    memory_valid: bool,
    build_args: Arguments,
}
#[derive(Deserialize)]
struct Arguments {
    kind: String,
    delta_time_seconds: f32,
    visible_metadata: Value,
}

fn compare(actual: &[f32], expected: &[f32], width: usize) -> Result<f32> {
    if actual.len() != width || expected.len() != width {
        return Err("unexpected reference vector width".into());
    }
    let mut largest = 0.0f32;
    for (&x, &y) in actual.iter().zip(expected) {
        let delta = (x - y).abs();
        if !delta.is_finite() || delta > 1e-5 + 1e-4 * y.abs() {
            return Err(format!(
                "CPU reference mismatch at coordinate width {width}, absolute error {delta}"
            )
            .into());
        }
        largest = largest.max(delta);
    }
    Ok(largest)
}

/// Check every shipped input ID, semantic coordinate, availability flag and assembled
/// feature. A missing or truncated reference must never count as a successful run.
pub(super) fn verify(core: &OsStr, handoff: &OsStr) -> Result<Value> {
    let bundle = Bundle::open(Path::new(core), Path::new(handoff))?;
    let reference: Reference = serde_json::from_value(bundle.synthetic_reference()?)?;
    if reference.revision != bundle.descriptor.revision || reference.events.len() != 7 {
        return Err("expected the seven CPU fixtures for this E5 revision".into());
    }
    let mut events = vec![];
    for (i, c) in reference.events.iter().enumerate() {
        if i != c.seq
            || c.raw_text.trim().is_empty()
            || c.model_input != format!("query: {}", c.raw_text.trim())
            || c.build_args.kind != "OBSERVATION"
            || c.build_args.delta_time_seconds != 60. * i as f32
            || c.build_args.visible_metadata["private_chat"].as_f64() != Some(1.)
        {
            return Err("inconsistent CPU reference inputs".into());
        }
        events.push(json!({"sequence":i+1, "id":format!("check-{}",i+1),
            "kind":c.build_args.kind, "text":c.raw_text, "dt_seconds":c.build_args.delta_time_seconds,
            "metadata":c.build_args.visible_metadata,"remember":true}));
    }
    let mut doc = example();
    doc["scope"]["audience"] = json!("direct");
    doc["events"] = json!(events);
    doc["candidates"] = json!([]);
    let mut encodings = vec![];
    let p = prepare(
        serde_json::from_value(doc)?,
        &bundle.projection,
        bundle.core.model().config(),
        |t| {
            let v = bundle.encoder.encode(t)?;
            let embedding = v.embedding.clone();
            encodings.push(v);
            Ok(embedding)
        },
    )?;
    if [p.request.events.len(), p.traces.len(), encodings.len()] != [7; 3] {
        return Err("incomplete CPU reference replay".into());
    }
    let mut checks = vec![];
    let mut ids = 0;
    for (index, c) in reference.events.iter().enumerate() {
        let enc = &encodings[index];
        let trace = &p.traces[index];
        let strategy = match trace.strategy {
            Strategy::None => "none",
            Strategy::Mean => "mean_all",
            Strategy::CenteredTop4 => "centered_top4",
            Strategy::CosineTop4 => "cosine_top4",
        };
        if enc.input_ids.as_slice() != std::slice::from_ref(&c.input_ids)
            || trace.available != c.eligible_memory_count
            || trace.available != index
            || trace.memory_valid != c.memory_valid
            || strategy != c.retrieval_branch
        {
            return Err(format!("token or retrieval mismatch at fixture {index}").into());
        }
        ids += c.input_ids.len();
        let sem = compare(&enc.embedding, &c.semantic_384, 384)?;
        let features = compare(&p.request.events[index].x, &c.event_512, 512)?;
        checks.push(
            json!({"fixture":index, "retrieval":strategy, "token_count":c.input_ids.len(),
            "semantic_max_abs":sem,"features_max_abs":features}),
        );
    }
    let result = replay(&bundle.core, p.request, None)?;
    Ok(
        json!({"model":result.model,"text_frontend":bundle.descriptor,"cases":checks,"input_ids":ids,
        "compared":7*(384+512),"checkpoint_sha256":result.checkpoint.checksum}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn example_is_a_bounded_private_experiment_without_action_authority() {
        let req: TextRequest = serde_json::from_value(example()).unwrap();
        assert!(req.events[0].remember);
        assert!(!req.events[1].remember);
        assert!(!req.candidates.last().unwrap().valid);
        let mut altered = example();
        altered["events"][0]["future_outcome"] = json!(true);
        assert!(serde_json::from_value::<TextRequest>(altered).is_err());
    }

    #[test]
    fn verification_rejects_bad_shapes_nonfinite_results_and_outliers() {
        assert!(compare(&[1.], &[1.], 2).is_err());
        assert!(compare(&[f32::NAN], &[1.], 1).is_err());
        assert!(compare(&[1.001], &[1.], 1).is_err());
        assert_eq!(compare(&[1.], &[1.], 1).unwrap(), 0.);
    }
}
