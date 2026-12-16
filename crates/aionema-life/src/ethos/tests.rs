//! Purpose-built arithmetic fixtures independent of user models or subject state.
use super::*;
use std::sync::OnceLock;

fn tensor(shape: &[usize], values: Vec<f32>) -> Tensor {
    Tensor {
        shape: shape.to_vec(),
        values,
    }
}

fn zero_weights() -> BTreeMap<String, Tensor> {
    PARAMETERS
        .iter()
        .map(|p| {
            (
                p.name.to_owned(),
                tensor(p.shape, vec![0.; p.shape.iter().product()]),
            )
        })
        .collect()
}

fn model() -> &'static Ethos5M {
    static MODEL: OnceLock<Ethos5M> = OnceLock::new();
    MODEL.get_or_init(|| {
        let mut weights = zero_weights();
        for (name, index, value) in [
            ("key.bias", 0, 1.0),
            ("value.bias", 0, 1.0),
            ("action_type.bias", 2, 3.0),
            ("query.bias", 0, 1.0),
            ("candidate.weight", 0, 1.0),
            ("outcome.0.weight", 384, 1.0),
            ("outcome.2.weight", 0, 2.0),
            ("next_event.bias", 0, 3.0),
            ("next_event.bias", 1, 4.0),
            ("affect_head.bias", 2, 7.0),
            ("attention.bias", 0, 0.8),
        ] {
            weights.get_mut(name).unwrap().values[index] = value;
        }
        Ethos5M::from_tensors(weights).unwrap()
    })
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() <= 2e-6, "actual {a}, expected {b}");
}

#[test]
fn reset_scales_the_full_recurrent_candidate_after_its_affine() {
    // Two different reset gates and off-diagonal recurrent weights distinguish both reset conventions.
    let mut weights = BTreeMap::new();
    weights.insert("g.weight_ih".into(), tensor(&[6, 1], vec![0.; 6]));
    weights.insert(
        "g.bias_ih".into(),
        tensor(&[6], vec![3f32.ln(), -3f32.ln(), 0., 0., 0., 0.]),
    );
    let mut hh = vec![0.; 12];
    hh[9] = 1.;
    hh[10] = 1.;
    weights.insert("g.weight_hh".into(), tensor(&[6, 2], hh));
    weights.insert(
        "g.bias_hh".into(),
        tensor(&[6], vec![0., 0., 0., 0., 0.25, -0.5]),
    );
    let g = Gru::load(&mut weights, "g");
    let next = g.forward(&[13.], &[0., 1.]).unwrap();
    near(next[0], 0.5 * (0.75f32 * 1.25).tanh());
    near(next[1], 0.5 + 0.5 * (0.25f32 * (-0.5)).tanh());
}

#[test]
fn transition_preserves_padding_decays_idle_and_projects_active_plasticity() {
    let model = model();
    let mut state = State::initial();
    state.f[0] = 1.;
    state.a[0] = 1.;
    state.p[0] = 0.5;
    state.i[0] = -0.5;
    state.plastic[129] = 8.;
    let x = vec![0.; 512];
    let padding = model
        .transition(&state, &x, 2592000., Step::Padding, [0.; 3])
        .unwrap();
    assert_eq!(padding.state, state);
    let idle = model
        .transition(&state, &x, 1800., Step::Idle, [0.; 3])
        .unwrap()
        .state;
    near(idle.f[0], 0.5);
    near(idle.a[0], 2f32.powf(-1. / 12.));
    assert_eq!(idle.p, state.p);
    assert_eq!(idle.i, state.i);
    let month = model
        .transition(&state, &x, 2592000., Step::Idle, [0.; 3])
        .unwrap()
        .state;
    near(month.plastic[129], 4.);
    let active = model
        .transition(
            &state,
            &x,
            0.,
            Step::SelfReflection {
                evidence: "synthetic-source",
            },
            [0.03, 0.005, 1.],
        )
        .unwrap();
    near(active.state.f[0], 0.5);
    near(active.state.a[0], 0.5);
    near(active.state.p[0], 0.49625);
    near(active.state.i[0], -0.499375);
    near(norm(&active.state.plastic).unwrap(), 8.);
    let scale = 8. / (64.0f32 + 0.025f32.powi(2)).sqrt();
    near(active.state.plastic[0], 0.025 * scale);
    near(active.state.plastic[129], 8. * scale);
    assert_eq!(active.z.len(), 384);
}

#[test]
fn closed_identity_gate_is_bitwise_inert_at_a_nonzero_start() {
    let mut state = State::initial();
    state.i[..4].copy_from_slice(&[-0., 0.25, -0.75, f32::from_bits(1)]);
    let bits = |s: &State| s.i.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    let mut x = [0.; 512];
    // A self tick alone cannot open an Active gate.
    x[387] = 1.;
    for step in [
        Step::Active,
        Step::SelfReflection {
            evidence: "synthetic-root",
        },
    ] {
        let out = model()
            .transition(&state, &x, 21_600., step, [0.03, 0., 1.])
            .unwrap();
        assert_eq!(bits(&out.state), bits(&state));
    }
    assert!(
        model()
            .transition(&state, &x, 0., Step::Active, [0., 0.0005, 0.])
            .is_err()
    );
}

#[test]
fn rank_uses_mask_only_for_scores_and_raw_projection_for_outcomes() {
    let mut first = Candidate {
        features: vec![0.; 416],
        type_id: 2,
        valid: true,
    };
    first.features[0] = 4.;
    let mut padded = Candidate {
        valid: false,
        ..first.clone()
    };
    padded.features[0] = -2.;
    let values = model().rank(&[0.; 384], &[first, padded]).unwrap();
    assert_eq!(values.scores, [11., -1e9]);
    assert_eq!(values.types.len(), 16);
    near(values.types[2], 3.);
    near(values.outcome[0][0], 2. * 4. * sigmoid(4.));
    near(values.outcome[1][0], 2. * (-2.) * sigmoid(-2.));
    assert!(values.outcome.iter().all(|x| x.len() == 8));
    near(values.next_event[0], 0.6);
    near(values.next_event[1], 0.8);
    assert_eq!(values.next_event.len(), 384);
    near(values.affect[2], 7.);
    assert_eq!(values.affect.len(), 8);
    assert_eq!(values.attention, [0.8]);
}

#[test]
fn architecture_and_external_inputs_are_checked_before_state_can_change() {
    assert_eq!(
        PARAMETERS
            .iter()
            .map(|s| s.shape.iter().product::<usize>())
            .sum::<usize>(),
        PARAMETER_COUNT
    );
    assert!(Ethos5M::from_tensors(BTreeMap::new()).is_err());
    let mut weights = zero_weights();
    weights.get_mut("key.weight").unwrap().shape.reverse();
    assert!(Ethos5M::from_tensors(weights).is_err());
    let mut s = State::initial();
    let m = model();
    let x = [0.; 512];
    assert!(m.transition(&s, &x, -1., Step::Idle, [0.; 3]).is_err());
    assert!(
        m.transition(&s, &x, 0., Step::Active, [0., 0.001, 0.])
            .is_err()
    );
    assert!(
        m.transition(
            &s,
            &x,
            0.,
            Step::SelfReflection { evidence: " " },
            [0., 0.001, 0.]
        )
        .is_err()
    );
    assert!(
        m.transition(&s, &x, 0., Step::Active, [f32::NAN, 0., 0.])
            .is_err()
    );
    assert!(
        m.transition(&s, &x[1..], 0., Step::Padding, [0.; 3])
            .is_err()
    );
    s.plastic[0] = 8.1;
    assert!(s.validate().is_err());
    s.plastic[0] = f32::INFINITY;
    assert!(s.validate().is_err());
    let c = Candidate {
        features: vec![0.; 416],
        type_id: 0,
        valid: true,
    };
    assert!(m.rank(&[0.; 384], &vec![c.clone(); 33]).is_err());
    assert!(
        m.rank(
            &[0.; 384],
            &[Candidate {
                valid: false,
                ..c.clone()
            }]
        )
        .is_err()
    );
    assert!(
        m.rank(&[0.; 384], &[Candidate { type_id: 16, ..c }])
            .is_err()
    );
}

#[test]
fn configured_inference_changes_state_and_ranking_without_replacing_permissions() {
    let mut weights = zero_weights();
    for key in ["key.bias", "value.bias", "query.bias", "candidate.bias"] {
        weights.get_mut(key).unwrap().values[0] = 1.;
    }
    let mut net = Ethos5M::from_tensors(weights).unwrap();
    net.config.plasticity.eta = 0.15;
    net.config.half_life_seconds.fast = 90.;
    net.config.score_temperature_scale = 2.5;
    net.config.invalid_candidate_fill = -12345.;
    net.config.caps_max.slow = 0.02;
    let x = vec![0.; 512];
    let mut s = State::initial();
    s.f[0] = 0.5;
    let idle = net.transition(&s, &x, 90., Step::Idle, [0.; 3]).unwrap();
    near(idle.state.f[0], 0.25);
    let transition = net
        .transition(&s, &x, 0., Step::Active, [0.02, 0., 1.])
        .unwrap();
    near(transition.state.plastic[0], 0.075);
    assert!(
        net.transition(&s, &x, 0., Step::Active, [0.03, 0., 0.])
            .is_err()
    );
    assert!(
        net.transition(&s, &x, 0., Step::Active, [0.01, 0.001, 0.])
            .is_err()
    );
    let candidates = [true, false].map(|valid| Candidate {
        features: vec![0.; 416],
        type_id: 0,
        valid,
    });
    let heads = net.rank(&transition.z, &candidates).unwrap();
    assert_eq!(heads.scores, [2.5, -12345.]);
    net.config.plasticity.eta = f32::NAN;
    assert!(net.config.validate().is_err());
    net.config.plasticity.eta = 0.15;
    net.config.half_life_seconds.affect = 0.;
    assert!(net.config.validate().is_err());
}
