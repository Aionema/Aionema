//! Synthetic source rows exercise registration, historical attribution and the native action fence.
use super::*;
use crate::store::continuity::{Advance, Registration};

fn registration() -> Registration {
    Registration {
        deployment: "synthetic-lab".into(),
        source_id: "instance-A".into(),
        operator: "synthetic-operator".into(),
        evidence: "Compared the synthetic deployment record and instance inventory.".into(),
        initial_sha256: batch().sources[0].clone(),
    }
}

fn profile() -> BirthProfile {
    BirthProfile {
        name: "Synthetic predecessor".into(),
        source: "offline synthetic registration".into(),
        grants: vec![],
    }
}

fn shadow(path: &Path) -> Ledger {
    Ledger::create_shadow(
        path,
        profile(),
        &Timestamp(0),
        Gate::Relevant,
        registration(),
    )
    .unwrap()
}

fn fixture() -> (Advance, Batch) {
    let origin = registration();
    let mut source = batch();
    source.namespace = origin.source_key().unwrap();
    source.lineage = Some(Lineage {
        mode: IdentityMode::Continue,
        source: source.namespace.clone(),
    });
    // A verified original, a pending original, and an external claim in the same room.
    let mut received = source.items[0].clone();
    received.item.key = "message/43".into();
    received.item.status = Status::Active;
    received.item.metadata["row_id"] = json!(43);
    received.item.metadata["receipt_evidence"] = json!("received");
    received.item.metadata["received_at"] = json!("2026-01-05 13:15:00");
    source.items.push(received);
    let mut claim = source.items[1].clone();
    claim.item.key = "claim/44".into();
    claim.item.category = "legacy-profile".into();
    claim.item.parents = vec!["message/43".into()];
    source.items.push(claim);
    (
        Advance {
            watermark: 16,
            source_sha256: origin.initial_sha256,
            snapshot_sha256: sha(b"synthetic logical snapshot"),
            source_path: "/synthetic/offline-backup".into(),
            operator: origin.operator,
            evidence: origin.evidence,
            new_scopes: vec![scope("first")],
        },
        source,
    )
}

fn commit(db: &mut Ledger, advance: &Advance, source: &Batch) -> Impact {
    let rev = db.snapshot().unwrap().revision();
    let plan = db.preview_continuity(rev, advance, source).unwrap();
    db.apply_continuity(
        rev,
        advance,
        source,
        &BTreeMap::new(),
        &plan.receipt,
        &Timestamp(11),
    )
    .unwrap()
}

#[test]
fn existing_lives_cannot_be_claimed_and_shadow_copies_cannot_send() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shadow");
    let mut original = shadow(&path);
    let (advance, source) = fixture();
    let plan = commit(&mut original, &advance, &source);
    let expected = original.snapshot().unwrap();
    let native_path = dir.path().join("ordinary");
    let mut ordinary =
        Ledger::create(&native_path, profile(), &Timestamp(0), Gate::Relevant).unwrap();
    assert!(matches!(
        Ledger::create_shadow(
            &native_path,
            profile(),
            &Timestamp(3),
            Gate::Relevant,
            registration()
        ),
        Err(StoreError::Occupied)
    ));
    ordinary
        .transition(Lifecycle::Active, &Timestamp(1))
        .unwrap();
    let lease = ordinary.acquire(100, &Timestamp(1)).unwrap();
    assert!(ordinary.preview_continuity(1, &advance, &source).is_err());
    assert!(
        Ledger::create_shadow(
            &native_path,
            profile(),
            &Timestamp(3),
            Gate::Relevant,
            registration()
        )
        .is_err()
    );
    let mut false_origin = registration();
    false_origin.source_id = "another-instance".into();
    assert!(
        Ledger::create_shadow(
            &path,
            profile(),
            &Timestamp(3),
            Gate::Relevant,
            false_origin
        )
        .is_err()
    );
    drop(original);
    let resumed = shadow(&path);
    assert_eq!(resumed.snapshot().unwrap(), expected);
    assert_eq!(
        resumed.continuity_status().unwrap().unwrap().life,
        plan.life
    );
    drop(resumed);
    let copy = dir.path().join("closed-copy");
    std::fs::copy(&path, &copy).unwrap();
    for file in [path, copy] {
        let readonly = Ledger::open_read_only(&file).unwrap();
        assert_eq!(
            readonly.continuity_status().unwrap().unwrap().latest,
            Some(advance.clone())
        );
        drop(readonly);
        let mut ledger = Ledger::open(&file).unwrap();
        // A rejected host start cannot advance the shadow clock.
        assert!(
            ledger
                .transition(Lifecycle::Active, &Timestamp(1000))
                .is_err()
        );
        assert!(ledger.acquire(20, &Timestamp(11)).is_err());
        assert!(
            ledger
                .dispatch("anything", &lease, &Timestamp(11), &mut NoSend)
                .is_err()
        );
        assert!(
            ledger
                .grant_chat_scope(
                    Grant {
                        scope: scope("first"),
                        can_send: true
                    },
                    &Timestamp(11)
                )
                .is_err()
        );
        assert!(
            ledger
                .apply_import(&source, &BTreeMap::new(), &plan.receipt, &Timestamp(11))
                .is_err()
        );
        assert!(ledger.preview_import(&source).is_err());
        assert!(ledger.preview_import(&batch()).is_err());
        assert!(
            ledger
                .verify_import_receipt(&source, &plan.receipt)
                .is_err()
        );
        assert_eq!(ledger.snapshot().unwrap(), expected);
        assert!(ledger.uncertain_deliveries().unwrap().is_empty());
        assert_eq!(ledger.journal().unwrap().len(), 2);
    }
}

#[test]
fn historical_receipt_review_preserves_provenance_and_erasure_without_synthesizing_actions() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = shadow(&dir.path().join("shadow"));
    let (advance, source) = fixture();
    let result = commit(&mut db, &advance, &source);
    let ids: Vec<_> = result
        .results
        .iter()
        .map(|r| r.event.as_deref().unwrap())
        .collect();
    let state = db.snapshot().unwrap();
    assert_eq!(
        state.grants(),
        &[Grant {
            scope: scope("first"),
            can_send: false
        }]
    );
    assert!(state.event(ids[0]).is_none());
    assert!(matches!(
        state.event(ids[1]).unwrap().kind,
        EventKind::Continued { .. }
    ));
    assert!(matches!(
        state.event(ids[2]).unwrap().kind,
        EventKind::Inherited { .. }
    ));
    assert_eq!(
        db.archive_record(&scope("first"), ids[1])
            .unwrap()
            .unwrap()
            .archive_sha256,
        source.sources
    );
    assert!(
        db.archive_review(&scope("first"), ids[0])
            .unwrap()
            .is_some()
    );
    let status = db.continuity_status().unwrap().unwrap();
    assert_eq!(status.registration, registration());
    assert_eq!(status.latest.as_ref(), Some(&advance));
    let before = state.revision();
    let verified = db
        .review_archive_entry(
            &who("operator"),
            &scope("first"),
            ids[0],
            ReviewChange {
                version: 0,
                action: ReviewAction::Verify,
                reason: "checked synthetic receipt",
            },
            &Timestamp(11),
        )
        .unwrap();
    let projection = verified.review.projection_event.as_deref().unwrap();
    let state = db.checkpoint().unwrap();
    assert!(
        matches!(&state.event(projection).unwrap().kind,EventKind::Continued{parents,..} if parents == &[ids[0]])
    );
    assert_eq!(
        state
            .catalog(&scope("first"))
            .iter()
            .filter(|v| v.basis == Basis::Continued)
            .count(),
        2
    );
    assert!(state.trace().iter().all(|t| t.stage == Stage::Imported));
    assert_eq!(db.delivery_status(projection).unwrap(), None);
    assert!(
        db.review_archive_entry(
            &who("operator"),
            &scope("first"),
            ids[0],
            ReviewChange {
                version: 1,
                action: ReviewAction::Revoke,
                reason: "misread synthetic receipt"
            },
            &Timestamp(11)
        )
        .is_ok()
    );
    db.erase_evidence(result.life, &scope("first"), ids[1], &Timestamp(11))
        .unwrap();
    assert!(db.load_checkpoint(state.revision()).unwrap().is_none());
    let rev = db.snapshot().unwrap().revision();
    let replay = db
        .apply_continuity(
            before - 1,
            &advance,
            &source,
            &BTreeMap::new(),
            &result.receipt,
            &Timestamp(11),
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.results[1].decision, Decision::Erased);
    assert_eq!(db.snapshot().unwrap().revision(), rev);
    assert!(db.snapshot().unwrap().catalog(&scope("first")).is_empty());
    // A later sealed backup still contains the erased row and its derived claim.
    let mut later = source.clone();
    let mut next = advance.clone();
    next.new_scopes.clear();
    next.watermark += 1;
    next.source_sha256 = sha(b"synthetic subsequent backup");
    next.snapshot_sha256 = sha(b"synthetic subsequent snapshot");
    later.sources = vec![next.source_sha256.clone()];
    let restored = commit(&mut db, &next, &later);
    assert_eq!(restored.results[1].decision, Decision::Erased);
    assert_eq!(restored.results[2].decision, Decision::Erased);
    assert!(db.snapshot().unwrap().event(ids[1]).is_none());
    assert!(db.snapshot().unwrap().catalog(&scope("first")).is_empty());
}

#[test]
fn scope_changes_and_watermarks_commit_only_with_the_confirmed_file_and_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shadow");
    let mut db = shadow(&path);
    let (advance, source) = fixture();
    let original = db.preview_continuity(1, &advance, &source).unwrap();
    assert!(db.snapshot().unwrap().grants().is_empty());
    let mut swapped = advance.clone();
    swapped.source_path = "/synthetic/other-file".into();
    assert!(
        db.apply_continuity(
            1,
            &swapped,
            &source,
            &BTreeMap::new(),
            &original.receipt,
            &Timestamp(10)
        )
        .is_err()
    );
    let mut bad = source.clone();
    bad.items[2].item.image = Some(sha(b"missing image"));
    let review = db.preview_continuity(1, &advance, &bad).unwrap();
    assert!(
        db.apply_continuity(
            1,
            &advance,
            &bad,
            &BTreeMap::new(),
            &review.receipt,
            &Timestamp(10)
        )
        .is_err()
    );
    assert!(db.continuity_status().unwrap().unwrap().latest.is_none());
    assert!(db.snapshot().unwrap().grants().is_empty());
    let first = commit(&mut db, &advance, &source);
    assert_eq!(first.receipt, original.receipt);
    let mut retry = advance.clone();
    retry.new_scopes.clear();
    let after_first = db.snapshot().unwrap();
    let regen = commit(&mut db, &retry, &source);
    assert!(regen.replayed);
    assert_eq!(regen.receipt, first.receipt);
    assert_eq!(db.snapshot().unwrap(), after_first);
    let mut packed = advance.clone();
    packed.source_sha256 = sha(b"different ZIP wrapper");
    packed.source_path = "/synthetic/backup.zip".into();
    packed.new_scopes.clear();
    let mut repack = source.clone();
    repack.sources = vec![packed.source_sha256.clone(), advance.source_sha256.clone()];
    let retry = commit(&mut db, &packed, &repack);
    assert!(
        retry
            .results
            .iter()
            .all(|r| r.decision == Decision::Duplicate)
    );
    let before = db.snapshot().unwrap();
    let mut wrong = packed.clone();
    wrong.snapshot_sha256 = sha(b"changed at the same watermark");
    assert!(
        db.preview_continuity(before.revision(), &wrong, &repack)
            .is_err()
    );
    wrong = packed.clone();
    wrong.watermark -= 1;
    assert!(
        db.preview_continuity(before.revision(), &wrong, &repack)
            .is_err()
    );
    wrong.watermark += 2;
    assert!(
        db.preview_continuity(before.revision(), &wrong, &repack)
            .is_err()
    );
    let mut next = wrong.clone();
    next.source_sha256 = sha(b"genuinely later source");
    next.snapshot_sha256 = sha(b"later logical snapshot");
    next.new_scopes = vec![scope("second")];
    let mut later = source.clone();
    later.sources = vec![next.source_sha256.clone()];
    let plan = db
        .preview_continuity(before.revision(), &next, &later)
        .unwrap();
    let mut writer = Ledger::open(&path).unwrap();
    let mut alternate = next.clone();
    alternate.source_path = "/synthetic/other-review".into();
    let other = writer
        .preview_continuity(before.revision(), &alternate, &later)
        .unwrap();
    db.apply_continuity(
        before.revision(),
        &next,
        &later,
        &BTreeMap::new(),
        &plan.receipt,
        &Timestamp(11),
    )
    .unwrap();
    assert!(
        writer
            .apply_continuity(
                before.revision(),
                &alternate,
                &later,
                &BTreeMap::new(),
                &other.receipt,
                &Timestamp(11)
            )
            .is_err()
    );
    let status = writer.continuity_status().unwrap().unwrap();
    assert_eq!(status.latest, Some(next));
    assert!(
        writer
            .snapshot()
            .unwrap()
            .grants()
            .iter()
            .all(|g| !g.can_send)
    );
    assert!(
        writer
            .preview_continuity(before.revision(), &advance, &source)
            .is_err()
    );
}

#[test]
fn native_bundle_preserves_shadow_receipts_review_boundaries_and_retirement() {
    use crate::store::life_archive::RestoreStatus;
    let dir = tempfile::tempdir().unwrap();
    let mut db = shadow(&dir.path().join("source"));
    let destination = dir.path().join("copy");
    let (advance, source) = fixture();
    let plan = commit(&mut db, &advance, &source);
    let room = scope("first");
    let raw = plan.results[0].event.as_ref().unwrap();
    let first = db.export_life_archive().unwrap();
    assert!(first.info().unwrap().shadow);
    assert_eq!(
        Ledger::restore_life_archive(&destination, &first).unwrap(),
        RestoreStatus::Restored
    );
    let mut copy = Ledger::open(&destination).unwrap();
    assert_eq!(
        copy.continuity_status().unwrap(),
        db.continuity_status().unwrap()
    );
    assert!(copy.snapshot().unwrap().event(raw).is_none());
    assert!(
        copy.snapshot()
            .unwrap()
            .grants()
            .iter()
            .all(|g| !g.can_send)
    );
    assert_eq!(
        copy.archive_review(&room, raw)
            .unwrap()
            .unwrap()
            .review
            .status,
        ReviewStatus::PendingReview
    );
    assert!(matches!(
        copy.transition(Lifecycle::Active, &Timestamp(100)),
        Err(StoreError::Shadow)
    ));
    assert!(matches!(
        copy.acquire(120, &Timestamp(100)),
        Err(StoreError::Shadow)
    ));
    let verify = |db: &mut Ledger, version, action| {
        db.review_archive_entry(
            &who("operator"),
            &room,
            raw,
            ReviewChange {
                version,
                action,
                reason: "synthetic check",
            },
            &Timestamp(12),
        )
        .unwrap()
    };
    let projection = verify(&mut db, 0, ReviewAction::Verify)
        .review
        .projection_event
        .unwrap();
    let rev = db.checkpoint().unwrap().revision();
    let second = db.export_life_archive().unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&destination, &second).unwrap(),
        RestoreStatus::Advanced
    );
    assert!(matches!(
        copy.snapshot().unwrap().event(&projection).unwrap().kind,
        EventKind::Continued { .. }
    ));
    verify(&mut db, 1, ReviewAction::Revoke);
    let third = db.export_life_archive().unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&destination, &third).unwrap(),
        RestoreStatus::Advanced
    );
    assert!(copy.snapshot().unwrap().event(&projection).is_none());
    assert!(copy.load_checkpoint(rev).unwrap().is_none());
    assert_eq!(
        copy.archive_review(&room, raw)
            .unwrap()
            .unwrap()
            .review
            .status,
        ReviewStatus::Revoked
    );
    assert_eq!(
        Ledger::restore_life_archive(&destination, &second).unwrap(),
        RestoreStatus::KeptLocal
    );
    db.erase_evidence(plan.life, &room, raw, &Timestamp(13))
        .unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&destination, &db.export_life_archive().unwrap()).unwrap(),
        RestoreStatus::Advanced
    );
    assert!(copy.archive_review(&room, raw).unwrap().is_none());
    assert!(
        copy.preview_continuity(copy.snapshot().unwrap().revision(), &advance, &source)
            .unwrap()
            .replayed
    );
    assert!(copy.archive_review(&room, raw).unwrap().is_none());
}

#[test]
fn streamed_continuation_loads_only_confirmed_media() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = shadow(&dir.path().join("shadow"));
    let (advance, mut batch) = fixture();
    let bytes = streamed::png(3, 5);
    let hash = sha(&bytes);
    batch
        .items
        .push(streamed::picture("photo", Some(&hash), false));
    let revision = db.head_revision().unwrap();
    let plan = db.preview_continuity(revision, &advance, &batch).unwrap();
    assert!(
        db.apply_continuity_streamed(
            revision,
            &advance,
            &batch,
            &mut |_| panic!("stale receipt loaded media"),
            "stale",
            &Timestamp(10)
        )
        .is_err()
    );
    db.apply_continuity_streamed(
        revision,
        &advance,
        &batch,
        &mut |h| {
            assert_eq!(h, hash);
            Ok(bytes.clone())
        },
        &plan.receipt,
        &Timestamp(10),
    )
    .unwrap();
    assert_eq!(
        db.chat_media(&scope("first"), &hash).unwrap().unwrap().1,
        bytes
    );
}
