//! Daily planning is always delegated to the life's selected language model.
//! Ethos supplies an optional, local personality readout, never a choice or reply.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::{
    Snapshot,
    personality::{ContinuationChoice, ContinuationMode, PersonalityConsent},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    enabled: bool,
    model_version: i64,
    #[serde(default)]
    download: bool,
    continuation: Option<ContinuationChoice>,
}

impl Update {
    fn consent(&self, login_expires_at: i64) -> PersonalityConsent<'_> {
        PersonalityConsent {
            life: self.life,
            version: self.version,
            model_version: self.model_version,
            login_expires_at,
            continuation: self.continuation.as_ref(),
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
    if let Some(pending) = &settings.continuation {
        let matched = binding(app) == Some(pending.binding_sha256.as_str());
        #[cfg(feature = "ethos5m")]
        let matched = matched
            || (binding(app).is_none()
                && pending.binding_sha256 == hub::BINDING
                && body["download"]["supported"] == true);
        body["continuation"]["matching"] = json!(matched);
    }
    Ok(Json(body))
}

fn context_scope(
    db: &Ledger,
    path: &std::collections::HashMap<String, String>,
) -> Result<Scope, HostError> {
    if let Some(room) = path.get("room") {
        return resolve(db, room);
    }
    // The global API never takes a selected room. Legacy routes project the
    // same state and supply a scope only for their access check.
    db.snapshot()?
        .grants()
        .first()
        .map(|g| g.scope.clone())
        .ok_or(HostError::Forbidden)
}

async fn get_settings(
    State(app): State<App>,
    Route(path): Route<std::collections::HashMap<String, String>>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = context_scope(&db, &path)?;
        app.settings()?
            .with_registry(&mut db, Some(&who), |_, _, db| {
                status(&app, &db.snapshot()?, &scope)
            })
    })
    .await
}

async fn set_settings(
    State(app): State<App>,
    Route(path): Route<std::collections::HashMap<String, String>>,
    Extension(who): Extension<EditorIdentity>,
    Json(update): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = context_scope(&db, &path)?;
        let resume = update
            .continuation
            .as_ref()
            .filter(|v| v.mode == ContinuationMode::Resume);
        if !update.enabled && update.continuation.is_some() {
            return Err(HostError::Bad("请在启用人格时选择如何处理档案中的观察。"));
        }
        if update.download {
            if !update.enabled {
                return Err(HostError::Bad("停用人格时不能请求下载。"));
            }
            #[cfg(not(feature = "ethos5m"))]
            return Err(HostError::Bad("本程序未包含 Ethos5M。"));
            #[cfg(feature = "ethos5m")]
            {
                if resume.is_some_and(|v| v.binding_sha256 != hub::BINDING) {
                    return Err(HostError::Bad(
                        "延续需要档案中记录的模型版本。请先恢复原有文件。",
                    ));
                }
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
                            .ok_or(HostError::Bad("请先为当前人格绑定外部模型。"))?;
                        if state
                            .personality(&scope)?
                            .binding_sha256
                            .as_deref()
                            .is_some_and(|pin| pin != hub::BINDING)
                        {
                            return Err(HostError::Bad(
                                "当前人格授权的是其他模型版本，请恢复原有文件。",
                            ));
                        }
                        config::Settings::connect_pin(
                            conn,
                            state.birth().life_id,
                            profile,
                            &scope,
                            None,
                        )?;
                        let consent = update.consent(config::Settings::login_expiry(conn, &who)?);
                        db.check_personality_install(&who, &scope, consent, &WallClock)?;
                        Ok(())
                    })?;
                app.ethos.install(&app.data)?;
            }
        }
        // The operator may have signed out, lost access, switched models or
        // entered a research session while files were downloading.
        let saved = app
            .settings()?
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
                        .ok_or(HostError::Bad("请先为当前人格绑定外部模型。"))?;
                    // Prove the selected profile can be opened, without sending a request.
                    config::Settings::connect_pin(
                        conn,
                        state.birth().life_id,
                        profile,
                        &scope,
                        None,
                    )?;
                    let digest = binding(&app)
                        .ok_or(HostError::Bad("本机尚未加载匹配的 Ethos5M 和 E5 资产。"))?;
                    if resume.is_some_and(|v| v.binding_sha256 != digest) {
                        return Err(HostError::Bad(
                            "本机模型版本与原档案不符，已保留待延续的记录。",
                        ));
                    }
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
                Ok(db.set_personality(&who, &scope, consent, pin, &WallClock)?)
            })?;
        // Consent is durable. A cache miss or a failed local reconstruction
        // must never be reported as a failed grant or trigger a second install.
        #[cfg(feature = "ethos5m")]
        let replay = resume.map(|_| {
            match app
                .ethos
                .bundle()
                .map(|b| db.warm_personality(b, &scope, saved.version))
            {
                Some(Ok(true)) => "ready",
                Some(Ok(false)) => "deferred",
                _ => "failed",
            }
        });
        #[cfg(not(feature = "ethos5m"))]
        let replay: Option<&str> = None;
        app.settings()?.with_operator(&who, || {
            let current = db.snapshot()?;
            if current.personality(&scope)?.version != saved.version
                || current.model_binding(&scope)?.version != update.model_version
            {
                return Err(StoreError::Stale.into());
            }
            let mut result = status(&app, &current, &scope)?;
            if let Some(replay) = replay {
                result.0["replay"] = json!(replay);
            }
            Ok(result)
        })
    })
    .await
}

#[cfg(feature = "ethos5m")]
async fn get_readout(
    State(app): State<App>,
    Route(path): Route<std::collections::HashMap<String, String>>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<aionema_runtime::store::personality_cache::PersonalityView>, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        let scope = context_scope(&db, &path)?;
        let bundle = app.ethos.bundle().ok_or(HostError::Forbidden)?;
        app.settings()?.with_operator(&who, || {
            Ok(Json(db.personality_view(&who, &scope, bundle, &WallClock)?))
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    let routes = Router::new()
        .route("/api/personality", get(get_settings).post(set_settings))
        .route(
            "/api/rooms/{room}/personality",
            get(get_settings).post(set_settings),
        );
    #[cfg(feature = "ethos5m")]
    let routes = routes
        .route("/api/personality/readout", get(get_readout))
        .route("/api/rooms/{room}/personality/readout", get(get_readout));
    routes
}

pub(super) fn plan(app: &App, db: &mut Ledger, scope: &Scope, id: &str) -> Result<(), HostError> {
    #[cfg(feature = "ethos5m")]
    db.set_memory_ranking(None);
    let response = plan_once(app, db, scope, id);
    #[cfg(feature = "ethos5m")]
    db.set_memory_ranking(None);
    response
}

fn plan_once(app: &App, db: &mut Ledger, scope: &Scope, id: &str) -> Result<(), HostError> {
    let (version, model) = chat_roles::resolve(app, db, scope)?;
    let state = db.snapshot()?;
    if !state.needs_plan(id) {
        return Ok(());
    }
    let settings = state.personality(scope)?;
    let initiative = state
        .event(id)
        .is_some_and(|e| matches!(e.kind, EventKind::Initiative { .. }));
    let Some(model) = model else {
        if initiative {
            return Err(HostError::Forbidden);
        }
        if settings.enabled {
            return Err(HostError::Bad(
                "当前人格需要外部模型。未调用模拟回复，请重新绑定模型。",
            ));
        }
        if scope.platform == "console" || app.local_simulation {
            plugins::decide(app, db, id, version, LocalChat, false)?;
        } else {
            // Keep the accepted observation and local learning. Never deliver
            // a simulator's message through a live adapter by default.
            db.skip_chat_decision(scope, id, &WallClock)?;
        }
        return Ok(());
    };
    let execute = || {
        let planner = if let Some(pin) = settings.binding_sha256.as_deref() {
            with_state(app, db, model, &state, scope, id, pin)?
        } else {
            #[cfg(feature = "ethos5m")]
            {
                let ranking = memory_ranker::prepare(app, db, &state, scope, id, None);
                db.set_memory_ranking(ranking);
            }
            model
        };
        if initiative {
            // A timer never re-submits a previous attachment to another service.
            return plugins::decide(app, db, id, version, planner, true);
        }
        let query = dense_memory::query(app, db, scope, id);
        db.with_memory_query(query, |db| {
            visual_memory::plan(app, db, scope, id, version, planner)
        })
    };
    #[cfg(feature = "ethos5m")]
    if settings.enabled || app.ethos.bundle().is_some() {
        return app.local_inference(state.birth().life_id, execute);
    }
    execute()
}

#[cfg(feature = "ethos5m")]
fn with_state(
    app: &App,
    db: &mut Ledger,
    model: aionema_runtime::provider::ApiModel,
    state: &Snapshot,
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
    let (basis, readout) = if state.identity_replay_required() {
        aionema_life::compute::with_device(false, || {
            db.personality_readout(bundle, scope, id, state.revision())
        })
        .0?
    } else {
        db.personality_readout(bundle, scope, id, state.revision())?
    };
    let ranking = memory_ranker::prepare(app, db, state, scope, id, Some(&basis));
    db.set_memory_ranking(ranking);
    model
        .with_personality(basis, &readout)
        .map_err(|_| HostError::Forbidden)
}

#[cfg(not(feature = "ethos5m"))]
fn with_state(
    _: &App,
    _: &mut Ledger,
    _: aionema_runtime::provider::ApiModel,
    _: &Snapshot,
    _: &Scope,
    _: &str,
    _: &str,
) -> Result<aionema_runtime::provider::ApiModel, HostError> {
    Err(HostError::Bad(
        "本程序未启用所需的 Ethos5M 支持，未发送回复。",
    ))
}
