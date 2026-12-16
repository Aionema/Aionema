use super::*;
use crate::{Receipt, ReplyRef, store::chat::ChatInput};
use aionema_life::Grant;

mod dependencies;
mod lifecycle;
mod rebuild;

fn observed(db: &Ledger, scope: &Scope, event: &str) -> crate::PictureEvidence {
    db.lookup_picture(KEY, scope, event)
        .unwrap()
        .unwrap()
        .evidence()
}

pub(super) const NOW: Timestamp = Timestamp(50);
pub(super) const KEY: &str = "synthetic-generation";
pub(super) const IMAGE_KEY: &str = "synthetic-image-generation";

pub(super) fn room(name: &str) -> Scope {
    Scope {
        platform: "synthetic".into(),
        account: "one".into(),
        conversation: name.into(),
        audience: if name == "direct" {
            Audience::Direct
        } else {
            Audience::Group
        },
        topic: None,
    }
}

fn unbound(path: &Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Dawn".into(),
            source: "synthetic/r2-visual-v1".into(),
            grants: ["alpha", "other", "direct"]
                .map(|name| Grant {
                    scope: room(name),
                    can_send: true,
                })
                .to_vec(),
        },
        &NOW,
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    db.reset_visual(Some(KEY), &NOW).unwrap();
    db
}

fn bind(db: &mut Ledger) {
    db.select_room_model(
        &room("alpha"),
        0,
        Some(binding::ModelRef {
            name: "visual".into(),
            provider: "synthetic".into(),
            model: "fixture".into(),
            generation: "one".into(),
        }),
        "owner",
        &NOW,
    )
    .unwrap();
}

pub(super) fn start(path: &Path) -> Ledger {
    let mut db = unbound(path);
    bind(&mut db);
    db
}

fn meter() -> crate::ModelCall {
    crate::ModelCall {
        profile: "visual".into(),
        provider: "synthetic".into(),
        requested_model: "fixture".into(),
        returned_model: None,
        template: "fixture".into(),
        max_output_tokens: 32,
        temperature: None,
        reasoning_effort: None,
        usage: crate::TokenUsage::default(),
    }
}

pub(super) fn assess(
    db: &mut Ledger,
    id: &str,
    meaning: crate::meaning::Meaning,
    learning: Vec<crate::Hint>,
) {
    struct Fixture(crate::meaning::Meaning, Vec<crate::Hint>);
    impl Model for Fixture {
        fn decide(&mut self, _: &crate::Context) -> std::result::Result<crate::Choice, String> {
            unreachable!()
        }
        fn plan(&mut self, _: &crate::Context) -> std::result::Result<crate::DecisionPlan, String> {
            Ok(crate::DecisionPlan {
                reply_to: Default::default(),
                choice: crate::Choice::Silence,
                model: Some(meter()),
                meaning: Some(self.0.clone()),
                learning: std::mem::take(&mut self.1),
                topic: None,
                knowledge: None,
                tool: None,
                commitments: vec![],
            })
        }
    }
    db.decide(id, &NOW, &mut Fixture(meaning, learning))
        .unwrap();
}

pub(super) fn correct(db: &mut Ledger, id: &str) {
    assess(
        db,
        id,
        crate::meaning::Meaning {
            link: crate::meaning::Link::Correction,
            ..Default::default()
        },
        vec![],
    );
}
fn hold(db: &mut Ledger, id: &str) {
    assess(
        db,
        id,
        crate::meaning::Meaning {
            privacy: crate::meaning::Privacy::Hold,
            ..Default::default()
        },
        vec![],
    );
}

#[test]
fn an_unbound_picture_cannot_enter_automatic_or_historical_visual_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = unbound(&dir.path().join("life.db"));
    let scope = room("alpha");
    db.receive_chat(input(&scope, "unbound", "raw only", true, None), &NOW)
        .unwrap();
    let snapshot = db.snapshot().unwrap();
    assert!(snapshot.event("unbound").is_some());
    assert!(!snapshot.subject.pending.contains("unbound"));
    for _ in 0..2 {
        assert!(!db.eligible_visual(KEY, &scope, "unbound", &NOW).unwrap());
        assert!(
            !db.claim_visual(KEY, &scope, "unbound", "describe", 20, &NOW)
                .unwrap()
        );
        let origins: i64 = db
            .connection
            .query_row(
                "SELECT count(*) FROM visual_origins WHERE event='unbound'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(origins, 0);
        if db
            .snapshot()
            .unwrap()
            .model_binding(&scope)
            .unwrap()
            .target
            .is_none()
        {
            bind(&mut db);
        }
    }
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, 0);
}

pub(super) fn input(
    scope: &Scope,
    id: &str,
    text: &str,
    image: bool,
    reply: Option<&str>,
) -> ChatInput {
    let attachment = image.then(|| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    });
    ChatInput {
        interaction: None,
        platform_fingerprint: None,
        platform_media: None,
        scope: scope.clone(),
        id: id.into(),
        speaker: "member".into(),
        display: "Member".into(),
        text: text.into(),
        platform_time: Some(1),
        addressed: true,
        attachment,
        reply_to: reply.map(|id| ReplyRef {
            event: Some(id.into()),
            platform_message: id.into(),
            to_subject: false,
        }),
    }
}
pub(super) fn picture() -> Picture {
    Picture {
        description: "A violet sign".into(),
        ocr: "周六北坡集合".into(),
        category: "screenshot".into(),
        tags: vec!["mountain".into()],
        uncertain: vec!["foggy".into()],
    }
}

pub(super) fn describe(db: &mut Ledger, scope: &Scope, id: &str, caption: &str) {
    prepare_picture(db, scope, id, caption);
    accept(db, id);
}

fn accept(db: &mut Ledger, id: &str) {
    assess(db, id, Default::default(), vec![]);
}

pub(super) fn prepare_picture(db: &mut Ledger, scope: &Scope, id: &str, caption: &str) {
    db.receive_chat(input(scope, id, caption, true, None), &NOW)
        .unwrap();
    assert!(
        db.claim_visual(KEY, scope, id, "describe", 20, &NOW)
            .unwrap()
    );
    db.record_picture(KEY, scope, id, picture(), &NOW).unwrap();
}

pub(super) fn color_picture(
    db: &mut Ledger,
    scope: &Scope,
    id: &str,
    caption: &str,
    red: u8,
    reply: Option<&str>,
) {
    let mut image = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(2, 2, image::Rgb([red, 0, 0]))
        .write_to(&mut image, image::ImageFormat::Png)
        .unwrap();
    let mut message = input(scope, id, caption, false, reply);
    message.attachment = Some(image.into_inner());
    db.receive_chat(message, &NOW).unwrap();
    if db
        .claim_visual(KEY, scope, id, "describe", 20, &NOW)
        .unwrap()
    {
        db.record_picture(KEY, scope, id, picture(), &NOW).unwrap();
    }
    accept(db, id);
    assert!(db.lookup_picture(KEY, scope, id).unwrap().is_some());
}

pub(super) fn image_embedding(db: &mut Ledger, scope: &Scope, id: &str, values: &[f32]) {
    assert!(
        db.claim_image_embedding(KEY, IMAGE_KEY, scope, id, 20, &NOW)
            .unwrap()
    );
    db.finish_image_embedding(KEY, IMAGE_KEY, scope, id, Some(values), &NOW)
        .unwrap();
}

#[test]
fn image_grants_are_forward_only_and_same_room_reuse_is_free() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let (a, b) = (room("alpha"), room("other"));
    color_picture(&mut db, &a, "old", "before image grant", 1, None);
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    assert!(
        !db.claim_image_embedding(KEY, IMAGE_KEY, &a, "old", 20, &NOW)
            .unwrap()
    );
    color_picture(&mut db, &a, "first", "first caption", 1, None);
    image_embedding(&mut db, &a, "first", &[1.0, 0.0]);
    color_picture(&mut db, &a, "copy", "unrelated caption", 1, None);
    assert!(
        !db.claim_image_embedding(KEY, IMAGE_KEY, &a, "copy", 1, &NOW)
            .unwrap()
    );
    let stats = db.visual_stats(KEY, &NOW).unwrap();
    assert_eq!((stats.image_indexed, stats.today), (2, 2));
    color_picture(&mut db, &b, "foreign", "another room", 1, None);
    assert!(
        db.claim_image_embedding(KEY, IMAGE_KEY, &b, "foreign", 20, &NOW)
            .unwrap()
    );
    drop(db);

    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(
        db.visual_generations().unwrap(),
        (Some(KEY.into()), Some(IMAGE_KEY.into()))
    );
    let basis = crate::VisualBasis {
        generation: KEY.into(),
        sources: vec![observed(&db, &a, "first"), observed(&db, &a, "copy")],
        image_generation: Some(IMAGE_KEY.into()),
    };
    assert!(
        db.snapshot()
            .unwrap()
            .visual_current(&db.connection, &a, Some(&basis))
            .unwrap()
    );
    let next = "next-image-generation";
    db.reset_image_index(KEY, Some(next), &NOW).unwrap();
    assert!(
        !db.snapshot()
            .unwrap()
            .visual_current(&db.connection, &a, Some(&basis))
            .unwrap()
    );
    assert!(
        db.finish_image_embedding(KEY, IMAGE_KEY, &b, "foreign", Some(&[1.0]), &NOW)
            .is_err()
    );
    assert!(
        !db.claim_image_embedding(KEY, next, &a, "copy", 20, &NOW)
            .unwrap()
    );
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().image_indexed, 0);
    color_picture(&mut db, &a, "fresh", "after rotation", 1, None);
    assert!(
        db.claim_image_embedding(KEY, next, &a, "fresh", 20, &NOW)
            .unwrap()
    );
    db.finish_image_embedding(KEY, next, &a, "fresh", None, &NOW)
        .unwrap();
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().failed, 1);
    assert_eq!(
        db.similar_pictures(KEY, &a, "fresh").unwrap()[0]
            .match_kind
            .as_deref(),
        Some("same_file")
    );
    db.reset_visual(None, &NOW).unwrap();
    assert_eq!(db.visual_generations().unwrap(), (None, None));
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, 5);
}

#[test]
fn visual_matches_rank_by_evidence_kind_and_respect_the_turn_horizon() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    color_picture(&mut db, &sc, "near", "other wording", 1, None);
    image_embedding(&mut db, &sc, "near", &[1.0, 0.0]);
    color_picture(&mut db, &sc, "far", "summit", 2, None);
    image_embedding(&mut db, &sc, "far", &[0.0, 1.0]);
    color_picture(&mut db, &sc, "original", "trip", 3, None);
    image_embedding(&mut db, &sc, "original", &[0.98, 0.1]);
    for (id, reply) in [("turn", None), ("quote", Some("far")), ("future", None)] {
        color_picture(&mut db, &sc, id, "summit", 3, reply);
        assert!(
            !db.claim_image_embedding(KEY, IMAGE_KEY, &sc, id, 20, &NOW)
                .unwrap()
        );
    }
    let hits = db.recall_pictures(KEY, &sc, "turn", None).unwrap();
    assert_eq!(
        hits.iter()
            .map(|x| (x.event.as_str(), x.match_kind.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("turn", None),
            ("original", Some("same_file")),
            ("near", Some("visual_similarity")),
        ]
    );
    assert!(hits[2].similarity_milli.unwrap() > 990);
    assert!(hits[2].same_observation(&db.lookup_picture(KEY, &sc, "near").unwrap().unwrap()));
    let quoted = db.recall_pictures(KEY, &sc, "quote", None).unwrap();
    assert_eq!(quoted.len(), 2);
    assert_eq!(quoted[1].event, "far");
    assert_eq!(quoted[1].match_kind, None);
    let related = db.similar_pictures(KEY, &sc, "turn").unwrap();
    assert_eq!(
        related.iter().map(|x| x.event.as_str()).collect::<Vec<_>>(),
        ["future", "quote", "original", "near"]
    );
    assert!(
        db.similar_pictures(KEY, &room("other"), "turn")
            .unwrap()
            .is_empty()
    );
    db.receive_chat(
        input(&sc, "hold-near", "/knowledge hold near", false, None),
        &NOW,
    )
    .unwrap();
    let related = db.similar_pictures(KEY, &sc, "turn").unwrap();
    assert!(related.iter().all(|x| x.event != "near"));
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().image_indexed, 5);
    db.reset_image_index(KEY, None, &NOW).unwrap();
    assert_eq!(db.similar_pictures(KEY, &sc, "turn").unwrap().len(), 3);
}

#[test]
fn same_timestamp_grants_do_not_backfill_and_daily_claims_survive_rotation() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    let direct = room("direct");
    db.reset_visual(None, &NOW).unwrap();
    db.reset_visual(None, &NOW).unwrap();
    db.receive_chat(input(&sc, "old", "Before consent", true, None), &NOW)
        .unwrap();
    let grant = "groups:initial";
    db.reset_visual(Some(grant), &NOW).unwrap();
    assert!(
        !db.receive_chat(input(&sc, "old", "Before consent", true, None), &NOW)
            .unwrap()
    );
    db.receive_chat(input(&direct, "private", "direct", true, None), &NOW)
        .unwrap();
    db.receive_chat(input(&sc, "new", "After consent", true, None), &NOW)
        .unwrap();
    assert_eq!(
        db.connection
            .query_row("SELECT count(*) FROM visual_sources", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(
        !db.claim_visual(grant, &sc, "old", "describe", 1, &NOW)
            .unwrap()
    );
    assert!(
        !db.claim_visual(grant, &direct, "private", "describe", 1, &NOW)
            .unwrap()
    );
    let revision = db.snapshot().unwrap().revision();
    assert!(
        db.claim_visual(grant, &sc, "new", "describe", 1, &NOW)
            .unwrap()
    );
    let mut peer = Ledger::open(&path).unwrap();
    assert!(
        !peer
            .claim_visual(grant, &sc, "new", "describe", 2, &NOW)
            .unwrap()
    );
    peer.reset_visual(Some(KEY), &NOW).unwrap();
    assert_eq!(db.snapshot().unwrap().revision(), revision);
    assert!(
        db.record_picture(grant, &sc, "new", picture(), &NOW)
            .is_err()
    );
    assert!(!db.eligible_visual(KEY, &sc, "new", &NOW).unwrap());
    db.receive_chat(input(&direct, "d2", "Allowed", true, None), &NOW)
        .unwrap();
    assert!(
        !db.claim_visual(KEY, &direct, "d2", "describe", 1, &NOW)
            .unwrap()
    );
    // Only an accepted earlier source remains eligible on the next day.
    accept(&mut db, "d2");
    assert!(
        db.claim_visual(KEY, &direct, "d2", "describe", 1, &Timestamp(86_400_000))
            .unwrap()
    );
    db.visual_failure(KEY, "d2", "describe", &NOW).unwrap();
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().failed, 1);
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, 1);
    assert!(
        db.record_picture(KEY, &direct, "d2", picture(), &NOW)
            .is_err()
    );
}

fn waiting_for(db: &Ledger, event: &str) -> Option<String> {
    db.connection
        .query_row(
            "SELECT waiting_for FROM visual_sources WHERE event=?1",
            [event],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn concurrent_descriptions_share_one_claim_and_keep_each_caption() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    let (a, b) = ("first", "second");
    for (id, caption) in [(a, "one caption"), (b, "another caption")] {
        db.receive_chat(input(&sc, id, caption, true, None), &NOW)
            .unwrap();
    }
    let mut peer = Ledger::open(&path).unwrap();
    let ready = std::sync::Barrier::new(2);
    let (first, second) = std::thread::scope(|s| {
        let worker = s.spawn(|| {
            let reused = peer.reuse_picture(KEY, &sc, b, &NOW);
            ready.wait();
            assert!(!reused.unwrap());
            peer.claim_visual(KEY, &sc, b, "describe", 20, &NOW)
                .unwrap()
        });
        let reused = db.reuse_picture(KEY, &sc, a, &NOW);
        ready.wait();
        assert!(!reused.unwrap());
        let first = db.claim_visual(KEY, &sc, a, "describe", 20, &NOW).unwrap();
        (first, worker.join().unwrap())
    });
    assert_ne!(first, second);
    let (owner, follower) = if first { (a, b) } else { (b, a) };
    assert_eq!(waiting_for(&db, follower).as_deref(), Some(owner));
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, 1);
    assert!(db.lookup_picture(KEY, &sc, follower).unwrap().is_none());
    db.record_picture(KEY, &sc, owner, picture(), &NOW).unwrap();
    assert_eq!(waiting_for(&db, follower), None);
    for (id, caption) in [(a, "one caption"), (b, "another caption")] {
        assert!(peer.lookup_picture(KEY, &sc, id).unwrap().is_none());
        accept(&mut db, id);
        let item = peer.lookup_picture(KEY, &sc, id).unwrap().unwrap();
        assert_eq!(item.picture, picture());
        assert_eq!(item.caption, caption);
    }
}

#[test]
fn an_unfinished_description_releases_its_independent_follower() {
    let sc = room("alpha");
    for end in ["failure", "suspension", "withdrawal"] {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = start(&tmp.path().join("life.db"));
        for id in ["owner", "follower"] {
            db.receive_chat(input(&sc, id, id, true, None), &NOW)
                .unwrap();
        }
        assert!(
            db.claim_visual(KEY, &sc, "owner", "describe", 20, &NOW)
                .unwrap()
        );
        assert!(db.reuse_picture(KEY, &sc, "follower", &NOW).unwrap());
        assert_eq!(waiting_for(&db, "follower").as_deref(), Some("owner"));
        accept(&mut db, "follower");
        match end {
            "failure" => db.visual_failure(KEY, "owner", "describe", &NOW).unwrap(),
            "suspension" => {
                db.transition(Lifecycle::Suspended, &NOW).unwrap();
                db.transition(Lifecycle::Active, &NOW).unwrap();
            }
            "withdrawal" => {
                db.recall_chat(
                    Event {
                        version: 1,
                        id: "withdrawal".into(),
                        scope: sc.clone(),
                        speaker: "member".into(),
                        platform_time: None,
                        text: "recalled".into(),
                        kind: EventKind::Withdraw {
                            question: "owner".into(),
                        },
                    },
                    &NOW,
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        assert_eq!(waiting_for(&db, "follower"), None, "{end}");
        assert!(
            db.record_picture(KEY, &sc, "owner", picture(), &NOW)
                .is_err()
        );
        assert!(db.lookup_picture(KEY, &sc, "follower").unwrap().is_none());
        assert!(
            db.claim_visual(KEY, &sc, "follower", "describe", 20, &NOW)
                .unwrap()
        );
        db.record_picture(KEY, &sc, "follower", picture(), &NOW)
            .unwrap();
        assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, 2);
    }
}

#[test]
fn recall_uses_the_authorized_event_caption_and_never_looks_ahead() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let (a, b) = (room("alpha"), room("other"));
    describe(&mut db, &a, "photo", "hiking club");
    assert!(
        db.claim_visual(KEY, &a, "photo", "embed", 20, &NOW)
            .unwrap()
    );
    for bad in [&[][..], &[0.0, 0.0], &[1.0, f32::NAN], &[f32::INFINITY]] {
        assert!(db.record_embedding(KEY, &a, "photo", bad, &NOW).is_err());
    }
    db.record_embedding(KEY, &a, "photo", &[0.0, 2.0], &NOW)
        .unwrap();
    assert!(db.has_visual_index(KEY, &a).unwrap());
    assert!(!db.has_visual_index(KEY, &b).unwrap());
    db.receive_chat(input(&b, "foreign", "other", true, None), &NOW)
        .unwrap();
    assert!(!db.reuse_picture(KEY, &b, "foreign", &NOW).unwrap());
    assert!(db.lookup_picture(KEY, &b, "photo").unwrap().is_none());
    for n in 0..13 {
        db.receive_chat(input(&a, &format!("turn-{n}"), "hi", false, None), &NOW)
            .unwrap();
    }
    db.receive_chat(
        input(&a, "question", "Where shall we meet?", false, None),
        &NOW,
    )
    .unwrap();
    assert!(
        db.claim_visual(KEY, &a, "question", "query", 20, &NOW)
            .unwrap()
    );
    db.finish_visual_query(KEY, &a, "question", &NOW).unwrap();
    assert!(
        !db.claim_visual(KEY, &a, "question", "query", 20, &NOW)
            .unwrap()
    );
    db.receive_chat(input(&a, "again", "meet", true, None), &NOW)
        .unwrap();
    assert!(db.reuse_picture(KEY, &a, "again", &NOW).unwrap());
    accept(&mut db, "again");
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().indexed, 1);
    assert!(
        db.claim_visual(KEY, &a, "again", "embed", 20, &NOW)
            .unwrap()
    );
    assert!(
        db.record_embedding(KEY, &a, "again", &[0.0, 1.0, 2.0], &NOW)
            .is_err()
    );
    db.record_embedding(KEY, &a, "again", &[1.0, 0.0], &NOW)
        .unwrap();
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert!(
        db.recall_pictures(KEY, &a, "question", None)
            .unwrap()
            .is_empty()
    );
    assert!(
        db.recall_pictures(KEY, &a, "question", Some(&[1.0]))
            .unwrap()
            .is_empty()
    );
    let found = db
        .recall_pictures(KEY, &a, "question", Some(&[0.0, 1.0]))
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].event, "photo");
    assert_eq!(found[0].caption, "hiking club");
    assert_eq!(found[0].picture, picture());
    assert_eq!(
        db.list_pictures(KEY, &a, "北坡").unwrap()[0].caption,
        "meet"
    );
    assert!(db.list_pictures(KEY, &a, "foggy").unwrap().is_empty());
    db.receive_chat(input(&a, "q2", "上次北坡的图", true, Some("photo")), &NOW)
        .unwrap();
    assert!(db.reuse_picture(KEY, &a, "q2", &NOW).unwrap());
    let items = db.recall_pictures(KEY, &a, "q2", None).unwrap();
    assert_eq!(
        items.iter().map(|x| x.event.as_str()).collect::<Vec<_>>(),
        ["q2", "photo"]
    );
    let snapshot = serde_json::to_string(&db.checkpoint().unwrap()).unwrap();
    assert!(!snapshot.contains("violet") && !snapshot.contains(KEY));
}

#[test]
fn governance_retires_dependent_records_and_rejects_late_results() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    describe(&mut db, &sc, "image", "original");
    let original = observed(&db, &sc, "image");
    let valid = |db: &Ledger| {
        basis_valid(
            &db.connection,
            &db.snapshot().unwrap(),
            &sc,
            &crate::VisualBasis {
                generation: KEY.into(),
                sources: vec![original.clone()],
                image_generation: None,
            },
        )
        .unwrap()
    };
    assert!(valid(&db));
    db.receive_chat(input(&sc, "linked", "quote", true, Some("image")), &NOW)
        .unwrap();
    assert!(db.reuse_picture(KEY, &sc, "linked", &NOW).unwrap());
    assert!(
        db.claim_visual(KEY, &sc, "linked", "embed", 20, &NOW)
            .unwrap()
    );
    db.receive_chat(
        input(&sc, "revision", "更正：改去南门", false, Some("image")),
        &NOW,
    )
    .unwrap();
    correct(&mut db, "revision");
    assert!(!valid(&db));
    assert!(db.list_pictures(KEY, &sc, "").unwrap().is_empty());
    assert!(
        db.record_embedding(KEY, &sc, "linked", &[1.0], &NOW)
            .is_err()
    );
    assert!(db.eligible_visual(KEY, &sc, "revision", &NOW).unwrap());
    describe(&mut db, &sc, "second", "two");
    db.receive_chat(
        input(&sc, "hold", "/knowledge hold second", false, None),
        &NOW,
    )
    .unwrap();
    assert!(db.lookup_picture(KEY, &sc, "second").unwrap().is_none());
    for (id, text) in [("cmd", "/source"), ("private", "keep this private")] {
        db.receive_chat(input(&sc, id, text, true, None), &NOW)
            .unwrap();
        if id == "private" {
            hold(&mut db, id);
        }
        assert!(!db.claim_visual(KEY, &sc, id, "describe", 20, &NOW).unwrap());
    }
    describe(&mut db, &sc, "third", "three");
    describe(&mut db, &room("other"), "fourth", "four");
    db.transition(Lifecycle::Suspended, &NOW).unwrap();
    db.recall_chat(
        Event {
            version: 1,
            id: "recall".into(),
            scope: sc.clone(),
            speaker: "member".into(),
            platform_time: None,
            text: "recalled".into(),
            kind: EventKind::Withdraw {
                question: "third".into(),
            },
        },
        &NOW,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().pictures, 1);
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &room("other"), "fourth", &NOW)
        .unwrap();
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().pictures, 0);
    describe(&mut db, &sc, "last", "five");
    for can_send in [false, true] {
        db.grant_chat_scope(
            Grant {
                scope: sc.clone(),
                can_send,
            },
            &NOW,
        )
        .unwrap();
    }
    assert!(db.lookup_picture(KEY, &sc, "last").unwrap().is_none());
    assert!(!db.eligible_visual(KEY, &sc, "last", &NOW).unwrap());
    describe(&mut db, &sc, "end", "six");
    db.transition(Lifecycle::Suspended, &NOW).unwrap();
    db.terminate(life, &NOW).unwrap();
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().pictures, 0);
}

struct Planner(crate::VisualBasis);
impl Model for Planner {
    fn decide_with_metadata(
        &mut self,
        c: &crate::Context,
    ) -> std::result::Result<(crate::Choice, Option<crate::ModelCall>), String> {
        Ok((self.decide(c)?, Some(meter())))
    }
    fn visual_basis(&self) -> Option<&crate::VisualBasis> {
        Some(&self.0)
    }
    fn decide(&mut self, _: &crate::Context) -> std::result::Result<crate::Choice, String> {
        Ok(crate::Choice::Reply("Synthetic answer".into()))
    }
}

#[derive(Default)]
struct Sink(usize);
impl crate::Sender for Sink {
    fn send(&mut self, _: &crate::Action) -> Receipt {
        self.0 += 1;
        Receipt::Delivered(format!("receipt-{}", self.0))
    }
}

#[test]
fn filtering_old_replies_does_not_hide_unrelated_new_answers() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    let lease = db.acquire(2000, &NOW).unwrap();
    let mut sink = Sink::default();
    color_picture(&mut db, &sc, "photo", "old schedule", 1, None);
    for i in 0..14 {
        db.receive_chat(input(&sc, &format!("note-{i}"), "hello", false, None), &NOW)
            .unwrap();
    }
    color_picture(&mut db, &sc, "other", "independent", 2, None);
    let mut planner = Planner(crate::VisualBasis {
        generation: KEY.into(),
        sources: vec![observed(&db, &sc, "photo")],
        image_generation: None,
    });
    for (id, text) in [
        ("asked", "What time?"),
        ("continued", "And where?"),
        ("hold", "/knowledge hold photo"),
        ("fresh", "New topic"),
        ("next", "Carry on"),
    ] {
        db.receive_chat(input(&sc, id, text, false, None), &NOW)
            .unwrap();
        if matches!(id, "hold" | "next") {
            continue;
        }
        db.decide(id, &NOW, &mut planner).unwrap();
        db.dispatch(id, &lease, &NOW, &mut sink).unwrap();
        planner.0.sources = vec![observed(&db, &sc, "other")];
    }
    let history = db
        .snapshot()
        .unwrap()
        .subject
        .dialogue_history(&sc, Some("next"));
    let offered = |id: &str| {
        history
            .iter()
            .any(|line| line.from_subject && line.event == id)
    };
    assert_eq!(sink.0, 3);
    assert!(!offered("asked"));
    assert!(!offered("continued"));
    assert!(
        history
            .iter()
            .any(|line| !line.from_subject && line.event == "asked")
    );
    assert!(offered("fresh"));
}

#[test]
fn quote_lineage_and_in_flight_delivery_follow_the_image_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    let mut sink = Sink::default();
    let lease = db.acquire(2000, &NOW).unwrap();
    describe(&mut db, &sc, "old-photo", "original");
    for i in 0..14 {
        db.receive_chat(input(&sc, &format!("line-{i}"), "hello", false, None), &NOW)
            .unwrap();
    }
    let mut planner = Planner(crate::VisualBasis {
        generation: KEY.into(),
        sources: vec![observed(&db, &sc, "old-photo")],
        image_generation: None,
    });
    db.receive_chat(input(&sc, "question", "Where?", false, None), &NOW)
        .unwrap();
    db.decide("question", &NOW, &mut planner).unwrap();
    db.dispatch("question", &lease, &NOW, &mut sink).unwrap();
    assert_eq!(sink.0, 1);
    let snap = db.snapshot().unwrap();
    let sources = snap.reply_sources(&sc, "question").unwrap();
    assert!(sources.iter().any(|e| e.event == "old-photo"));
    let mut quote = input(&sc, "quote", "new caption", true, Some("question"));
    quote.reply_to.as_mut().unwrap().to_subject = true;
    db.receive_chat(quote, &NOW).unwrap();
    assert!(db.reuse_picture(KEY, &sc, "quote", &NOW).unwrap());
    db.receive_chat(input(&sc, "unrelated", "independent", true, None), &NOW)
        .unwrap();
    assert!(db.reuse_picture(KEY, &sc, "unrelated", &NOW).unwrap());
    accept(&mut db, "unrelated");
    db.receive_chat(
        input(&sc, "held", "/knowledge hold old-photo", false, None),
        &NOW,
    )
    .unwrap();
    assert!(!db.eligible_visual(KEY, &sc, "quote", &NOW).unwrap());
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().pictures, 1);
    planner.0.sources = vec![observed(&db, &sc, "unrelated")];
    db.receive_chat(input(&sc, "pending", "Which?", false, None), &NOW)
        .unwrap();
    let snapshot = db.snapshot().unwrap();
    let answered = |line: &crate::DialogueLine| line.event == "question" && line.from_subject;
    assert!(
        !snapshot
            .subject
            .dialogue_history(&sc, Some("pending"))
            .iter()
            .any(answered)
    );
    assert!(
        snapshot
            .subject
            .dialogue_history(&sc, None)
            .iter()
            .any(answered)
    );
    db.decide("pending", &NOW, &mut planner).unwrap();
    assert!(db.snapshot().unwrap().queued_reply("pending"));
    Ledger::open(&path)
        .unwrap()
        .reset_visual(None, &NOW)
        .unwrap();
    assert_eq!(
        db.dispatch("pending", &lease, &NOW, &mut sink).unwrap(),
        Some(DeliveryStatus::Suppressed)
    );
    assert_eq!(sink.0, 1);
}

#[test]
fn correction_rejects_stale_delivery_and_historical_embedding_work() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    let lease = db.acquire(2_000, &NOW).unwrap();
    describe(&mut db, &sc, "source", "posted schedule");
    db.receive_chat(input(&sc, "waiting", "When?", false, None), &NOW)
        .unwrap();
    let mut planner = Planner(crate::VisualBasis {
        generation: KEY.into(),
        image_generation: None,
        sources: vec![observed(&db, &sc, "source")],
    });
    db.decide("waiting", &NOW, &mut planner).unwrap();
    assert!(db.snapshot().unwrap().queued_reply("waiting"));

    // The operator has authorized text embeddings, but the old version's
    // grant must not silently cover a revised description.
    let spec = super::rebuild::GrantSpec {
        generation: KEY.into(),
        image_generation: None,
        semantic: true,
        daily_limit: 20,
    };
    let original = db.rebuild_preview(&spec, &sc, 10, &NOW).unwrap();
    let batch = db
        .start_rebuild(&spec, &sc, 10, &original.receipt, &NOW)
        .unwrap();
    let in_flight = db.claim_rebuild(&spec, &NOW).unwrap().unwrap();
    let mut who = editor::EditorIdentity {
        operator: "reviewer".into(),
        login: "test-session".into(),
        expected_branch: None,
    };
    let session = db
        .enable_editor(&who, &sc, "read timetable", 10_000, &NOW)
        .unwrap();
    who.expected_branch = Some(session.branch);
    let mut corrected = picture();
    corrected.ocr = "Sunday at noon".into();
    db.edit_picture(
        &who,
        &sc,
        "source",
        1,
        corrected,
        "Read the visible date",
        &NOW,
    )
    .unwrap();
    let approval = db
        .prepare_picture_repair(&who, &sc, "source", 2, &NOW)
        .unwrap();
    db.apply_picture_repair(&who, &sc, "source", &approval.token, approval.life_id, &NOW)
        .unwrap();

    let status = db.rebuild_job().unwrap().unwrap();
    assert_eq!(status.id, batch.id);
    assert_eq!(status.status, "cancelled");
    assert!(
        db.finish_rebuild(
            &spec,
            &in_flight,
            super::rebuild::Output::Vector(vec![1.0, 0.0]),
            &NOW
        )
        .is_err()
    );
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().indexed, 0);
    assert!(
        !db.claim_visual(KEY, &sc, "source", "embed", 20, &NOW)
            .unwrap()
    );
    assert!(
        !db.snapshot()
            .unwrap()
            .visual_current(&db.connection, &sc, planner.visual_basis())
            .unwrap()
    );
    let mut sink = Sink::default();
    assert_eq!(
        db.dispatch("waiting", &lease, &NOW, &mut sink).unwrap(),
        Some(DeliveryStatus::Suppressed)
    );
    assert_eq!(sink.0, 0);
    let fresh = db.rebuild_preview(&spec, &sc, 10, &NOW).unwrap();
    assert_eq!((fresh.describe, fresh.text), (0, 1));
    db.start_rebuild(&spec, &sc, 10, &fresh.receipt, &NOW)
        .unwrap();
    let work = db.claim_rebuild(&spec, &NOW).unwrap().unwrap();
    assert!(
        matches!(&work.input,super::rebuild::Input::Text(line) if line.contains("Sunday at noon") && !line.contains("周六北坡集合"))
    );
    db.finish_rebuild(
        &spec,
        &work,
        super::rebuild::Output::Vector(vec![0.0, 1.0]),
        &NOW,
    )
    .unwrap();
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().indexed, 1);
    assert_eq!(observed(&db, &sc, "source").version, 2);
}

#[test]
fn a_focused_follow_up_does_not_import_another_posters_matching_ocr() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let scope = room("alpha");
    color_picture(&mut db, &scope, "first", "天文台登山路线", 25, None);
    color_picture(&mut db, &scope, "second", "礼堂排练日程", 85, None);
    db.receive_chat(
        input(
            &scope,
            "question",
            "天文台登山路线周六北坡集合吗？",
            false,
            Some("first"),
        ),
        &NOW,
    )
    .unwrap();
    let recalled = db.recall_pictures(KEY, &scope, "question", None).unwrap();
    assert_eq!(
        recalled
            .iter()
            .map(|p| p.event.as_str())
            .collect::<Vec<_>>(),
        ["first"]
    );
    assert!(db.lookup_picture(KEY, &scope, "second").unwrap().is_some());
}

mod workspace;
