use super::{PARITY, Ranker, RankerError, Result, STATE, X};
use crate::ethos::math::{Linear, silu};
use crate::memory_rank::{Inputs, Scores, unit};
use serde::Deserialize;

const INPUT: RankerError = RankerError("invalid ranker input or presence mask");
const NUMERIC: RankerError = RankerError("nonfinite FP32 ranker result");

fn affine(layer: &Linear, input: &[f32]) -> Result<Vec<f32>> {
    layer.forward(input).map_err(|_| NUMERIC)
}

fn present(mask: f32, values: &[f32]) -> bool {
    mask == 1. || (mask == 0. && values.iter().all(|&x| x == 0.))
}

fn check_inputs(x: &[f32], state: &[f32]) -> Result<()> {
    if x.len() != X
        || state.len() != STATE
        || !x.iter().chain(state).all(|v| v.is_finite())
        || !present(state[408], &state[..400])
        || !present(state[409], &state[400..408])
        || (0..24).any(|i| {
            let value = x[1536 + i];
            !(0.0..=1.0).contains(&value) || !present(x[1560 + i], &[value])
        })
    {
        return Err(INPUT);
    }
    Ok(())
}

impl Ranker {
    // The four published operator fixtures have prepacked synthetic features.
    // They exercise this arithmetic without posing as semantic embeddings.
    fn forward(&self, x: &[f32], state: &[f32]) -> Result<([f32; 4], Scores)> {
        check_inputs(x, state)?;
        let mut hidden = affine(&self.body0, x)?;
        silu(&mut hidden);
        let mut h = affine(&self.body2, &hidden)?;
        silu(&mut h);
        let base = affine(&self.base, &h)?;
        h.extend_from_slice(state);
        let mut personal = affine(&self.personal0, &h)?;
        silu(&mut personal);
        let p = affine(&self.personal2, &personal)?[0] * state[408];
        let logits = [base[0], base[1], base[2], p];
        let scores = Scores::from_logits(logits, state[408] == 1.).ok_or(NUMERIC)?;
        Ok((logits, scores))
    }

    /// Return uncalibrated diagnostic scores for one already approved candidate.
    /// Public Inputs fields can also be constructed outside Inputs::pack.
    pub fn infer(&self, inputs: &Inputs) -> Result<Scores> {
        let x = &inputs.x;
        if !unit(&x[..384])
            || !unit(&x[384..768])
            || (0..384).any(|i| {
                let (q, v) = (x[i], x[384 + i]);
                x[768 + i] != q * v || x[1152 + i] != (q - v).abs()
            })
        {
            return Err(INPUT);
        }
        self.forward(x, &inputs.state).map(|(_, scores)| scores)
    }

    /// None preserves native retrieval. Reference v1 has no approved calibration.
    pub fn daily_scores(&self, inputs: &Inputs) -> Option<Scores> {
        if !self.report.calibrated {
            return None;
        }
        self.infer(inputs).ok()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Golden {
    x: [Vec<f32>; 4],
    state: [Vec<f32>; 4],
    logits: [[f32; 4]; 4],
    sigmoid: [[f32; 4]; 4],
}

fn compare(actual: f32, expected: f32) -> Result<f32> {
    let delta = (actual - expected).abs();
    if !delta.is_finite() || delta > 1e-5 + 1e-4 * expected.abs() {
        return Err(PARITY);
    }
    Ok(delta)
}

impl Golden {
    fn check(&self, i: usize) -> Result<()> {
        const MASKS: [[f32; 2]; 4] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        let (x, state) = (&self.x[i], &self.state[i]);
        check_inputs(x, state).map_err(|_| PARITY)?;
        if state[408..] != MASKS[i]
            || (i == 0 && x.iter().any(|&v| v != 0.))
            || (i != 0 && (x[1536..1560] != [0.5; 24] || x[1560..] != [1.; 24]))
            || (state[408] == 0. && (self.logits[i][3] != 0. || self.sigmoid[i][3] != 0.5))
            || self.sigmoid[i].iter().any(|v| !(0.0..=1.0).contains(v))
            || !self.logits[i].iter().all(|v| v.is_finite())
        {
            return Err(PARITY);
        }
        Ok(())
    }

    pub(super) fn verify(&self, ranker: &mut Ranker) -> Result<()> {
        for i in 0..4 {
            self.check(i)?;
            let (logits, scores) = ranker.forward(&self.x[i], &self.state[i])?;
            let probabilities = [
                scores.relevance,
                scores.usefulness,
                scores.mention,
                scores.personal,
            ];
            let comparisons = logits
                .into_iter()
                .zip(self.logits[i])
                .chain(probabilities.into_iter().zip(self.sigmoid[i]));
            for (actual, expected) in comparisons {
                let error = compare(actual, expected)?;
                ranker.report.max_abs_error = ranker.report.max_abs_error.max(error);
                ranker.report.compared += 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ethos::Tensor;
    use std::collections::BTreeMap;

    #[test]
    fn small_affine_silu_and_tolerance_contract() {
        let mut tensors = BTreeMap::from([
            (
                "unit.weight".into(),
                Tensor {
                    shape: vec![2, 2],
                    values: vec![1., 2., 3., 4.],
                },
            ),
            (
                "unit.bias".into(),
                Tensor {
                    shape: vec![2],
                    values: vec![1., -2.],
                },
            ),
        ]);
        let layer = Linear::load(&mut tensors, "unit");
        let mut output = affine(&layer, &[2., -1.]).unwrap();
        assert_eq!(output, [1., 0.]);
        silu(&mut output);
        assert!(compare(output[0], 0.7310586).is_ok());
        assert_eq!(output[1], 0.);
        assert_eq!(affine(&layer, &[f32::MAX, f32::MAX]), Err(NUMERIC));
        assert_eq!(compare(0.001, 0.), Err(PARITY));
        assert_eq!(compare(f32::NAN, 1.), Err(PARITY));
        assert_eq!(compare(1., f32::INFINITY), Err(PARITY));
    }

    #[test]
    fn reject_hidden_features_and_invalid_presence_masks() {
        let mut x = [0.; X];
        let mut state = [0.; STATE];
        x[1536] = 0.5;
        assert_eq!(check_inputs(&x, &state), Err(INPUT));
        x[1560] = 1.;
        state[401] = 1.;
        assert_eq!(check_inputs(&x, &state), Err(INPUT));
        state[409] = 1.;
        state[408] = 0.5;
        assert_eq!(check_inputs(&x, &state), Err(INPUT));
        state[408] = 1.;
        assert!(check_inputs(&x, &state).is_ok());
        state[0] = f32::NAN;
        assert_eq!(check_inputs(&x, &state), Err(INPUT));
        assert_eq!(check_inputs(&[], &[]), Err(INPUT));
    }

    #[test]
    fn malformed_golden_cases_fail_before_matrix_operations() {
        let mut invalid = Golden {
            x: std::array::from_fn(|_| vec![0.; X]),
            state: std::array::from_fn(|_| vec![0.; STATE]),
            logits: [[0.; 4]; 4],
            sigmoid: [[0.5; 4]; 4],
        };
        invalid.logits[0][3] = 1e-8;
        assert_eq!(invalid.check(0), Err(PARITY));
        assert_eq!(invalid.check(1), Err(PARITY));
        invalid.state[2].clear();
        assert_eq!(invalid.check(2), Err(PARITY));
        invalid.x[3].clear();
        assert_eq!(invalid.check(3), Err(PARITY));
    }
}
