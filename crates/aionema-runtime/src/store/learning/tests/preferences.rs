//! End-to-end checks through a metered synthetic planner. No external
//! requests, real chat archives or model packages are needed.
use super::*;
use crate::store::tools::memory;
use serde_json::json;

#[test]
fn disabling_associations_keeps_explicit_retrieval_and_suppresses_duplicate_copies() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let sc = room(Audience::Group);
    chat(
        &mut db,
        &sc,
        "fact",
        "Amber lantern near the east gate",
        None,
    );
    propose(
        &mut db,
        "fact",
        vec![excerpt(
            Kind::Memory,
            "Amber",
            "Amber lantern near the east gate",
        )],
    );
    let item = db
        .snapshot()
        .unwrap()
        .catalog(&sc)
        .into_iter()
        .find(|r| r.kind == Kind::Memory)
        .unwrap()
        .clone();
    // A native fact yields a direct extract. A model inference, even when
    // quoted verbatim, may only become a reflection interpretation.
    db.observe(
        crate::Event {
            version: crate::EVENT_VERSION,
            id: "statement".into(),
            scope: sc.clone(),
            speaker: "guest".into(),
            text: "Beacon by the north gate".into(),
            platform_time: Some(10),
            kind: EventKind::Statement {
                key: "Beacon".into(),
                replaces: None,
                source: crate::SourceKind::Observation,
            },
        },
        &NOW,
    )
    .unwrap();
    db.queue_reflection(
        &sc,
        reflection::Spec {
            id: "extract".into(),
            kind: reflection::Kind::Consolidation,
            objects: vec!["fact:Beacon".into()],
            topic: "Beacon".into(),
            max_passages: 1,
            expires_at: 100,
        },
        &NOW,
    )
    .unwrap();
    db.run_reflection(
        &sc,
        "extract",
        &NOW,
        &mut reflection_rules::RuleReflector::Prioritized,
    )
    .unwrap();
    assert!(
        !db.snapshot()
            .unwrap()
            .consolidated(&sc, "Beacon")
            .is_empty()
    );
    chat(&mut db, &sc, "vocabulary", "Amber terminology", None);
    propose(
        &mut db,
        "vocabulary",
        vec![
            hint(Kind::Jargon, "Amber"),
            hint(Kind::Expression, "terminology"),
        ],
    );
    let saved = update(&mut db, &sc, |p| {
        p.preferences.recall_limit = 0;
        p.preferences.history_limit = 0;
        p.preferences.learning_threshold = 5;
    });
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(
        db.snapshot().unwrap().learning_settings(&sc).unwrap(),
        saved
    );
    chat(&mut db, &sc, "question", "Amber Beacon terminology", None);
    let mut calls = 0;
    plan(&mut db, "question", |ctx| {
        calls += 1;
        let view = ctx.chat.as_ref().unwrap();
        assert!(view.history.is_empty());
        assert!(ctx.consolidated.iter().all(|i| i.kind != Kind::Memory));
        assert!(view.learned.iter().all(|i| i.kind != Kind::Memory));
        assert!(view.learned.iter().any(|i| i.kind == Kind::Jargon));
        assert!(view.learned.iter().any(|i| i.kind == Kind::Expression));
        let recall = view.recall.as_ref().unwrap();
        let mut reply = decision(Choice::Silence, vec![]);
        if calls == 1 {
            assert!(recall.results.is_empty());
            assert!(recall.trace.candidates.is_empty());
            assert!(memory::menu(ctx).contains(&"memory.search"));
            reply.tool = memory::decode(json!({"operation":"memory.search",
                "arguments":{"kind":"semantic","query":"Amber","limit":1}}));
        } else {
            assert!(memory::menu(ctx).is_empty());
            assert_eq!(recall.results.len(), 1);
            assert!(recall.results[0].item.summary.contains("east gate"));
            assert_eq!(recall.results[0].evidence[0].event, "fact");
        }
        reply
    })
    .unwrap();
    assert_eq!(calls, 2);
    assert!(!db.snapshot().unwrap().queued_reply("question"));
    assert!(
        db.snapshot()
            .unwrap()
            .catalog(&sc)
            .iter()
            .any(|v| v.id == item.id)
    );

    // Explicit reads bypass association speed, never category authorization.
    update(&mut db, &sc, |p| p.memory.use_catalog = false);
    chat(&mut db, &sc, "restricted", "Amber terminology", None);
    let mut count = 0;
    plan(&mut db, "restricted", |ctx| {
        count += 1;
        let mut reply = decision(Choice::Silence, vec![]);
        if count == 1 {
            reply.tool = memory::decode(json!({"operation":"memory.search",
                "arguments":{"kind":"semantic","query":"Amber"}}));
        } else {
            assert!(
                ctx.chat
                    .as_ref()
                    .unwrap()
                    .recall
                    .as_ref()
                    .unwrap()
                    .results
                    .is_empty()
            );
        }
        reply
    })
    .unwrap();
    assert_eq!(count, 2);
}
