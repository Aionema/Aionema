//! Authorization, request and isolation checks only. These tests deliberately
//! do not issue a successful inspection or run any experimental comparisons.
use super::*;
use crate::{EVENT_VERSION, EventKind};
use aionema_life::{Audience, Grant};
use serde_json::{Value, json};

fn room() -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        audience: Audience::Group,
        conversation: "fixture".into(),
        topic: None,
    }
}

fn who() -> EditorIdentity {
    EditorIdentity {
        operator: "owner".into(),
        login: "test-login".into(),
        expected_branch: None,
    }
}

fn start(path: &std::path::Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "fixture".into(),
            grants: vec![Grant {
                scope: room(),
                can_send: true,
            }],
        },
        &Timestamp(0),
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(1)).unwrap();
    use crate::store::recall::tests::{assess, bind_planner, personal};
    use aionema_memory::learning::claims::Predicate;
    bind_planner(&mut db, &room(), 1);
    for (t, id, text, hint) in [
        (
            2,
            "one",
            "I like trails",
            Some(personal(Predicate::Preference, "trails")),
        ),
        (
            3,
            "two",
            "I live in Delft",
            Some(personal(Predicate::Residence, "Delft")),
        ),
        (4, "three", "A casual message", None),
    ] {
        db.observe(
            Event {
                version: EVENT_VERSION,
                scope: room(),
                speaker: "visitor".into(),
                id: id.into(),
                text: text.into(),
                platform_time: Some(t),
                kind: EventKind::Message {
                    interaction: None,
                    display: "Sam".into(),
                    deadline: 100,
                    addressed: true,
                    reply_to: None,
                    media: None,
                },
            },
            &Timestamp(t),
        )
        .unwrap();
        if let Some(hint) = hint {
            assess(&mut db, id, t, vec![hint], None);
        }
    }
    db
}

fn open(db: &mut Ledger) -> EditorIdentity {
    let mut operator = who();
    let authorized = db
        .enable_editor(&operator, &room(), "permission fixture", 100, &Timestamp(5))
        .unwrap();
    operator.expected_branch = Some(authorized.branch);
    operator
}

fn request(scope: &InspectionScope) -> InspectionRequest {
    InspectionRequest {
        checkpoint: scope.checkpoint,
        basis: scope.basis.clone(),
        query: "synthetic".into(),
        watermark: scope.positions,
        graph: true,
        ranker: false,
        mask_episodes: true,
        mask_relations: false,
        mask_personality: true,
        fixed: vec![],
    }
}

#[test]
fn live_maintenance_or_an_unbound_login_cannot_inspect_a_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = start(&path);
    let read = Ledger::open_read_only(&path).unwrap();
    let mut operator = who();
    assert!(
        read.inspection_scope(&operator, &room(), &Timestamp(5))
            .is_err()
    );
    let live = db
        .enable_maintenance(&operator, &room(), 100, &Timestamp(6))
        .unwrap();
    operator.expected_branch = Some(live.branch);
    assert!(
        read.inspection_scope(&operator, &room(), &Timestamp(7))
            .is_err()
    );
}

#[test]
fn exact_session_and_current_source_are_required_without_advancing_the_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = start(&path);
    let operator = open(&mut db);
    let read = Ledger::open_read_only(&path).unwrap();
    let snapshot = db.snapshot().unwrap();
    let journal = db.journal().unwrap().len();
    let bounds = read
        .inspection_scope(&operator, &room(), &Timestamp(6))
        .unwrap();
    assert_eq!(bounds.positions, 2);
    assert!(!bounds.personality_available);
    assert!(!serde_json::to_string(&bounds).unwrap().contains("Delft"));
    for identity in [
        who(),
        EditorIdentity {
            login: "other".into(),
            ..operator.clone()
        },
        EditorIdentity {
            operator: "other".into(),
            ..operator.clone()
        },
        EditorIdentity {
            expected_branch: Some("other".into()),
            ..operator.clone()
        },
    ] {
        assert!(
            read.inspection_scope(&identity, &room(), &Timestamp(6))
                .is_err()
        );
    }
    let different = Scope {
        audience: Audience::Direct,
        ..room()
    };
    assert!(
        read.inspection_scope(&operator, &different, &Timestamp(6))
            .is_err()
    );
    assert!(
        read.inspection_scope(&operator, &room(), &Timestamp(100))
            .is_err()
    );
    let mut invalid = request(&bounds);
    invalid.fixed = vec!["a".repeat(64)];
    assert!(matches!(
        read.inspect_memory(&operator, &room(), &invalid, &Timestamp(6)),
        Err(StoreError::Stale)
    ));
    assert_eq!(snapshot, db.snapshot().unwrap());
    assert_eq!(journal, db.journal().unwrap().len());
    db.grant_chat_scope(
        Grant {
            scope: room(),
            can_send: false,
        },
        &Timestamp(7),
    )
    .unwrap();
    assert!(
        read.inspection_scope(&operator, &room(), &Timestamp(8))
            .is_err()
    );
    db.grant_chat_scope(
        Grant {
            scope: room(),
            can_send: true,
        },
        &Timestamp(9),
    )
    .unwrap();
    assert!(
        read.inspection_scope(&operator, &room(), &Timestamp(10))
            .is_err()
    );
}

#[test]
fn candidate_tokens_and_watermarks_cannot_escape_the_approved_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = start(&path);
    let operator = open(&mut db);
    let read = Ledger::open_read_only(&path).unwrap();
    let tx = read.connection.unchecked_transaction().unwrap();
    let mut visible = view(&tx, &operator, &room(), &Timestamp(6)).unwrap();
    let mut input = request(&visible.bounds);
    let last = visible
        .docs
        .values()
        .max_by_key(|r| r.record.sequence)
        .unwrap();
    input.fixed = vec![token(&visible.bounds, last).unwrap()];
    assert_eq!(visible.candidates(&input).unwrap().len(), 1);
    input.watermark = 1;
    visible.restrict(&input).unwrap();
    assert!(matches!(visible.candidates(&input), Err(StoreError::Stale)));
    input.watermark = visible.bounds.positions + 1;
    assert!(visible.restrict(&input).is_err());
    input.watermark = 1;
    input.checkpoint += 1;
    assert!(matches!(visible.restrict(&input), Err(StoreError::Stale)));
    tx.commit().unwrap();
    db.disable_editor(&operator, Some(&room())).unwrap();
    assert!(
        read.inspection_scope(&operator, &room(), &Timestamp(7))
            .is_err()
    );
}

#[test]
fn request_schema_rejects_missing_controls_or_injected_routes() {
    let fields = json!({
        "basis":"a".repeat(64), "checkpoint":4, "watermark":1, "query":"text",
        "mask_episodes":false, "mask_relations":false, "mask_personality":true,
        "graph":true, "ranker":false, "fixed":[]
    });
    let accepted = |value| {
        serde_json::from_value::<InspectionRequest>(value).is_ok_and(|r| r.validate().is_ok())
    };
    assert!(accepted(fields.clone()));
    for (key, value) in [
        ("life", json!("foreign")),
        ("branch", json!("other")),
        ("provider", json!("live")),
        ("mask_personality", Value::Null),
        ("watermark", json!(0)),
        ("query", json!("  ")),
        ("fixed", json!(["guessed-id"])),
        ("fixed", json!(["a".repeat(64), "a".repeat(64)])),
    ] {
        let mut malformed = fields.clone();
        malformed[key] = value;
        assert!(!accepted(malformed));
    }
}
