use super::*;
use crate::{ReplyRef, store::chat::ChatInput};
use aionema_life::Grant;

const NOW: Timestamp = Timestamp(50);
const KEY: &str = "synthetic-generation";

fn room(name: &str) -> Scope {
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

fn start(path: &Path) -> Ledger {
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

fn input(scope: &Scope, id: &str, text: &str, image: bool, reply: Option<&str>) -> ChatInput {
    let attachment = image.then(|| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    });
    ChatInput {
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
fn picture() -> Picture {
    Picture {
        description: "A violet sign".into(),
        ocr: "周六北坡集合".into(),
        category: "screenshot".into(),
        tags: vec!["mountain".into()],
        uncertain: vec!["foggy".into()],
    }
}

fn describe(db: &mut Ledger, scope: &Scope, id: &str, caption: &str) {
    db.receive_chat(input(scope, id, caption, true, None), &NOW)
        .unwrap();
    assert!(
        db.claim_visual(KEY, scope, id, "describe", 20, &NOW)
            .unwrap()
    );
    db.record_picture(KEY, scope, id, picture(), &NOW).unwrap();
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
        ["q2", "photo", "again"]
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
    let valid = |db: &Ledger| {
        basis_valid(
            &db.connection,
            &db.snapshot().unwrap(),
            KEY,
            &sc,
            &["image".into()],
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
        sources: vec!["old-photo".into()],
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
    db.receive_chat(
        input(&sc, "held", "/knowledge hold old-photo", false, None),
        &NOW,
    )
    .unwrap();
    assert!(!db.eligible_visual(KEY, &sc, "quote", &NOW).unwrap());
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().pictures, 1);
    planner.0.sources = vec!["unrelated".into()];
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
