use super::*;
#[cfg(feature = "ethos5m")]
use crate::{EVENT_VERSION, EventKind};
use aionema_life::{Audience, Grant};
use editor::EditorIdentity;
#[cfg(feature = "ethos5m")]
use personality::PersonalityConsent;

fn room() -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "lab".into(),
        audience: Audience::Group,
        conversation: "observatory".into(),
        topic: None,
    }
}
fn owner() -> EditorIdentity {
    EditorIdentity {
        operator: "owner".into(),
        login: "synthetic-session".into(),
        expected_branch: None,
    }
}
fn pin() -> binding::ModelRef {
    binding::ModelRef {
        name: "plan".into(),
        provider: "openai_compatible".into(),
        model: "fixture".into(),
        generation: "one".into(),
    }
}
fn start(dir: &tempfile::TempDir) -> Ledger {
    let mut db = Ledger::create(
        dir.path().join("life"),
        BirthProfile {
            name: "Vega".into(),
            source: "synthetic/identity".into(),
            grants: vec![
                Grant {
                    scope: room(),
                    can_send: true,
                },
                Grant {
                    scope: Scope {
                        audience: Audience::Direct,
                        ..room()
                    },
                    can_send: true,
                },
            ],
        },
        &Timestamp(1),
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    db.select_room_model(&room(), 0, Some(pin()), "owner", &Timestamp(3))
        .unwrap();
    db
}

#[cfg(feature = "ethos5m")]
fn control(db: &mut Ledger, action: Action, at: i64) {
    let token = db.snapshot().unwrap().identity_token().unwrap();
    db.set_identity(&owner(), &token, action, &Timestamp(at))
        .unwrap();
}

#[test]
fn birth_is_frozen_and_ordinary_privileges_are_insufficient() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let s = db.snapshot().unwrap();
    assert!(s.identity.empty());
    let tok = s.identity_token().unwrap();
    assert!(
        db.set_identity(
            &owner(),
            &tok,
            Action::Mode { controlled: true },
            &Timestamp(5)
        )
        .is_err()
    );
    assert!(
        db.set_identity(
            &owner(),
            &tok,
            Action::Source {
                scope: room(),
                enabled: true
            },
            &Timestamp(6)
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<Action>(r#"{"action":"mode","controlled":true,"cap":0.1}"#).is_err()
    );
    assert!(serde_json::from_str::<Action>(r#"{"action":"commit","target":[0,1]}"#).is_err());
    assert_eq!(db.snapshot().unwrap(), s);
}

#[cfg(feature = "ethos5m")]
fn enable(db: &mut Ledger, binding: &str, at: i64) {
    let s = db.snapshot().unwrap();
    let pending =
        s.personality(&room())
            .unwrap()
            .continuation
            .map(|c| personality::ContinuationChoice {
                mode: personality::ContinuationMode::Resume,
                observations: c.observations,
                binding_sha256: c.binding_sha256,
                checksum: c.checksum,
            });
    let consent = PersonalityConsent {
        life: s.birth().life_id,
        version: s.subject.personality_version(&room()),
        model_version: s.subject.model_version(&room()),
        login_expires_at: i64::MAX,
        continuation: pending.as_ref(),
    };
    db.set_personality(&owner(), &room(), consent, Some(binding), &Timestamp(at))
        .unwrap();
}

#[cfg(feature = "ethos5m")]
#[test]
fn a_new_grant_never_uses_an_old_or_frozen_observation() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    enable(&mut db, &"a".repeat(64), 4);
    let old = db.snapshot().unwrap().identity_token().unwrap();
    control(&mut db, Action::Mode { controlled: true }, 5);
    assert!(matches!(
        db.set_identity(
            &owner(),
            &old,
            Action::Source {
                scope: room(),
                enabled: true
            },
            &Timestamp(5)
        ),
        Err(StoreError::Stale)
    ));
    control(
        &mut db,
        Action::Source {
            scope: room(),
            enabled: true,
        },
        6,
    );
    control(&mut db, Action::Mode { controlled: false }, 7);
    control(&mut db, Action::Mode { controlled: true }, 10);
    let s = db.snapshot().unwrap();
    assert_eq!(s.identity.sources.len(), 1);
    let permit = &s.identity.sources[0];
    let layout: i64 = db
        .connection
        .query_row(
            "SELECT json_extract(snapshot,'$.layout') FROM life",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(layout, 33);
    assert_eq!(
        db.connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    let e = message("x", "Synthetic observation", None);
    let mut direct = e.clone();
    direct.scope.audience = Audience::Direct;
    assert!(
        cohort(
            [(&e, 6), (&e, 9), (&e, 10), (&direct, 11)].into_iter(),
            permit,
            12
        )
        .is_empty()
    );
    assert_eq!(cohort([(&e, 11)].into_iter(), permit, 12).len(), 1);
}

#[cfg(feature = "ethos5m")]
fn message(id: &str, text: &str, link: Option<&str>) -> Event {
    Event {
        version: EVENT_VERSION,
        id: id.into(),
        scope: room(),
        speaker: "observer".into(),
        text: text.into(),
        platform_time: None,
        kind: EventKind::Message {
            interaction: None,
            reply_to: link.map(|id| crate::ReplyRef {
                event: Some(id.to_owned()),
                platform_message: format!("msg-{id}"),
                to_subject: true,
            }),
            display: "Observer".into(),
            deadline: i64::MAX,
            addressed: true,
            media: None,
        },
    }
}

#[cfg(feature = "ethos5m")]
mod online;
