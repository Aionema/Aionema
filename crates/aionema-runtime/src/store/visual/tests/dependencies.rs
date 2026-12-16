//! No raw visual material or derived answer may seed generic text recall.
use super::*;
use crate::{Choice, Context, store::recall::VisualDependencies};
use aionema_memory::long_term::{Direction, EvidenceRef};

struct Text(&'static str);
impl Model for Text {
    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(Choice, Option<crate::ModelCall>), String> {
        Ok((self.decide(c)?, Some(meter())))
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(Choice::Reply(self.0.into()))
    }
}

fn delivered(
    db: &mut Ledger,
    id: &str,
    text: &str,
    model: &mut impl Model,
    lease: &Lease,
    sink: &mut Sink,
) {
    db.receive_chat(input(&room("alpha"), id, text, false, None), &NOW)
        .unwrap();
    db.decide(id, &NOW, model).unwrap();
    db.dispatch(id, lease, &NOW, sink).unwrap();
}

#[test]
fn generic_recall_distinguishes_the_question_from_a_picture_derived_answer_and_its_followups() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = start(&path);
    let sc = room("alpha");
    let lease = db.acquire(2000, &NOW).unwrap();
    let mut sink = Sink::default();
    describe(&mut db, &sc, "picture", "restricted-caption");
    let mut visual = Planner(crate::VisualBasis {
        generation: KEY.into(),
        image_generation: None,
        sources: vec![observed(&db, &sc, "picture")],
    });
    delivered(
        &mut db,
        "question",
        "Independent question",
        &mut visual,
        &lease,
        &mut sink,
    );
    delivered(
        &mut db,
        "next",
        "And then?",
        &mut Text("first visual derivative"),
        &lease,
        &mut sink,
    );
    delivered(
        &mut db,
        "later",
        "Anything else?",
        &mut Text("second visual derivative"),
        &lease,
        &mut sink,
    );
    assert_eq!(sink.0, 3);
    let mut quoted = input(&sc, "quoted", "I like GuessedOCR", false, Some("later"));
    quoted.reply_to.as_mut().unwrap().to_subject = true;
    db.receive_chat(quoted, &NOW).unwrap();
    let state = db.snapshot().unwrap();
    let boundary = VisualDependencies::new(&state);
    assert!(boundary.visual_input("picture"));
    assert!(boundary.visual_input("quoted"));
    assert!(!boundary.visual_input("question"));
    for id in ["question", "next", "later"] {
        assert!(boundary.visual_reply(id));
        assert!(boundary.allows_evidence(&EvidenceRef::new(id, Direction::Incoming, 1)));
        assert!(!boundary.allows_evidence(&EvidenceRef::new(id, Direction::Delivery, 1)));
    }
    let assert_filtered = |db: &Ledger| {
        let docs = db.memory_records(&sc).unwrap();
        assert!(docs.iter().any(|r| r.body == "Independent question"));
        assert!(docs.iter().all(|r| !r.body.contains("Synthetic answer")
            && !r.body.contains("visual derivative")
            && !r.body.contains("GuessedOCR")
            && !r.body.contains("restricted-caption")));
        let raw: i64 = db
            .connection
            .query_row(
                "SELECT count(*) FROM lm_records WHERE document LIKE '%visual derivative%'
              OR document LIKE '%GuessedOCR%' OR document LIKE '%Synthetic answer%'
              OR document LIKE '%restricted-caption%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw, 0);
    };
    assert_filtered(&db);
    db.reset_visual(None, &NOW).unwrap();
    db.rebuild_memory_index(state.birth().life_id).unwrap();
    drop(db);
    let db = Ledger::open(&path).unwrap();
    assert_filtered(&db);
    assert!(
        db.memory_catalog(&sc, "GuessedOCR", true, 16)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_tool_reply_reference_outside_history_remains_a_transitive_dependency() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life"));
    let sc = room("alpha");
    let lease = db.acquire(2000, &NOW).unwrap();
    let mut sink = Sink::default();
    describe(&mut db, &sc, "photo", "raw image");
    let mut visual = Planner(crate::VisualBasis {
        generation: KEY.into(),
        image_generation: None,
        sources: vec![observed(&db, &sc, "photo")],
    });
    delivered(
        &mut db,
        "old",
        "What's on the board?",
        &mut visual,
        &lease,
        &mut sink,
    );
    for i in 0..15 {
        db.receive_chat(
            input(
                &sc,
                &format!("line-{i}"),
                &format!("unrelated {i}"),
                false,
                None,
            ),
            &NOW,
        )
        .unwrap();
    }
    delivered(
        &mut db,
        "tool",
        "Later question",
        &mut Text("A new reply"),
        &lease,
        &mut sink,
    );
    delivered(
        &mut db,
        "child",
        "Follow-up",
        &mut Text("An answer"),
        &lease,
        &mut sink,
    );
    let mut state = db.snapshot().unwrap();
    let current = VisualDependencies::new(&state);
    assert!(current.visual_reply("old"));
    assert!(!current.visual_reply("tool"));
    assert!(!current.visual_reply("child"));
    // The host appends the chosen tool sources after constructing the normal
    // decision. Model execution and historical raw output are unnecessary here.
    let turn = state
        .subject
        .trace
        .iter_mut()
        .find(|r| r.event == "tool" && matches!(r.stage, Stage::Decision { .. }))
        .unwrap();
    turn.reply_evidence.push("old".into());
    let guarded = VisualDependencies::new(&state);
    assert!(guarded.visual_reply("tool"));
    assert!(guarded.visual_reply("child"));
    assert!(!guarded.visual_input("tool"));
    let mut event = EvidenceRef::new("tool", Direction::Incoming, 1);
    assert!(guarded.allows_evidence(&event));
    event.media_sha256 = Some("a".repeat(64));
    assert!(!guarded.allows_evidence(&event));
}
