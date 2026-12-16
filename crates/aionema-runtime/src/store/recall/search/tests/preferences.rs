//! Exercise life settings on the same ledger prefix. No timestamps, labels
//! or corroborations are derived from the query text.
use super::*;
use crate::{
    meaning::{Link, Meaning},
    store::fixture,
};
use aionema_memory::learning::MemoryPreferences;

fn tune(db: &mut Ledger, at: i64, change: impl FnOnce(&mut MemoryPreferences)) {
    let owner = editor::EditorIdentity {
        operator: "owner".into(),
        login: "fixture".into(),
        expected_branch: None,
    };
    let sc = room(false);
    let mut old = db.snapshot().unwrap().learning_settings(&sc).unwrap();
    change(&mut old.settings.preferences);
    db.set_learning_settings(&owner, &sc, old.version, old.settings, &Timestamp(at))
        .unwrap();
}

fn source(db: &Ledger, event: &str, kind: MemoryKind) -> MemoryRecord {
    db.memory_records(&room(false))
        .unwrap()
        .into_iter()
        .find(|r| r.kind == kind && r.evidence.len() == 1 && r.evidence[0].event == event)
        .unwrap()
}

fn returned(read: &TurnRecall, key: &RecordRef) -> bool {
    read.results.iter().any(|r| r.key == *key)
}

fn approve(db: &mut Ledger, id: &str, speaker: &str, at: i64, catalog: bool) {
    let text = "Amber canopy";
    input(db, id, text, at, speaker, false, None);
    let mut plan = fixture::plan(Choice::Silence);
    plan.meaning = Some(Meaning {
        link: Link::Independent,
        confirmed: Some(text.into()),
        ..Default::default()
    });
    if catalog {
        plan.learning = vec![fixture::quote(LearnedKind::Memory, "Amber", text)];
    }
    fixture::decide(db, id, &Timestamp(at), plan);
}

#[test]
fn formation_counts_independent_approved_sources_and_binds_their_versions() {
    for catalog in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(dir.path());
        tune(&mut db, 5, |p| {
            p.learning_threshold = 5;
            p.recall_limit = 1;
            p.history_limit = 0;
        });
        for (i, speaker) in ["a", "b", "c", "d"].into_iter().enumerate() {
            approve(&mut db, speaker, speaker, 10 + i as i64, catalog);
        }
        // Repeated authors, unassessed text and a different partition
        // cannot turn four independent observations into five.
        approve(&mut db, "repeat", "d", 14, false);
        input(
            &mut db,
            "unreviewed",
            "Amber canopy",
            15,
            "other",
            false,
            None,
        );
        input(&mut db, "private", "Amber canopy", 16, "guest", true, None);
        fixture::annotate(
            &mut db,
            "private",
            &Timestamp(16),
            Meaning {
                link: Link::Independent,
                confirmed: Some("Amber canopy".into()),
                ..Default::default()
            },
        );
        let kind = if catalog {
            MemoryKind::Semantic
        } else {
            MemoryKind::Episodic
        };
        let original = source(&db, "a", kind);
        say(&mut db, "ask", "Amber canopy", 17);
        let before = query(&db, "ask", 18);
        assert!(
            recall(&before)
                .meta
                .excluded
                .contains(&(original.key.clone(), policy::Exclusion::Forming)),
            "{:?}",
            recall(&before)
        );
        let explicit = lookup(
            &db,
            &before,
            Operation::Search,
            json!({"query":"Amber canopy","limit":4,"known_at_ms":10}),
            18,
        )
        .unwrap();
        assert!(returned(&explicit, &original.key), "{:?}", explicit);
        assert!(
            explicit
                .results
                .iter()
                .flat_map(|r| &r.evidence)
                .all(|e| e.event != "private")
        );

        tune(&mut db, 19, |p| p.learning_threshold = 4);
        drop(db);
        let mut db = Ledger::open(dir.path().join("life.db")).unwrap();
        let admitted = query(&db, "ask", 20);
        assert_eq!(
            recall(&admitted).results.len(),
            1,
            "{:?}",
            recall(&admitted)
        );
        assert!(
            returned(recall(&admitted), &original.key),
            "catalog {catalog} {:?}",
            recall(&admitted)
        );
        assert_eq!(source(&db, "a", kind), original);
        tune(&mut db, 21, |p| p.learning_threshold = 5);
        assert!(!db.recall_current(&admitted, 21));
        assert!(!returned(recall(&query(&db, "ask", 21)), &original.key));
        approve(&mut db, "fifth", "e", 22, catalog);
        let witness = source(&db, "fifth", kind);
        say(&mut db, "again", "Amber canopy", 23);
        let next = query(&db, "again", 24);
        assert!(
            returned(recall(&next), &original.key),
            "{:?}",
            recall(&next)
        );
        assert!(
            recall(&next)
                .meta
                .proofs
                .iter()
                .any(|(k, _)| *k == witness.key)
        );
        assert!(db.recall_current(&next, 24));
        let life = db.snapshot().unwrap().birth().life_id;
        db.erase_evidence(life, &room(false), "fifth", &Timestamp(25))
            .unwrap();
        assert!(!db.recall_current(&next, 26));
        assert!(!returned(recall(&query(&db, "again", 26)), &original.key));
    }
}

#[test]
fn aging_changes_accessibility_by_kind_without_rewriting_facts_or_blocking_explicit_reads() {
    const DAY: i64 = 86_400_000;
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    say(&mut db, "scene", "Kestrel archive", 10);
    say(&mut db, "item", "Kestrel passage", 11);
    fixture::learn(
        &mut db,
        "item",
        &Timestamp(11),
        LearnedKind::Memory,
        "Kestrel",
    );
    let scene = source(&db, "scene", MemoryKind::Episodic);
    let item = source(&db, "item", MemoryKind::Semantic);
    tune(&mut db, 12, |p| p.half_life_days = 1);
    let at = 5 * DAY;
    say(&mut db, "ask", "Kestrel", at);
    let short = query(&db, "ask", at);
    assert!(
        recall(&short)
            .meta
            .excluded
            .contains(&(scene.key.clone(), policy::Exclusion::Archived)),
        "{:?}",
        recall(&short)
    );
    assert!(returned(recall(&short), &item.key), "{:?}", recall(&short));
    let catalog = db.memory_catalog(&room(false), "", false, 20).unwrap();
    let page = db
        .browse_memory(&room(false), &Browse::default(), false, &Timestamp(at))
        .unwrap();
    for (key, stage) in [
        (&scene.key, policy::Stage::Archived),
        (&item.key, policy::Stage::Dormant),
    ] {
        assert_eq!(
            catalog
                .iter()
                .find(|r| r.record.key == *key)
                .unwrap()
                .lifecycle,
            Some(stage)
        );
        assert!(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["record"]["key"] == json!(key) && r["lifecycle"] == json!(stage))
        );
    }
    tune(&mut db, at + 1, |p| p.half_life_days = 3650);
    drop(db);
    let mut db = Ledger::open(dir.path().join("life.db")).unwrap();
    let long = query(&db, "ask", at + 2);
    for key in [&scene.key, &item.key] {
        assert!(returned(recall(&long), key), "{:?}", recall(&long));
    }
    tune(&mut db, at + 3, |p| p.half_life_days = 1);
    let later = 10 * DAY;
    say(&mut db, "later", "Kestrel", later);
    let aged = query(&db, "later", later);
    let explicit = lookup(
        &db,
        &aged,
        Operation::Search,
        json!({"query":"Kestrel"}),
        later,
    )
    .unwrap();
    for key in [&scene.key, &item.key] {
        assert!(!returned(recall(&aged), key));
        assert!(returned(&explicit, key), "{explicit:?}");
    }
    assert_eq!(source(&db, "scene", MemoryKind::Episodic), scene);
    assert_eq!(source(&db, "item", MemoryKind::Semantic), item);
}

#[test]
fn cooldown_uses_delivery_time_after_a_preference_change_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    let lease = db.acquire(1000, &Timestamp(4)).unwrap();
    say(&mut db, "prior", "Kestrel", 10);
    say(&mut db, "ask", "Kestrel?", 11);
    db.decide(
        "ask",
        &Timestamp(12),
        &mut Planner {
            cite: true,
            ..Default::default()
        },
    )
    .unwrap();
    db.dispatch(
        "ask",
        &lease,
        &Timestamp(13),
        &mut Adapter(Receipt::Delivered("ok".into())),
    )
    .unwrap();
    let key = projection::event_ref("prior");
    input(&mut db, "again", "Kestrel", 14, "bob", false, None);
    assert!(!returned(recall(&query(&db, "again", 15)), &key));
    tune(&mut db, 16, |p| p.cooldown_minutes = 0);
    assert!(returned(recall(&query(&db, "again", 17)), &key));
    tune(&mut db, 18, |p| p.cooldown_minutes = 1);
    drop(db);
    let mut db = Ledger::open(dir.path().join("life.db")).unwrap();
    say(&mut db, "boundary", "Kestrel", 60_012);
    assert!(!returned(recall(&query(&db, "boundary", 60_012)), &key));
    let after = query(&db, "boundary", 60_013);
    assert!(returned(recall(&after), &key), "{:?}", recall(&after));
    tune(&mut db, 60_014, |p| p.cooldown_minutes = 1440);
    let suppressed = query(&db, "boundary", 60_015);
    assert!(!returned(recall(&suppressed), &key));
    let explicit = lookup(
        &db,
        &suppressed,
        Operation::Search,
        json!({"query":"Kestrel"}),
        60_015,
    )
    .unwrap();
    assert!(returned(&explicit, &key));
}

#[test]
fn disabling_automatic_recall_leaves_only_authorized_planner_selectors() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    tune(&mut db, 5, |p| {
        p.recall_limit = 0;
        p.history_limit = 2;
    });
    say(&mut db, "source", "Amber canopy", 10);
    input(&mut db, "hidden", "Amber canopy", 11, "guest", true, None);
    input(&mut db, "request", "⋈", 12, "alice", false, Some("source"));
    let ctx = query(&db, "request", 13);
    let chat = ctx.chat.as_ref().unwrap();
    assert_eq!(chat.referenced.as_ref().unwrap().event, "source");
    assert!(recall(&ctx).results.is_empty());
    assert!(parse(&ctx, Operation::Search, json!({"history":[2]})).is_none());
    let read = lookup(&db, &ctx, Operation::Search, json!({"history":[1]}), 13).unwrap();
    assert_eq!(read.meta.topics, ["source"]);
    assert!(returned(&read, &projection::event_ref("source")));
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &room(false), "source", &Timestamp(14))
        .unwrap();
    assert!(lookup(&db, &ctx, Operation::Search, json!({"history":[1]}), 15).is_err());
}
