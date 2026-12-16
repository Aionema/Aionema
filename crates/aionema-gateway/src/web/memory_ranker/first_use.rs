//! First-use activation is a user action, never a side effect of a status
//! query, model discovery or normal conversation. Revalidate after transfer.
use super::super::hub::ranker as pin;
use super::*;
use aionema_runtime::ethos::memory_ranking::read_package;
use std::sync::atomic::Ordering;

fn may_fetch(app: &App, s: &Snapshot) -> bool {
    !app.is_shadow()
        && !app.ranker.manual()
        && pin::available()
        && s.global_model_binding()
            .target
            .is_some_and(|p| p.provider != "local")
        && (app.ethos.bundle().is_some() || app.ethos.download_status()["supported"] == true)
}

pub(super) fn offer(app: &App, owner: bool, s: &Snapshot, mut view: Json<Value>) -> Json<Value> {
    if owner
        && may_fetch(app, s)
        && matches!(view["weights"].as_str(), Some("missing" | "assets_missing"))
    {
        let prerequisite = if app.ethos.bundle().is_none() {
            hub::total_bytes()
        } else {
            0
        };
        view.0["download"] = json!({"repo":pin::REPO,"revision":pin::REVISION,"sha256":pin::DIGEST,
            "bytes":pin::SIZE,"prerequisite_bytes":prerequisite});
    }
    view
}

pub(super) async fn progress(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move||model_tasks::with_operator(&app,&who,None,|c,life|{
        if !owner(c,&who)?{return Err(HostError::Forbidden)}
        let status=app.ethos.download_status();
        Ok(Json(json!({"life":life,"prerequisite":status["bytes"],"bytes":app.ranker.transfer.load(Ordering::Acquire)})))
    })).await
}

fn verify_session(app: &App, who: &EditorIdentity, update: &Update) -> Result<(), HostError> {
    model_tasks::with_operator(app, who, Some(update.life), |c, life| {
        if !owner(c, who)? {
            return Err(HostError::Forbidden);
        }
        let db = app.ledger()?;
        let state = db.snapshot()?;
        let grant = state.grants().first().ok_or(HostError::Forbidden)?;
        let policy = db.read_rank_policy(life)?;
        if state.birth().life_id != life
            || update.model_version != state.global_model_binding().version
            || update.personality_version != state.personality(&grant.scope)?.version
            || policy.version != update.version
            || !may_fetch(app, &state)
        {
            return Err(StoreError::Stale.into());
        }
        let installed: Option<String> = c
            .query_row(
                "SELECT digest FROM ranker4m_install WHERE life=?1",
                [life.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        if installed.as_deref().is_some_and(|id| id != pin::DIGEST) {
            return Err(StoreError::Stale.into());
        }
        Ok(())
    })
}

use rusqlite::OptionalExtension;

fn existing(app: &App) -> Result<Option<Vec<u8>>, HostError> {
    let dir = app.data.join("ranker4m");
    if !dir.try_exists()? {
        return Ok(None);
    }
    if !local::metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Err(HostError::Bad("ranker4m_directory"));
    }
    let path = dir.join(format!("{}.zip", pin::DIGEST));
    if !path.try_exists()? {
        return Ok(None);
    }
    let bytes = read_package(&path).map_err(|e| HostError::Bad(local::reason(e)))?;
    if bytes.len() != pin::SIZE || format!("{:x}", Sha256::digest(&bytes)) != pin::DIGEST {
        return Err(HostError::Bad("ranker4m_conflict"));
    }
    Ok(Some(bytes))
}

pub(super) fn prepare(
    app: &App,
    who: &EditorIdentity,
    update: &mut Update,
) -> Result<(), HostError> {
    prepare_from(app, who, update, || {
        pin::fetch(|n| app.ranker.transfer.store(n, Ordering::Release))
            .map_err(HostError::ModelDownload)
    })
}

fn prepare_from(
    app: &App,
    who: &EditorIdentity,
    update: &mut Update,
    load: impl FnOnce() -> Result<Vec<u8>, HostError>,
) -> Result<(), HostError> {
    if !update.confirm
        || !learned(&update.mode)
        || update.package_token.as_deref() != Some(pin::DIGEST)
    {
        return Err(HostError::Forbidden);
    }
    verify_session(app, who, update)?;
    let pending = upload::Pending::begin(app, who, update.life, update.version, pin::DIGEST)?;
    app.ranker.transfer.store(0, Ordering::Release);
    if app.ethos.bundle().is_none() {
        // Installing the prerequisite is separate from activating persistent
        // personality. Do not grant any source or identity write permission.
        app.ethos.install(&app.data)?;
        verify_session(app, who, update)?;
    }
    let bytes = match existing(app)? {
        Some(bytes) => bytes,
        None => load()?,
    };
    verify_session(app, who, update)?;
    let _ = pending.finish(&bytes)?;
    update.version = update.version.checked_add(1).ok_or(StoreError::Stale)?;
    update.download = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aionema_runtime::store::binding::ModelRef;
    use std::path::Path;

    #[test]
    #[ignore = "requires local AIONEMA_ETHOS_BUNDLE, AIONEMA_ETHOS_E5 and AIONEMA_TEST_RANKER4M"]
    fn offline_activation_has_no_live_transfer_and_cached_reuse_has_no_second_fetch() {
        let fixture = super::super::tests::fixture();
        let f = &fixture.app;
        assert!(f.ethos.bundle().is_some() && !f.ranker.manual());
        let mut db = f.ledger().unwrap();
        let scope = db.snapshot().unwrap().grants()[0].scope.clone();
        let pin = ModelRef {
            name: "local-proof".into(),
            generation: "one".into(),
            provider: "openai_compatible".into(),
            model: "mock".into(),
        };
        db.select_room_model(&scope, 0, Some(pin), "owner", &WallClock)
            .unwrap();
        let first = settings(f, &fixture.owner, None).unwrap().0;
        assert_eq!(first["mode"], "disabled");
        assert_eq!(first["download"]["sha256"], pin::DIGEST);
        let mut update = Update {
            life: fixture.life,
            version: 0,
            personality_version: 0,
            model_version: 1,
            mode: Setting::Observe,
            confirm: true,
            download: true,
            package_token: Some(pin::DIGEST.into()),
        };
        assert!(
            prepare_from(f, &fixture.admin, &mut update, || panic!(
                "admin started a transfer"
            ))
            .is_err()
        );
        assert!(
            prepare_from(f, &fixture.owner, &mut update, || Err(HostError::Bad(
                "offline"
            )))
            .is_err()
        );
        assert_eq!(db.read_rank_policy(fixture.life).unwrap(), Saved::default());
        let bytes = read_package(Path::new(
            &std::env::var_os("AIONEMA_TEST_RANKER4M").unwrap(),
        ))
        .unwrap();
        prepare_from(f, &fixture.owner, &mut update, || Ok(bytes)).unwrap();
        assert_eq!(
            db.read_rank_policy(fixture.life).unwrap().mode,
            Setting::Disabled
        );
        let active = settings(f, &fixture.owner, Some(update)).unwrap().0;
        assert_eq!(active["mode"], "observe");
        assert_eq!(active["effective"], "observe");
        assert_eq!(active["version"], 2);
        assert!(active.get("download").is_none());
        let next = App::new(f.data.clone(), None).unwrap();
        let ready = settings(&next, &fixture.owner, None).unwrap().0;
        assert_eq!(ready["package_token"], pin::DIGEST);
        assert_eq!(ready["effective"], "observe");
        assert!(ready.get("download").is_none());
        assert!(!db.snapshot().unwrap().personality(&scope).unwrap().enabled);
        assert_eq!(db.snapshot().unwrap().trace().len(), 0);
    }
}
