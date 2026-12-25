//! Local temporary ledger, accounts and synthetic bytes. No external models.
use super::*;

pub(super) fn life() -> LifeId {
    serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap()
}

fn ready() -> Capabilities {
    Capabilities {
        version: 7,
        model_version: 5,
        binding: Some("local-fixture".into()),
        availability: "ready",
        package: Package {
            status: "ready",
            manual: false,
            manifest: Some("a".repeat(64)),
            archive: Some("b".repeat(64)),
            revision: Some("synthetic-v4".into()),
        },
    }
}
fn update(version: i64, mode: Setting) -> Update {
    Update {
        life: life(),
        version,
        personality_version: 7,
        model_version: 5,
        mode,
        confirm: true,
        download: false,
        package_token: Some("b".repeat(64)),
    }
}

pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    pub app: App,
    pub owner: EditorIdentity,
    pub admin: EditorIdentity,
    pub session: String,
    pub life: LifeId,
}

pub(super) fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = config::Settings::open(&config::Settings::path(dir.path())).unwrap();
    let owner_token = settings.bootstrap(None).unwrap().unwrap();
    let admin_token = settings.add_admin("reader").unwrap();
    settings
        .with_plugin_host(|c| create_initial_life(dir.path(), "Fixture", c))
        .unwrap();
    let mut login = |token: &str| {
        let (session, operator) = settings
            .set_initial_password("", token, "Trial-Cosmos-42")
            .unwrap();
        let who = EditorIdentity {
            operator: operator.name,
            login: format!("{:x}", Sha256::digest(session.as_bytes())),
            expected_branch: None,
        };
        (who, session)
    };
    let (owner, session) = login(&owner_token);
    let (admin, _) = login(&admin_token);
    let app = App::new(dir.path().to_owned(), None).unwrap();
    let life = app.ledger().unwrap().snapshot().unwrap().birth().life_id;
    Fixture {
        _dir: dir,
        app,
        owner,
        admin,
        session,
        life,
    }
}

#[tokio::test]
async fn authenticated_read_only_admin_and_owner_compare_and_swap() {
    let fixture = fixture();
    let get = |who: EditorIdentity| get_settings(State(fixture.app.clone()), Extension(who));
    let admin = get(fixture.admin.clone()).await.unwrap().0;
    assert_eq!(admin["can_change"], false);
    assert_eq!(admin["can_upload"], false);
    assert_eq!(admin["effective"], "disabled");
    let owner = get(fixture.owner.clone()).await.unwrap().0;
    assert_eq!(owner["can_change"], true);
    let save = |who: EditorIdentity| {
        set_settings(
            State(fixture.app.clone()),
            Extension(who),
            Json(Update {
                life: fixture.life,
                version: 0,
                personality_version: owner["personality_version"].as_i64().unwrap(),
                model_version: owner["model_version"].as_i64().unwrap(),
                mode: Setting::Disabled,
                confirm: true,
                download: false,
                package_token: None,
            }),
        )
    };
    assert!(matches!(
        save(fixture.admin.clone()).await,
        Err(HostError::Forbidden)
    ));
    assert_eq!(save(fixture.owner.clone()).await.unwrap().0["version"], 1);
    assert!(matches!(
        save(fixture.owner.clone()).await,
        Err(HostError::Store(StoreError::Stale))
    ));
    assert_eq!(get(fixture.admin.clone()).await.unwrap().0["version"], 1);
    fixture
        .app
        .settings()
        .unwrap()
        .logout(&fixture.session)
        .unwrap();
    assert!(matches!(
        get(fixture.owner.clone()).await,
        Err(HostError::Unauthorized)
    ));
}

#[test]
fn explicit_consent_binds_life_model_personality_and_package() {
    let mut caps = ready();
    let off = Saved::default();
    let mut request = update(0, Setting::Observe);
    request.confirm = false;
    assert!(caps.change(true, life(), &off, request).is_err());
    let mut wrong = update(0, Setting::Apply);
    wrong.package_token = Some("c".repeat(64));
    assert!(caps.change(true, life(), &off, wrong).is_err());
    assert!(
        caps.change(false, life(), &off, update(0, Setting::Apply))
            .is_err()
    );
    let other = serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9221""#).unwrap();
    assert!(
        caps.change(true, other, &off, update(0, Setting::Apply))
            .is_err()
    );
    let observe = caps
        .change(true, life(), &off, update(0, Setting::Observe))
        .unwrap();
    let apply = caps
        .change(true, life(), &observe, update(1, Setting::Apply))
        .unwrap();
    assert_eq!(caps.view(true, life(), &apply).0["effective"], "apply");
    assert_eq!(apply.package, caps.package.manifest);
    assert_eq!(apply.binding, caps.binding);
    for failure in [
        |c: &mut Capabilities| c.version += 1,
        |c: &mut Capabilities| c.model_version += 1,
        |c: &mut Capabilities| c.binding = None,
        |c: &mut Capabilities| c.package.manifest = Some("replacement".into()),
        |c: &mut Capabilities| c.package.status = "golden",
    ] {
        caps = ready();
        failure(&mut caps);
        assert!(caps.view(true, life(), &apply).0["stale"] == true);
        assert_eq!(caps.view(true, life(), &apply).0["effective"], "disabled");
    }
    let disabled = caps
        .change(true, life(), &apply, update(2, Setting::Disabled))
        .unwrap();
    assert_eq!(disabled.package, None);
    assert_eq!(disabled.binding, None);
}

#[test]
fn structured_personality_allows_set_selection_without_rules() {
    let mut caps = ready();
    caps.availability = "structured";
    assert!(!caps.allows(&Setting::Rules));
    for setting in [Setting::Observe, Setting::Apply] {
        let choice = caps
            .change(true, life(), &Saved::default(), update(0, setting))
            .unwrap();
        assert_eq!(
            caps.view(false, life(), &choice).0["effective"],
            json!(setting)
        );
    }
    for unavailable in [
        "unsupported",
        "planner_missing",
        "binding_mismatch",
        "assets_missing",
    ] {
        caps.availability = unavailable;
        assert!(!caps.allows(&Setting::Observe));
        assert!(!caps.allows(&Setting::Apply));
        assert!(!caps.allows(&Setting::Rules));
    }
    caps.availability = "waiting";
    caps.package = Package::unavailable("missing", false);
    let rules = caps
        .change(true, life(), &Saved::default(), update(0, Setting::Rules))
        .unwrap();
    assert_eq!(caps.view(true, life(), &rules).0["effective"], "disabled");
    caps.availability = "ready";
    assert_eq!(caps.view(true, life(), &rules).0["effective"], "rules");
    assert!(
        !caps
            .view(false, life(), &rules)
            .0
            .to_string()
            .contains("local-fixture")
    );
}
