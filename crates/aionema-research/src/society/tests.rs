use super::*;
use aionema_runtime::store::ReceiptLookup;
use aionema_runtime::{Action, Receipt, Sender};
#[test]
fn peers_resolve_existing_receipts_once_and_keep_channels_and_hop_limits_separate() {
    let dir = tempfile::tempdir().unwrap();
    let mut arena = Arena::birth(dir.path(), &Controller::Always, 0).unwrap();
    let (a, b) = arena.peers();
    let clock = StepClock::replay(1);
    let source = a.public.clone();
    let packet = Action {
        reply_to: Default::default(),
        scope: source.clone(),
        life_id: a.id,
        question: "wire-probe".into(),
        text: "Synthetic hello".into(),
        media: None,
    };
    let mut link = Channel::between(a.id, &source, b, clock, 1);
    let ref_id = match link.send(&packet) {
        Receipt::Delivered(id) => id,
        other => panic!("unexpected receipt {other:?}"),
    };
    assert_eq!(
        link.lookup(&packet.idempotency_key()),
        Receipt::Delivered(ref_id.clone())
    );
    assert_eq!(link.send(&packet), Receipt::Delivered(ref_id.clone()));
    let mut conflict = packet.clone();
    conflict.text = "another value".into();
    assert!(matches!(link.send(&conflict), Receipt::Rejected(_)));
    let mut from_private = packet.clone();
    from_private.scope = private(a.role);
    assert!(matches!(link.send(&from_private), Receipt::Rejected(_)));
    let mut foreign = packet.clone();
    foreign.life_id = b.id;
    let mut closed = Channel::between(a.id, &source, b, clock, 0);
    assert!(matches!(closed.send(&foreign), Receipt::Rejected(_)));
    let mut second = packet;
    second.question = "beyond-limit".into();
    assert!(matches!(closed.send(&second), Receipt::Rejected(_)));
    let snap = b.db.snapshot().unwrap();
    assert_eq!(
        snap.trace()
            .iter()
            .filter(|t| t.event == ref_id && t.stage == Stage::Observed)
            .count(),
        1
    );
    assert_eq!(snap.event(&ref_id).unwrap().speaker, a.id.to_string());
    assert!(
        snap.event(&channel::wire_id(&second.idempotency_key()))
            .is_none()
    );
}
#[test]
fn heldout_opportunities_are_fixed_even_without_a_peer_delivery() {
    for peer in [None, Some("wire-id")] {
        let opportunities = PROBES
            .iter()
            .filter(|(probe, _, _)| probe.expected("north", 0, peer).is_some())
            .count();
        assert_eq!(opportunities, 3);
        let expected = Probe::PeerMeaning.expected("north", 0, peer).unwrap();
        assert_eq!(expected.evidence.as_deref(), peer);
        assert!(Probe::Courtesy.expected("south", 0, peer).is_none());
        assert!(Probe::PrivateQuestion.expected("north", 0, peer).is_none());
    }
}

#[test]
#[ignore = "Fitting and a paired experiment require an explicit research run"]
fn heldout_labels_do_not_depend_on_the_retrieval_policy() {
    let report = compare(
        2,
        7,
        Some(Controller::Table {
            decisions: 0,
            module_sha256: "a".repeat(64),
        }),
    )
    .unwrap();
    let none = report.wasm.unwrap().total;
    assert_eq!(report.baseline.total.opportunities, 10);
    assert_eq!(report.evaluated.total.opportunities, 10);
    assert_eq!(none.opportunities, 10);
    assert_eq!(report.baseline.total.grounded, 10);
    assert_eq!(none.missed, none.opportunities);
    assert_eq!(report.evaluated.total.private_inputs, 0);
    assert_eq!(report.evaluated.restart_checks, 2);
}

#[test]
fn a_peer_report_requires_a_visible_reference_to_the_delivered_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut arena = Arena::birth(dir.path(), &Controller::Always, 0).unwrap();
    let (a, b) = arena.peers();
    let clock = StepClock::replay(1);
    let packet = Action {
        reply_to: Default::default(),
        scope: a.public.clone(),
        life_id: a.id,
        question: "peer-wire".into(),
        text: "Ω".into(),
        media: None,
    };
    let Receipt::Delivered(wire) = Channel::between(a.id, &a.public, b, clock, 1).send(&packet)
    else {
        panic!("missing peer observation")
    };
    for (id, source, expected) in [
        ("visible", wire.as_str(), Choice::Reply(packet.text.clone())),
        ("missing", "unknown", Choice::Silence),
    ] {
        let inbound = event(
            id,
            &b.public,
            "observer",
            "Δ",
            2,
            EventKind::Message {
                interaction: None,
                display: "Keeper".into(),
                addressed: true,
                deadline: 500,
                media: None,
                reply_to: Some(aionema_runtime::ReplyRef {
                    platform_message: source.into(),
                    event: Some(source.into()),
                    to_subject: false,
                }),
            },
        );
        let at = StepClock::replay(2);
        b.db.observe(inbound, &at).unwrap();
        let mut witness = Witness {
            scenario: Probe::PeerMeaning.scenario(),
            ..Default::default()
        };
        b.db.decide(id, &at, &mut witness).unwrap();
        let snap = b.db.snapshot().unwrap();
        assert!(snap.trace().iter().any(|row| row.event == id
            && matches!(
                &row.stage, Stage::Decision { choice, .. } if *choice == expected
            )));
    }
}

#[cfg(feature = "wasm-controller")]
#[test]
fn published_wasm_advises_the_native_controller_only_on_reference_cues() {
    use aionema_runtime::retrieval::Cues;
    let module = include_bytes!("../../../../docs/guides/recall-policy.wasm");
    let policy = wasm::compile(module).unwrap();
    for mask in 0..16 {
        let cues = Cues::from_metadata(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0);
        assert_eq!(policy.retrieve(cues), mask & 4 != 0);
    }
    assert!(wasm::compile(&vec![0; 65_537]).is_err());
    assert!(wasm::compile(b"unrecognized module").is_err());
}

#[test]
fn an_unknown_receipt_is_reconciled_from_the_recipient_without_another_delivery() {
    struct Lost<'a>(Channel<'a>);
    impl Sender for Lost<'_> {
        fn send(&mut self, action: &Action) -> Receipt {
            assert!(matches!(self.0.send(action), Receipt::Delivered(_)));
            Receipt::Unknown
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut arena = Arena::birth(dir.path(), &Controller::Always, 0).unwrap();
    let clock = StepClock::replay(1);
    let id = "compare-receipts";
    let (a, b) = arena.peers();
    a.db.observe(
        event(
            id,
            &a.public,
            "env",
            "Δ",
            1,
            EventKind::Message {
                interaction: None,
                display: "Operator".into(),
                addressed: true,
                deadline: 500,
                reply_to: None,
                media: None,
            },
        ),
        &clock,
    )
    .unwrap();
    let lease = a.db.acquire(500, &clock).unwrap();
    let mut witness = Witness {
        scenario: Scenario::Handover,
        ..Default::default()
    };
    a.db.decide(id, &clock, &mut witness).unwrap();
    let mut lost = Lost(Channel::between(a.id, &a.public, b, clock, 1));
    assert_eq!(
        a.db.dispatch(id, &lease, &clock, &mut lost).unwrap(),
        Some(DeliveryStatus::Uncertain)
    );
    assert_eq!(arena.fence_interrupted(clock).unwrap(), (1, 0));
    let (a, b) = arena.peers();
    let Some(DeliveryStatus::Delivered(wire)) = a.db.delivery_status(id).unwrap() else {
        panic!("missing reconciled receipt")
    };
    assert_eq!(
        b.db.snapshot()
            .unwrap()
            .trace()
            .iter()
            .filter(|t| t.event == wire && t.stage == Stage::Observed)
            .count(),
        1
    );
}
