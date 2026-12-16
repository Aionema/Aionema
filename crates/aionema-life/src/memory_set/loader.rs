//! Closed architecture and v4 policy. Bundle provenance and the ONNX file
//! are checked separately by the host.
use super::*;
use crate::ethos::assets;
use serde_json::{Value, json};

pub(super) fn shapes() -> BTreeMap<String, Vec<usize>> {
    let mut tensors = BTreeMap::new();
    let mut layer = |name: &str, input: usize, output: usize| {
        let w = if input == 0 {
            vec![output]
        } else {
            vec![output, input]
        };
        tensors.insert(format!("{name}.weight"), w);
        tensors.insert(format!("{name}.bias"), vec![output]);
    };
    for (name, input, output) in [
        ("input.0", 1584, 512),
        ("input.1", 0, 512),
        ("input.4", 512, 256),
        ("input.5", 0, 256),
        ("relation.0", 32, 64),
        ("relation.2", 64, 24),
        ("final_norm", 0, 256),
        ("base", 256, 3),
        ("past", 9, 256),
        ("personal.0", 512, 128),
        ("personal.2", 128, 1),
        ("pick.0", 774, 256),
        ("pick.2", 256, 1),
        ("stop.0", 514, 128),
        ("stop.2", 128, 1),
    ] {
        layer(name, input, output);
    }
    for (i, width) in STATE_WIDTHS.into_iter().enumerate() {
        layer(&format!("project.{i}"), width, WIDTH);
    }
    for i in 0..3 {
        for name in ["norm1", "norm2"] {
            layer(&format!("blocks.{i}.{name}"), 0, WIDTH);
        }
        layer(&format!("blocks.{i}.ff.0"), WIDTH, 768);
        layer(&format!("blocks.{i}.ff.2"), 768, WIDTH);
    }
    for prefix in ["read_set", "read_person"] {
        for name in ["query_norm", "context_norm"] {
            layer(&format!("{prefix}.{name}"), 0, WIDTH);
        }
    }
    for prefix in [
        "blocks.0",
        "blocks.1",
        "blocks.2",
        "read_set",
        "read_person",
    ] {
        for p in ["q", "k", "v", "o"] {
            layer(&format!("{prefix}.attention.{p}"), WIDTH, WIDTH);
        }
    }
    tensors
}

fn fields(actual: &Value, expected: Value) -> Result<()> {
    for (key, value) in expected.as_object().expect("fixed object") {
        if actual.get(key) != Some(value) {
            return Err(Error(format!("unsupported memory set field {key}")));
        }
    }
    Ok(())
}

const MINIMUM: u64 = 50;
const HEADS: [&str; 6] = ["r", "u", "m", "p", "pick", "stop"];
const SUPPORT: [&str; 13] = [
    "r",
    "u",
    "m",
    "p",
    "pick",
    "stop",
    "empty_margin",
    "mention_threshold",
    "paired_delivery",
    "paired_reversal",
    "personal_scale",
    "personal_scope",
    "selection",
];

/// Only the offline verifier can invoke this model. It has no ranking,
/// installation, dereference or conversion interface.
pub struct ObservationModel(Model);

impl ObservationModel {
    pub fn verify(&self, golden: &[u8]) -> Result<Report> {
        self.0.verify(golden)
    }
}

fn count(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| Error("missing calibration count".into()))
}

fn supported_pair(evidence: &Value, delivered: bool, minimum: u64) -> Result<()> {
    let n = count(
        &evidence[if delivered {
            "delivered_pairs"
        } else {
            "pairs"
        }],
    )?;
    let correct = count(
        &evidence[if delivered {
            "delivered_correct"
        } else {
            "correct"
        }],
    )?;
    require(
        n >= minimum && correct <= n && correct > n / 2,
        "insufficient paired evidence",
    )
}

fn calibrate(c: &Value, observation: bool) -> Result<Calibration> {
    fields(
        c,
        json!({
            "version":4,"calibrated":!observation,"observation_only":observation,
            "decision":"mention > threshold, candidate > STOP","split":"calibration",
            "personal_scope":"mutual-same-goal-v1",
            "personal_status": if observation {"disabled"} else {"enabled"}
        }),
    )?;
    let flags = &c["supported"];
    let declined = c["policy_check"]["declined"]
        .as_array()
        .ok_or_else(|| Error("missing policy result".into()))?;
    require(
        flags.as_object().is_some_and(|m| m.len() == SUPPORT.len())
            && SUPPORT.iter().all(|&key| flags[key].is_boolean())
            && SUPPORT
                .iter()
                .all(|&key| flags[key] == false || !declined.iter().any(|v| v == key))
            && declined.len() == SUPPORT.iter().filter(|&&key| flags[key] == false).count()
            && SUPPORT
                .iter()
                .all(|&key| flags[key] == true || declined.iter().any(|v| v == key))
            && observation != declined.is_empty(),
        "inconsistent calibration support",
    )?;
    for head in HEADS {
        let v = &c["counts"][head];
        let (low, high, total) = (count(&v["low"])?, count(&v["high"])?, count(&v["total"])?);
        require(
            low.checked_add(high).is_some_and(|n| n <= total)
                && (flags[head] == false || low.min(high) >= MINIMUM),
            "insufficient head support",
        )?;
    }
    let minimum = count(&c["reversal"]["minimum_pairs"])?;
    require(minimum >= MINIMUM, "insufficient calibration floor")?;
    if !observation {
        for key in [
            "multi_exact",
            "positive_exact",
            "set_exact",
            "stop_on_empty",
        ] {
            require(
                count(&c["policy_check"]["groups"][key])? >= MINIMUM,
                "insufficient policy evidence",
            )?;
        }
        supported_pair(&c["reversal"], false, minimum)?;
        supported_pair(&c["reversal"], true, minimum)?;
    }
    let number = |x: &Value| {
        x.as_f64()
            .map(|n| n as f32)
            .filter(|n| n.is_finite())
            .ok_or_else(|| Error("invalid calibration scalar".into()))
    };
    let temp = |key: &str| {
        let n = number(&c["temperatures"][key])?;
        require(n.is_normal() && n > 0., "invalid temperature")?;
        Ok::<_, Error>(n)
    };
    let patterns: Vec<u8> = serde_json::from_value(c["patterns"].clone())
        .map_err(|_| Error("invalid calibration patterns".into()))?;
    require(
        patterns.is_empty() == observation
            && patterns.len() <= 64
            && patterns.iter().collect::<HashSet<_>>().len() == patterns.len(),
        "unsupported personality scope",
    )?;
    for n in &patterns {
        require(*n < 64 && n.count_ones() >= 2, "invalid state pattern")?;
        supported_pair(&c["scope_evidence"][n.to_string()], false, minimum)?;
    }
    let personal_scale = number(&c["personal_scale"])?;
    let empty_margin = number(&c["empty_margin"])?;
    let mention_threshold = number(&c["mention_threshold"])?;
    require(
        [personal_scale, empty_margin, mention_threshold]
            .into_iter()
            .all(|v| (0.0..=1.0).contains(&v)),
        "out-of-range calibration",
    )?;
    if observation {
        require(
            personal_scale == 0.
                && empty_margin == 0.
                && mention_threshold == 1.
                && HEADS
                    .iter()
                    .all(|&k| c["temperatures"][k].as_f64() == Some(1.)),
            "observation profile must be neutral",
        )?;
    } else {
        require(
            personal_scale > 0.,
            "missing active personality calibration",
        )?;
    }
    Ok(Calibration {
        temperatures: [temp("r")?, temp("u")?, temp("m")?, temp("p")?],
        pick: temp("pick")?,
        stop: temp("stop")?,
        personal_scale,
        patterns,
        empty_margin,
        mention_threshold,
    })
}

impl Model {
    /// Load only the declared FP32 set model. No files are opened and no
    /// code from the handoff is evaluated. Verify its goldens before use.
    pub fn load(weights: &[u8], model_json: &[u8], calibration: &[u8]) -> Result<Self> {
        Self::load_profile(weights, model_json, calibration, false)
    }

    /// Check a non-deployable observation handoff with the same model ABI.
    /// A valid observation handoff can never be loaded by Model::load.
    pub fn load_observation(
        weights: &[u8],
        model_json: &[u8],
        calibration: &[u8],
    ) -> Result<ObservationModel> {
        Self::load_profile(weights, model_json, calibration, true).map(ObservationModel)
    }

    fn load_profile(
        weights: &[u8],
        model_json: &[u8],
        calibration: &[u8],
        observation: bool,
    ) -> Result<Self> {
        require(
            weights.len() > PARAMETERS * 4
                && weights.len() <= PARAMETERS * 4 + 65536
                && model_json.len() <= 128 * 1024
                && calibration.len() <= 64 * 1024,
            "invalid set model sizes",
        )?;
        let m = assets::document("model.json", model_json)
            .map_err(|_| Error("invalid model JSON".into()))?;
        let c = assets::document("calibration.json", calibration)
            .map_err(|_| Error("invalid calibration JSON".into()))?;
        require(
            m["revision"].as_str().is_some_and(|s| !s.trim().is_empty())
                && m["dropout"]
                    .as_f64()
                    .is_some_and(|p| (0.0..1.0).contains(&p)),
            "invalid revision or dropout",
        )?;
        fields(
            &m,
            json!({
                "model_schema":MODEL_SCHEMA,"feature_schema":FEATURE_SCHEMA,"plan":"Beta.MemoryRanker4M",
                "candidate_width":1584,"relation_width":32,"state_widths":STATE_WIDTHS,
                "past_width":9,"d_model":WIDTH,"heads":8,"set_layers":3,"ffn":768,"cross_layers":2,
                "relation_hidden":64,"max_candidates":MAX_CANDIDATES,"max_picks":MAX_PICKS,
                "layer_norm_eps":1e-5,"activation":"silu","trainable_parameters":PARAMETERS,
                "export_tensors":TENSORS,"export_dtype":"F32","output_heads":["r","u","m","p"],
                "attention":{"bias_order":"layer,head,receiver,observed","empty_row":"zero","head_width":32,"layout":"separate q,k,v,o [out,in]"},
                "caps":{"autobiography":0.4,"commitment":0.0,"episode":0.2,"exact":0.0,
                        "implicit":0.3,"knowledge":0.05,"reflection":0.4,"time":0.0},
                "operations":["input: (linear,layernorm,silu) x2","relation: linear,silu,linear",
                    "3x pre-LN residual attention then pre-LN residual FFN","final_norm","base",
                    "state projections, past projection","read_set","read_person","personal",
                    "pick,stop with shared cached representations"],
                "weights_sha256":assets::hash(weights)
            }),
        )?;
        fields(
            &m["selection_policy"],
            json!({
                "version":4,"personal_scope":"mutual-same-goal-v1","requires_policy_support":true,
                "anchor":"stable highest legal score without personal delta, strictly above STOP",
                "eligible":"positive caps and both unadjusted scores above current STOP boundary",
                "fallback":"retain base scores if no eligible peers, no nonzero offsets or no adjusted peer beats STOP",
                "golden_delta":"per step, top-level delta is the first step",
                "peers":"bidirectional visible known same_goal (10,26), no exclusions or known dependencies (4..9)",
                "selection":"rank only the winning peer group on this step, then recompute all legal items"
            }),
        )?;
        fields(
            &m["onnx"],
            json!({"calibration_sha256":assets::hash(calibration),"precision":"FP32","external_data":false}),
        )?;
        let calibration = calibrate(&c, observation)?;
        let layout = shapes();
        let declared = &m["tensors"];
        require(
            declared.as_object().is_some_and(|obj| obj.len() == TENSORS)
                && layout
                    .iter()
                    .all(|(key, shape)| declared[key] == json!({"shape":shape,"dtype":"F32"})),
            "incompatible tensor declarations",
        )?;
        let spec: Vec<_> = layout
            .iter()
            .map(|(key, dims)| (key.as_str(), dims.as_slice()))
            .collect();
        // Reuse the frozen core's strict duplicate-key, offset, extent, finite
        // value and dtype checks with this model's independent shape table.
        let mut tensors = assets::decode(weights, &spec, false)
            .map_err(|_| Error("invalid set safetensors".into()))?;
        let mut layers = BTreeMap::new();
        for name in layout.keys().filter_map(|s| s.strip_suffix(".weight")) {
            let w = tensors
                .remove(&format!("{name}.weight"))
                .expect("validated weight");
            let bias = tensors
                .remove(&format!("{name}.bias"))
                .expect("validated bias")
                .values;
            let cols = *w.shape.last().expect("validated shape");
            let weight = Matrix::from_shape_vec((w.values.len() / cols, cols), w.values)
                .expect("validated extent");
            layers.insert(name.to_owned(), Layer { weight, bias });
        }
        Ok(Self {
            layers,
            calibration,
        })
    }
}

#[cfg(test)]
#[test]
fn layout_is_complete_and_independent() {
    let tensors = shapes();
    assert_eq!(tensors.len(), TENSORS);
    assert_eq!(
        tensors
            .values()
            .map(|s| s.iter().product::<usize>())
            .sum::<usize>(),
        PARAMETERS
    );
    assert!(Model::load(&[], b"{}", b"{}").is_err());
}

#[cfg(test)]
#[test]
fn profiles_are_disjoint_and_neutrality_cannot_be_relaxed() {
    let mut c = json!({
        "version":4,"calibrated":false,"observation_only":true,
        "decision":"mention > threshold, candidate > STOP","split":"calibration",
        "personal_scope":"mutual-same-goal-v1","personal_status":"disabled",
        "patterns":[], "personal_scale":0., "empty_margin":0., "mention_threshold":1.,
        "reversal":{"minimum_pairs":50}, "policy_check":{"declined": SUPPORT},
        "counts":{}, "supported":{}, "temperatures":{}
    });
    for key in SUPPORT {
        c["supported"][key] = json!(false);
    }
    for key in HEADS {
        c["counts"][key] = json!({"low":0,"high":0,"total":0});
        c["temperatures"][key] = json!(1.);
    }
    assert!(calibrate(&c, true).is_ok());
    assert!(calibrate(&c, false).is_err());
    for (field, value) in [
        ("patterns", json!([55])),
        ("empty_margin", json!(0.1)),
        ("personal_scale", json!(0.1)),
        ("mention_threshold", json!(0.5)),
    ] {
        let mut bad = c.clone();
        bad[field] = value;
        assert!(calibrate(&bad, true).is_err());
    }
    c["temperatures"]["stop"] = json!(0.5);
    assert!(calibrate(&c, true).is_err());
}

#[cfg(test)]
#[test]
fn unsupported_pairs_cannot_pass_by_lowering_the_document_floor() {
    assert!(supported_pair(&json!({"pairs":50, "correct":26}), false, MINIMUM).is_ok());
    for (n, right) in [(49, 49), (50, 25), (50, 51)] {
        assert!(supported_pair(&json!({"pairs":n, "correct":right}), false, MINIMUM).is_err());
    }
}
