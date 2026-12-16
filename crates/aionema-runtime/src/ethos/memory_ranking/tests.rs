use super::*;
use crate::store::personality::PersonalityBasis;
use aionema_life::{Audience, Scope};
use aionema_memory::long_term::{
    Budget, CONTRACT, Direction, EvidenceRef, Partition, Period, Provenance, RecordRef, Trigger,
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture(
    guard: Guard,
) -> (
    MemoryRanking,
    RecallRequest,
    MemoryRecord,
    policy::Channels,
    Policy,
) {
    let scope = Scope {
        platform: "console".into(),
        account: "lab".into(),
        audience: Audience::Group,
        conversation: "garden".into(),
        topic: None,
    };
    let life = serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap();
    let partition = Partition {
        life_id: life,
        branch: "native".into(),
        scope: scope.clone(),
    };
    let basis = PersonalityBasis {
        life,
        scope,
        event: "q".into(),
        revision: 3,
        version: 2,
        binding_sha256: "fixture".into(),
    };
    let ranking = MemoryRanking::new(
        (basis.life, basis.scope, basis.event),
        6,
        9,
        Some(Frozen::new(Signals {
            z: [0.; 384],
            affect: [0.5; 8],
            change: [1.; 8],
        })),
        None,
        guard,
        || 90,
    );
    let request = RecallRequest {
        authority: Authority {
            partition: partition.clone(),
            purpose: Purpose::Planning,
            authorization: 9,
            recipient: "planner".into(),
            index_generation: 3,
            watermark: 6,
        },
        operation: Operation::Search,
        trigger: Trigger::Implicit,
        query: " Which garden?".into(),
        requester: "alice".into(),
        target: None,
        current_event: Some("q".into()),
        known_at: 80,
        valid: None,
        historical: false,
        allow_media: false,
        budget: Budget::daily(100),
    };
    let key = RecordRef {
        id: "garden".into(),
        version: 2,
    };
    let record = MemoryRecord {
        schema: CONTRACT,
        partition,
        key: key.clone(),
        kind: MemoryKind::Episodic,
        title: "Basil".into(),
        body: "Never copy this text".into(),
        participants: vec!["alice".into()],
        subject: None,
        claimant: None,
        evidence: vec![EvidenceRef::new("e1", Direction::Incoming, 1)],
        parents: vec![],
        provenance: Provenance::Observation,
        confidence: 9000,
        importance: 9000,
        valid: Some(Period {
            from: 0,
            until: None,
        }),
        known: Period {
            from: 1,
            until: None,
        },
        sequence: 1,
        status: Status::Current,
    };
    let mut channels: policy::Channels = Default::default();
    channels[1] = Some(vec![policy::Hit {
        key: key.clone(),
        strength: Some(9000),
    }]);
    let mut p = Policy::default();
    p.signals
        .insert(key, policy::Signal::approved("A garden visit."));
    (ranking, request, record, channels, p)
}

#[test]
fn memory_ranker_rules_are_bounded_and_do_not_change_evidence() {
    let (ranking, q, row, channels, mut p) = fixture(Box::new(|| true));
    let rows = std::slice::from_ref(&row);
    let original = policy::select(&q, &q.authority, rows, &channels, &p, 90).unwrap();
    assert_eq!(
        ranking.apply_ranked(&q, &q.authority, rows, &channels, &mut p),
        1
    );
    assert!(p.personality_enabled);
    assert!((1..=1000).contains(&p.signals[&row.key].personality.unwrap()));
    let updated = policy::select(&q, &q.authority, rows, &channels, &p, 90).unwrap();
    assert_eq!(original.results, updated.results);
    assert_eq!(
        original.trace.candidates[0].base,
        updated.trace.candidates[0].base
    );
    assert!((1..=300).contains(&updated.trace.candidates[0].personality_delta));
    p.signals.get_mut(&row.key).unwrap().protected = true;
    assert_eq!(
        ranking.apply_ranked(&q, &q.authority, rows, &channels, &mut p),
        0
    );
    assert!(!p.personality_enabled);
    assert!(p.signals[&row.key].personality.is_none());
}

#[test]
fn memory_ranker_is_inert_on_stale_authority_wrong_event_or_a_different_prefix() {
    let (ranking, req, row, channels, mut p) = fixture(Box::new(|| true));
    let rows = std::slice::from_ref(&row);
    for change in 0..9 {
        let mut q = req.clone();
        let mut current = req.authority.clone();
        match change {
            0 => q.authority.watermark += 1,
            1 => q.current_event = Some("later".into()),
            2 => q.authority.authorization += 1,
            3 => q.authority.partition.scope.audience = Audience::Direct,
            4 => q.authority.partition.branch = "isolated".into(),
            5 => q.authority.purpose = Purpose::Investigation,
            6 => q.historical = true,
            7 => q.budget.deadline_ms = 80,
            _ => current.recipient = "other".into(),
        }
        if change != 8 {
            current = q.authority.clone();
        }
        assert_eq!(
            ranking.apply_ranked(&q, &current, rows, &channels, &mut p),
            0
        );
        assert!(p.signals[&row.key].personality.is_none());
    }
}

#[test]
fn memory_ranker_revocation_before_acceptance_discards_the_adjustment() {
    let count = AtomicUsize::new(0);
    let (ranking, q, row, channels, mut p) =
        fixture(Box::new(move || count.fetch_add(1, Ordering::SeqCst) == 0));
    assert_eq!(
        ranking.apply_ranked(
            &q,
            &q.authority,
            std::slice::from_ref(&row),
            &channels,
            &mut p
        ),
        0
    );
    assert!(!p.personality_enabled);
    assert!(p.signals[&row.key].personality.is_none());
    assert!(!ranking.is_current());
}

#[test]
fn memory_ranker_preserves_zero_when_evidence_is_ineligible() {
    let (ranking, q, mut row, channels, mut p) = fixture(Box::new(|| true));
    for status in [
        Status::Disputed,
        Status::PendingReview,
        Status::Revoked,
        Status::Erased,
    ] {
        row.status = status;
        assert_eq!(
            ranking.apply_ranked(
                &q,
                &q.authority,
                std::slice::from_ref(&row),
                &channels,
                &mut p
            ),
            0
        );
    }
    row.status = Status::Current;
    p.signals.get_mut(&row.key).unwrap().relevance = Some(0);
    assert_eq!(
        ranking.apply_ranked(
            &q,
            &q.authority,
            std::slice::from_ref(&row),
            &channels,
            &mut p
        ),
        0
    );
    let mut signals = Signals {
        z: [0.; 384],
        affect: [0.; 8],
        change: [0.; 8],
    };
    assert_eq!(adjustment(&signals, 10000, 10000), None);
    signals.change.fill(f32::MAX);
    assert_eq!(adjustment(&signals, 10000, 10000), Some(1000));
    assert_eq!(adjustment(&signals, 0, 0), Some(-1000));
    signals.z[3] = f32::NAN;
    assert_eq!(adjustment(&signals, 0, 0), None);
}
