use super::*;
use crate::store::fixture;
use crate::{Choice, Context, Receipt, Sender};
use aionema_life::{Audience, Grant};
use aionema_memory::learning::Kind;
use serde_json::json;

const RAW: &str = "I promised to take the synthetic quartz-sextant to the observatory.";
const TITLE: &str = "Secret-title-quartz";

fn scope(name: &str) -> Scope {
    Scope {
        platform: "synthetic".into(),
        account: "test-life".into(),
        audience: Audience::Group,
        conversation: name.into(),
        topic: None,
    }
}
fn who(name: &str) -> editor::EditorIdentity {
    editor::EditorIdentity {
        operator: name.into(),
        login: format!("login-{name}"),
        expected_branch: None,
    }
}
fn open(path: &Path) -> Ledger {
    let profile = BirthProfile {
        name: "test-life".into(),
        source: "synthetic/archive-v1".into(),
        grants: ["first", "second"]
            .map(|name| Grant {
                scope: scope(name),
                can_send: true,
            })
            .to_vec(),
    };
    let mut db = Ledger::create(path, profile, &Timestamp(0), Gate::Relevant).unwrap();
    db.transition(Lifecycle::Active, &Timestamp(1)).unwrap();
    db
}
fn batch() -> Batch {
    Batch {
        namespace: "synthetic-archive".into(),
        sources: vec![sha(b"synthetic file bytes")],
        genesis: None,
        lineage: None,
        selection: sha(b"synthetic selection"),
        items: vec![Placed {
            scope: scope("first"),
            mapped_actor: Some("mapped-speaker".into()),
            item: Material {
                key: "message/42".into(),
                category: "legacy-message".into(),
                title: TITLE.into(),
                text: RAW.into(),
                status: Status::PendingReview,
                projection: Some(Kind::Memory),
                metadata: json!({"source_path":"fixture.db","table":"messages","row_id":42,
                    "receipt_evidence":"missing","received_at":null}),
                actor: Some("source-speaker".into()),
                parents: vec![],
                source_time_ms: Some(-5000),
                image: None,
                persona: None,
            },
        }],
    }
}
fn apply(db: &mut Ledger, batch: &Batch) -> Impact {
    let plan = db.preview_import(batch).unwrap();
    db.apply_import(batch, &BTreeMap::new(), &plan.receipt, &Timestamp(10))
        .unwrap()
}
fn ask(db: &mut Ledger, name: &str, id: &str) {
    db.observe(
        Event {
            version: EVENT_VERSION,
            scope: scope(name),
            id: id.into(),
            speaker: "guest".into(),
            platform_time: None,
            text: "What do you remember about the observatory?".into(),
            kind: EventKind::Message {
                interaction: None,
                reply_to: None,
                display: "Guest".into(),
                addressed: true,
                deadline: 500,
                media: None,
            },
        },
        &Timestamp(10),
    )
    .unwrap();
}
struct Recall(bool);
impl Model for Recall {
    fn plan(&mut self, context: &Context) -> std::result::Result<crate::DecisionPlan, String> {
        let chat = context.chat.as_ref().unwrap();
        if chat.tool_result.is_none() {
            if !self.0 {
                assert!(!serde_json::to_string(context).unwrap().contains(RAW));
                assert!(
                    chat.recall
                        .as_ref()
                        .is_none_or(|r| !r.results.iter().any(|e| e.item.summary.contains(RAW)))
                );
            }
            let mut ask = fixture::plan(Choice::Silence);
            ask.tool = crate::store::tools::memory::decode(serde_json::json!({
                "operation":"memory.search","arguments":{"query":"synthetic quartz-sextant observatory"}
            }));
            return Ok(ask);
        }
        Ok(fixture::plan(self.decide(context)?))
    }
    fn decide(&mut self, context: &Context) -> std::result::Result<Choice, String> {
        let recalled = context.chat.as_ref().unwrap().recall.as_ref();
        assert_eq!(
            recalled.is_some_and(|r| r.results.iter().any(|e| e.item.summary.contains(RAW))),
            self.0
        );
        Ok(if self.0 {
            Choice::Reply(RAW.into())
        } else {
            Choice::Silence
        })
    }
}
struct NoSend;
impl Sender for NoSend {
    fn send(&mut self, _: &crate::Action) -> Receipt {
        panic!("revoked reply was dispatched");
    }
}

#[test]
fn raw_archive_stays_out_of_subject_until_verified_and_revocation_purges_derived_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let at = Timestamp(10);
    let first = scope("first");
    let second = scope("second");
    let source = batch();
    fixture::bind(&mut db, &first, &at);
    let plan = apply(&mut db, &source);
    let raw = plan.results[0].event.as_ref().unwrap();
    assert_eq!(plan.results[0].decision, Decision::Archive);
    let pending = db.archive_review(&first, raw).unwrap().unwrap();
    assert_eq!(pending.archive.material.text, RAW);
    assert_eq!(pending.archive.archive_sha256, source.sources);
    assert!(pending.history.is_empty());
    assert_eq!(pending.review.status, ReviewStatus::PendingReview);
    assert!(db.archive_record(&first, raw).unwrap().is_none());
    assert!(db.archive_review(&second, raw).unwrap().is_none());
    assert!(db.archive_reviews(&scope("not granted")).is_err());
    assert!(db.archive_reviews(&second).unwrap().is_empty());
    let listing = serde_json::to_string(
        &db.archive_reviews_page(&first, Some(ReviewStatus::PendingReview), 0, 1)
            .unwrap(),
    )
    .unwrap();
    assert!(!listing.contains(RAW) && !listing.contains(TITLE));
    assert!(
        db.archive_reviews_page(&first, None, 1, 1)
            .unwrap()
            .is_empty()
    );
    let pending_snapshot = db.checkpoint().unwrap();
    let serialized = serde_json::to_string(&pending_snapshot).unwrap();
    assert!(!serialized.contains(TITLE) && !serialized.contains(RAW));
    assert!(db.consolidate_if_changed(&first, &at).unwrap().is_none());
    assert!(
        db.enable_editor(&who("researcher"), &first, "empty", 200, &at)
            .is_err()
    );
    ask(&mut db, "first", "before");
    db.decide("before", &at, &mut Recall(false)).unwrap();
    let operator = who("admin");
    assert!(
        db.review_archive_entry(
            &operator,
            &second,
            raw,
            ReviewChange {
                version: 0,
                action: ReviewAction::Verify,
                reason: "foreign scope"
            },
            &at
        )
        .is_err()
    );
    let verified = db
        .review_archive_entry(
            &operator,
            &first,
            raw,
            ReviewChange {
                version: 0,
                action: ReviewAction::Verify,
                reason: "checked source delivery report",
            },
            &at,
        )
        .unwrap();
    let projection = verified.review.projection_event.as_deref().unwrap();
    assert!(verified.archive.material.metadata["received_at"].is_null());
    let audit = &verified.history[0];
    assert_eq!(
        (
            audit.operator.as_str(),
            audit.at,
            audit.version,
            audit.reason.as_str()
        ),
        ("admin", 10, 1, "checked source delivery report")
    );
    assert_eq!(audit.receipt.len(), 64);
    let state = db.snapshot().unwrap();
    let event = state.event(projection).unwrap();
    assert_eq!(event.platform_time, Some(-5000));
    assert!(
        matches!(&event.kind,EventKind::Inherited{parents,..} if parents.as_slice() == std::slice::from_ref(raw))
    );
    assert!(state.event(raw).is_none());
    assert!(
        state
            .trace()
            .iter()
            .all(|t| t.event != projection || t.stage == Stage::Imported)
    );
    let learned = &state.catalog(&first)[0];
    assert_eq!(learned.basis, Basis::Inherited);
    assert_eq!(learned.evidence, vec![projection]);
    assert!(
        db.archive_reviews_page(&first, Some(ReviewStatus::PendingReview), 0, 1)
            .unwrap()
            .is_empty()
    );
    ask(&mut db, "second", "other");
    db.decide("other", &at, &mut Recall(false)).unwrap();
    let mut same_name_direct = first.clone();
    same_name_direct.audience = Audience::Direct;
    db.grant_chat_scope(
        Grant {
            scope: same_name_direct.clone(),
            can_send: true,
        },
        &at,
    )
    .unwrap();
    assert!(db.archive_review(&same_name_direct, raw).unwrap().is_none());
    assert!(db.snapshot().unwrap().catalog(&same_name_direct).is_empty());

    db.grant_chat_scope(
        Grant {
            scope: first.clone(),
            can_send: false,
        },
        &at,
    )
    .unwrap();
    let lease = db.acquire(50, &at).unwrap();
    ask(&mut db, "first", "read-only-room");
    db.decide("read-only-room", &at, &mut Recall(true)).unwrap();
    assert!(
        !db.snapshot()
            .unwrap()
            .trace()
            .iter()
            .any(|r| r.event == "read-only-room" && r.reviewed)
    );
    assert!(
        db.snapshot()
            .unwrap()
            .trace()
            .iter()
            .any(|t| t.event == "read-only-room" && t.stage == Stage::SendDenied)
    );
    assert!(
        db.dispatch("read-only-room", &lease, &at, &mut NoSend)
            .unwrap()
            .is_none()
    );
    db.grant_chat_scope(
        Grant {
            scope: first.clone(),
            can_send: true,
        },
        &at,
    )
    .unwrap();
    ask(&mut db, "first", "after");
    db.decide("after", &at, &mut Recall(true)).unwrap();
    let saved = db.checkpoint().unwrap();
    assert_eq!(saved.queued_action("after").unwrap().text, RAW);

    let job = db.consolidate_if_changed(&first, &at).unwrap().unwrap();
    let editor = who("researcher");
    db.enable_editor(&editor, &first, "source check", 300, &at)
        .unwrap();
    assert!(
        db.review_archive_entry(
            &editor,
            &first,
            raw,
            ReviewChange {
                version: 1,
                action: ReviewAction::Revoke,
                reason: "branch attempt"
            },
            &at
        )
        .is_err()
    );
    let id = Uuid::new_v4();
    let request = binding::ReviewRequest {
        id,
        expected_version: 1,
        candidate: binding::ModelRef {
            name: "test".into(),
            generation: "one".into(),
            provider: "local".into(),
            model: "simulated".into(),
        },
        objects: vec![binding::Pick {
            object: study::Object::Catalog(learned.id.clone()),
            version: 1,
        }],
        prompts: ["a", "b", "c", "d"].map(String::from),
    };
    // The branch login cannot run a life-wide comparison. Keep both the
    // branch and the daily operator's independent preview open at revocation.
    assert!(matches!(
        db.prepare_model_review(&editor, &first, request.clone(), 300, &at),
        Err(StoreError::Research(_))
    ));
    let preview = db
        .prepare_model_review(&operator, &first, request, 300, &at)
        .unwrap();
    assert!(
        preview
            .probes
            .iter()
            .all(|p| p.input.memories.iter().any(|m| m.contains(RAW)))
    );

    let revoked = db
        .review_archive_entry(
            &operator,
            &first,
            raw,
            ReviewChange {
                version: 1,
                action: ReviewAction::Revoke,
                reason: "receipt disputed",
            },
            &at,
        )
        .unwrap();
    assert_eq!(revoked.review.status, ReviewStatus::Revoked);
    assert_eq!(revoked.history.len(), 2);
    assert_eq!(revoked.archive.material.text, RAW);
    let state = db.snapshot().unwrap();
    assert!(state.catalog(&first).iter().all(|v| v.id != learned.id));
    assert!(!serde_json::to_string(&state).unwrap().contains(RAW));
    assert!(state.queued_action("after").is_none());
    assert!(db.load_checkpoint(saved.revision()).unwrap().is_none());
    assert!(
        db.load_checkpoint(pending_snapshot.revision())
            .unwrap()
            .is_some()
    );
    assert!(db.reflection_status(&first, &job.job).is_err());
    assert!(db.editor_status(&editor, &first, &at).unwrap().is_none());
    assert!(db.model_review(&operator, &first, id, &at).is_err());
    db.dispatch("after", &lease, &at, &mut NoSend).unwrap();
    ask(&mut db, "first", "after-revoke");
    db.decide("after-revoke", &at, &mut Recall(false)).unwrap();
    drop(db);

    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(
        db.archive_review(&first, raw)
            .unwrap()
            .unwrap()
            .review
            .version,
        2
    );
    assert!(
        db.apply_import(&source, &BTreeMap::new(), &plan.receipt, &at)
            .unwrap()
            .replayed
    );
    assert!(db.snapshot().unwrap().catalog(&first).is_empty());
    let next = db
        .review_archive_entry(
            &operator,
            &first,
            raw,
            ReviewChange {
                version: 2,
                action: ReviewAction::Verify,
                reason: "corrected receipt",
            },
            &at,
        )
        .unwrap();
    assert_ne!(next.review.projection_event.as_deref().unwrap(), projection);
    // Erasing an earlier projection covers the same original, its review history, and its latest projection.
    db.erase_evidence(state.birth().life_id, &first, projection, &at)
        .unwrap();
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert!(db.archive_review(&first, raw).unwrap().is_none());
    assert!(db.archive_reviews(&first).unwrap().is_empty());
    assert!(db.archive_record(&first, raw).unwrap().is_none());
    assert!(db.snapshot().unwrap().catalog(&first).is_empty());
    assert_eq!(
        apply(&mut db, &source).results[0].decision,
        Decision::Erased
    );
    assert!(
        db.erase_evidence(state.birth().life_id, &first, raw, &at)
            .unwrap()
            .already_erased
    );
}

#[test]
fn import_cannot_change_review_state_or_publish_dependents() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let mut pending = batch();
    pending.items[0].item.metadata["backup_member"] =
        json!({"sha256":sha(b"original database component")});
    pending.sources.push(sha(b"original database component"));
    let mut invalid = pending.clone();
    invalid.items[0].item.category = "summary".into();
    assert!(db.preview_import(&invalid).is_err());
    invalid = pending.clone();
    invalid.items[0].item.metadata = json!({});
    assert!(db.preview_import(&invalid).is_err());
    invalid = pending.clone();
    invalid.items[0].item.projection = Some(Kind::Person);
    assert!(db.preview_import(&invalid).is_err());
    let mut derived = pending.items[0].clone();
    derived.item.key = "summary/1".into();
    derived.item.category = "summary".into();
    derived.item.parents = vec![pending.items[0].item.key.clone()];
    derived.item.status = Status::Active;
    let mut selected = pending.clone();
    selected.items.push(derived.clone());
    let results = apply(&mut db, &selected).results;
    assert_eq!(results[1].decision, Decision::MissingEvidence);
    derived.item.status = Status::Frozen;
    selected.items = vec![derived];
    assert_eq!(
        apply(&mut db, &selected).results[0].decision,
        Decision::MissingEvidence
    );
    let mut changed = pending.clone();
    changed.items[0].item.status = Status::Active;
    assert!(db.preview_import(&changed).is_err());
    changed.items[0].item.metadata["receipt_evidence"] = json!("received");
    changed.items[0].item.metadata["received_at"] = json!("2000-01-01T00:00:00Z");
    assert_eq!(
        apply(&mut db, &changed).results[0].decision,
        Decision::Conflict
    );
    let mut repack = changed.clone();
    repack.namespace = "renamed-source".into();
    repack.sources = vec![
        sha(b"repacked archive"),
        sha(b"original database component"),
    ];
    repack.items[0]
        .item
        .metadata
        .as_object_mut()
        .unwrap()
        .remove("backup_member");
    assert_eq!(
        apply(&mut db, &repack).results[0].decision,
        Decision::Conflict
    );
    changed.items[0].item.status = Status::Deleted;
    assert_eq!(
        apply(&mut db, &changed).results[0].decision,
        Decision::Conflict
    );
    assert_eq!(
        db.archive_reviews(&scope("first")).unwrap()[0].status,
        ReviewStatus::PendingReview
    );
    let mut later = pending.clone();
    later.sources = vec![sha(b"newer database with the unchanged row")];
    assert_eq!(
        apply(&mut db, &later).results[0].decision,
        Decision::Duplicate
    );
    let id = results[0].event.as_ref().unwrap();
    let admin = who("logged-out");
    db.disable_editor(&admin, None).unwrap();
    assert!(
        db.review_archive_entry(
            &admin,
            &scope("first"),
            id,
            ReviewChange {
                version: 0,
                action: ReviewAction::Verify,
                reason: "review"
            },
            &Timestamp(10)
        )
        .is_err()
    );
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &scope("first"), id, &Timestamp(10))
        .unwrap();
    assert_eq!(
        apply(&mut db, &pending).results[0].decision,
        Decision::Erased
    );
    assert_eq!(
        apply(&mut db, &repack).results[0].decision,
        Decision::Erased
    );
    later.namespace = "restored-copy".into();
    later.items[0]
        .item
        .metadata
        .as_object_mut()
        .unwrap()
        .remove("backup_member");
    assert_eq!(apply(&mut db, &later).results[0].decision, Decision::Erased);
}

#[test]
fn concurrent_verification_commits_one_version_after_a_read_only_inspection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let mut released = batch();
    released.items[0].item.category = "knowledge".into();
    released.items[0].item.key = "prior/7".into();
    released.items[0].item.status = Status::Active;
    let prior = apply(&mut db, &released).results.remove(0).event.unwrap();
    let state = db.checkpoint().unwrap();
    drop(db);
    let inspection = Ledger::open_read_only(&path).unwrap();
    assert_eq!(inspection.snapshot().unwrap(), state);
    assert_eq!(
        inspection
            .archive_record(&scope("first"), &prior)
            .unwrap()
            .unwrap()
            .material
            .key,
        "prior/7"
    );
    assert!(
        inspection
            .archive_reviews(&scope("first"))
            .unwrap()
            .is_empty()
    );
    drop(inspection);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(db.load_checkpoint(state.revision()).unwrap(), Some(state));
    let raw = apply(&mut db, &batch()).results.remove(0).event.unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    std::thread::scope(|threads| {
        let mut jobs = vec![];
        for name in ["alice", "bob"] {
            let barrier = barrier.clone();
            let id = &raw;
            let file = &path;
            jobs.push(threads.spawn(move || {
                let mut db = Ledger::open(file).unwrap();
                barrier.wait();
                db.review_archive_entry(
                    &who(name),
                    &scope("first"),
                    id,
                    ReviewChange {
                        version: 0,
                        action: ReviewAction::Verify,
                        reason: "concurrent attestation",
                    },
                    &Timestamp(10),
                )
            }));
        }
        let results: Vec<_> = jobs.into_iter().map(|j| j.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(results.iter().any(|r| matches!(r, Err(StoreError::Stale))));
    });
    let detail = db.archive_review(&scope("first"), &raw).unwrap().unwrap();
    assert_eq!(detail.history.len(), 1);
    assert_eq!(detail.review.version, 1);
}

mod continuity;

#[test]
fn room_cleanup_erases_pending_and_verified_imports_and_fences_reimport() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let operator = who("owner");
    let scope = scope("first");
    let at = Timestamp(10);
    let mut items = batch();
    let mut pending = items.items[0].clone();
    pending.item.key = "message/49".into();
    pending.item.metadata["row_id"] = json!(49);
    items.items.push(pending);
    let plan = apply(&mut db, &items);
    let raw = plan.results[0].event.as_ref().unwrap();
    let first = db.preview_room_cleanup(&operator, &scope, &at).unwrap();
    assert_eq!((first.observations, first.archived), (0, 2));
    db.review_archive_entry(
        &operator,
        &scope,
        raw,
        ReviewChange {
            version: 0,
            action: ReviewAction::Verify,
            reason: "synthetic check",
        },
        &at,
    )
    .unwrap();
    assert!(db.clean_room(&operator, &first, false, &at).is_err());
    let next = db.preview_room_cleanup(&operator, &scope, &at).unwrap();
    db.clean_room(&operator, &next, false, &at).unwrap();
    assert!(db.archive_reviews(&scope).unwrap().is_empty());
    assert!(db.snapshot().unwrap().catalog(&scope).is_empty());
    assert!(
        db.connection
            .query_row(
                "SELECT count(*) FROM archive_objects WHERE record IS NOT NULL",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap()
            == 0
    );
    assert!(
        db.preview_import(&items)
            .unwrap()
            .results
            .iter()
            .all(|r| !r.decision.adds())
    );
    Ledger::restore_life_archive(
        dir.path().join("restored"),
        &db.export_life_archive().unwrap(),
    )
    .unwrap();
}

mod streamed;
