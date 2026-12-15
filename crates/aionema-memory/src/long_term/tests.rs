//! Public, synthetic contract fixtures. Product-path retrieval and ranking
//! have separate assertions at the ledger and gateway boundaries.
use super::*;
use aionema_life::Audience;

fn sample() -> (RecallRequest, MemoryRecord) {
    let partition = Partition {
        life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap(),
        branch: "main".into(),
        scope: Scope {
            platform: "console".into(),
            account: "lab".into(),
            audience: Audience::Group,
            conversation: "observatory".into(),
            topic: None,
        },
    };
    (
        RecallRequest {
            authority: Authority {
                partition: partition.clone(),
                purpose: Purpose::Planning,
                authorization: 4,
                recipient: "test-planner".into(),
                index_generation: 3,
                watermark: 7,
            },
            operation: Operation::Person,
            trigger: Trigger::Explicit,
            query: "Which tea?".into(),
            requester: "mira".into(),
            target: Some("mira".into()),
            current_event: Some("question".into()),
            known_at: 80,
            valid: None,
            historical: false,
            allow_media: false,
            budget: Budget::daily(100),
        },
        MemoryRecord {
            schema: CONTRACT,
            partition,
            key: RecordRef {
                id: "preference".into(),
                version: 1,
            },
            kind: MemoryKind::Social,
            title: "茶".into(),
            body: "喜欢桂花乌龙".into(),
            participants: vec!["mira".into()],
            subject: Some("mira".into()),
            claimant: Some("mira".into()),
            evidence: vec![EvidenceRef::new("tea", Direction::Incoming, 1)],
            parents: vec![],
            provenance: Provenance::SelfReport,
            confidence: 9000,
            importance: 5000,
            valid: Some(Period {
                from: 20,
                until: None,
            }),
            known: Period {
                from: 40,
                until: None,
            },
            sequence: 1,
            status: Status::Current,
        },
    )
}

#[test]
fn same_display_name_does_not_substitute_an_account_or_source() {
    let (mut req, tea) = sample();
    for body in ["喜欢桂花乌龙", "住在乌得勒支", "擅长修相机"] {
        let r = MemoryRecord {
            body: body.into(),
            ..tea.clone()
        };
        assert!(
            req.admits(&r, &req.authority, 81, |_| true, |_| true)
                .is_ok()
        );
    }
    req.target = Some("different-mira".into());
    assert_eq!(
        req.admits(&tea, &req.authority, 81, |_| true, |_| true),
        Err(MemoryError::Unavailable)
    );
    req.target = None;
    let mut private = tea.clone();
    private.partition.scope.audience = Audience::Direct;
    private.body = "担心家里的情况".into();
    assert_eq!(
        req.admits(&private, &req.authority, 81, |_| panic!(), |_| panic!()),
        Err(MemoryError::Scope)
    );
    let mut other = req.authority.clone();
    other.recipient = "writer".into();
    assert_eq!(
        req.admits(&tea, &other, 81, |_| true, |_| true),
        Err(MemoryError::Stale)
    );
}

#[test]
fn indirect_and_implicit_memories_require_every_hop_and_current_authority() {
    let (mut req, mut r) = sample();
    req.trigger = Trigger::Implicit;
    req.query = "凌晨三点的廉价机票".into();
    r.kind = MemoryKind::Episodic;
    r.body = "乘红眼航班后睡掉了第一天".into();
    r.evidence = vec![EvidenceRef::new("flight", Direction::Incoming, 1)];
    assert!(
        req.admits(&r, &req.authority, 81, |_| true, |_| true)
            .is_ok()
    );
    r.body = "研究组与项目".into();
    r.evidence
        .push(EvidenceRef::new("project", Direction::Incoming, 2));
    r.parents.push(RecordRef {
        id: "supervisor".into(),
        version: 2,
    });
    assert_eq!(
        req.admits(&r, &req.authority, 81, |e| e.revision == 1, |_| true),
        Err(MemoryError::Unavailable)
    );
    assert_eq!(
        req.admits(&r, &req.authority, 81, |_| true, |e| e.version == 1),
        Err(MemoryError::Unavailable)
    );
    r.evidence[0].event = "question".into();
    assert_eq!(
        req.admits(&r, &req.authority, 81, |_| true, |_| true),
        Err(MemoryError::Unavailable)
    );
    r.evidence[0].event = "flight".into();
    for flag in [Status::PendingReview, Status::Revoked, Status::Erased] {
        r.status = flag;
        assert_eq!(
            req.admits(&r, &req.authority, 81, |_| true, |_| true),
            Err(MemoryError::Unavailable)
        );
    }
}

#[test]
fn past_images_and_corrections_preserve_both_time_axes() {
    let (mut req, mut image) = sample();
    image.body = "北坡".into();
    image.provenance = Provenance::VisualDescription;
    image.evidence[0].direction = Direction::Media;
    image.evidence[0].span = Some([0, 3]);
    assert!(image.evidence[0].valid_for(&image.body));
    assert!(!image.evidence[0].valid_for("12北坡"));
    let admit =
        |q: &RecallRequest, r: &MemoryRecord| q.admits(r, &q.authority, 81, |_| true, |_| true);
    assert_eq!(admit(&req, &image), Err(MemoryError::Unavailable));
    req.allow_media = true;
    image.status = Status::Superseded;
    image.valid.as_mut().unwrap().until = Some(55);
    image.known.until = Some(70);
    let mut correction = image.clone();
    correction.body = "改在南门".into();
    correction.key.version = 2;
    correction.provenance = Provenance::ResearchEdit;
    correction.valid = Some(Period {
        from: 55,
        until: None,
    });
    correction.known = Period {
        from: 70,
        until: None,
    };
    correction.status = Status::Current;
    assert!(admit(&req, &correction).is_ok());
    assert_eq!(admit(&req, &image), Err(MemoryError::Time));
    req.historical = true;
    req.known_at = 60;
    req.valid = Some(Period {
        from: 50,
        until: Some(55),
    });
    assert!(admit(&req, &image).is_ok());
    assert_eq!(admit(&req, &correction), Err(MemoryError::Time));
    req.valid = Some(Period {
        from: 55,
        until: Some(57),
    });
    assert_eq!(admit(&req, &image), Err(MemoryError::Time));
    req.known_at = 70;
    assert!(admit(&req, &correction).is_ok());
}

#[test]
fn a_decision_is_not_a_receipt_and_recall_can_return_nothing() {
    let (mut req, mut r) = sample();
    r.kind = MemoryKind::Autobiographical;
    r.provenance = Provenance::SubjectDecision;
    r.evidence[0].direction = Direction::Decision;
    assert_eq!(r.validate(), Ok(()));
    r.provenance = Provenance::ConfirmedDelivery;
    assert_eq!(r.validate(), Err(MemoryError::Invalid));
    req.query = "不聊这个了".into();
    req.budget.tokens = 0;
    assert_eq!(req.check(&req.authority, 81), Err(MemoryError::Budget));
    assert_eq!(
        Operation::ALL
            .iter()
            .map(|k| k.tool())
            .collect::<BTreeSet<_>>()
            .len(),
        8
    );
    assert!(serde_json::from_str::<MemoryRecord>(&serde_json::to_string(&r).unwrap()).is_ok());
}
