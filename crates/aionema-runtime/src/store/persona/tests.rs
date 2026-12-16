//! Synthetic, metered observations, never a provider or a platform account.
use super::*;
use crate::{Choice, EVENT_VERSION, EventKind, meaning::Meaning, store::fixture};
use aionema_life::{Audience, Grant, Scope};
use aionema_memory::knowledge::{Candidate, Kind};

fn channel(private: bool) -> Scope {
    Scope {
        audience: if private {
            Audience::Direct
        } else {
            Audience::Group
        },
        platform: "console".into(),
        account: "operator-51".into(),
        conversation: if private { "guest-12" } else { "room-34" }.into(),
        topic: None,
    }
}
fn actor() -> editor::EditorIdentity {
    editor::EditorIdentity {
        operator: "owner".into(),
        login: "session".into(),
        expected_branch: None,
    }
}
fn start(path: &std::path::Path) -> Ledger {
    let grants = [true, false]
        .into_iter()
        .map(|private| Grant {
            scope: channel(private),
            can_send: true,
        })
        .collect();
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "synthetic/persona".into(),
            grants,
        },
        &Timestamp(0),
        Gate::MentionsOnly,
    )
    .unwrap();
    db.initialize_persona(
        Profile {
            description: "Quiet afternoons".into(),
            style: "Curious".into(),
            group_guidance: "group-text".into(),
            direct_guidance: "private-text".into(),
            likes: vec!["opera".into()],
            dislikes: vec!["crowds".into()],
            evolve_preferences: true,
            ..Default::default()
        },
        "owner",
        &Timestamp(1),
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    fixture::bind(&mut db, &channel(false), &Timestamp(2));
    db
}
fn incoming(db: &mut Ledger, id: &str, private: bool, at: i64, text: &str) {
    db.observe(
        Event {
            id: id.into(),
            scope: channel(private),
            speaker: "guest-12".into(),
            version: EVENT_VERSION,
            platform_time: Some(i64::MAX),
            text: text.into(),
            kind: EventKind::Message {
                interaction: None,
                display: "Synthetic visitor".into(),
                reply_to: None,
                media: None,
                deadline: at + 60000,
                addressed: false,
            },
        },
        &Timestamp(at),
    )
    .unwrap();
}

fn experience(
    db: &mut Ledger,
    id: &str,
    private: bool,
    day: i64,
    topic: &str,
    link: Link,
    privacy: Privacy,
) {
    let at = day * DAY + 5;
    let quote = format!("The performance of {topic} was very long");
    incoming(db, id, private, at, &quote);
    let mut decision = fixture::plan(Choice::Silence);
    decision.meaning = Some(Meaning {
        link,
        privacy,
        source: Some(Kind::Observation),
        preference: Some(Proposal {
            topic: topic.into(),
            feeling: Feeling::Dislike,
            quote: quote.clone(),
        }),
        ..Default::default()
    });
    decision.knowledge = Some(Candidate {
        topic: topic.into(),
        content: "very long".into(),
        quote,
    });
    fixture::decide(db, id, &Timestamp(at), decision);
}

fn view(db: &Ledger) -> View {
    db.snapshot().unwrap().persona().unwrap()
}

#[test]
fn a_personal_inclination_is_shared_but_its_quotes_are_not_and_it_can_be_reversed() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life"));
    let seed = db.snapshot().unwrap().subject.persona_seed().unwrap();
    assert!(seed.contains("opera") && seed.contains("crowds"));
    assert!(!seed.contains("private-text") && !seed.contains("group-text"));
    for (id, day, link) in [
        ("induced", 1, Link::Induced),
        ("same", 2, Link::Independent),
        ("again", 2, Link::Independent),
    ] {
        experience(&mut db, id, true, day, "opera", link, Privacy::Scoped);
    }
    assert_eq!(
        (view(&db).current[0].score, view(&db).current[0].experiences),
        (40, 1)
    );
    experience(
        &mut db,
        "hidden",
        true,
        3,
        "opera",
        Link::Independent,
        Privacy::Hold,
    );
    assert_eq!(view(&db).current[0].score, 40);
    experience(
        &mut db,
        "next",
        true,
        4,
        "opera",
        Link::Independent,
        Privacy::Scoped,
    );
    let after = view(&db);
    assert_eq!(
        (
            after.current[0].initial,
            after.current[0].score,
            after.current[0].experiences
        ),
        (40, 20, 2)
    );
    assert_eq!(after.current[1].score, -40);
    assert_eq!(
        db.snapshot().unwrap().subject.persona_seed().as_deref(),
        Some(seed.as_str())
    );
    let at = Timestamp(DAY * 5);
    incoming(&mut db, "out", false, at.0, "How was your day?");
    let ctx = db.snapshot().unwrap().subject.context("out", at.0);
    let body = serde_json::to_string(&ctx).unwrap();
    for hidden in [
        "very long",
        "private-text",
        "guest-12/private",
        "preference_sources",
    ] {
        assert!(!body.contains(hidden));
    }
    assert!(body.contains("group-text"));
    let persona = ctx.persona.unwrap();
    assert_eq!(persona.preferences[0].score, 20);
    assert_eq!(persona.preference_sources, ["same", "next"]);
    fixture::decide(
        &mut db,
        "out",
        &at,
        fixture::plan(Choice::Reply("A thought".into())),
    );
    let copy = db.snapshot().unwrap().subject.outbox["out"].clone();
    incoming(&mut db, "hold", true, at.0, "/knowledge hold next");
    let state = db.snapshot().unwrap();
    assert_eq!(view(&db).current[0].score, 40);
    assert!(state.subject.block_delivery(&copy, at.0).is_some());
    db.erase_evidence(after.life, &channel(true), "next", &at)
        .unwrap();
    let after = db.snapshot().unwrap();
    assert!(
        !after
            .trace()
            .iter()
            .any(|r| r.event == "out" && matches!(r.stage, Stage::Decision { .. }))
    );
    db.export_life_archive().unwrap().info().unwrap();
}

#[test]
fn later_experiences_can_introduce_a_new_public_topic_only_with_complete_proof() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life"));
    for day in 1..=2 {
        experience(
            &mut db,
            &format!("scoped-{day}"),
            true,
            day,
            "harbour",
            Link::Independent,
            Privacy::Scoped,
        );
        experience(
            &mut db,
            &format!("public-{day}"),
            false,
            day,
            "aqua",
            Link::Independent,
            Privacy::General,
        );
    }
    assert!(view(&db).current.iter().all(|p| p.label != "harbour"));
    assert_eq!(
        view(&db).current[2],
        Preference {
            label: "aqua".into(),
            initial: 0,
            score: -20,
            experiences: 2
        }
    );
    db.sharing_mode(
        &channel(false),
        crate::social::Mode::StrictConsent,
        &Timestamp(3 * DAY),
    )
    .unwrap();
    assert_eq!(view(&db).current.len(), 2);
}

#[test]
fn pausing_new_appraisals_preserves_old_scores_and_manual_edits_are_versioned() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = start(&path);
    for day in 1..=2 {
        experience(
            &mut db,
            &format!("approval-{day}"),
            false,
            day,
            "opera",
            Link::Independent,
            Privacy::Scoped,
        );
    }
    let old = view(&db);
    let mut profile = old.profile;
    profile.evolve_preferences = false;
    db.update_persona(
        &actor(),
        old.life,
        old.version,
        profile.clone(),
        &Timestamp(3 * DAY),
    )
    .unwrap();
    assert!(matches!(
        db.update_persona(
            &actor(),
            old.life,
            old.version,
            profile.clone(),
            &Timestamp(3 * DAY)
        ),
        Err(StoreError::Stale)
    ));
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    experience(
        &mut db,
        "paused",
        false,
        4,
        "opera",
        Link::Independent,
        Privacy::Scoped,
    );
    assert_eq!(
        (view(&db).current[0].score, view(&db).current[0].experiences),
        (20, 2)
    );
    profile.dislikes.push(profile.likes.pop().unwrap());
    db.update_persona(
        &actor(),
        old.life,
        old.version + 1,
        profile,
        &Timestamp(5 * DAY),
    )
    .unwrap();
    let edited = view(&db);
    assert_eq!(
        (edited.current[1].score, edited.current[1].experiences),
        (-40, 0)
    );
    let target = dir.path().join("new-life");
    Ledger::restore_life_archive(&target, &db.export_life_archive().unwrap()).unwrap();
    let restored = Ledger::open(&target).unwrap();
    assert_eq!(view(&restored).profile, edited.profile);
    assert_eq!(view(&restored).current, edited.current);
}
