//! Small synthetic contracts. No packaged weights, snapshots or user data.
use super::*;
use decoder::{choose, decide};

fn input(n: usize) -> Input {
    let mut a = Input::empty();
    a.q[0] = 1.;
    a.v = vec![a.q.clone(); n];
    a.f = vec![vec![0.; 24]; n];
    a.known = vec![vec![false; 24]; n];
    a.valid = vec![true; n];
    a.rel = vec![vec![vec![0.; 32]; n]; n];
    a.visible = vec![vec![true; n]; n];
    a.exclude = vec![vec![false; n]; n];
    a.entities = vec![vec![false; 64]; n];
    a.past = vec![vec![0.; 9]; n];
    a.cap = vec![0.2; n];
    a.cost = vec![1; n];
    a.tie = (0..n).rev().collect();
    a.budget = [4, 8];
    a
}

fn fixture() -> Model {
    let mut layers = BTreeMap::new();
    for (key, shape) in loader::shapes() {
        let Some(name) = key.strip_suffix(".weight") else {
            continue;
        };
        let cols = *shape.last().unwrap();
        let rows = shape.iter().product::<usize>() / cols;
        layers.insert(
            name.to_owned(),
            Layer {
                weight: Matrix::zeros((rows, cols)),
                bias: vec![0.; shape[0]],
            },
        );
    }
    // Constant candidate values create exact ties across every permutation.
    layers.get_mut("stop.2").unwrap().bias[0] = -2.;
    layers.get_mut("personal.2").unwrap().bias[0] = 1.;
    Model {
        layers,
        calibration: Calibration {
            temperatures: [1.; 4],
            pick: 1.,
            stop: 1.,
            personal_scale: 1.,
            patterns: vec![63],
            empty_margin: 0.,
            mention_threshold: 0.5,
        },
    }
}

fn link(a: &mut Input, i: usize, j: usize) {
    for (x, y) in [(i, j), (j, i)] {
        a.rel[x][y][10] = 1.;
        a.rel[x][y][26] = 1.;
    }
}

#[test]
fn validate_rejects_bad_shapes_masks_and_nonfinite_data() {
    let a = input(2);
    a.validate().unwrap();
    let changes: &[fn(&mut Input)] = &[
        |a| a.q[0] = 0.,
        |a| a.v[0][1] = f32::NAN,
        |a| a.state[4] = 0.5,
        |a| a.state_mask[0] = true,
        |a| a.f[0][1] = 0.3,
        |a| a.past[1][0] = f32::INFINITY,
        |a| a.past[1][8] = 0.5,
        |a| a.rel[0][1][10] = 1.,
        |a| a.rel[0][1][24] = 0.5,
        |a| a.rel[0][1].truncate(31),
        |a| a.visible[0].clear(),
        |a| a.exclude.clear(),
        |a| a.entities[0].clear(),
        |a| a.tie[1] = a.tie[0],
        |a| a.cap[1] = 0.5,
        |a| a.cost[0] = 0,
        |a| a.valid[0] = false,
        |a| a.budget[0] = 17,
    ];
    for change in changes {
        let mut b = a.clone();
        change(&mut b);
        assert!(b.validate().is_err());
    }
    assert!(input(65).validate().is_err());
    let mut b = a.clone();
    b.state[2] = f32::NAN;
    b.state_mask[0] = true;
    b.pattern = 1;
    assert!(b.validate().is_err());
}

#[test]
fn scope_only_changes_visible_independent_peers_that_already_beat_stop() {
    let mut a = input(3);
    link(&mut a, 0, 1);
    let select = |a: &Input, potential: &[f32]| {
        decide(
            a,
            Step {
                legal: vec![true; 3],
                scores: vec![0.6, 0.5, 0.59],
                stop: 0.4,
                ..Default::default()
            },
            potential,
        )
    };
    let potential = [-0.18, -0.05, 0.2];
    let step = select(&a, &potential);
    assert_eq!(step.choice, Some(1));
    assert_eq!(step.decision_mask, [true, true, false]);
    assert_eq!(step.delta, [-0.18, -0.05, 0.]);
    let changes: &[fn(&mut Input)] = &[
        |a| a.rel[0][1][10] = 0.,
        |a| a.visible[1][0] = false,
        |a| a.exclude[0][1] = true,
        |a| a.cap[0] = 0.,
        |a| a.cap[1] = 0.,
        |a| {
            a.rel[1][0][6] = 1.;
            a.rel[1][0][22] = 1.;
        },
    ];
    for change in changes {
        let mut b = a.clone();
        change(&mut b);
        assert_eq!(select(&b, &potential).choice, Some(0));
        assert_eq!(select(&b, &potential).delta, [0.; 3]);
    }
    for p in [[0.; 3], [-0.25, -0.11, 0.2]] {
        assert_eq!(select(&a, &p).decision_mask, [true; 3]);
    }
    assert_eq!(choose(&[0.7, 0.7], &[true, true], &[1, 0], 0.5), Some(1));
    assert_eq!(choose(&[0.5, 0.5], &[true, true], &[1, 0], 0.5), None);
}

#[test]
fn ragged_batch_isolates_padding_budget_and_mutual_exclusions() {
    let model = fixture();
    let mut a = input(4);
    a.exclude[2][3] = true;
    a.exclude[3][2] = true;
    a.cost[1] = 3;
    a.budget = [4, 2];
    a.visible = vec![vec![false; 4]; 4];
    let mut padded = input(1);
    padded.valid[0] = false;
    padded.cost[0] = 0;
    padded.v[0].fill(0.);
    padded.cap[0] = 0.;
    padded.visible[0][0] = false;
    let batch = [Input::empty(), padded, a.clone(), input(2)];
    let out = model.batch(&batch).unwrap();
    for (x, y) in batch.iter().zip(&out) {
        assert_eq!(model.infer(x).unwrap(), *y);
    }
    assert_eq!(out[0], Output::default());
    assert_eq!(out[1].probabilities, [[0.; 4]]);
    assert!(out[1].order.is_empty());
    assert_eq!(out[2].order, [3, 0]);
    assert_eq!(out[2].steps[1].legal, [true, false, false, false]);
    assert_eq!(out[3].order, [1, 0]);
    a.budget = [0, 5];
    assert!(model.infer(&a).unwrap().order.is_empty());
    a.budget = [5, 0];
    assert!(model.infer(&a).unwrap().order.is_empty());
    assert!(model.verify(br#"{"cases":[]}"#).is_err());
}

#[test]
fn unsupported_personality_patterns_cannot_contribute_delta() {
    let model = fixture();
    let mut a = input(2);
    link(&mut a, 0, 1);
    a.person_ok = true;
    for pattern in [0u8, 1, 3, 55, 63] {
        a.pattern = pattern;
        a.state_mask = std::array::from_fn(|i| pattern & (1 << i) != 0);
        let y = model.infer(&a).unwrap();
        assert_eq!(y.logits[0][3] != 0., pattern.count_ones() >= 2);
        assert_eq!(y.steps[0].delta[0] > 0., pattern == 63);
    }
    a.person_ok = false;
    assert_eq!(model.infer(&a).unwrap().steps[0].delta, [0., 0.]);
}
