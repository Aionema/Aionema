use super::*;
use crate::{EVENT_VERSION, EventKind};
use aionema_life::{Audience, Grant};
use editor::{Edit, EditorIdentity};

fn room(direct: bool) -> Scope {
    Scope {
        platform: "console".into(),
        account: "lab".into(),
        audience: if direct {
            Audience::Direct
        } else {
            Audience::Group
        },
        conversation: "same".into(),
        topic: None,
    }
}
fn start(path: &Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Vega".into(),
            source: "synthetic memory contract".into(),
            grants: [true, false]
                .into_iter()
                .map(|direct| Grant {
                    scope: room(direct),
                    can_send: true,
                })
                .collect(),
        },
        &Timestamp(1),
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    db
}
fn say(db: &mut Ledger, id: &str, text: &str, direct: bool, at: i64) {
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: id.into(),
            scope: room(direct),
            speaker: "alice".into(),
            platform_time: Some(at - 1),
            text: text.into(),
            kind: EventKind::Message {
                reply_to: None,
                display: "Alice".into(),
                addressed: true,
                deadline: 9999,
                media: None,
            },
        },
        &Timestamp(at),
    )
    .unwrap();
}

#[test]
fn live_versions_survive_reopen_and_derived_data_can_be_rebuilt_or_erased() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    say(&mut db, "tea", "我喜欢桂花乌龙", false, 10);
    say(&mut db, "home", "我住在乌得勒支", false, 11);
    say(&mut db, "skill", "我擅长修相机", false, 12);
    say(&mut db, "private", "我喜欢红茶", true, 13);
    let list = |db: &Ledger, q: &str| db.memory_catalog(&room(false), q, false, 64).unwrap();
    let rows = list(&db, "桂花乌龙");
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!(r.record.kind, MemoryKind::Social);
    assert_eq!(r.claim.as_ref().unwrap().subject.as_deref(), Some("alice"));
    assert_eq!(r.record.valid.unwrap().from, 9);
    assert_eq!(r.record.known.from, 10);
    assert!(list(&db, "红茶").is_empty());
    assert_eq!(
        list(&db, "").iter().filter(|d| d.claim.is_some()).count(),
        3
    );
    let key = db.snapshot().unwrap().birth().life_id;
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    db.rebuild_memory_index(key).unwrap();
    assert_eq!(list(&db, "桂花乌龙"), rows);
    db.erase_evidence(key, &room(false), "tea", &Timestamp(20))
        .unwrap();
    assert!(list(&db, "桂花乌龙").is_empty());
    let edges: i64 = db
        .connection
        .query_row(
            "SELECT COUNT(*) FROM lm_evidence WHERE event='tea'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(edges, 0);
    assert_eq!(
        db.memory_catalog(&room(true), "红茶", false, 64)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(list(&db, "相机").len(), 1);
}

#[test]
fn maintenance_replaces_the_default_search_view_and_keeps_history_separate() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let scope = room(false);
    say(
        &mut db,
        "dictionary",
        "Skyglass means violet tide.",
        false,
        10,
    );
    let list = |db: &Ledger, word: &str, old| db.memory_catalog(&scope, word, old, 32).unwrap();
    let original = list(&db, "violet", false);
    assert_eq!(original.len(), 1);
    let mut who = EditorIdentity {
        operator: "owner".into(),
        login: "operator-session".into(),
        expected_branch: None,
    };
    who.expected_branch = Some(
        db.enable_maintenance(&who, &scope, 150, &Timestamp(20))
            .unwrap()
            .branch,
    );
    db.edit_catalog(
        &who,
        &scope,
        original[0].catalog.as_ref().unwrap(),
        Edit {
            expected_version: 1,
            label: "Skyglass".into(),
            detail: "silver lake".into(),
            image: None,
            reason: "verified correction".into(),
        },
        &Timestamp(21),
    )
    .unwrap();
    assert!(list(&db, "violet", false).is_empty());
    assert_eq!(list(&db, "silver", false).len(), 1);
    assert_eq!(
        list(&db, "violet", true)[0].record.status,
        Status::Superseded
    );
    assert!(
        db.memory_records(&scope)
            .unwrap()
            .iter()
            .all(|r| !r.body.contains("violet"))
    );
}

#[test]
fn the_ledger_links_shared_episodes_to_receipts_not_drafts() {
    use crate::{Action, Choice, Context, Receipt, Sender};
    struct Reply;
    impl Model for Reply {
        fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
            Ok(Choice::Reply("I brought the violet chart".into()))
        }
    }
    struct Sink(Receipt);
    impl Sender for Sink {
        fn send(&mut self, _: &Action) -> Receipt {
            self.0.clone()
        }
    }
    for outcome in [
        Receipt::Delivered("ok".into()),
        Receipt::Rejected("no".into()),
        Receipt::Unknown,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life.db"));
        let lease = db.acquire(500, &Timestamp(3)).unwrap();
        say(
            &mut db,
            "invite",
            "#starwalk an invitation for Friday",
            false,
            10,
        );
        say(
            &mut db,
            "follow",
            "#starwalk which map are you bringing?",
            false,
            20,
        );
        let scope = room(false);
        db.decide("follow", &Timestamp(21), &mut Reply).unwrap();
        let list = |db: &Ledger| db.memory_catalog(&scope, "", false, 128).unwrap();
        let first = list(&db);
        assert!(
            first
                .iter()
                .any(|d| d.origin == Origin::Episode && d.record.title == "starwalk")
        );
        assert!(
            !first
                .iter()
                .any(|d| d.shared || d.record.body.contains("violet chart"))
        );
        db.dispatch("follow", &lease, &Timestamp(22), &mut Sink(outcome.clone()))
            .unwrap();
        let after = list(&db);
        let delivered = matches!(outcome, Receipt::Delivered(_));
        assert_eq!(after.iter().any(|d| d.shared), delivered);
        assert_eq!(
            after.iter().any(|d| d.record.body.contains("violet chart")),
            delivered
        );
        assert!(after.iter().any(|d| d.origin == Origin::Review));
        let versions: Vec<_> = after
            .iter()
            .filter(|d| d.group.is_some())
            .map(|d| d.record.key.clone())
            .collect();
        say(
            &mut db,
            "separate",
            "I have a different conversation",
            true,
            23,
        );
        assert_eq!(
            list(&db)
                .iter()
                .filter(|d| d.group.is_some())
                .map(|d| d.record.key.clone())
                .collect::<Vec<_>>(),
            versions
        );
        let life = db.snapshot().unwrap().birth().life_id;
        db.erase_evidence(life, &scope, "follow", &Timestamp(25))
            .unwrap();
        assert!(list(&db).iter().all(|d| !d.shared
            && !d.record.body.contains("violet chart")
            && d.record.evidence.iter().all(|e| e.event != "follow")));
    }
}
