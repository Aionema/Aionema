//! Paired, in-memory interventions on the last step of an authorized trajectory.
use super::{
    Audience, Bundle, Error, Ethos5M, EventMetadata, MemoryProjection, PersonalityEvent, Result,
    Scope, State, Step, TextEvent, TextKind, affect, require, state_hash, text, walk,
};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Treatment {
    #[serde(deserialize_with = "no_parameters")]
    ZeroPlastic,
    #[serde(deserialize_with = "no_parameters")]
    FreezeSlow,
    #[serde(deserialize_with = "no_parameters")]
    MaskAffect,
    /// Use the state immediately after this one-based observation.
    SwapEarlier { after: usize },
}

// Serde's default internally tagged unit visitor ignores extra parameters.
fn no_parameters<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<(), D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    Empty::deserialize(d).map(drop)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    /// Unmodified and intervened states immediately before the simulated invitation.
    pub before_sha256: String,
    pub intervened_sha256: String,
    /// Baseline and treated states immediately after that same invitation.
    pub baseline_sha256: String,
    pub after_sha256: String,
    /// The common 512 FP32 input coordinates, in little-endian order.
    pub frame_sha256: String,
    pub baseline: [f32; 8],
    pub treated: [f32; 8],
    /// Treated minus baseline, in the same order as the daily affect readout.
    pub delta: [f32; 8],
}

/// Replay the supplied room prefix once. The caller authorizes the history and
/// checks the branch again before exposing the result. No live state is modified.
pub fn compare(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    sample: &str,
    treatment: Treatment,
    cancelled: impl Fn() -> bool,
) -> Result<Comparison> {
    compute(
        (bundle.core.model(), &bundle.projection),
        scope,
        events,
        sample,
        treatment,
        cancelled,
        |text| Ok(bundle.encoder.encode(text)?.embedding),
    )
}

fn compute(
    (model, projection): (&Ethos5M, &MemoryProjection),
    scope: &Scope,
    events: &[PersonalityEvent],
    sample: &str,
    treatment: Treatment,
    cancelled: impl Fn() -> bool,
    mut encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<Comparison> {
    let check = || require(!cancelled(), "personality intervention cancelled");
    check()?;
    require(
        !sample.trim().is_empty() && sample.len() <= text::MAX_TEXT_BYTES,
        "invalid intervention invitation",
    )?;
    if let Treatment::SwapEarlier { after } = treatment {
        require(
            (1..events.len()).contains(&after),
            "expected an earlier observation in this room",
        )?;
    }

    let mut state = State::initial();
    let mut earlier = None;
    let (_, history) = walk(
        scope,
        events,
        model.config(),
        projection,
        None,
        |text| {
            check()?;
            encode(text)
        },
        |frame| {
            check()?;
            state = model
                .transition(&state, &frame.x, frame.dt_seconds, Step::Active, frame.caps)?
                .state;
            if matches!(treatment, Treatment::SwapEarlier { after } if frame.sequence == after as u64)
            {
                earlier = Some(state.clone());
            }
            Ok(())
        },
    )?;
    check()?;
    // Both arms read the same full history, even when the treated state is older.
    let mut frame = TextEvent {
        sequence: events.len() as u64 + 1,
        id: "simulated-invitation".into(),
        kind: TextKind::Observation,
        text: String::new(),
        dt_seconds: 0.,
        metadata: EventMetadata {
            group_chat: Some(f32::from(scope.audience == Audience::Group)),
            private_chat: Some(f32::from(scope.audience == Audience::Direct)),
            reply_to_self: Some(0.),
            ..Default::default()
        },
        remember: false,
    }
    .frame(scope, model.config())?;
    let vector = text::semantic(sample, &mut encode)?;
    check()?;
    history.fill(&mut frame, scope, &vector, projection)?;
    let mut sha = Sha256::new();
    for value in &frame.x {
        sha.update(value.to_le_bytes());
    }
    let before_sha256 = state_hash(&state);
    check()?;
    let baseline_step = model.transition(&state, &frame.x, 0., Step::Active, frame.caps)?;
    let baseline = affect(model, &baseline_step.z)?;
    let mut caps = frame.caps;
    match treatment {
        Treatment::ZeroPlastic => state.plastic.fill(0.),
        Treatment::FreezeSlow => caps[0] = 0.,
        Treatment::MaskAffect => state.a.fill(0.),
        Treatment::SwapEarlier { .. } => {
            state = earlier.ok_or(Error::Invalid("missing earlier state"))?;
        }
    }
    let intervened_sha256 = state_hash(&state);
    check()?;
    let treated_step = model.transition(&state, &frame.x, 0., Step::Active, caps)?;
    let treated = affect(model, &treated_step.z)?;
    let delta = std::array::from_fn(|i| treated[i] - baseline[i]);
    require(
        delta.iter().all(|v| v.is_finite()),
        "non-finite intervention effect",
    )?;
    check()?;
    Ok(Comparison {
        before_sha256,
        intervened_sha256,
        baseline_sha256: state_hash(&baseline_step.state),
        after_sha256: state_hash(&treated_step.state),
        frame_sha256: format!("{:x}", sha.finalize()),
        baseline,
        treated,
        delta,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aionema_life::ethos::{PARAMETERS, Tensor};

    #[test]
    fn a_single_history_supplies_both_arms_and_only_the_final_step_changes() {
        let tensors = PARAMETERS
            .iter()
            .map(|spec| {
                let mut values = vec![0.; spec.shape.iter().product()];
                match spec.name {
                    "slow.bias_ih" | "affect.bias_ih" => values[2 * spec.shape[0] / 3] = 1.,
                    "readout.0.weight" => values[384] = 1.,
                    "readout.0.bias" => values[1] = 1.,
                    "readout.1.weight" => values.fill(1.),
                    "key.bias" | "value.bias" | "affect_head.weight" => values[0] = 1.,
                    _ => {}
                }
                (
                    spec.name.to_owned(),
                    Tensor {
                        shape: spec.shape.to_vec(),
                        values,
                    },
                )
            })
            .collect();
        let model = Ethos5M::from_tensors(tensors).unwrap();
        let scope = Scope {
            platform: "replay".into(),
            account: "test".into(),
            conversation: "one".into(),
            audience: Audience::Direct,
            topic: None,
        };
        let events = ["dawn", "noon"].map(|s| PersonalityEvent {
            scope: scope.clone(),
            id: s.into(),
            text: s.into(),
            at: 100,
            reply_to_self: false,
        });
        let trial = |treatment| {
            let mut calls = 0;
            let comparison = compute(
                (&model, text::tests::projection()),
                &scope,
                &events,
                "join us?",
                treatment,
                || false,
                |_| {
                    let mut vector = vec![0.; 384];
                    vector[calls] = 1.;
                    calls += 1;
                    Ok(vector)
                },
            )
            .unwrap();
            assert_eq!(calls, 3);
            assert_eq!(
                comparison.delta,
                std::array::from_fn(|i| comparison.treated[i] - comparison.baseline[i])
            );
            comparison
        };
        let baseline = trial(Treatment::FreezeSlow);
        assert_eq!(baseline.before_sha256, baseline.intervened_sha256);
        assert_ne!(baseline.baseline_sha256, baseline.after_sha256);
        for treatment in [
            Treatment::ZeroPlastic,
            Treatment::MaskAffect,
            Treatment::SwapEarlier { after: 1 },
        ] {
            let result = trial(treatment);
            assert_eq!(result.baseline_sha256, baseline.baseline_sha256);
            assert_eq!(result.frame_sha256, baseline.frame_sha256);
            assert_ne!(result.intervened_sha256, baseline.before_sha256);
            assert_ne!(result.after_sha256, result.baseline_sha256);
        }
        assert!(serde_json::from_str::<Treatment>(r#"{"kind":"mask_affect","after":1}"#).is_err());
    }
}
