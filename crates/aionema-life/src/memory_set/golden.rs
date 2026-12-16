//! Verification of the independent FP32 handoff vectors. All comparisons
//! use unrounded model values. Masks and choices must be exact.
use super::decoder::{choose, decide};
use super::network::pack;
use super::*;

/// Successful reference checks, without per-query data or model internals.
#[derive(Default, Debug, Serialize)]
pub struct Report {
    pub cases: usize,
    pub steps: usize,
    pub comparisons: usize,
    pub max_abs_error: f64,
    pub scope_checks: usize,
    pub tie_checks: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Golden {
    atol: f64,
    rtol: f64,
    cases: Vec<Case>,
    scope_operator: Scope,
    ties: Ties,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    case: String,
    #[serde(rename = "K")]
    count: usize,
    delta: Vec<f32>,
    selected: Vec<bool>,
    input: Option<Input>,
    #[serde(default)]
    padding_width: usize,
    #[serde(default, rename = "H")]
    h: Vec<Vec<f32>>,
    #[serde(default)]
    layers: Layers,
    #[serde(default)]
    logits: Vec<[f32; 4]>,
    #[serde(default)]
    sigmoid: Vec<[f32; 4]>,
    #[serde(default)]
    steps: Vec<ReferenceStep>,
}
#[derive(Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layers {
    x: Vec<Vec<f32>>,
    bias: Vec<Vec<Vec<Vec<f32>>>>,
    h0: Vec<Vec<f32>>,
    h1: Vec<Vec<f32>>,
    h2: Vec<Vec<f32>>,
    h3: Vec<Vec<f32>>,
    p0: Vec<Vec<f32>>,
    p1: Vec<Vec<f32>>,
    z: Vec<Vec<f32>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReferenceStep {
    choice: i64,
    decision_mask: Vec<bool>,
    delta: Vec<f32>,
    legal: Vec<bool>,
    pick_logits: Vec<f32>,
    scores: Vec<f32>,
    stop: f32,
    stop_logit: f32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    input_case: String,
    base: Vec<Vec<f32>>,
    potential: Vec<Vec<f32>>,
    legal: Vec<Vec<bool>>,
    stop: Vec<f32>,
    empty_margin: f32,
    applied: Vec<Vec<f32>>,
    choice: Vec<i64>,
    decision_mask: Vec<Vec<bool>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ties {
    scores: Vec<Vec<f32>>,
    key_order: Vec<Vec<usize>>,
    stop: Vec<f32>,
    choice: Vec<i64>,
}
const ATOL: f64 = 1e-5;
const RTOL: f64 = 1e-4;

fn index(choice: Option<usize>) -> i64 {
    choice.map_or(-1, |i| i as i64)
}

impl Report {
    fn compare(&mut self, field: &'static str, actual: f32, target: f32) -> Result<()> {
        let residual = (f64::from(actual) - f64::from(target)).abs();
        self.max_abs_error = self.max_abs_error.max(residual);
        self.comparisons += 1;
        if !residual.is_finite() || residual > ATOL + RTOL * f64::from(target).abs() {
            return Err(Error(format!(
                "golden case {} field {field} outside FP32 tolerance at comparison {}",
                self.cases, self.comparisons
            )));
        }
        Ok(())
    }

    fn vector(&mut self, key: &'static str, got: &[f32], wanted: &[f32]) -> Result<()> {
        require(got.len() == wanted.len(), "golden vector shape mismatch")?;
        for (&v, &t) in got.iter().zip(wanted) {
            self.compare(key, v, t)?;
        }
        Ok(())
    }

    fn matrix(&mut self, key: &'static str, m: &Matrix, rows: &[Vec<f32>]) -> Result<()> {
        require(m.nrows() == rows.len(), "golden matrix shape mismatch")?;
        for (row, wanted) in m.rows().into_iter().zip(rows) {
            self.vector(key, row.as_slice().expect("contiguous row"), wanted)?;
        }
        Ok(())
    }

    fn check(&mut self, out: &Output, case: &Case) -> Result<()> {
        require(
            out.selected == case.selected
                && !out.steps.is_empty()
                && out.steps.len() == case.steps.len()
                && out.logits.len() == case.logits.len()
                && case.sigmoid.len() == case.logits.len(),
            "golden selection or output dimensions differ",
        )?;
        self.vector("delta", &out.steps[0].delta, &case.delta)?;
        for (i, row) in out.logits.iter().enumerate() {
            self.vector("logits", row, &case.logits[i])?;
            self.vector("sigmoid", &row.map(sigmoid), &case.sigmoid[i])?;
        }
        for (step, reference) in out.steps.iter().zip(&case.steps) {
            self.steps += 1;
            self.vector("pick_logits", &step.pick_logits, &reference.pick_logits)?;
            self.compare("stop_logit", step.stop_logit, reference.stop_logit)?;
            self.compare("stop", step.stop, reference.stop)?;
            self.vector("scores", &step.scores, &reference.scores)?;
            self.vector("step delta", &step.delta, &reference.delta)?;
            require(
                step.legal == reference.legal
                    && step.decision_mask == reference.decision_mask
                    && index(step.choice) == reference.choice,
                "golden decision mismatch",
            )?;
        }
        Ok(())
    }

    fn scope(&mut self, a: &Input, s: &Scope) -> Result<()> {
        let k = a.valid.len();
        let n = s.base.len();
        require(
            n >= 2
                && [
                    s.potential.len(),
                    s.stop.len(),
                    s.legal.len(),
                    s.choice.len(),
                    s.applied.len(),
                    s.decision_mask.len(),
                ]
                .into_iter()
                .all(|len| len == n),
            "invalid scope operator checks",
        )?;
        for i in 0..n {
            require(
                [s.base[i].len(), s.legal[i].len(), s.potential[i].len()]
                    .into_iter()
                    .all(|len| len == k)
                    && s.base[i]
                        .iter()
                        .chain(&s.potential[i])
                        .all(|x| x.is_finite())
                    && s.stop[i].is_finite()
                    && s.legal[i]
                        .iter()
                        .zip(&a.valid)
                        .all(|(&legal, &valid)| !legal || valid),
                "invalid scope operator input",
            )?;
            let result = decide(
                a,
                Step {
                    scores: s.base[i].clone(),
                    legal: s.legal[i].clone(),
                    stop: s.stop[i] + s.empty_margin,
                    ..Default::default()
                },
                &s.potential[i],
            );
            self.vector("scope applied", &result.delta, &s.applied[i])?;
            require(
                result.decision_mask == s.decision_mask[i] && index(result.choice) == s.choice[i],
                "scope operator mismatch",
            )?;
            self.scope_checks += 1;
        }
        Ok(())
    }

    fn ties(&mut self, t: &Ties) -> Result<()> {
        let n = t.scores.len();
        require(
            n >= 2
                && [t.key_order.len(), t.choice.len(), t.stop.len()]
                    .into_iter()
                    .all(|len| len == n),
            "invalid tie checks",
        )?;
        for i in 0..n {
            let k = t.scores[i].len();
            require(
                (2..=MAX_CANDIDATES).contains(&k)
                    && t.key_order[i].len() == k
                    && t.scores[i].iter().all(|x| x.is_finite())
                    && t.stop[i].is_finite()
                    && t.key_order[i].iter().collect::<HashSet<_>>().len() == k,
                "invalid tie input",
            )?;
            let choice = choose(&t.scores[i], &vec![true; k], &t.key_order[i], t.stop[i]);
            require(index(choice) == t.choice[i], "stable tie check failed")?;
            self.tie_checks += 1;
        }
        Ok(())
    }
}

impl Model {
    /// Compare all reference activations, decisions, masks, scope and ties.
    /// The file cannot raise the fixed FP32 tolerances.
    pub fn verify(&self, golden: &[u8]) -> Result<Report> {
        require(golden.len() <= 32 * 1024 * 1024, "oversized golden file")?;
        let g: Golden =
            serde_json::from_slice(golden).map_err(|_| Error("invalid golden document".into()))?;
        require(
            g.atol == ATOL && g.rtol == RTOL && g.cases.len() >= 10 && g.cases.len() <= 64,
            "incomplete golden contract or changed tolerance",
        )?;
        let mut names = HashSet::new();
        let mut coverage = HashSet::new();
        let mut patterns = HashSet::new();
        let mut report = Report::default();
        for case in &g.cases {
            report.cases += 1;
            require(
                !case.case.is_empty() && names.insert(case.case.as_str()),
                "duplicate golden case",
            )?;
            coverage.insert(case.count);
            if case.count == 0 {
                let out = self.infer(&Input::empty())?;
                require(
                    out.order.is_empty()
                        && case.delta.is_empty()
                        && case.selected == out.selected
                        && case.layers == Layers::default()
                        && case.input.is_none()
                        && case.padding_width == 0
                        && case.steps.is_empty()
                        && case.logits.is_empty()
                        && case.sigmoid.is_empty()
                        && case.h.is_empty(),
                    "invalid empty golden case",
                )?;
                continue;
            }
            let a = case
                .input
                .as_ref()
                .ok_or_else(|| Error("missing golden input".into()))?;
            let n = a.valid.len();
            require(
                n == case.padding_width && a.valid.iter().filter(|&&b| b).count() == case.count,
                "golden padding mismatch",
            )?;
            let one = std::slice::from_ref(a);
            let (h0, bias) = self.project(one)?;
            if a.person_ok && a.pattern.count_ones() >= 2 {
                patterns.insert(a.pattern);
            }
            let l = &case.layers;
            report.matrix("x", &pack(one), &l.x)?;
            require(
                l.bias.len() == 3
                    && l.bias.iter().all(|layer| {
                        layer.len() == 8
                            && layer
                                .iter()
                                .all(|m| m.len() == n && m.iter().all(|r| r.len() == n))
                    }),
                "invalid golden bias dimensions",
            )?;
            for i in 0..n {
                for j in 0..n {
                    for h in 0..24 {
                        report.compare("bias", bias[(i * n + j, h)], l.bias[h / 8][h % 8][i][j])?;
                    }
                }
            }
            let encoded = self.encode(
                a,
                h0,
                bias.view(),
                Some(&mut |name, m| {
                    let rows = match name {
                        "h0" => &l.h0,
                        "h1" => &l.h1,
                        "h2" => &l.h2,
                        "h3" => &l.h3,
                        "H" => &case.h,
                        "p0" => &l.p0,
                        "p1" => &l.p1,
                        "z" => &l.z,
                        _ => return Err(Error("unknown golden layer".into())),
                    };
                    report.matrix(name, m, rows)
                }),
            )?;
            let out = self.select(a, encoded)?;
            report.check(&out, case)?;
            if case.case == g.scope_operator.input_case {
                require(
                    g.scope_operator.empty_margin == self.calibration.empty_margin,
                    "scope margin mismatch",
                )?;
                report.scope(a, &g.scope_operator)?;
            }
        }
        require(
            [0, 1, 5, 8, 16, 32, 64]
                .iter()
                .all(|k| coverage.contains(k))
                && report.scope_checks > 0,
            "missing golden widths or peer check",
        )?;
        // The isolated scope operator does not run the neural path. Exercise
        // every calibrated state mask in a complete nonempty example too.
        require(
            self.calibration
                .patterns
                .iter()
                .all(|p| patterns.contains(p)),
            "missing golden state pattern",
        )?;
        report.ties(&g.ties)?;
        Ok(report)
    }
}
