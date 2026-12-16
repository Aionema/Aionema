//! Optional numerical contract against local, owner-supplied assets only.
use super::*;
use crate::{Context, ModelCall, Receipt, Sender, TokenUsage};
use aionema_life::ethos::e5::Bundle;
use personality::PersonalityBasis;

use crate::meaning::{Feedback, Link, Meaning};

fn independent() -> Meaning {
    Meaning {
        link: Link::Independent,
        ..Default::default()
    }
}
fn follow_up() -> Meaning {
    Meaning {
        link: Link::Continuation,
        feedback: Feedback::FollowUp,
        ..Default::default()
    }
}

struct SyntheticPlanner(PersonalityBasis, Meaning);
impl Model for SyntheticPlanner {
    fn plan(&mut self, c: &Context) -> std::result::Result<crate::DecisionPlan, String> {
        let (choice, model) = self.decide_with_metadata(c)?;
        Ok(crate::DecisionPlan {
            reply_to: Default::default(),
            choice,
            model,
            meaning: Some(self.1.clone()),
            tool: None,
            commitments: vec![],
            topic: c.chat.as_ref().and_then(|chat| chat.topic.clone()),
            knowledge: None,
            learning: vec![],
        })
    }
    fn personality_basis(&self) -> Option<&PersonalityBasis> {
        Some(&self.0)
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<crate::Choice, String> {
        Ok(crate::Choice::Reply("Here is a hint.".into()))
    }
    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(crate::Choice, Option<ModelCall>), String> {
        Ok((
            self.decide(c)?,
            Some(ModelCall {
                profile: pin().name,
                provider: pin().provider,
                requested_model: pin().model,
                returned_model: None,
                template: "synthetic".into(),
                max_output_tokens: 32,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage {
                    input: Some(4),
                    output: Some(2),
                    total: Some(6),
                    cached_input: None,
                },
            }),
        ))
    }
}
struct Adapter;
impl Sender for Adapter {
    fn send(&mut self, a: &crate::Action) -> Receipt {
        Receipt::Delivered(format!(
            "{}/{}/msg-{}",
            a.scope.platform,
            crate::social::room_key(&a.scope),
            a.question
        ))
    }
}
fn turn(db: &mut Ledger, bundle: &Bundle, e: Event, at: i64) {
    planned(db, bundle, e, at, independent())
}

fn planned(db: &mut Ledger, bundle: &Bundle, e: Event, at: i64, meaning: Meaning) {
    let now = Timestamp(at);
    let id = e.id.clone();
    let scope = e.scope.clone();
    db.observe(e, &now).unwrap();
    let state = db.snapshot().unwrap();
    let (basis, _) = db
        .personality_readout(bundle, &scope, &id, state.revision())
        .unwrap();
    db.decide_with_binding(
        &id,
        Some(state.subject.model_version(&scope)),
        &now,
        &mut SyntheticPlanner(basis, meaning),
    )
    .unwrap();
    let lease = db.acquire(at + 1, &now).unwrap();
    db.dispatch(&id, &lease, &now, &mut Adapter).unwrap();
    db.release(&lease, &now).unwrap();
}
fn payload(db: &Ledger) -> Vec<u8> {
    db.connection
        .query_row("SELECT payload FROM personality_cache", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
#[ignore = "requires local AIONEMA_ETHOS_BUNDLE and AIONEMA_ETHOS_E5"]
fn maintenance_commit_freeze_restart_restore_and_erasure() {
    let bundle = Bundle::open(
        Path::new(&std::env::var_os("AIONEMA_ETHOS_BUNDLE").unwrap()),
        Path::new(&std::env::var_os("AIONEMA_ETHOS_E5").unwrap()),
    )
    .unwrap();
    let binding = &bundle.descriptor.binding_sha256;
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let signals = |db: &Ledger| db.identity_signals(&bundle, &room()).unwrap();
    assert_eq!(signals(&db).status, "unavailable");
    enable(&mut db, binding, 4);
    assert_eq!(signals(&db).status, "newborn");
    assert_eq!(signals(&db).mask, [true, true, true, false, true, true]);
    turn(
        &mut db,
        &bundle,
        message("prior", "The blue telescope?", None),
        5,
    );
    assert_eq!(
        db.maintain_identity(&bundle, 0, &Timestamp(6)).unwrap(),
        Maintenance::Idle
    );
    control(&mut db, Action::Mode { controlled: true }, 7);
    control(
        &mut db,
        Action::Source {
            scope: room(),
            enabled: true,
        },
        8,
    );
    turn(
        &mut db,
        &bundle,
        message("a", "Workshop seating?", None),
        10,
    );
    planned(
        &mut db,
        &bundle,
        message("feedback", "Those cards helped.", Some("a")),
        11,
        follow_up(),
    );
    turn(&mut db, &bundle, message("b", "How do we join?", None), 12);
    let now = DAY + 14;
    let summary = db.snapshot().unwrap();
    let mut during_turn = summary.clone();
    during_turn
        .subject
        .log(now, "b", crate::Stage::ModelRequested, vec!["b".into()]);
    assert!(during_turn.busy(now));
    assert!(!during_turn.busy(now + DAY));
    assert_eq!(
        db.maintain_identity(&bundle, 0, &Timestamp(now)).unwrap(),
        Maintenance::Skipped {
            reason: Reason::InsufficientRoots
        }
    );
    let v = db.snapshot().unwrap().revision;
    assert_eq!(
        db.maintain_identity(&bundle, 0, &Timestamp(now)).unwrap(),
        Maintenance::Idle
    );
    assert_eq!(db.snapshot().unwrap().revision, v);
    turn(
        &mut db,
        &bundle,
        message("c", "Can we participate?", None),
        now + 1,
    );
    assert!(!signals(&db).mask[3]);
    // Crash between preparation and publication: one durable candidate,
    // no charge and no newer state. A fresh process resumes the same work.
    let pending = match db
        .begin_reflection(&bundle, 0, &Timestamp(now + 2))
        .unwrap()
    {
        worker::Work::Run(p) => p,
        _ => panic!("expected a scoped candidate"),
    };
    let stale = db.compute_transition(&bundle, &pending).unwrap();
    let old = db.snapshot().unwrap();
    assert_eq!(old.identity.active(), 0);
    assert_eq!(old.identity.pending.as_ref(), Some(pending.as_ref()));
    let study = db.checkpoint().unwrap();
    assert!(
        study.identity.pending.is_none()
            && study.identity.sources.is_empty()
            && !study.identity.controlled
    );
    assert_eq!(
        db.snapshot().unwrap().identity.pending.as_ref(),
        Some(pending.as_ref())
    );
    drop(db);
    let mut db = Ledger::open(dir.path().join("life")).unwrap();
    let Maintenance::Committed {
        revision,
        cap_ppm: 500,
    } = db
        .maintain_identity(&bundle, 0, &Timestamp(now + 3))
        .unwrap()
    else {
        panic!("expected a transition")
    };
    let mixed = payload(&db);
    assert!(matches!(
        db.publish_transition(&pending, stale.0, stale.1, &Timestamp(now + 3)),
        Err(StoreError::Stale)
    ));
    assert_eq!(payload(&db), mixed);
    let committed = db.snapshot().unwrap();
    let applied = committed.identity.history[0].applied.as_ref().unwrap();
    assert_eq!(applied.proposal.assessment.support, ["a", "b", "c"]);
    assert!(f64::from_bits(applied.delta_bits) > 0.);
    assert_eq!(committed.identity.active(), 1);
    let approved = signals(&db);
    assert_eq!(approved.status, "controlled");
    assert_eq!(approved.mask, [true; 6]);
    assert_eq!(approved.last_reflection, Some(revision));
    assert_eq!(approved.widths, [384, 128, 320, 192, 384, 16]);
    eprintln!(
        "synthetic self-reflection: {:.9} L2, {} ppm, {}",
        f64::from_bits(applied.delta_bits),
        500,
        approved.schema
    );
    assert!(db.maintain_identity(&bundle, 0, &Timestamp(now)).is_err());
    assert_eq!(
        db.maintain_identity(&bundle, 0, &Timestamp(now + 4))
            .unwrap(),
        Maintenance::Skipped {
            reason: Reason::NoNewSupport
        }
    );
    assert_eq!(db.snapshot().unwrap().identity.decisions.len(), 1);
    control(&mut db, Action::Mode { controlled: false }, now + 5);
    assert_eq!(signals(&db).status, "frozen");
    assert!(signals(&db).mask[3]);
    let mut private = message("direct", "The observatory closes at sunset.", None);
    private.scope.audience = Audience::Direct;
    turn(&mut db, &bundle, private, now + 6);
    let original = payload(&db);
    assert_eq!(signals(&db).mask, [true; 6]);
    assert_eq!(db.snapshot().unwrap().identity.history.len(), 1);
    assert!(db.warm_personality(&bundle, &room(), 1).unwrap());
    assert_eq!(payload(&db), original);
    // Make the service inactive before transfer. Resuming the local
    // trajectory and reauthorizing the former model are separate decisions.
    db.select_room_model(&room(), 1, None, "owner", &Timestamp(now + 6))
        .unwrap();
    let transfer = db.export_life_archive_with_personality().unwrap();
    let registry = [(pin().name, pin())].into_iter().collect();
    db.rollback_room_model(&room(), 2, Some(1), &registry, "owner", &Timestamp(now + 7))
        .unwrap();
    assert_eq!(transfer.version(), 3);
    assert_eq!(transfer.info().unwrap().counts["identity_updates"], 1);
    assert_eq!(
        db.export_life_archive().unwrap().info().unwrap().counts["identity_updates"],
        0
    );
    let mut forged = serde_json::to_value(&transfer).unwrap();
    forged["snapshot"]["identity"]["history"][0]["charge"]["cap_ppm"] = 501.into();
    assert!(
        serde_json::from_value::<life_archive::NativeArchive>(forged)
            .unwrap()
            .info()
            .is_err()
    );
    let fresh = dir.path().join("restored");
    Ledger::restore_life_archive(&fresh, &transfer).unwrap();
    let mut restored = Ledger::open(fresh).unwrap();
    assert_eq!(signals(&restored).status, "unavailable");
    assert!(!restored.snapshot().unwrap().grants()[0].can_send);
    restored
        .grant_chat_scope(
            Grant {
                scope: room(),
                can_send: true,
            },
            &Timestamp(now + 7),
        )
        .unwrap();
    restored
        .grant_chat_scope(
            Grant {
                scope: Scope {
                    audience: Audience::Direct,
                    ..room()
                },
                can_send: true,
            },
            &Timestamp(now + 7),
        )
        .unwrap();
    assert_eq!(restored.snapshot().unwrap().identity.active(), 1);
    let ver = restored.snapshot().unwrap().subject.model_version(&room());
    restored
        .rollback_room_model(
            &room(),
            ver,
            Some(1),
            &registry,
            "owner",
            &Timestamp(now + 7),
        )
        .unwrap();
    enable(&mut restored, binding, now + 8);
    assert!(restored.warm_personality(&bundle, &room(), 1).unwrap());
    assert_eq!(payload(&restored), original);
    assert_eq!(signals(&restored).status, "frozen");
    assert!(restored.snapshot().unwrap().identity.sources.is_empty());
    let inflight = restored
        .snapshot()
        .unwrap()
        .outbound(
            &Scope {
                audience: Audience::Direct,
                ..room()
            },
            std::iter::empty(),
        )
        .unwrap();
    control(&mut restored, Action::Revoke { revision }, now + 9);
    assert!(!inflight.current(&restored.snapshot().unwrap()));
    assert_eq!(signals(&restored).status, "rebuilding");
    assert!(restored.warm_personality(&bundle, &room(), 1).unwrap());
    assert!(!signals(&restored).mask[3]);
    let clean = payload(&restored);
    assert_ne!(original, clean);
    control(
        &mut db,
        Action::Source {
            scope: room(),
            enabled: false,
        },
        now + 10,
    );
    assert!(db.warm_personality(&bundle, &room(), 1).unwrap());
    assert_eq!(payload(&db), clean);
    let state = db.snapshot().unwrap();
    assert_eq!(state.identity.charges().count(), 1);
    assert_eq!(state.identity.active(), 0);
    // Erasure on a separate restored life cancels the effect automatically.
    let erased = dir.path().join("erased");
    Ledger::restore_life_archive(&erased, &transfer).unwrap();
    let mut db = Ledger::open(erased).unwrap();
    db.grant_chat_scope(
        Grant {
            scope: room(),
            can_send: true,
        },
        &Timestamp(now + 7),
    )
    .unwrap();
    db.rollback_room_model(
        &room(),
        ver,
        Some(1),
        &registry,
        "owner",
        &Timestamp(now + 7),
    )
    .unwrap();
    enable(&mut db, binding, now + 8);
    db.erase_evidence(
        state.birth().life_id,
        &room(),
        "feedback",
        &Timestamp(now + 9),
    )
    .unwrap();
    assert_eq!(db.snapshot().unwrap().identity.active(), 0);
    assert!(db.warm_personality(&bundle, &room(), 1).unwrap());
    assert!(!signals(&db).mask[3]);
    assert_eq!(db.snapshot().unwrap().identity.charges().count(), 1);
    db.export_life_archive_with_personality().unwrap();
}

#[test]
#[ignore = "requires local AIONEMA_ETHOS_BUNDLE, AIONEMA_ETHOS_E5 and AIONEMA_TEST_RANKER4M"]
fn full_state_reaches_local_set_selection_and_disabling_it_fences_an_unsent_reply() {
    use crate::ethos::memory_ranking::{Verified, read_package};
    use crate::store::recall::rank_policy::{Saved, Setting};
    use std::sync::Arc;
    let bundle = Arc::new(
        Bundle::open(
            Path::new(&std::env::var_os("AIONEMA_ETHOS_BUNDLE").unwrap()),
            Path::new(&std::env::var_os("AIONEMA_ETHOS_E5").unwrap()),
        )
        .unwrap(),
    );
    let bytes = read_package(Path::new(
        &std::env::var_os("AIONEMA_TEST_RANKER4M").unwrap(),
    ))
    .unwrap();
    let hash = archive::sha(&bytes);
    let model = Arc::new(Verified::from_zip(&bytes, &hash, &bundle).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    enable(&mut db, &bundle.descriptor.binding_sha256, 4);
    control(&mut db, Action::Mode { controlled: true }, 5);
    control(
        &mut db,
        Action::Source {
            scope: room(),
            enabled: true,
        },
        6,
    );
    let goal = Meaning {
        goal: Some("观测木星".into()),
        ..independent()
    };
    for (id, text, link, at, meaning) in [
        (
            "garden",
            "花园里的望远镜换了镜片。目标：观测木星",
            None,
            10,
            goal.clone(),
        ),
        (
            "follow",
            "多谢，这条线索很有用",
            Some("garden"),
            11,
            follow_up(),
        ),
        (
            "field",
            "北边观测站的天文望远镜换了蓝色镜片。目标：观测木星",
            None,
            12,
            goal.clone(),
        ),
        (
            "trip",
            "天文望远镜搬到北边观测站了。目标：观测木星",
            None,
            DAY + 11,
            goal,
        ),
    ] {
        planned(&mut db, &bundle, message(id, text, link), at, meaning);
    }
    assert!(matches!(
        db.maintain_identity(&bundle, 0, &Timestamp(DAY + 12))
            .unwrap(),
        Maintenance::Committed { .. }
    ));
    let state = db.snapshot().unwrap();
    let life = state.birth().life_id;
    let policy = Saved {
        mode: Setting::Apply,
        version: 1,
        personality_version: state.personality(&room()).unwrap().version,
        model_version: state.global_model_binding().version,
        binding: Some(bundle.descriptor.binding_sha256.clone()),
        package: Some(model.manifest_sha256().into()),
    };
    db.write_rank_policy(life, 0, &policy).unwrap();
    let at = Timestamp(DAY + 13);
    let id = "question";
    db.observe(message(id, "北边观测站的天文望远镜还能用吗？", None), &at)
        .unwrap();
    let (basis, _) = db
        .personality_readout(&bundle, &room(), id, db.head_revision().unwrap())
        .unwrap();
    let checkpoint = payload(&db);
    let order = db
        .memory_ranking(
            bundle.clone(),
            &room(),
            id,
            Some(&basis),
            &policy,
            Some(model),
            || DAY + 13,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        order
            .selector
            .as_ref()
            .unwrap()
            .signals
            .as_ref()
            .unwrap()
            .pattern(),
        63
    );
    // Selection may inspect a tentative projection without publishing it.
    assert_eq!(payload(&db), checkpoint);
    db.set_memory_ranking(Some(order));
    db.decide_with_binding(
        id,
        Some(policy.model_version),
        &at,
        &mut SyntheticPlanner(basis, independent()),
    )
    .unwrap();
    db.set_memory_ranking(None);
    assert_ne!(payload(&db), checkpoint);
    let reviewed = payload(&db);
    let version = state.personality(&room()).unwrap().version;
    assert!(db.warm_personality(&bundle, &room(), version).unwrap());
    assert_eq!(payload(&db), reviewed);
    let view = recall::report(&db.connection, &db.snapshot().unwrap(), &room(), id).unwrap();
    let result = &view[0]["set_ranker"];
    assert_eq!(result["pattern"], 63, "{result}");
    assert!(
        result["steps"].as_u64().unwrap() > 0 && result["fallback"].is_null(),
        "{result}"
    );
    assert_eq!(db.snapshot().unwrap().identity.active(), 1);
    // The policy is local. No new life revision is necessary to invalidate a
    // pending selection or prevent a later model from seeing its reports.
    db.write_rank_policy(
        life,
        1,
        &Saved {
            version: 2,
            ..Default::default()
        },
    )
    .unwrap();
    let view = recall::report(&db.connection, &db.snapshot().unwrap(), &room(), id).unwrap();
    assert_eq!(view, serde_json::json!([]));
    let lease = db.acquire(DAY + 99, &at).unwrap();
    assert_eq!(
        db.dispatch(id, &lease, &at, &mut Adapter).unwrap(),
        Some(DeliveryStatus::Suppressed)
    );
}
