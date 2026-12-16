//! Greedy selection over one immutable set, with v4 mutual-goal scope.
use super::*;
use network::Encoded;

pub(super) fn choose(scores: &[f32], legal: &[bool], tie: &[usize], stop: f32) -> Option<usize> {
    let mut best = None;
    for (i, &score) in scores.iter().enumerate() {
        if legal[i]
            && score > stop
            && best.is_none_or(|j| score > scores[j] || (score == scores[j] && tie[i] < tie[j]))
        {
            best = Some(i);
        }
    }
    best
}

fn peer(a: &Input, i: usize, j: usize) -> bool {
    let r = &a.rel[i][j];
    a.visible[i][j]
        && !a.exclude[i][j]
        && r[10] > 0.
        && r[26] > 0.
        && !(4..10).any(|k| r[k] > 0. && r[k + 16] > 0.)
}

/// The highest legal unadjusted score anchors the peer group. If this
/// group cannot deliver an adjusted result, retain the whole base decision.
pub(super) fn decide(a: &Input, mut step: Step, potential: &[f32]) -> Step {
    step.decision_mask = step.legal.clone();
    step.delta = vec![0.; a.valid.len()];
    let winner = choose(&step.scores, &step.legal, &a.tie, step.stop);
    if let Some(anchor) = winner.filter(|&j| a.cap[j] > 0.) {
        let eligible: Vec<_> = (0..a.valid.len())
            .map(|i| {
                i == anchor
                    || (step.legal[i]
                        && step.scores[i] > step.stop
                        && a.cap[i] > 0.
                        && peer(a, i, anchor)
                        && peer(a, anchor, i))
            })
            .collect();
        if eligible.iter().filter(|&&b| b).count() > 1
            && (0..eligible.len()).any(|i| eligible[i] && potential[i] != 0.)
            && (0..eligible.len()).any(|i| eligible[i] && step.scores[i] + potential[i] > step.stop)
        {
            step.decision_mask = eligible;
            for (i, &offset) in potential.iter().enumerate() {
                if step.decision_mask[i] {
                    step.delta[i] = offset;
                    step.scores[i] += offset;
                }
            }
        }
    }
    for (score, &on) in step.scores.iter_mut().zip(&step.decision_mask) {
        if !on {
            *score = 0.;
        }
    }
    step.choice = choose(&step.scores, &step.decision_mask, &a.tie, step.stop);
    step
}

fn pool(h: &Matrix, mask: &[bool]) -> Vec<f32> {
    let mut mean = vec![0.; WIDTH];
    let mut n = 0;
    for (i, &enabled) in mask.iter().enumerate() {
        if enabled {
            for (x, y) in mean.iter_mut().zip(h.row(i)) {
                *x += y;
            }
            n += 1;
        }
    }
    if n > 0 {
        for x in &mut mean {
            *x /= n as f32;
        }
    }
    mean
}

impl Model {
    pub(super) fn select(&self, a: &Input, encoded: Encoded) -> Result<Output> {
        let Encoded { h, logits } = encoded;
        let n = a.valid.len();
        let c = &self.calibration;
        let probabilities: Vec<[f32; 4]> = logits
            .iter()
            .enumerate()
            .map(|(i, row)| {
                std::array::from_fn(|j| {
                    if a.valid[i] {
                        sigmoid(row[j] / c.temperatures[j])
                    } else {
                        0.
                    }
                })
            })
            .collect();
        let mut out = Output {
            logits,
            probabilities,
            selected: vec![false; n],
            ..Default::default()
        };
        if !a.valid.contains(&true) {
            return Ok(out);
        }
        let supported = a.person_ok && c.patterns.contains(&a.pattern);
        let potential: Vec<_> = (0..n)
            .map(|i| {
                if supported && a.valid[i] {
                    a.cap[i] * c.personal_scale * (2. * out.probabilities[i][3] - 1.)
                } else {
                    0.
                }
            })
            .collect();
        let all = pool(&h, &a.valid);
        let [max_count, budget] = a.budget;
        let mut remaining = budget;
        let mut covered = [false; 64];
        for t in 0..MAX_PICKS {
            let context = pool(&h, &out.selected);
            let budget_features = [
                t as f32 / max_count.max(1) as f32,
                remaining as f32 / budget.max(1) as f32,
            ];
            let stop_x = [&all[..], &context, &budget_features].concat();
            let stop_logit = self.mlp(
                "stop",
                &Matrix::from_shape_vec((1, 514), stop_x).expect("fixed stop shape"),
            )?[(0, 0)];
            let stop = sigmoid(stop_logit / c.stop) + if t == 0 { c.empty_margin } else { 0. };
            let mut candidates = Matrix::zeros((n, 774));
            let mut legal = vec![false; n];
            for i in 0..n {
                let mut repeat = 0f32;
                let mut same_episode = false;
                let mut excluded = out.selected[i];
                for &j in &out.order {
                    let rel = &a.rel[i][j];
                    repeat = repeat.max(rel[15]);
                    same_episode |= rel[1] > 0.;
                    excluded |= a.exclude[i][j];
                }
                legal[i] = a.valid[i] && !excluded && t < max_count && a.cost[i] <= remaining;
                let novel = a.entities[i]
                    .iter()
                    .zip(covered)
                    .any(|(&entity, seen)| entity && !seen);
                let mut row = candidates.row_mut(i);
                for k in 0..WIDTH {
                    row[k] = h[(i, k)];
                    row[k + WIDTH] = context[k];
                    row[k + 2 * WIDTH] = h[(i, k)] * context[k];
                }
                for (j, v) in [
                    budget_features[0],
                    budget_features[1],
                    a.cost[i] as f32 / budget.max(1) as f32,
                    repeat,
                    f32::from(same_episode),
                    f32::from(novel),
                ]
                .into_iter()
                .enumerate()
                {
                    row[3 * WIDTH + j] = v;
                }
            }
            let pick_logits = self.mlp("pick", &candidates)?.column(0).to_vec();
            let scores = (0..n)
                .map(|i| {
                    let [r, u, _, _] = out.probabilities[i];
                    0.6 * sigmoid(pick_logits[i] / c.pick) + 0.4 * (0.4 * r + 0.6 * u)
                        - 0.1 * candidates[(i, 771)]
                })
                .collect();
            let step = decide(
                a,
                Step {
                    scores,
                    stop,
                    legal,
                    pick_logits,
                    stop_logit,
                    ..Default::default()
                },
                &potential,
            );
            let choice = step.choice;
            out.steps.push(step);
            let Some(chosen) = choice else {
                break;
            };
            out.order.push(chosen);
            out.selected[chosen] = true;
            remaining -= a.cost[chosen];
            for (old, &new) in covered.iter_mut().zip(&a.entities[chosen]) {
                *old |= new;
            }
        }
        Ok(out)
    }
}
