//! Daily planning is always delegated to the room's selected language model.
//! Ethos supplies an optional, local personality readout, never a choice or reply.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::{Snapshot, personality::PersonalityConsent};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    enabled: bool,
    model_version: i64,
    #[serde(default)]
    download: bool,
}

impl Update {
    fn consent(&self, login_expires_at: i64) -> PersonalityConsent {
        PersonalityConsent {
            life: self.life,
            version: self.version,
            model_version: self.model_version,
            login_expires_at,
        }
    }
}

pub(super) fn binding(_app: &App) -> Option<&str> {
    #[cfg(feature = "ethos5m")]
    if let Some(bundle) = _app.ethos.bundle() {
        return Some(&bundle.descriptor.binding_sha256);
    }
    None
}

fn status(app: &App, state: &Snapshot, scope: &Scope) -> Result<Json<Value>, HostError> {
    let settings = state.personality(scope)?;
    let service = state.model_binding(scope)?;
    let mut body = serde_json::to_value(&settings)?;
    body["available"] = json!(binding(app).is_some_and(|hash| {
        settings
            .binding_sha256
            .as_deref()
            .is_none_or(|pin| pin == hash)
    }));
    body["model"] = json!(service.target.map(|t| t.name));
    body["model_version"] = json!(service.version);
    #[cfg(feature = "ethos5m")]
    {
        body["download"] = app.ethos.download_status();
        if settings
            .binding_sha256
            .as_deref()
            .is_some_and(|pin| pin != hub::BINDING)
        {
            body["download"]["supported"] = json!(false);
            body["download"]["status"] = json!("manual");
        }
    }
    #[cfg(not(feature = "ethos5m"))]
    {
        body["download"] =
            json!({"supported":false,"status":"unavailable","bytes":0,"total":0,"error":null});
    }
    Ok(Json(body))
}

async fn get_settings(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        app.settings()?
            .with_registry(&mut db, Some(&who), |_, _, db| {
                status(&app, &db.snapshot()?, &scope)
            })
    })
    .await
}

async fn set_settings(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    Json(update): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        if update.download {
            if !update.enabled {
                return Err(HostError::Bad("停用人格时不能请求下载。"));
            }
            #[cfg(not(feature = "ethos5m"))]
            return Err(HostError::Bad("本程序未包含 Ethos5M。"));
            #[cfg(feature = "ethos5m")]
            {
                // Validate login, authority and the selected provider before
                // spending bandwidth. No database or room lock spans the transfer.
                app.settings()?
                    .with_registry(&mut db, Some(&who), |conn, _, db| {
                        let state = db.snapshot()?;
                        let model = state.model_binding(&scope)?;
                        if model.version != update.model_version {
                            return Err(StoreError::Stale.into());
                        }
                        let profile = model
                            .target
                            .as_ref()
                            .ok_or(HostError::Bad("请先为当前会话绑定外部模型。"))?;
                        if state
                            .personality(&scope)?
                            .binding_sha256
                            .as_deref()
                            .is_some_and(|pin| pin != hub::BINDING)
                        {
                            return Err(HostError::Bad(
                                "本会话授权的是其他模型版本，请恢复原有文件。",
                            ));
                        }
                        config::Settings::connect_pin(conn, profile, &scope, None)?;
                        let consent = update.consent(config::Settings::login_expiry(conn, &who)?);
                        db.check_personality_install(&who, &scope, consent, &WallClock)?;
                        Ok(())
                    })?;
                app.ethos.install(&app.data)?;
            }
        }
        // The operator may have signed out, lost access, switched models or
        // entered a research session while files were downloading.
        app.settings()?
            .with_registry(&mut db, Some(&who), |conn, _, db| {
                let state = db.snapshot()?;
                let model = state.model_binding(&scope)?;
                let settings = state.personality(&scope)?;
                if model.version != update.model_version
                    || settings.version != update.version
                    || settings.life != update.life
                {
                    return Err(StoreError::Stale.into());
                }
                let pin = if update.enabled {
                    let profile = model
                        .target
                        .as_ref()
                        .ok_or(HostError::Bad("请先为当前会话绑定外部模型。"))?;
                    // Prove the selected profile can be opened, without sending a request.
                    config::Settings::connect_pin(conn, profile, &scope, None)?;
                    let digest = binding(&app)
                        .ok_or(HostError::Bad("本机尚未加载匹配的 Ethos5M 和 E5 资产。"))?;
                    if settings
                        .binding_sha256
                        .as_deref()
                        .is_some_and(|old| old != digest)
                    {
                        return Err(HostError::Bad(
                            "人格模型已改变。请检查原模型，或明确停用后重新启用。",
                        ));
                    }
                    Some(digest)
                } else {
                    None
                };
                let consent = update.consent(config::Settings::login_expiry(conn, &who)?);
                db.set_personality(&who, &scope, consent, pin, &WallClock)?;
                status(&app, &db.snapshot()?, &scope)
            })
    })
    .await
}

#[cfg(feature = "ethos5m")]
async fn get_readout(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<aionema_runtime::store::personality_cache::PersonalityView>, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        let scope = resolve(&db, &room)?;
        let bundle = app.ethos.bundle().ok_or(HostError::Forbidden)?;
        app.settings()?.with_operator(&who, || {
            Ok(Json(db.personality_view(&who, &scope, bundle, &WallClock)?))
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    let routes = Router::new().route(
        "/api/rooms/{room}/personality",
        get(get_settings).post(set_settings),
    );
    #[cfg(feature = "ethos5m")]
    let routes = routes.route("/api/rooms/{room}/personality/readout", get(get_readout));
    routes
}

pub(super) fn plan(app: &App, db: &mut Ledger, scope: &Scope, id: &str) -> Result<(), HostError> {
    let (version, model) = app.settings()?.bound_model(db, scope)?;
    let state = db.snapshot()?;
    if !state.needs_plan(id) {
        return Ok(());
    }
    let settings = state.personality(scope)?;
    let Some(model) = model else {
        if settings.enabled {
            return Err(HostError::Bad(
                "本会话的人格模式需要外部模型。未调用模拟回复，请重新绑定模型。",
            ));
        }
        if scope.platform == "console" || app.local_simulation {
            db.decide_with_binding(id, Some(version), &WallClock, &mut LocalChat)?;
        } else {
            // Keep the accepted observation and local learning. Never deliver
            // a simulator's message through a live adapter by default.
            db.skip_chat_decision(scope, id, &WallClock)?;
        }
        return Ok(());
    };
    let mut planner = if let Some(pin) = settings.binding_sha256.as_deref() {
        with_state(app, db, model, state.revision(), scope, id, pin)?
    } else {
        model
    };
    db.decide_with_binding(id, Some(version), &WallClock, &mut planner)?;
    Ok(())
}

#[cfg(feature = "ethos5m")]
fn with_state(
    app: &App,
    db: &mut Ledger,
    model: aionema_runtime::provider::ApiModel,
    revision: i64,
    scope: &Scope,
    id: &str,
    pin: &str,
) -> Result<aionema_runtime::provider::ApiModel, HostError> {
    let bundle = app
        .ethos
        .bundle()
        .filter(|b| b.descriptor.binding_sha256 == pin)
        .ok_or(HostError::Bad(
            "当前人格模型与授权版本不符或不可用，已停止本轮决策。",
        ))?;
    let (basis, readout) = db.personality_readout(bundle, scope, id, revision)?;
    model
        .with_personality(basis, &readout)
        .map_err(|_| HostError::Forbidden)
}

#[cfg(not(feature = "ethos5m"))]
fn with_state(
    _: &App,
    _: &mut Ledger,
    _: aionema_runtime::provider::ApiModel,
    _: i64,
    _: &Scope,
    _: &str,
    _: &str,
) -> Result<aionema_runtime::provider::ApiModel, HostError> {
    Err(HostError::Bad(
        "本程序未启用所需的 Ethos5M 支持，未发送回复。",
    ))
}
