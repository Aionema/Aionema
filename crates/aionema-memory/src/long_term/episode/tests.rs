use super::*;
use aionema_life::Audience;

fn partition() -> Partition {
    Partition {
        life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap(),
        branch: "main".into(),
        scope: aionema_life::Scope {
            platform: "synthetic".into(),
            account: "test".into(),
            audience: Audience::Group,
            conversation: "lab".into(),
            topic: None,
        },
    }
}

fn source(sequence: u64, at: i64, text: &str) -> MemoryRecord {
    let name = format!("source-{sequence}");
    MemoryRecord {
        schema: CONTRACT,
        partition: partition(),
        key: RecordRef {
            id: name.clone(),
            version: 1,
        },
        kind: MemoryKind::Episodic,
        title: "Interview".into(),
        body: text.into(),
        participants: vec!["a".into()],
        subject: None,
        claimant: Some("a".into()),
        evidence: vec![EvidenceRef::new(name, Direction::Incoming, 1)],
        parents: vec![],
        provenance: Provenance::Observation,
        confidence: 8100,
        importance: 2000,
        valid: Some(Period {
            from: at,
            until: None,
        }),
        known: Period {
            from: at,
            until: None,
        },
        sequence,
        status: Status::Current,
    }
}

fn decision(sequence: u64, at: i64) -> MemoryRecord {
    let mut row = source(sequence, at, "UNSENT draft");
    row.title = "UNSENT draft title".into();
    row.kind = MemoryKind::Autobiographical;
    row.provenance = Provenance::SubjectDecision;
    row.evidence = vec![EvidenceRef::new("source-1", Direction::Decision, sequence)];
    row
}

fn subject_cues(r: &MemoryRecord) -> Cues {
    let action = Some(match r.sequence {
        2 => Action::SendIntent,
        3 => Action::DeliveryFailed,
        4 => Action::Declined,
        5 => Action::Silence,
        6 => Action::Rest,
        7 => Action::PositionChange,
        _ => Action::Delivered,
    });
    Cues {
        phase: Some("Early days".into()),
        action,
        ..Cues::default()
    }
}

#[test]
fn one_interview_has_four_traceable_stages_under_a_goal_and_a_late_result() {
    let rows = [
        source(1, 1, "The invitation arrived."),
        source(2, 2, "We practiced a talk."),
        source(3, 3, "The interview was today."),
        source(4, 4 * DAY, "The lab made an offer."),
    ];
    let cues = |row: &MemoryRecord| Cues {
        topics: vec!["Interview".into()],
        goal: Some("Join the lab".into()),
        stage: Some(
            ["Invitation", "Practice", "Meeting", "Outcome"][row.sequence as usize - 1].into(),
        ),
        place: Some("Campus".into()),
        outcome: row.sequence == 4,
        continues: (row.sequence == 4).then(|| rows[2].key.clone()),
        interpretation: Some("Possible progress".into()),
        affect: Some(row.sequence as i16),
        ..Cues::default()
    };
    let before = build(&partition(), &rows, 3, cues).unwrap();
    assert_eq!(before.episodes[0].closed_at, None);
    let dormant = build(&partition(), &rows, 3 + DAY, cues).unwrap();
    assert_eq!(dormant.episodes[0].closed_at, Some(3 + DAY));
    let book = build_with(
        &partition(),
        &rows,
        5 * DAY,
        Settings {
            revision: 9,
            ..Settings::default()
        },
        cues,
    )
    .unwrap();
    let event = &book.episodes[0];
    assert_eq!(event.level, Level::Event);
    assert_eq!(event.record.key.id, before.episodes[0].record.key.id);
    assert_eq!(event.record.key.version, 9);
    assert_eq!(event.members.len(), 4);
    assert_eq!(event.members[3].source, rows[3].key);
    assert_eq!(event.resumed, [rows[3].key.clone()]);
    assert_eq!(event.closed_at, Some(4 * DAY));
    assert_eq!(event.members[3].affect, Some(4));
    assert_eq!(event.record.valid.unwrap().until, Some(4 * DAY + 1));
    assert_eq!(event.record.known.from, 4 * DAY);
    assert_eq!(event.record.parents, event.milestones);
    assert_eq!(event.milestones.len(), event.record.body.lines().count());
    assert!(!event.record.body.contains("Possible progress"));
    let goal = book
        .episodes
        .iter()
        .find(|r| r.level == Level::Goal)
        .unwrap();
    assert_eq!(event.parent.as_ref(), Some(&goal.record.key));
    let stages: Vec<_> = book
        .episodes
        .iter()
        .filter(|r| r.level == Level::Stage)
        .collect();
    assert_eq!(stages.len(), 4);
    assert!(
        stages
            .iter()
            .all(|stage| stage.parent.as_ref() == Some(&event.record.key))
    );
    assert_eq!(book.links().count(), 12);
    assert!(book.reviews.is_empty());
    assert!(book.records().all(|r| r.validate().is_ok()));
    let encoded = serde_json::to_string(&book).unwrap();
    assert_eq!(serde_json::from_str::<Chronicle>(&encoded).unwrap(), book);
    let derived: Vec<_> = book.records().cloned().collect();
    assert!(
        build(&partition(), &derived, 5 * DAY, |_| panic!())
            .unwrap()
            .episodes
            .is_empty()
    );
}

#[test]
fn verified_quotes_splits_merges_and_multiple_topics_follow_visible_anchors() {
    let rows = [
        source(1, 1, "One"),
        source(2, 2, "Two"),
        source(3, 3, "Three"),
        source(4, 4, "Four"),
        source(5, 5, "Five"),
        source(6, 6, "Six"),
    ];
    let cues = |r: &MemoryRecord| match r.sequence {
        1 => Cues {
            topics: vec!["Interview".into(), "Travel".into()],
            ..Cues::default()
        },
        2 => Cues {
            reply_to: Some(rows[0].key.clone()),
            ..Cues::default()
        },
        3 => Cues {
            split: true,
            ..Cues::default()
        },
        4 => Cues {
            topics: vec!["Research".into()],
            ..Cues::default()
        },
        5 => Cues {
            merge: vec![rows[2].key.clone(), rows[3].key.clone()],
            ..Cues::default()
        },
        6 => Cues {
            reply_to: Some(rows[3].key.clone()),
            ..Cues::default()
        },
        _ => unreachable!(),
    };
    let split = build(&partition(), &rows, 4, cues).unwrap();
    assert_eq!(split.episodes.len(), 4);
    let merged = build(&partition(), &rows, 6, cues).unwrap();
    assert_eq!(merged.episodes.len(), 3);
    assert_eq!(merged.episodes[0].members, merged.episodes[1].members);
    assert_eq!(merged.episodes[2].members.len(), 4);
    assert_eq!(merged.episodes[2].record.parents[0], rows[2].key);
    assert_eq!(merged.episodes[2].record.parents[3], rows[5].key);
}

#[test]
fn a_choice_and_a_failed_delivery_cannot_become_a_shared_success() {
    let mut rows = vec![source(1, 1, "May I ask?"), decision(2, 2), decision(3, 3)];
    rows[2]
        .evidence
        .push(EvidenceRef::new("source-1", Direction::Delivery, 3));
    rows.extend((4..=8).map(|n| decision(n, n as i64)));
    let unconfirmed = build(&partition(), &rows, 9, subject_cues).unwrap();
    assert_eq!(unconfirmed.episodes.len(), 1);
    let event = &unconfirmed.episodes[0];
    assert!(!event.shared);
    assert_eq!(event.members[7].action, Action::Decision);
    assert!(event.record.body.contains("Delivery failed"));
    assert!(!event.record.body.contains("Delivery confirmed"));
    assert!(
        !serde_json::to_string(&unconfirmed)
            .unwrap()
            .contains("UNSENT")
    );
    let mut receipt = decision(9, 9);
    receipt.provenance = Provenance::ConfirmedDelivery;
    receipt.evidence = vec![EvidenceRef::new("source-1", Direction::Delivery, 9)];
    receipt.body = "Confirmed text".into();
    rows.push(receipt);
    let confirmed = build(&partition(), &rows, 9, subject_cues).unwrap();
    assert!(confirmed.episodes[0].shared);
    assert_eq!(confirmed.reviews.len(), 4);
    for review in &confirmed.reviews {
        assert_eq!(review.record.kind, MemoryKind::Autobiographical);
        assert!(review.record.body.contains("Delivery confirmed"));
        assert!(!review.record.body.contains("May I ask?"));
        assert_eq!(review.record.provenance, Provenance::Inference);
        assert_eq!(review.members.last().unwrap().evidence, rows[8].evidence);
        assert_eq!(review.members.last().unwrap().action, Action::Delivered);
        assert_eq!(review.members[1].action, Action::DeliveryFailed);
        assert_eq!(review.members[3].action, Action::Silence);
    }
}

#[test]
fn review_buckets_use_actual_utc_calendar_dates_and_monday_boundaries() {
    let rows = [
        decision(1, -1),
        decision(2, 0),
        decision(3, 4 * DAY),
        decision(4, 1_709_164_800_000),
        decision(5, 1_709_251_200_000),
    ];
    let book = build(&partition(), &rows, rows[4].known.from, subject_cues).unwrap();
    for date in [
        "1969-12-31",
        "1970-01-01",
        "1970-01-05",
        "2024-02-29",
        "2024-03-01",
    ] {
        assert!(
            book.reviews.iter().any(|r| r.record.title == date),
            "{date}"
        );
    }
    let counts = |period| {
        book.reviews
            .iter()
            .find(|r| r.period == period)
            .unwrap()
            .members
            .len()
    };
    assert_eq!(counts(ReviewPeriod::Week { monday: -3 }), 2);
    assert_eq!(counts(ReviewPeriod::Week { monday: 4 }), 1);
    assert_eq!(
        counts(ReviewPeriod::Month {
            year: 2024,
            month: 2
        }),
        1
    );
    assert_eq!(
        counts(ReviewPeriod::Phase {
            label: "Early days".into()
        }),
        5
    );
}

fn request() -> RecallRequest {
    RecallRequest {
        authority: Authority {
            partition: partition(),
            purpose: Purpose::Projection,
            authorization: 2,
            recipient: "authorized".into(),
            index_generation: 9,
            watermark: 50,
        },
        operation: Operation::Episode,
        trigger: Trigger::Explicit,
        query: "Interview".into(),
        requester: "a".into(),
        target: None,
        current_event: None,
        known_at: 40,
        valid: None,
        historical: false,
        allow_media: false,
        budget: Budget::daily(100),
    }
}

#[test]
fn material_is_filtered_before_cues_and_derived_outputs_do_not_reveal_it() {
    let req = request();
    let mut rows = vec![source(1, 1, "The discussion"), source(2, 2, "SECRET")];
    let mut blocked = source(3, 3, "SECRET parent");
    blocked.parents.push(rows[1].key.clone());
    rows.push(blocked);
    let mut amendment = source(4, 4, "SECRET amendment");
    amendment.evidence[0].amendment = Some(rows[1].key.clone());
    rows.push(amendment);
    let mut foreign = source(5, 5, "SECRET other room");
    foreign.partition.scope.topic = Some("private".into());
    rows.push(foreign);
    for status in [
        Status::Disputed,
        Status::PendingReview,
        Status::Revoked,
        Status::Erased,
        Status::Superseded,
    ] {
        let mut row = source(rows.len() as u64 + 1, 6, "SECRET inactive");
        row.status = status;
        rows.push(row);
    }
    for p in [
        Provenance::Inherited,
        Provenance::Continued,
        Provenance::Hypothesis,
        Provenance::Fiction,
        Provenance::Inference,
        Provenance::ThirdPartyClaim,
        Provenance::VisualDescription,
    ] {
        let mut row = source(rows.len() as u64 + 1, 7, "SECRET unverified");
        row.provenance = p;
        rows.push(row);
    }
    rows.push(source(18, 50, "SECRET future"));
    rows.push(source(75, 35, "SECRET later sequence"));
    let make = |authority: &Authority| {
        build_for(
            &req,
            authority,
            &rows,
            55,
            |e| e.event != "source-2",
            |r| r.id != "source-2",
            |r| {
                assert_eq!(r.sequence, 1);
                Cues::default()
            },
        )
    };
    let public = make(&req.authority).unwrap();
    assert_eq!(public.episodes.len(), 1);
    assert_eq!(public.episodes[0].record.parents, [rows[0].key.clone()]);
    assert!(!serde_json::to_string(&public).unwrap().contains("SECRET"));
    let mut stale = req.authority.clone();
    stale.authorization += 1;
    assert_eq!(make(&stale), Err(MemoryError::Stale));
}

#[test]
fn rebuilding_a_revision_keeps_only_the_permitted_current_evidence() {
    let req = request();
    let old = source(1, 1, "North");
    let mut repair = old.clone();
    repair.body = "South".into();
    repair.key.version = 2;
    repair.sequence = 2;
    repair.known.from = 2;
    repair.provenance = Provenance::ResearchEdit;
    repair.evidence = vec![EvidenceRef::new("repair", Direction::Revision, 2)];
    let project = |rows: &[MemoryRecord], allow: bool| {
        build_for(
            &req,
            &req.authority,
            rows,
            45,
            |e| allow || e.event != "repair",
            |_| true,
            |_| Cues::default(),
        )
        .unwrap()
    };
    let mut rows = vec![old, repair.clone(), repair.clone()];
    let visible = project(&rows, true);
    assert_eq!(visible.links().count(), 1);
    let current = &visible.episodes[0].record;
    assert_eq!(current.evidence, repair.evidence);
    assert_eq!(current.parents, [repair.key]);
    assert!(current.body.contains("South") && !current.body.contains("North"));
    assert!(project(&rows, false).episodes.is_empty());
    let mut erased = rows[1].clone();
    erased.sequence = 80;
    erased.known.from = 100;
    erased.key.version = 3;
    erased.status = Status::Erased;
    rows.push(erased);
    assert!(project(&rows, true).episodes.is_empty());
}

#[test]
fn stale_replies_and_time_gaps_do_not_reconnect_independent_events() {
    let mut first = source(1, 0, "Opening");
    first.known.until = Some(6 * DAY);
    let mut next = source(2, 3 * DAY, "Another occasion");
    next.valid = None;
    let mut third = source(3, 3 * DAY + 1, "A different person");
    third.participants = vec!["b".into()];
    let rows = [first, next, third];
    let book = build(&partition(), &rows, 4 * DAY, |row| Cues {
        reply_to: (row.sequence == 2).then(|| RecordRef {
            id: rows[0].key.id.clone(),
            version: 99,
        }),
        ..Cues::default()
    })
    .unwrap();
    assert_eq!(book.episodes.len(), 3);
    assert_eq!(book.episodes[0].record.known.until, Some(6 * DAY));
    assert_eq!(book.episodes[1].record.valid, None);
    assert_eq!(book.episodes[1].closed_at, Some(4 * DAY));
    assert!(book.episodes[2].closed_at.is_none());
}
