//! Exercise page persistence separately from FP32 validation in daily::checkpoint.
use super::*;
use crate::{EVENT_VERSION, EventKind, ethos::daily::checkpoint::PAGE_BYTES};
use aionema_life::{Audience, Grant};

fn room() -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        conversation: "garden".into(),
        audience: Audience::Group,
        topic: None,
    }
}

fn staged(dir: &tempfile::TempDir) -> Ledger {
    let path = dir.path().join("life");
    Ledger::create(
        path,
        BirthProfile {
            name: "Synthetic".into(),
            source: "synthetic/cache".into(),
            grants: vec![Grant {
                scope: room(),
                can_send: true,
            }],
        },
        &Timestamp(1),
        Gate::MentionsOnly,
    )
    .unwrap()
}

fn start(dir: &tempfile::TempDir) -> (Ledger, PersonalitySettings, Vec<PersonalityEvent>) {
    let mut db = staged(dir);
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    let mut settings = db.snapshot().unwrap().personality(&room()).unwrap();
    settings.version = 2;
    settings.binding_sha256 = Some("a".repeat(64));
    settings.enabled = true;
    let events = (0..6)
        .map(|i| PersonalityEvent {
            scope: room(),
            id: format!("e{i}"),
            text: format!("plant {i}"),
            at: i + 3,
            reply_to_self: false,
        })
        .collect();
    (db, settings, events)
}

fn fixture(n: usize) -> Checkpoint {
    Checkpoint {
        state: vec![3; STATE_LEN],
        pages: (0..n)
            .map(|i| Page::new(i, &vec![i as u8 + 1; PAGE_BYTES]).unwrap())
            .collect(),
    }
}

fn save(
    db: &Ledger,
    settings: &PersonalitySettings,
    events: &[PersonalityEvent],
    cache: &Checkpoint,
) {
    let tx = db.connection.unchecked_transaction().unwrap();
    save_checkpoint(
        &tx,
        settings,
        &events.last().unwrap().id,
        events.len(),
        cache,
    )
    .unwrap();
    tx.commit().unwrap();
}

fn page_count(db: &Ledger) -> i64 {
    db.connection
        .query_row("SELECT count(*) FROM personality_cache_pages", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn append_updates_only_the_tail_and_missing_or_corrupt_pages_never_return_partial_state() {
    let dir = tempfile::tempdir().unwrap();
    let (db, settings, events) = start(&dir);
    let first = fixture(2);
    save(&db, &settings, &events[..4], &first);
    assert_eq!(
        load_prefix(&db.connection, &settings, &events[..5])
            .unwrap()
            .as_deref(),
        Some(&first)
    );
    assert!(
        load_checkpoint(&db.connection, &settings, &events[..5])
            .unwrap()
            .is_none()
    );
    db.connection
        .execute_batch(
            "CREATE TEMP TRIGGER immutable_prefix BEFORE UPDATE ON personality_cache_pages
        WHEN old.page<2 BEGIN SELECT RAISE(ABORT,'rewrote an old page'); END;",
        )
        .unwrap();
    let full = fixture(3);
    save(&db, &settings, &events, &full);
    assert_eq!(page_count(&db), 3);
    let read = || load_checkpoint(&db.connection, &settings, &events).unwrap();
    assert_eq!(read().as_deref(), Some(&full));
    db.connection
        .execute_batch("DROP TRIGGER immutable_prefix")
        .unwrap();
    for sql in [
        "DELETE FROM personality_cache_pages WHERE page=2",
        "DELETE FROM personality_cache_pages WHERE page=1",
        "UPDATE personality_cache_pages SET digest=zeroblob(32) WHERE page=0",
        "UPDATE personality_cache_pages SET payload=zeroblob(length(payload)) WHERE page=1",
        "UPDATE personality_cache_pages SET page=4 WHERE page=1",
        "UPDATE personality_cache SET generation=generation+1",
    ] {
        db.connection.execute(sql, []).unwrap();
        assert!(read().is_none(), "{sql}");
        save(&db, &settings, &events, &full);
        assert_eq!(read().as_deref(), Some(&full));
    }
    // A failed transaction keeps the old manifest and every page.
    let tx = db.connection.unchecked_transaction().unwrap();
    save_checkpoint(&tx, &settings, "e3", 4, &first).unwrap();
    tx.rollback().unwrap();
    assert_eq!(read().as_deref(), Some(&full));
    save(&db, &settings, &events[..4], &first);
    assert_eq!(page_count(&db), 2);
}

#[test]
fn downgrade_of_authority_erasure_and_native_transfer_retain_no_derived_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, settings, events) = start(&dir);
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: "e0".into(),
            scope: room(),
            speaker: "visitor".into(),
            platform_time: None,
            text: "A sample".into(),
            kind: EventKind::Message {
                interaction: None,
                display: "Synthetic".into(),
                addressed: false,
                deadline: 500,
                media: None,
                reply_to: None,
            },
        },
        &Timestamp(3),
    )
    .unwrap();
    let cold = db.export_life_archive_with_personality().unwrap();
    save(&db, &settings, &events, &fixture(3));
    let warm = db.export_life_archive_with_personality().unwrap();
    assert_eq!(cold, warm);
    let restored = dir.path().join("restored");
    Ledger::restore_life_archive(&restored, &warm).unwrap();
    assert_eq!(page_count(&Ledger::open(&restored).unwrap()), 0);
    db.erase_evidence(settings.life, &room(), "e0", &Timestamp(20))
        .unwrap();
    assert_eq!(page_count(&db), 0);
    save(&db, &settings, &events, &fixture(3));
    db.grant_chat_scope(
        Grant {
            scope: room(),
            can_send: false,
        },
        &Timestamp(21),
    )
    .unwrap();
    assert_eq!(page_count(&db), 0);
}

#[test]
fn read_only_v33_is_unchanged_and_writable_upgrade_retires_unreviewed_inline_state() {
    let dir = tempfile::tempdir().unwrap();
    let (db, settings, events) = start(&dir);
    let path = dir.path().join("life");
    let baseline = db.snapshot().unwrap();
    let old = b"AE5DAY\0\x03synthetic";
    db.connection
        .execute_batch("DROP TABLE personality_cache_pages; PRAGMA user_version=33;")
        .unwrap();
    db.connection
        .execute(
            "INSERT INTO personality_cache VALUES(?1,?2,?3,'e5',6,?4)",
            params![
                settings.life.to_string(),
                settings.version,
                settings.binding_sha256,
                old.as_slice()
            ],
        )
        .unwrap();
    drop(db);
    let read = Ledger::open_read_only(&path).unwrap();
    assert_eq!(
        load_checkpoint(&read.connection, &settings, &events)
            .unwrap()
            .unwrap()
            .state,
        old
    );
    drop(read);
    let db = Ledger::open(&path).unwrap();
    assert_eq!(db.snapshot().unwrap(), baseline);
    assert_eq!(page_count(&db), 0);
    // Schema 36 invalidates pre-Planner projections. The old inline blob
    // remains readable only until the first writable migration.
    assert!(
        load_checkpoint(&db.connection, &settings, &events)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        db.connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    save(&db, &settings, &events, &fixture(3));
    drop(db);
    assert_eq!(page_count(&Ledger::open(&path).unwrap()), 3);
}

#[test]
fn planner_upgrade_removes_previous_pages_and_their_dependent_affect_rows() {
    for version in [34, 35] {
        let dir = tempfile::tempdir().unwrap();
        let (db, settings, events) = start(&dir);
        let baseline = db.snapshot().unwrap();
        save(&db, &settings, &events, &fixture(3));
        if version == 35 {
            db.connection
                .execute(
                    "INSERT INTO lm_rank_affect VALUES(?1, 'e5', 'legacy', zeroblob(32))",
                    [settings.life.to_string()],
                )
                .unwrap();
        }
        db.connection
            .pragma_update(None, "user_version", version)
            .unwrap();
        drop(db);
        let db = Ledger::open(dir.path().join("life")).unwrap();
        assert_eq!(db.snapshot().unwrap(), baseline);
        assert!(
            load_checkpoint(&db.connection, &settings, &events)
                .unwrap()
                .is_none()
        );
        assert_eq!(page_count(&db), 0);
        let affect: i64 = db
            .connection
            .query_row("SELECT count(*) FROM lm_rank_affect", [], |row| row.get(0))
            .unwrap();
        assert_eq!(affect, 0);
    }
}

#[test]
fn an_empty_approved_prefix_can_read_only_a_zero_count_head_and_no_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (db, settings, events) = start(&dir);
    let initial = fixture(0);
    let tx = db.connection.unchecked_transaction().unwrap();
    save_checkpoint(&tx, &settings, "", 0, &initial).unwrap();
    assert!(save_checkpoint(&tx, &settings, "nonempty", 0, &initial).is_err());
    assert!(save_checkpoint(&tx, &settings, "", 0, &fixture(1)).is_err());
    tx.commit().unwrap();
    assert_eq!(page_count(&db), 0);
    assert_eq!(
        load_prefix(&db.connection, &settings, &[])
            .unwrap()
            .as_deref(),
        Some(&initial)
    );
    assert_eq!(
        load_prefix(&db.connection, &settings, &events[..1])
            .unwrap()
            .as_deref(),
        Some(&initial)
    );
    assert!(
        load_checkpoint(&db.connection, &settings, &events[..1])
            .unwrap()
            .is_none()
    );
    save(&db, &settings, &events[..1], &fixture(1));
    assert!(
        load_checkpoint(&db.connection, &settings, &[])
            .unwrap()
            .is_none()
    );
}

#[test]
#[ignore = "requires local AIONEMA_ETHOS_BUNDLE and AIONEMA_ETHOS_E5"]
fn an_authorized_persona_is_ready_before_observation_one_and_survives_restart() {
    use crate::store::{fixture, persona::Profile, personality::PersonalityConsent};
    use aionema_life::ethos::e5::Bundle;
    let bundle = Bundle::open(
        Path::new(&std::env::var_os("AIONEMA_ETHOS_BUNDLE").unwrap()),
        Path::new(&std::env::var_os("AIONEMA_ETHOS_E5").unwrap()),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut db = staged(&dir);
    let mut profile = Profile {
        description: "Synthetic stargazer".into(),
        likes: vec!["astronomy".into()],
        dislikes: vec!["fog".into()],
        group_guidance: "group only".into(),
        direct_guidance: "private only".into(),
        ..Profile::default()
    };
    db.initialize_persona(profile.clone(), "owner", &Timestamp(1))
        .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    fixture::bind(&mut db, &room(), &Timestamp(3));
    let who = editor::EditorIdentity {
        operator: "owner".into(),
        login: "synthetic-session".into(),
        expected_branch: None,
    };
    let before = db.snapshot().unwrap();
    let life = before.birth().life_id;
    let seed = before.subject.persona_seed().unwrap();
    assert!(seed.contains("astronomy") && seed.contains("fog") && !seed.contains("only"));
    assert!(!db.warm_personality(&bundle, &room(), 0).unwrap());
    db.set_personality(
        &who,
        &room(),
        PersonalityConsent {
            life,
            version: 0,
            model_version: before.subject.model_version(&room()),
            login_expires_at: 100,
            continuation: None,
        },
        Some(&bundle.descriptor.binding_sha256),
        &Timestamp(4),
    )
    .unwrap();
    let state = db.snapshot().unwrap();
    let settings = state.personality(&room()).unwrap();
    let warm = |db: &mut Ledger| {
        assert!(
            db.warm_personality(&bundle, &room(), settings.version)
                .unwrap()
        )
    };
    let view = |db: &Ledger| {
        db.personality_view(&who, &room(), &bundle, &Timestamp(10))
            .unwrap()
    };
    let payload = |db: &Ledger| {
        db.connection
            .query_row("SELECT payload FROM personality_cache", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .unwrap()
    };
    assert!(view(&db).readout.is_none());
    warm(&mut db);
    let first = payload(&db);
    assert!(
        !first
            .windows(seed.len())
            .any(|bytes| bytes == seed.as_bytes())
    );
    assert_eq!(page_count(&db), 0);
    warm(&mut db);
    assert_eq!(payload(&db), first);
    assert_eq!(db.snapshot().unwrap(), state);
    let start = view(&db).readout.unwrap();
    assert_eq!(start.observations, 0);
    assert_eq!(start.change, [0.; 8]);
    let signals = db.identity_signals(&bundle, &room()).unwrap();
    assert_eq!(signals.status, "frozen");
    assert_eq!(signals.mask, [true, true, true, false, true, true]);
    profile.description = "Synthetic oceanographer".into();
    db.update_persona(&who, life, 1, profile.clone(), &Timestamp(5))
        .unwrap();
    assert!(view(&db).readout.is_none());
    warm(&mut db);
    let initial = view(&db).readout.unwrap();
    assert_ne!(initial.affect, start.affect);
    drop(db);
    let mut db = Ledger::open(dir.path().join("life")).unwrap();
    assert_eq!(view(&db).readout.unwrap().affect, initial.affect);
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: "first".into(),
            scope: room(),
            speaker: "visitor".into(),
            platform_time: None,
            text: "A sample".into(),
            kind: EventKind::Message {
                interaction: None,
                display: "Synthetic".into(),
                addressed: true,
                deadline: 500,
                media: None,
                reply_to: None,
            },
        },
        &Timestamp(6),
    )
    .unwrap();
    let pending = db.snapshot().unwrap();
    assert_eq!(pending.personality(&room()).unwrap().observations, 0);
    let (basis, one) = db
        .personality_readout(&bundle, &room(), "first", pending.revision())
        .unwrap();
    assert_eq!(one.observations, 1);
    assert_eq!(one.recalled, 0);
    assert_eq!(
        one.change,
        std::array::from_fn(|i| one.affect[i] - initial.affect[i])
    );
    assert_eq!(view(&db).readout.unwrap().affect, initial.affect);
    assert_eq!(page_count(&db), 0);
    db.decide_with_binding(
        "first",
        Some(pending.subject.model_version(&room())),
        &Timestamp(7),
        &mut fixture::Planner(fixture::plan(crate::Choice::Silence), Some(basis)),
    )
    .unwrap();
    assert_eq!(view(&db).observations, 1);
    assert_eq!(view(&db).readout.unwrap().affect, one.affect);
    let committed = payload(&db);
    let origin = db.snapshot().unwrap().subject.persona_seed();
    profile.description = "Later conversation guide".into();
    db.update_persona(&who, life, 2, profile, &Timestamp(8))
        .unwrap();
    assert_eq!(db.snapshot().unwrap().subject.persona_seed(), origin);
    db.connection
        .execute("DELETE FROM personality_cache", [])
        .unwrap();
    assert!(view(&db).readout.is_none());
    warm(&mut db);
    assert_eq!(payload(&db), committed);
    assert_eq!(view(&db).readout.unwrap().affect, one.affect);
    staged_turns::verify(db, &bundle, &dir, settings);
}

mod staged_turns;
