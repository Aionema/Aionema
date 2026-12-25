use super::*;
use aionema_runtime::store::archive::{ReviewAction, ReviewChange};

const FIXTURE: &[u8] =
    include_bytes!("../../../../../aionema-migration/tests/fixtures/instance-v149.zip");
const OWNER: &str = "synthetic-owner-for-first-run-only";

fn login(settings: &mut config::Settings, token: &str) -> (EditorIdentity, config::Operator) {
    let (session, op) = settings
        .set_initial_password("", token, "Trial-Cosmos-42")
        .unwrap();
    let who = EditorIdentity {
        operator: op.name.clone(),
        login: format!("{:x}", Sha256::digest(session.as_bytes())),
        expected_branch: None,
    };
    (who, op)
}

fn setup() -> (tempfile::TempDir, App, EditorIdentity, config::Operator) {
    let temp = tempfile::tempdir().unwrap();
    let mut settings = config::Settings::open(&config::Settings::path(temp.path())).unwrap();
    settings.bootstrap(Some(OWNER)).unwrap();
    let (who, op) = login(&mut settings, OWNER);
    let app = App::new(temp.path().to_path_buf(), None).unwrap();
    (temp, app, who, op)
}

async fn inspect_fixture(
    app: &App,
    who: &EditorIdentity,
    op: &config::Operator,
    slot: &Slot,
) -> Result<Value, HostError> {
    inspect(
        State(app.clone()),
        Extension(who.clone()),
        Extension(op.clone()),
        Extension(slot.clone()),
        Request::new(Body::from(FIXTURE)),
    )
    .await
    .map(|response| response.0)
}

async fn confirm(
    app: &App,
    who: &EditorIdentity,
    op: &config::Operator,
    slot: &Slot,
    ticket: &str,
    name: &str,
    yes: bool,
) -> Result<StatusCode, HostError> {
    create(
        State(app.clone()),
        Extension(who.clone()),
        Extension(op.clone()),
        Extension(slot.clone()),
        Extension(progress::Tracker::default()),
        Json(Confirm {
            ticket: ticket.into(),
            name: name.into(),
            confirm: yes,
        }),
    )
    .await
}

#[tokio::test]
async fn birth_backup_review_is_private_and_never_activates_external_accounts() {
    let (temp, app, who, op) = setup();
    let slot = Slot::default();
    let mut settings = app.settings().unwrap();
    let admin_token = settings.add_admin("other").unwrap();
    let (admin, admin_op) = login(&mut settings, &admin_token);
    assert!(matches!(
        inspect_fixture(&app, &admin, &admin_op, &slot).await,
        Err(HostError::Forbidden)
    ));
    let result = inspect_fixture(&app, &who, &op, &slot).await.unwrap();
    let ticket = result["ticket"].as_str().unwrap();
    assert_eq!(result["groups"], 1);
    assert_eq!(result["direct"], 1);
    assert_eq!(result["rooms"], 2);
    assert_eq!(result["persona"], true);
    assert_eq!(result["pending_review"], 3);
    assert_eq!(result["maibot_version"], "1.4.9");
    for token in [
        "quiet-orbit",
        "amber-meridian",
        "skip-this-synthetic-credential",
        "ignored.py",
        "unknown-secret-should-not-be-read",
    ] {
        assert!(!result.to_string().contains(token));
    }
    let (session, _) = settings.login("deployer", "Trial-Cosmos-42").unwrap();
    let other = EditorIdentity {
        operator: op.name.clone(),
        login: format!("{:x}", Sha256::digest(session.as_bytes())),
        expected_branch: None,
    };
    for (actor, value, name, approved) in [
        (&other, ticket, "Sky", true),
        (&who, "forged", "Sky", true),
        (&who, ticket, "   ", true),
        (&who, ticket, "Sky", false),
    ] {
        assert!(
            confirm(&app, actor, &op, &slot, value, name, approved)
                .await
                .is_err()
        );
        assert!(app.setup_required());
        assert!(!life_path(temp.path()).exists());
    }
    assert_eq!(
        confirm(&app, &who, &op, &slot, ticket, "  Sky  ", true)
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert!(!app.setup_required());
    let mut db = app.ledger().unwrap();
    let snap = db.snapshot().unwrap();
    assert_eq!(snap.birth().profile.name, "Sky");
    assert_eq!(snap.lifecycle(), Lifecycle::Active);
    let grants = snap.grants();
    assert_eq!(grants.len(), 4);
    assert!(
        grants
            .iter()
            .any(|g| g.scope.conversation == "MaiBot · Media"
                && snap.catalog(&g.scope).iter().any(|i| i.media.is_some()))
    );
    assert_eq!(grants[0].scope, default_scope());
    assert!(
        grants
            .iter()
            .all(|g| g.scope.platform == "console" && g.scope.account == "local")
    );
    assert!(snap.catalog(&default_scope()).is_empty());
    let group = &grants
        .iter()
        .skip(1)
        .find(|g| g.scope.audience == Audience::Group)
        .unwrap()
        .scope;
    let direct = &grants
        .iter()
        .find(|g| g.scope.audience == Audience::Direct)
        .unwrap()
        .scope;
    assert!(
        snap.catalog(group)
            .iter()
            .any(|e| e.detail.contains("amber-meridian"))
    );
    assert!(
        !snap
            .catalog(direct)
            .iter()
            .any(|e| e.detail.contains("amber-meridian"))
    );
    assert!(
        !snap
            .catalog(group)
            .iter()
            .any(|e| e.detail.contains("quiet-orbit"))
    );
    let pending = db
        .archive_reviews(group)
        .unwrap()
        .into_iter()
        .find(|review| review.source_key == "instance/mai_messages/2")
        .unwrap();
    db.review_archive_entry(
        &who,
        group,
        &pending.event,
        ReviewChange {
            action: ReviewAction::Verify,
            version: pending.version,
            reason: "verified synthetic receipt",
        },
        &WallClock,
    )
    .unwrap();
    assert!(
        db.snapshot()
            .unwrap()
            .catalog(group)
            .iter()
            .any(|e| e.detail.contains("quiet-orbit"))
    );
    assert!(
        !db.snapshot()
            .unwrap()
            .catalog(direct)
            .iter()
            .any(|e| e.detail.contains("quiet-orbit"))
    );
    let exported = serde_json::to_string(&db.export_life_archive().unwrap()).unwrap();
    for token in [
        "skip-this-synthetic-credential",
        "do not run fixture plugins",
        "unknown-secret-should-not-be-read",
        ticket,
    ] {
        assert!(!exported.contains(token));
    }
    assert!(matches!(
        confirm(&app, &who, &op, &slot, ticket, "overwrite", true).await,
        Err(HostError::AlreadyCreated)
    ));
    drop(db);
    let reopened = App::new(temp.path().to_path_buf(), None).unwrap();
    assert_eq!(
        reopened
            .ledger()
            .unwrap()
            .snapshot()
            .unwrap()
            .birth()
            .life_id,
        snap.birth().life_id
    );
}

#[tokio::test]
async fn birth_backup_cancel_expiry_and_blank_creation_preserve_the_first_winner() {
    let (temp, app, who, op) = setup();
    let slot = Slot::default();
    let result = inspect_fixture(&app, &who, &op, &slot).await.unwrap();
    let ticket = result["ticket"].as_str().unwrap();
    cancel(
        State(app.clone()),
        Extension(who.clone()),
        Extension(op.clone()),
        Extension(slot.clone()),
        Json(Cancel {
            ticket: ticket.into(),
        }),
    )
    .await
    .unwrap();
    assert!(
        confirm(&app, &who, &op, &slot, ticket, "expired", true)
            .await
            .is_err()
    );
    let result = inspect_fixture(&app, &who, &op, &slot).await.unwrap();
    let ticket = result["ticket"].as_str().unwrap();
    slot.lock().unwrap().as_mut().unwrap().expires_at = 0;
    assert!(
        confirm(&app, &who, &op, &slot, ticket, "expired", true)
            .await
            .is_err()
    );
    assert!(!life_path(temp.path()).exists());
    let result = inspect_fixture(&app, &who, &op, &slot).await.unwrap();
    let ticket = result["ticket"].as_str().unwrap();
    create_life(
        State(app.clone()),
        Extension(who.clone()),
        Json(FirstLife {
            persona: None,
            name: "Blank".into(),
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        confirm(&app, &who, &op, &slot, ticket, "other", true).await,
        Err(HostError::AlreadyCreated)
    ));
    assert_eq!(
        app.ledger()
            .unwrap()
            .snapshot()
            .unwrap()
            .birth()
            .profile
            .name,
        "Blank"
    );
}

#[tokio::test]
async fn birth_backup_upload_rejects_bad_sizes_and_never_relies_on_content_length() {
    let stream = futures_util::stream::iter(FIXTURE.chunks(37).map(Ok::<_, std::io::Error>));
    let input = spool(Request::new(Body::from_stream(stream)))
        .await
        .unwrap();
    let review = input.inspect(default_scope(), &WallClock).unwrap();
    let summary = review.summary();
    assert_eq!(summary.sha256, format!("{:x}", Sha256::digest(FIXTURE)));
    assert_eq!(summary.message_limit, 0);
    assert_eq!((summary.messages_total, summary.messages_scanned), (5, 5));
    assert!(!summary.truncated);
    assert_eq!(summary.images + summary.stickers, 1);
    for declared in [0, 5u64 * 1024 * 1024 * 1024, FIXTURE.len() as u64 + 1] {
        let mut req = Request::new(Body::from(FIXTURE));
        req.headers_mut()
            .insert(header::CONTENT_LENGTH, declared.into());
        assert!(spool(req).await.is_err());
    }
    let stream = futures_util::stream::iter([
        Ok(&FIXTURE[..8]),
        Err(std::io::Error::other("connection closed")),
    ]);
    assert!(
        spool(Request::new(Body::from_stream(stream)))
            .await
            .is_err()
    );
}
