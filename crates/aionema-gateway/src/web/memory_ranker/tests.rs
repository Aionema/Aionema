use super::*;

fn life() -> LifeId {
    serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap()
}
fn ready() -> Capabilities {
    Capabilities {
        version: 7,
        model_version: 5,
        binding: Some("local-fixture".into()),
        package: None,
        availability: "ready",
        weights: "missing",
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
        package_token: None,
    }
}

#[test]
fn policy_is_off_by_default_and_requires_fresh_owner_consent() {
    let caps = ready();
    let off = Saved::default();
    assert_eq!(caps.view(true, life(), &off).0["effective"], "disabled");
    assert!(
        caps.change(false, life(), &off, update(0, Setting::Rules))
            .is_err()
    );
    let mut no = update(0, Setting::Rules);
    no.confirm = false;
    assert!(caps.change(true, life(), &off, no).is_err());
    assert!(
        caps.change(true, life(), &off, update(0, Setting::Observe))
            .is_err()
    );
    let rules = caps
        .change(true, life(), &off, update(0, Setting::Rules))
        .unwrap();
    assert_eq!(caps.view(true, life(), &rules).0["effective"], "rules");
    assert!(
        caps.change(true, life(), &rules, update(0, Setting::Disabled))
            .is_err()
    );
    let disabled = caps
        .change(true, life(), &rules, update(1, Setting::Disabled))
        .unwrap();
    assert_eq!(disabled.version, 2);
    assert_eq!(disabled.mode, Setting::Disabled);
}

#[test]
fn fallback_and_status_are_life_local_and_never_serialize_assets() {
    let mut caps = ready();
    let approved = caps
        .change(true, life(), &Saved::default(), update(0, Setting::Rules))
        .unwrap();
    for unavailable in [
        "structured",
        "unsupported",
        "assets_missing",
        "binding_mismatch",
        "planner_missing",
        "waiting",
        "cache_missing",
    ] {
        caps.availability = unavailable;
        let status = caps.view(false, life(), &approved).0;
        assert_eq!(status["effective"], "disabled");
        assert_eq!(status["can_change"], false);
        assert!(!status.to_string().contains("local-fixture"));
    }
    caps.availability = "ready";
    caps.model_version += 1;
    assert!(!caps.accepts(&approved));
    caps.model_version -= 1;
    caps.version += 1;
    assert!(!caps.accepts(&approved));
}

#[test]
fn settings_persist_outside_the_life_and_disable_changes_the_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let path = config::Settings::path(tmp.path());
    let _settings = config::Settings::open(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    let caps = ready();
    let rules = caps
        .change(true, life(), &Saved::default(), update(0, Setting::Rules))
        .unwrap();
    rules.save(&db, life()).unwrap();
    let other = serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9221""#).unwrap();
    assert_eq!(Saved::read(&db, other).unwrap().mode, Setting::Disabled);
    let reopened = Connection::open(&path).unwrap();
    assert!(Saved::read(&reopened, life()).unwrap() == rules);
    let off = caps
        .change(true, life(), &rules, update(1, Setting::Disabled))
        .unwrap();
    off.save(&db, life()).unwrap();
    assert!(Saved::read(&reopened, life()).unwrap() != rules);
}

#[cfg(feature = "ethos5m")]
#[test]
fn startup_without_local_weights_has_no_observer() {
    let absent = Assets::configured(true, None);
    assert_eq!(absent.status(None), ("missing", None));
}

#[test]
fn replacing_a_package_invalidates_the_old_observation_offer() {
    // Metadata only. No weights or synthetic inference reports.
    let mut caps = ready();
    caps.package = Some("old-package".into());
    let mut request = update(0, Setting::Observe);
    request.package_token = caps.package_token();
    caps.package = Some("different-package".into());
    assert!(matches!(
        caps.change(true, life(), &Saved::default(), request),
        Err(HostError::Store(StoreError::Stale))
    ));
}
