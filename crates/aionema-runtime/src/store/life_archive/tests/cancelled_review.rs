//! Portable review evidence must survive without copying an unsent action.
use super::*;
use crate::{
    meaning::Meaning,
    store::{
        editor::EditorIdentity,
        persona::{Feeling, Profile, Proposal},
    },
};

#[test]
fn unsent_drafts_retain_only_completed_reviews_preferences_and_the_approved_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("source"));
    let scope = room(Audience::Group);
    let life = db.snapshot().unwrap().birth().life_id;
    let who = EditorIdentity {
        operator: "owner".into(),
        login: "synthetic".into(),
        expected_branch: None,
    };
    db.update_persona(
        &who,
        life,
        0,
        Profile {
            description: "Synthetic".into(),
            likes: vec!["maps".into()],
            evolve_preferences: true,
            ..Profile::default()
        },
        &Timestamp(3),
    )
    .unwrap();
    fixture::bind(&mut db, &scope, &Timestamp(4));
    let binding = "a".repeat(64);
    if cfg!(feature = "ethos5m") {
        db.set_personality(
            &who,
            &scope,
            personality::PersonalityConsent {
                life,
                version: 0,
                model_version: 1,
                login_expires_at: 100,
                continuation: None,
            },
            Some(&binding),
            &Timestamp(5),
        )
        .unwrap();
    }
    let day = 86_400_000;
    for (id, at) in [("early", 10), ("later", day + 10)] {
        let mut event = msg(&scope, id, "◇");
        if let EventKind::Message { deadline, .. } = &mut event.kind {
            *deadline = at + 500;
        }
        db.observe(event, &Timestamp(at)).unwrap();
        let mut plan = fixture::plan(Choice::Reply("unreleased synthetic draft".into()));
        plan.meaning = Some(Meaning {
            link: Link::Independent,
            preference: Some(Proposal {
                topic: "maps".into(),
                feeling: Feeling::Like,
                quote: "◇".into(),
            }),
            ..Meaning::default()
        });
        fixture::decide(&mut db, id, &Timestamp(at), plan);
        assert!(db.snapshot().unwrap().queued_reply(id));
    }
    let now = Timestamp(day + 20);
    let mut third = msg(&room(Audience::Direct), "consumer", "△");
    if let EventKind::Message { deadline, .. } = &mut third.kind {
        *deadline = day + 500;
    }
    db.observe(third, &now).unwrap();
    fixture::decide(&mut db, "consumer", &now, fixture::plan(Choice::Silence));
    let original = db.snapshot().unwrap();
    assert_eq!(original.persona().unwrap().current[0].score, 60);
    assert!(
        original
            .trace()
            .iter()
            .any(|r| r.event == "consumer" && r.preference_sources == ["early", "later"])
    );
    let archive = db.export_life_archive_with_personality().unwrap();
    assert_eq!(db.snapshot().unwrap(), original);
    let text = serde_json::to_string(&archive).unwrap();
    assert!(!text.contains("unreleased synthetic draft"));
    let archive: NativeArchive = serde_json::from_str(&text).unwrap();
    archive.info().unwrap();
    for id in ["early", "later"] {
        let call = original
            .trace()
            .iter()
            .find_map(|r| match &r.stage {
                Stage::Decision { model_call, .. } if r.event == id => model_call.as_deref(),
                _ => None,
            })
            .unwrap();
        let cancelled = archive
            .snapshot
            .trace()
            .iter()
            .find(|r| r.event == id && r.stage == Stage::Cancelled)
            .unwrap();
        assert_eq!(cancelled.cancelled_review.as_deref(), Some(call));
        assert!(
            archive
                .snapshot
                .trace()
                .iter()
                .any(|r| r.event == id && r.reviewed && r.preference.is_some())
        );
        assert!(!archive.snapshot.queued_reply(id));
    }
    for tamper in 0..5 {
        let mut broken = archive.clone();
        let rows = &mut broken.snapshot.subject.trace;
        let marker = rows
            .iter_mut()
            .find(|r| r.event == "early" && r.cancelled_review.is_some())
            .unwrap();
        match tamper {
            0 => marker.cancelled_review = None,
            1 => marker.stage = Stage::Dispatching,
            2 => marker.cancelled_review.as_mut().unwrap().provider = "local".into(),
            3 => rows.retain(|r| r.event != "early" || r.stage != Stage::ModelRequested),
            _ => {
                let copy = marker.clone();
                rows.push(copy);
            }
        }
        assert!(broken.info().is_err());
    }
    let destination = dir.path().join("copy");
    Ledger::restore_life_archive(&destination, &archive).unwrap();
    let mut restored = Ledger::open(&destination).unwrap();
    let state = restored.snapshot().unwrap();
    assert_eq!(
        state.persona().unwrap().current,
        original.persona().unwrap().current
    );
    assert!(state.global_model_binding().target.is_none());
    assert!(state.subject.pending.is_empty() && state.subject.outbox.is_empty());
    let pending = state.personality(&scope).unwrap();
    assert!(!pending.enabled);
    assert_eq!(
        pending.continuation.map(|c| c.observations),
        cfg!(feature = "ethos5m").then_some(3)
    );
    let lease = restored.acquire(day + 200, &now).unwrap();
    assert_eq!(
        restored
            .dispatch("early", &lease, &now, &mut Delivery(Receipt::Unknown))
            .unwrap(),
        None
    );
    restored.release(&lease, &now).unwrap();
    restored
        .erase_evidence(life, &scope, "early", &now)
        .unwrap();
    let clean = restored.snapshot().unwrap();
    assert_eq!(clean.persona().unwrap().current[0].score, 40);
    assert!(
        !clean
            .trace()
            .iter()
            .any(|r| r.event == "consumer" && r.metered_review())
    );
    restored
        .export_life_archive_with_personality()
        .unwrap()
        .info()
        .unwrap();
}
