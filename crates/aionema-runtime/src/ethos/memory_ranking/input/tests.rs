use super::*;
use crate::ethos::daily::identity::Access;

fn row(id: &str) -> Candidate {
    let mut vector = vec![0.; 384];
    vector[0] = 3.;
    Candidate {
        id: id.into(),
        revision: 1,
        vector,
        evidence: BTreeSet::from([format!("root-{id}")]),
        cost: 8,
        cap: 0.2,
        ..Default::default()
    }
}

#[test]
fn normalization_ties_padding_and_masked_measurements_follow_permutations() {
    let mut a = row("z");
    let mut b = row("a");
    a.features[0] = Some(0.);
    a.features[14] = Some(1.);
    a.entities.insert("plant".into());
    b.vector[0] = -1.;
    let mut rows = [a, b];
    let x = build(&rows[0].vector, &rows, None, None, [4, 500], 8).unwrap();
    assert_eq!(x.q[0], 1.);
    assert_eq!(&x.tie[..2], &[1, 0]);
    assert_eq!(x.cap[..2], [0., 0.2]);
    assert!(x.known[0][0] && !x.known[1][0]);
    assert_eq!(x.f[0][0], x.f[1][0]);
    assert_eq!(x.rel[0][1][14], -1.);
    assert_eq!(x.rel[0][1][29], 0.);
    assert_eq!(x.rel[0][1][31], 1.);
    assert!(x.entities[0][0]);
    assert!(!x.valid[2..].contains(&true));
    assert!(x.rel[1][2].iter().all(|v| *v == 0.));
    assert!(!x.person_ok);
    rows.swap(0, 1);
    let y = build(&x.q, &rows, None, None, [4, 500], 8).unwrap();
    assert_eq!(x.tie[0], y.tie[1]);
    assert_eq!(x.rel[0][1], y.rel[1][0]);
    assert_eq!(x.entities[0], y.entities[1]);
}

#[test]
fn all_directed_channels_use_only_the_given_visible_graph() {
    let (mut a, mut b) = (row("a"), row("b"));
    a.episode = Some("greenhouse".into());
    b.episode = a.episode.clone();
    a.subject = Some("person".into());
    b.subject = Some("other".into());
    a.goal = Some("care".into());
    b.goal = a.goal.clone();
    a.valid_at = Some(0);
    b.valid_at = Some(86_400_000);
    a.recorded_at = Some(900);
    b.recorded_at = Some(1);
    b.evidence.insert("root-a".into());
    let mut graph = Graph::default();
    graph.nodes.extend(["a".into(), "b".into()]);
    for kind in [
        Edge::Supports,
        Edge::Refutes,
        Edge::Causes,
        Edge::Quotes,
        Edge::Revises,
    ] {
        graph.edges.push(("a".into(), "b".into(), kind));
    }
    graph.exclusive.insert(("a".into(), "b".into()));
    let mut rows = [a, b];
    let make = |rows: &[Candidate], graph: &Graph| {
        build(&rows[0].vector, rows, Some(graph), None, [2, 42], 2).unwrap()
    };
    let x = make(&rows, &graph);
    let r = &x.rel[0][1];
    assert_eq!(&r[..12], &[0., 1., 0., 0., 1., 1., 1., 0., 1., 0., 1., 1.]);
    assert_eq!(r[19], 0.);
    assert_eq!(r[18], 1.);
    assert_eq!(r[12], -(2_f64.ln() / 3651_f64.ln()) as f32);
    assert_eq!(&r[13..16], &[0.5, 1., 0.5]);
    assert_eq!(x.rel[1][0][12], -r[12]);
    assert_eq!(x.rel[1][0][13], 0.);
    assert_eq!(x.rel[1][0][29], 1.);
    assert_eq!(x.rel[1][0][7], 1.);
    assert_eq!(x.rel[1][0][9], 1.);
    assert!(x.exclude[0][1] && x.exclude[1][0]);
    graph.edges.clear();
    graph
        .nodes
        .extend(["c".into(), "d".into(), "e".into(), "f".into()]);
    for (a, b) in [("a", "c"), ("c", "d"), ("d", "e"), ("e", "f"), ("f", "b")] {
        graph.edges.push((a.into(), b.into(), Edge::Link));
    }
    assert_eq!(make(&rows, &graph).rel[0][1][13], 0.);
    graph.edges.push(("e".into(), "b".into(), Edge::Link));
    assert_eq!(make(&rows, &graph).rel[0][1][13], 0.2);
    graph.hidden.insert(("a".into(), "d".into()));
    assert_eq!(make(&rows, &graph).rel[0][1][13], 0.);
    graph.hidden.insert(("a".into(), "b".into()));
    assert_eq!(make(&rows, &graph).rel[0][1], [0.; 32]);
    graph.hidden.clear();
    rows[0].valid_at = None;
    assert!(make(&rows, &graph).rel[0][1][12] > 0.);
    rows[0].recorded_at = None;
    assert_eq!(make(&rows, &graph).rel[0][1][28], 0.);
}

#[test]
fn state_is_derived_from_the_authorized_mask_and_ambiguous_past_is_absent() {
    let values = STATE_WIDTHS.map(|width| vec![0.; width]);
    let hash = "a".repeat(64);
    let mut view = Signals {
        schema: "aionema-personality-signals-v1",
        access: Access {
            watermark: 6,
            identity_version: 2,
            policy_version: "identity-reflection-v1",
            status: Status::Frozen,
        },
        mask: [true; 6],
        tokens: values.each_ref().map(|v| Some(v.as_slice())),
        last_reflection_revision: Some(4),
        dependencies_sha256: Some(&hash),
    };
    let state = State::from_signals(&view).unwrap();
    assert_eq!(state.pattern(), 63);
    let mut rows = [row("a"), row("b")];
    for row in &mut rows {
        row.past = Some([0.; 8]);
    }
    rows[1].evidence.insert("additional".into());
    let x = build(&rows[0].vector, &rows, None, Some(&state), [2, 100], 2).unwrap();
    assert!(x.person_ok && x.state_mask[3]);
    assert_eq!(x.past[0][8], 1.);
    assert_eq!(x.past[1][8], 0.);
    view.access.status = Status::Rebuilding;
    assert!(State::from_signals(&view).is_err());
    view.access.status = Status::Frozen;
    view.last_reflection_revision = None;
    assert!(State::from_signals(&view).is_err());
}

#[test]
fn empty_and_invalid_inputs_fail_closed() {
    assert!(
        build(&[], &[], None, None, [0, 0], 0)
            .unwrap()
            .valid
            .is_empty()
    );
    let mut c = row("a");
    let q = c.vector.clone();
    c.cap = 0.11;
    assert!(build(&q, &[c], None, None, [1, 1], 1).is_err());
    assert!(build(&q, &[row("a"), row("a")], None, None, [2, 1], 2).is_err());
    assert!(build(&[0.; 384], &[row("a")], None, None, [1, 1], 1).is_err());
    let mut g = Graph::default();
    g.hidden.insert(("a".into(), "b".into()));
    assert!(
        build(
            &q,
            &[row("a"), row("b"), row("c")],
            Some(&g),
            None,
            [3, 10],
            3
        )
        .is_err()
    );
    g.edges.push(("a".into(), "unapproved".into(), Edge::Link));
    assert!(build(&q, &[row("a")], Some(&g), None, [1, 10], 1).is_err());
}

#[test]
fn text_overlap_has_lexical_support_only_without_structured_reference_or_time() {
    let mut items = [row("entry")];
    let vector = items[0].vector.clone();
    let pool = Pool {
        scope: "fixture",
        query: "2026-01-11 Amber harbor?",
        vector: &vector,
        now_ms: Some(100),
        explicit: true,
        texts: vec!["Amber harbor"],
    };
    let selected = retrieve(pool, &mut items, None).unwrap();
    assert_eq!(selected, [0]);
    let item = &items[0];
    assert_eq!(item.features[0], None);
    assert_eq!(item.features[1], Some(1.));
    assert_eq!(item.features[5], None);
    assert_eq!(item.features[10], None);
    assert_eq!(item.cap, 0.2);
}
