//! Portable native archives use only synthetic events and simulated delivery.
use super::*;
use crate::{Action, Choice, Context, EventKind, Receipt, Sender, SourceKind, Stage, social::Mode};
use crate::{
    DecisionPlan, LearnedKind,
    meaning::{Link, Privacy},
    store::fixture,
};
use RestoreStatus::*;
use aionema_life::{
    Audience,
    character::{Dimension, TraitKey},
};
use tables::Cell::{Integer, Text};
mod cancelled_review;

fn room(audience: Audience) -> Scope {
    Scope {
        platform: "console".into(),
        account: "local-test".into(),
        conversation: "42".into(),
        audience,
        topic: None,
    }
}
fn bridge() -> Scope {
    Scope {
        platform: "telegram".into(),
        ..room(Audience::Group)
    }
}
fn start(path: &Path) -> Ledger {
    let grants = [room(Audience::Group), room(Audience::Direct), bridge()]
        .map(|scope| Grant {
            scope,
            can_send: true,
        })
        .to_vec();
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "native-v1".into(),
            grants,
        },
        &Timestamp(1),
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    db
}
fn msg(scope: &Scope, id: &str, text: &str) -> Event {
    Event {
        version: 1,
        id: id.into(),
        scope: scope.clone(),
        speaker: "author".into(),
        platform_time: Some(3),
        text: text.into(),
        kind: EventKind::Message {
            interaction: None,
            reply_to: None,
            display: "Alex".into(),
            addressed: true,
            deadline: 500,
            media: None,
        },
    }
}
struct Reply;
impl Model for Reply {
    fn plan(&mut self, c: &Context) -> std::result::Result<DecisionPlan, String> {
        Ok(fixture::plan(self.decide(c)?))
    }
    fn decide(&mut self, c: &Context) -> std::result::Result<Choice, String> {
        assert!(c.knowledge.is_empty());
        Ok(Choice::Reply("synthetic response".into()))
    }
}
struct Delivery(Receipt);
impl Sender for Delivery {
    fn send(&mut self, _: &Action) -> Receipt {
        self.0.clone()
    }
}
fn roundtrip(db: &Ledger, path: &Path) -> Ledger {
    let archive = db.export_life_archive().unwrap();
    let serialized = serde_json::to_vec(&archive).unwrap();
    let decoded: NativeArchive = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(decoded, archive);
    let (info, verified) = decoded.validated().unwrap();
    assert_eq!(info.life, db.snapshot().unwrap().birth().life_id);
    assert_eq!(verified.restore(path).unwrap(), Restored);
    Ledger::open(path).unwrap()
}

#[test]
fn restored_picture_receipts_require_a_new_grant_and_an_explicit_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("source.db"));
    let scope = room(Audience::Group);
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let now = Timestamp(10);
    fixture::bind(&mut db, &scope, &now);
    db.receive_chat(
        chat::ChatInput {
            interaction: None,
            id: "image".into(),
            scope: scope.clone(),
            display: "Alex".into(),
            speaker: "alex".into(),
            text: "poster".into(),
            addressed: true,
            platform_time: Some(5),
            attachment: Some(bytes.into_inner()),
            platform_media: None,
            platform_fingerprint: None,
            reply_to: None,
        },
        &now,
    )
    .unwrap();
    fixture::decide(&mut db, "image", &now, fixture::plan(Choice::Silence));
    db.reset_visual(Some("old-grant"), &now).unwrap();
    let spec = |key: &str| visual::rebuild::GrantSpec {
        generation: key.into(),
        image_generation: None,
        semantic: false,
        daily_limit: 10,
    };
    let old = spec("old-grant");
    let plan = db.rebuild_preview(&old, &scope, 1, &now).unwrap();
    db.start_rebuild(&old, &scope, 1, &plan.receipt, &now)
        .unwrap();
    let mut invalid = db.export_life_archive().unwrap();
    invalid.records.get_mut("visual_origins").unwrap()[0][2] = Integer(1);
    assert!(invalid.validated().is_err());
    let mut restored = roundtrip(&db, &tmp.path().join("copy.db"));
    assert!(restored.rebuild_job().unwrap().is_none());
    assert_eq!(restored.visual_generations().unwrap(), (None, None));
    assert!(restored.rebuild_preview(&old, &scope, 1, &now).is_err());
    restored.reset_visual(Some("new-grant"), &now).unwrap();
    let new = spec("new-grant");
    assert!(
        restored
            .list_pictures("new-grant", &scope, "")
            .unwrap()
            .is_empty()
    );
    assert!(
        !restored
            .eligible_visual("new-grant", &scope, "image", &now)
            .unwrap()
    );
    assert!(
        restored
            .start_rebuild(&new, &scope, 1, &plan.receipt, &now)
            .is_err()
    );
    let next = restored.rebuild_preview(&new, &scope, 1, &now).unwrap();
    assert_eq!((next.selected, next.describe), (1, 1));
    restored
        .start_rebuild(&new, &scope, 1, &next.receipt, &now)
        .unwrap();
    assert!(matches!(
        restored.claim_rebuild(&new, &now).unwrap().unwrap().input,
        visual::rebuild::Input::Describe(_)
    ));
}

#[test]
fn restores_both_audiences_without_live_authority_or_queued_actions() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let direct = room(Audience::Direct);
    let group = room(Audience::Group);
    let at = Timestamp(5);
    fixture::bind(&mut db, &group, &at);
    let old = db.acquire(99, &at).unwrap();
    db.sharing_mode(&direct, Mode::StrictConsent, &at).unwrap();
    db.observe(
        msg(&direct, "private", "Moonbell means invented-cobalt-tide."),
        &at,
    )
    .unwrap();
    fixture::claim(
        &mut db,
        "private",
        &at,
        "Moonbell",
        "invented-cobalt-tide",
        Link::Independent,
    );
    let allow = format!(
        "/knowledge allow private {} explain",
        crate::social::room_key(&group)
    );
    db.observe(msg(&direct, "allow", &allow), &at).unwrap();
    db.observe(msg(&direct, "secret", "Lantern means violet-shore."), &at)
        .unwrap();
    fixture::claim(
        &mut db,
        "secret",
        &at,
        "Lantern",
        "violet-shore",
        Link::Independent,
    );
    db.observe(msg(&direct, "hold", "Keep this here."), &at)
        .unwrap();
    fixture::hold(&mut db, "hold", &at, Privacy::HoldPrevious);
    db.observe(msg(&group, "public", "An ordinary group message."), &at)
        .unwrap();
    db.decide("public", &at, &mut Reply).unwrap();
    db.dispatch(
        "public",
        &old,
        &at,
        &mut Delivery(Receipt::Delivered("simulated-1".into())),
    )
    .unwrap();
    db.observe(msg(&bridge(), "external", "Ordinary external history"), &at)
        .unwrap();
    db.decide("external", &at, &mut Reply).unwrap();
    let source = db.checkpoint().unwrap();
    assert!(source.queued_reply("external"));
    assert!(source.social_view(&direct).unwrap().permissions[0].allowed);
    let mut copy = roundtrip(&db, &dir.path().join("copy"));
    assert_eq!(db.snapshot().unwrap(), source);
    let restored = copy.snapshot().unwrap();
    assert_eq!(source.birth().life_id, restored.birth().life_id);
    assert_eq!(copy.journal().unwrap(), db.journal().unwrap());
    assert_eq!(
        copy.load_checkpoint(source.revision).unwrap().unwrap(),
        restored
    );
    assert!(restored.subject.pending.is_empty() && restored.subject.outbox.is_empty());
    assert!(
        restored
            .grants()
            .iter()
            .all(|g| g.can_send == (g.scope.platform == "console"))
    );
    assert!(restored.model_binding(&bridge()).unwrap().target.is_none());
    assert_eq!(copy.model_history(&bridge()).unwrap().len(), 1);
    assert!(
        restored
            .model_bindings()
            .iter()
            .all(|b| b.version == 1 && b.target.is_none())
    );
    assert_eq!(copy.model_history(&direct).unwrap().len(), 1);
    assert!(copy.heartbeat(&old, &at).is_err());
    let fresh = copy.acquire(99, &at).unwrap();
    assert!(copy.heartbeat(&old, &at).is_err());
    assert_ne!(old.instance(), fresh.instance());
    assert!(
        restored
            .trace()
            .iter()
            .all(|row| row.event != "external" || !matches!(row.stage, Stage::Decision { .. }))
    );
    copy.observe(
        msg(&bridge(), "new-external", "Another external observation."),
        &at,
    )
    .unwrap();
    copy.decide("new-external", &at, &mut Reply).unwrap();
    assert!(!copy.snapshot().unwrap().queued_reply("new-external"));
    assert_eq!(
        copy.dispatch("new-external", &fresh, &at, &mut Delivery(Receipt::Unknown))
            .unwrap(),
        None
    );
    assert_eq!(
        copy.delivery_status("public").unwrap(),
        Some(DeliveryStatus::Delivered("simulated-1".into()))
    );
    assert!(
        restored
            .dialogue(&group)
            .iter()
            .all(|line| line.scope == group)
    );
    assert!(
        restored
            .dialogue(&direct)
            .iter()
            .any(|line| line.event == "private")
    );
    assert_eq!(restored.dialogue(&bridge()).len(), 1);
    let view = restored.social_view(&direct).unwrap();
    assert_eq!(view.mode, Mode::StrictConsent);
    assert!(view.permissions.iter().all(|p| !p.allowed));
    let mut invalid = db.export_life_archive().unwrap();
    invalid.snapshot.subject.social.permissions[0].allowed = true;
    assert!(invalid.info().is_err());
    assert!(
        view.knowledge
            .iter()
            .any(|k| k.event == "secret" && k.confidential)
    );
    copy.observe(msg(&group, "ask", "What does Moonbell mean?"), &at)
        .unwrap();
    copy.decide("ask", &at, &mut Reply).unwrap();
    copy.sharing_mode(&direct, Mode::Autonomous, &at).unwrap();
    copy.observe(msg(&group, "again", "What does Lantern mean?"), &at)
        .unwrap();
    copy.decide("again", &at, &mut Reply).unwrap();
    let local = copy.snapshot().unwrap();
    assert!(local.global_model_binding().target.is_none());
    for id in ["ask", "again"] {
        assert!(local.event(id).is_some());
        assert!(!local.needs_plan(id));
        assert!(local.queued_action(id).is_none());
        assert!(
            local
                .trace()
                .iter()
                .any(|r| r.event == id && r.stage == Stage::DecisionUnavailable)
        );
        assert!(!local.trace().iter().any(|r| r.event == id && r.reviewed));
    }
}

#[test]
fn withdrawal_removes_content_indexes_and_checkpoints_without_touching_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let scope = room(Audience::Direct);
    let at = Timestamp(5);
    fixture::bind(&mut db, &scope, &at);
    let keep = db.checkpoint().unwrap();
    let m = msg(
        &scope,
        "old",
        "I promised to bring synthetic-fuchsia-clock.",
    );
    db.observe(m.clone(), &at).unwrap();
    fixture::learn(
        &mut db,
        "old",
        &at,
        LearnedKind::Expression,
        "synthetic-fuchsia-clock",
    );
    let report = db.consolidate_if_changed(&scope, &at).unwrap().unwrap();
    let checkpoint = db.checkpoint().unwrap();
    let before = roundtrip(&db, &dir.path().join("copy-before"));
    let mut invalid = db.export_life_archive().unwrap();
    let Text(encoded) = &mut invalid.records.get_mut("reflections").unwrap()[0][6] else {
        unreachable!()
    };
    *encoded = encoded.replace("synthetic-fuchsia-clock", "tampered-quote");
    assert!(invalid.info().is_err());
    assert!(
        !before
            .reflection_extracts(&scope, &report.job)
            .unwrap()
            .is_empty()
    );
    db.recall_chat(
        Event {
            kind: EventKind::Withdraw {
                question: "old".into(),
            },
            ..msg(&scope, "recall", "recalled")
        },
        &at,
    )
    .unwrap();
    db.observe(msg(&scope, "present", "Only this line remains."), &at)
        .unwrap();
    let archive = db.export_life_archive().unwrap();
    assert!(
        !serde_json::to_string(&archive)
            .unwrap()
            .contains("synthetic-fuchsia-clock")
    );
    assert!(db.load_checkpoint(checkpoint.revision).unwrap().is_some());
    assert!(db.snapshot().unwrap().event("old").is_some());
    let mut restored = roundtrip(&db, &dir.path().join("target"));
    assert!(restored.load_checkpoint(keep.revision).unwrap().is_some());
    assert!(
        restored
            .load_checkpoint(checkpoint.revision)
            .unwrap()
            .is_none()
    );
    assert!(restored.snapshot().unwrap().event("present").is_some());
    assert!(restored.reflection_status(&scope, &report.job).is_err());
    assert!(restored.observe(m, &at).is_err());
}

#[test]
fn statement_corrections_character_and_terminal_lifecycle_survive_restoration() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let scope = room(Audience::Group);
    let at = Timestamp(7);
    for (id, text, replaces) in [
        ("prior", "blue", None),
        ("current", "green", Some("prior".to_owned())),
    ] {
        db.observe(
            Event {
                kind: EventKind::Statement {
                    key: "palette".into(),
                    source: SourceKind::SelfReport,
                    replaces,
                },
                ..msg(&scope, id, text)
            },
            &at,
        )
        .unwrap();
    }
    db.appraise(
        Appraisal {
            scope: scope.clone(),
            key: TraitKey {
                dimension: Dimension::Attitude,
                target: "palette".into(),
            },
            evidence: "current".into(),
            expected_revision: 0,
            delta: 8,
        },
        &at,
    )
    .unwrap();
    let checkpoint = db.checkpoint().unwrap();
    db.transition(Lifecycle::Suspended, &at).unwrap();
    db.terminate(checkpoint.birth().life_id, &at).unwrap();
    let mut copy = roundtrip(&db, &dir.path().join("terminated"));
    let state = copy.snapshot().unwrap();
    assert_eq!(state.lifecycle(), Lifecycle::Terminated);
    assert_eq!(state.character(), checkpoint.character());
    assert_eq!(state.memory(), checkpoint.memory());
    assert_eq!(
        state.memory().current(&scope, "palette").unwrap().version,
        2
    );
    assert!(copy.transition(Lifecycle::Active, &at).is_err());
    assert!(copy.acquire(55, &at).is_err());
    let mut tampered = db.export_life_archive().unwrap();
    tampered.snapshot.lifecycle = Lifecycle::Active;
    assert!(tampered.info().is_err());
}

#[test]
fn fast_forward_requires_unchanged_local_state_and_the_same_branch() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let scope = room(Audience::Group);
    let at = Timestamp(8);
    db.observe(msg(&scope, "one", "first"), &at).unwrap();
    let first = db.export_life_archive().unwrap();
    let path = dir.path().join("copy");
    assert_eq!(
        Ledger::restore_life_archive(&path, &first).unwrap(),
        Restored
    );
    assert_eq!(
        Ledger::restore_life_archive(&path, &first).unwrap(),
        AlreadyPresent
    );
    db.observe(msg(&scope, "two", "second"), &at).unwrap();
    let later = db.export_life_archive().unwrap();
    let restore = |archive: &NativeArchive| Ledger::restore_life_archive(&path, archive).unwrap();
    let mut divergent = later.clone();
    divergent.records.get_mut("native_history").unwrap()[1][1] = Text("f".repeat(64));
    assert_eq!(restore(&divergent), KeptLocal);
    assert_eq!(restore(&later), Advanced);
    assert_eq!(restore(&later), AlreadyPresent);
    assert_eq!(restore(&first), KeptLocal);
    let mut local = Ledger::open(&path).unwrap();
    db.observe(msg(&scope, "three", "third"), &at).unwrap();
    let newest = db.export_life_archive().unwrap();
    local.checkpoint().unwrap();
    assert_eq!(restore(&newest), KeptLocal);
    local
        .erase_evidence(first.snapshot.birth().life_id, &scope, "one", &at)
        .unwrap();
    db.observe(msg(&scope, "four", "fourth"), &at).unwrap();
    assert_eq!(restore(&db.export_life_archive().unwrap()), KeptLocal);
    assert!(local.snapshot().unwrap().event("one").is_none());
    let other = start(&dir.path().join("other"));
    assert!(matches!(
        Ledger::restore_life_archive(&path, &other.export_life_archive().unwrap()),
        Err(StoreError::Occupied)
    ));
}

#[test]
fn pending_delivery_and_local_work_fence_replacement_even_at_the_same_revision() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let scope = room(Audience::Group);
    let at = Timestamp(8);
    fixture::bind(&mut db, &scope, &at);
    let lease = db.acquire(99, &at).unwrap();
    db.observe(msg(&scope, "question", "What is Moonbell?"), &at)
        .unwrap();
    db.decide("question", &at, &mut Reply).unwrap();
    db.dispatch("question", &lease, &at, &mut Delivery(Receipt::Unknown))
        .unwrap();
    let path = dir.path().join("uncertain");
    let copy = roundtrip(&db, &path);
    db.observe(msg(&scope, "after", "Another event."), &at)
        .unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&path, &db.export_life_archive().unwrap()).unwrap(),
        KeptLocal
    );
    assert_eq!(copy.uncertain_deliveries().unwrap(), vec!["question"]);
    assert!(copy.snapshot().unwrap().event("after").is_none());
}

#[test]
fn malformed_native_tables_and_checkpoint_capabilities_fail_before_opening_a_destination() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let scope = room(Audience::Group);
    db.observe(msg(&scope, "observation", "synthetic"), &Timestamp(5))
        .unwrap();
    db.checkpoint().unwrap();
    let clean = db.export_life_archive().unwrap();
    let destination = dir.path().join("invalid");
    let refuses = |bad: NativeArchive| {
        assert!(Ledger::restore_life_archive(&destination, &bad).is_err());
        assert!(!destination.exists());
    };
    let mut bad = clean.clone();
    bad.records.insert("life; DROP TABLE life".into(), vec![]);
    refuses(bad);
    let mut bad = clean.clone();
    bad.records.get_mut("native_history").unwrap().pop();
    refuses(bad);
    let mut bad = clean.clone();
    bad.records.get_mut("journal").unwrap()[0][0] = Integer(77);
    refuses(bad);
    let mut bad = clean.clone();
    bad.snapshot.subject.trace[0].stage = Stage::Imported;
    refuses(bad);
    let mut bad = clean.clone();
    bad.snapshot
        .subject
        .social
        .superseded
        .insert("observation".into(), "observation".into());
    refuses(bad);
    let mut bad = clean.clone();
    bad.snapshot.subject.grants.as_mut().unwrap()[2].can_send = true;
    refuses(bad);
    let mut bad = clean.clone();
    bad.snapshot.subject.pending.insert("observation".into());
    refuses(bad);
    let mut bad = clean.clone();
    let mut checkpoint = bad.snapshot.clone();
    checkpoint.subject.pending.insert("observation".into());
    bad.records.get_mut("checkpoints").unwrap()[0][1] =
        Text(serde_json::to_string(&checkpoint).unwrap());
    refuses(bad);
    let mut bad = clean;
    bad.records.get_mut("erased_sources").unwrap().push(vec![
        Text(archive::digest(&(&scope, "observation")).unwrap()),
        Integer(5),
    ]);
    refuses(bad);
}

#[test]
fn read_only_export_and_later_writes_share_the_same_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let path = dir.path().join("destination");
    let mut db = start(&source);
    let at = Timestamp(10);
    let scope = room(Audience::Group);
    db.observe(msg(&scope, "old", "before export"), &at)
        .unwrap();
    db.checkpoint().unwrap();
    drop(db);
    let readonly = Ledger::open_read_only(&source).unwrap();
    let first = readonly.export_life_archive().unwrap();
    drop(readonly);
    assert_eq!(
        Ledger::restore_life_archive(&path, &first).unwrap(),
        Restored
    );
    let mut reopened = Ledger::open(&source).unwrap();
    reopened
        .observe(msg(&scope, "new", "after export"), &at)
        .unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&path, &reopened.export_life_archive().unwrap()).unwrap(),
        Advanced
    );
    assert!(
        Ledger::open_read_only(&path)
            .unwrap()
            .snapshot()
            .unwrap()
            .event("new")
            .is_some()
    );
}

#[test]
fn local_reflection_tombstone_and_schema_edits_are_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let scope = room(Audience::Group);
    let at = Timestamp(9);
    fixture::bind(&mut db, &scope, &at);
    db.observe(msg(&scope, "known", "I promised to bring a notebook."), &at)
        .unwrap();
    fixture::learn(&mut db, "known", &at, LearnedKind::Memory, "notebook");
    let first = db.export_life_archive().unwrap();
    db.observe(msg(&scope, "newer", "newer"), &at).unwrap();
    let later = db.export_life_archive().unwrap();
    for variant in ["pending", "erased", "changed-schema"] {
        let path = dir.path().join(variant);
        assert_eq!(
            Ledger::restore_life_archive(&path, &first).unwrap(),
            Restored
        );
        let mut copy = Ledger::open(&path).unwrap();
        let base = copy.snapshot().unwrap();
        match variant {
            "pending"=>copy.queue_reflection(&scope,reflection::Spec{id:"local-job".into(),kind:reflection::Kind::Consolidation,
                topic:"local reflection".into(),objects:vec![base.catalog(&scope)[0].id.clone()],max_passages:1,expires_at:50},&at).unwrap(),
            "erased"=>{copy.connection.execute("INSERT INTO erased_sources VALUES(?1,9)",["a".repeat(64)]).unwrap();},
            _=>copy.connection.execute_batch("CREATE TRIGGER unexpected AFTER DELETE ON life BEGIN DELETE FROM journal; END;").unwrap(),
        }
        let status = Ledger::restore_life_archive(&path, &later);
        if variant == "changed-schema" {
            assert!(matches!(status, Err(StoreError::Format)));
        } else {
            assert_eq!(status.unwrap(), KeptLocal);
        }
        assert_eq!(copy.snapshot().unwrap(), base);
        assert_eq!(copy.journal().unwrap().len() as i64, base.revision);
    }
}

#[test]
fn scoped_erasure_removes_reply_derivatives_and_cannot_be_undone_by_an_incomplete_successor() {
    struct Read;
    impl Model for Read {
        fn plan(&mut self, c: &Context) -> std::result::Result<DecisionPlan, String> {
            let mut decision = fixture::plan(Choice::Silence);
            if c.chat.as_ref().unwrap().tool_result.is_none() {
                assert!(c.knowledge.is_empty());
                decision.tool =
                    crate::store::tools::shared::decode(serde_json::json!({"purpose":"explain"}));
            } else {
                decision.choice = self.decide(c)?;
            }
            Ok(decision)
        }
        fn decide(&mut self, c: &Context) -> std::result::Result<Choice, String> {
            assert_eq!(c.knowledge.len(), 1);
            Ok(Choice::Reply(
                c.knowledge[0].view.proposition.content.clone(),
            ))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let path = dir.path().join("destination");
    let direct = room(Audience::Direct);
    let group = room(Audience::Group);
    let at = Timestamp(9);
    fixture::bind(&mut db, &group, &at);
    let lease = db.acquire(99, &at).unwrap();
    db.observe(
        msg(&direct, "original", "Moonbell means invented-cobalt-tide."),
        &at,
    )
    .unwrap();
    fixture::claim(
        &mut db,
        "original",
        &at,
        "Moonbell",
        "invented-cobalt-tide",
        Link::Independent,
    );
    db.observe(msg(&group, "request", "What does Moonbell mean?"), &at)
        .unwrap();
    db.decide("request", &at, &mut Read).unwrap();
    let planned = db.snapshot().unwrap();
    assert_eq!(
        planned.queued_action("request").unwrap().text,
        "invented-cobalt-tide"
    );
    assert!(planned.trace().iter().any(|row| row.event == "request"
        && matches!(row.stage, Stage::Decision { .. })
        && row.evidence.iter().any(|v| v == "original")));
    db.dispatch(
        "request",
        &lease,
        &at,
        &mut Delivery(Receipt::Delivered("simulated-2".into())),
    )
    .unwrap();
    let checkpoint = db.checkpoint().unwrap();
    let copy = roundtrip(&db, &path);
    let first = db.export_life_archive().unwrap();
    db.erase_evidence(checkpoint.birth().life_id, &direct, "original", &at)
        .unwrap();
    let clean = db.export_life_archive().unwrap();
    assert!(
        !serde_json::to_string(&clean)
            .unwrap()
            .contains("invented-cobalt-tide")
    );
    assert_eq!(
        Ledger::restore_life_archive(&path, &clean).unwrap(),
        Advanced
    );
    assert!(copy.load_checkpoint(checkpoint.revision).unwrap().is_none());
    assert!(copy.delivery_status("request").unwrap().is_none());
    assert!(
        copy.snapshot()
            .unwrap()
            .dialogue(&group)
            .iter()
            .all(|v| !v.from_subject)
    );
    assert_eq!(
        Ledger::restore_life_archive(&path, &first).unwrap(),
        KeptLocal
    );
    db.observe(msg(&group, "latest", "Current"), &at).unwrap();
    let mut forged = db.export_life_archive().unwrap();
    forged.records.get_mut("erased_sources").unwrap().clear();
    assert_eq!(
        Ledger::restore_life_archive(&path, &forged).unwrap(),
        KeptLocal
    );
    assert!(copy.snapshot().unwrap().event("latest").is_none());
}

#[test]
fn topic_clues_round_trip_without_turning_guesses_into_quotes_or_surviving_erasure() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life"));
    let at = Timestamp(20);
    let group = room(Audience::Group);
    fixture::bind(&mut db, &group, &at);
    let lease = db.acquire(200, &at).unwrap();
    for (id, text, pick) in [
        ("start", "The meridian telescope is in the dome.", None),
        ("other", "Rehearsal moved to the auditorium.", None),
        ("back", "Is it available?", Some(2usize)),
    ] {
        db.observe(msg(&group, id, text), &at).unwrap();
        let mut plan = fixture::plan(Choice::Reply("synthetic response".into()));
        if let Some(position) = pick {
            let state = db.snapshot().unwrap();
            let c = state.subject.context(id, at.0);
            let offered = c.chat.unwrap().topic.unwrap();
            assert_eq!(offered.candidates.len(), 2);
            assert_eq!(offered.resolution, crate::TopicResolution::Ambiguous);
            plan.topic = Some(crate::TopicView {
                resolution: crate::TopicResolution::Selected,
                candidates: vec![offered.candidates[position - 1].clone()],
            });
        }
        fixture::decide(&mut db, id, &at, plan);
        db.dispatch(
            id,
            &lease,
            &at,
            &mut Delivery(Receipt::Delivered(id.into())),
        )
        .unwrap();
    }
    db.checkpoint().unwrap();
    let mut restored = roundtrip(&db, &dir.path().join("copy"));
    let source = restored.snapshot().unwrap();
    let line = |s: &Snapshot| {
        s.dialogue(&group)
            .into_iter()
            .find(|l| l.event == "back" && !l.from_subject)
            .unwrap()
    };
    let revived = line(&source);
    assert!(revived.reply_to.is_none());
    let topic = revived.topic.unwrap();
    assert_eq!(topic.resolution, crate::TopicResolution::Selected);
    assert!(topic.candidates[0].anchor.from_subject);
    assert_eq!(topic.candidates[0].anchor.event, "start");
    let mut forged = db.export_life_archive().unwrap();
    let hint = forged
        .snapshot
        .subject
        .trace
        .iter_mut()
        .find_map(|r| r.topic.as_mut())
        .unwrap();
    hint.candidates[0].anchor.from_subject = false;
    // Both sides were visible. Only the delivered answer was offered.
    assert_eq!(hint.candidates[0].anchor.event, "start");
    assert!(forged.validated().is_err());
    restored
        .erase_evidence(source.birth().life_id, &group, "start", &at)
        .unwrap();
    let scrubbed = restored.snapshot().unwrap();
    assert!(line(&scrubbed).topic.is_none());
    assert!(scrubbed.event("back").is_some());
    assert!(scrubbed.event("start").is_none());
}
