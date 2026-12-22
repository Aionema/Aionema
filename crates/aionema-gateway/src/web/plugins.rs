//! Deployment-owner marketplace. Search and installation never execute code.
//! A separate, explicit grant is scoped to a life across all of its current and future conversations.
mod catalog;
mod compat;
mod dependencies;
mod diagnostics;
use diagnostics::{Record, Status};
mod events;
pub(super) use events::{Batch, delivery};
mod hooks;
pub(super) use hooks::{decide, filter_learner, learner_grant};
mod market;
mod package;
mod profiles;
pub(super) mod registry;
mod review;
mod runner;
#[cfg(test)]
mod scenario;

use super::*;
use aionema_runtime::store::plugins as commands;
use runner::{Service, ServiceResult};
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub(super) fn include_review_replies(
    app: &App,
    life: aionema_life::LifeId,
) -> Result<bool, HostError> {
    // Role filters must remain authoritative. Until the full request runs,
    // a filtered assistant message must never enter a compact preview.
    app.settings()?
        .with_plugin_host(|c| Ok(market::hooks(c, &life.to_string())?.is_empty()))
}

const BUSY: &str = "本机插件正在运行，请稍后再试。";
const NO_PYTHON: &str = "运行插件需要 Python 3.10 或更新版本。";

pub(super) struct Host {
    log: diagnostics::Log,
    environments: dependencies::Manager,
    observers: events::Observers,
    reviews: review::Reviews,
    docs: market::docs::Cache,
    python: OnceLock<Option<PathBuf>>,
    syncing: Mutex<()>,
    executing: Mutex<()>,
    #[cfg(test)]
    fixtures: Option<Arc<scenario::Fixtures>>,
}
impl Host {
    pub(super) fn new(data: &Path) -> Self {
        Self {
            log: diagnostics::Log::new(data),
            environments: dependencies::Manager::new(data),
            observers: Default::default(),
            reviews: Default::default(),
            docs: Default::default(),
            python: OnceLock::new(),
            syncing: Mutex::new(()),
            executing: Mutex::new(()),
            #[cfg(test)]
            fixtures: None,
        }
    }

    fn python(&self) -> Option<&Path> {
        self.python.get_or_init(runner::detect).as_deref()
    }

    fn native_catalog(&self) -> Result<registry::Snapshot, HostError> {
        #[cfg(test)]
        if let Some(fixtures) = &self.fixtures {
            return Ok(fixtures.native_catalog());
        }
        registry::Snapshot::fetch()
    }

    fn mai_catalog(&self) -> Result<catalog::Snapshot, HostError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixtures {
            return Ok(fixture.catalog());
        }
        catalog::refresh().map_err(HostError::PluginDirectory)
    }

    fn fetch(&self, request: market::Fetch) -> Result<package::Package, HostError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixtures {
            return fixture.fetch(request, self.python());
        }
        request.load(self.python())
    }

    fn execute(
        &self,
        installed: &market::Install,
        storage: &runner::Storage,
        call: runner::Invocation<'_>,
    ) -> Result<runner::Outcome, HostError> {
        let _slot = self
            .executing
            .try_lock()
            .map_err(|_| HostError::Bad(BUSY))?;
        let python = self.python().ok_or(HostError::Bad(NO_PYTHON))?;
        runner::run(
            python,
            self.environments.verify(installed, python)?.as_deref(),
            installed.package(),
            installed.config(),
            storage,
            call,
        )
    }
}

fn owner<T>(
    app: &App,
    who: &EditorIdentity,
    work: impl FnOnce(&Connection, &Ledger, &str) -> Result<T, HostError>,
) -> Result<T, HostError> {
    if app.shadow {
        return Err(HostError::Forbidden);
    }
    let db = app.ledger()?;
    app.settings()?.with_login(who, |c| {
        let owner: bool = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get(0),
        )?;
        if !owner {
            return Err(HostError::Forbidden);
        }
        db.check_life_operator(who, &WallClock)?;
        let key = db.snapshot()?.birth().life_id.to_string();
        work(c, &db, &key)
    })
}

async fn list(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Query(q): Query<market::Search>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        owner(&app, &who, |c, db, key| {
            Ok(Json(market::search(
                c,
                key,
                q,
                app.plugins.python().is_some(),
                &app.plugins.observers,
                app.plugins.environments.source(),
                &market::storage::Inventory::read(c, db, key)?,
            )?))
        })
    })
    .await
}

async fn refresh(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        owner(&app, &who, |_, _, _| Ok(()))?;
        let _slot = app
            .plugins
            .syncing
            .try_lock()
            .map_err(|_| HostError::Bad("目录正在同步。"))?;
        let snapshot = app.plugins.mai_catalog()?;
        owner(&app, &who, |c, _, _| market::refresh(c, &snapshot))?;
        finish_cleanup(&app)
    })
    .await
}

async fn sync_registry(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        owner(&app, &who, |_, _, _| Ok(()))?;
        let _slot = app
            .plugins
            .syncing
            .try_lock()
            .map_err(|_| HostError::Bad("目录正在同步。"))?;
        let snapshot = app.plugins.native_catalog()?;
        owner(&app, &who, |c, _, _| market::refresh_registry(c, &snapshot))?;
        finish_cleanup(&app)
    })
    .await
}

async fn import(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<package::Package>, axum::extract::rejection::JsonRejection>,
) -> Result<StatusCode, HostError> {
    let Json(p) =
        body.map_err(|_| HostError::Bad("请使用 SDK 生成的原生插件包，文件上限为 512 KiB。"))?;
    blocking(move || {
        owner(&app, &who, |c, _, _| market::import(c, &p))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub(super) fn turn_grant(c: &Connection, life: &str) -> Option<String> {
    market::hooks(c, life)
        .ok()
        .and_then(|items| hooks::generation(&items))
}

impl App {
    pub(super) fn clean_plugin_storage(&self) -> Result<(), HostError> {
        if self.is_shadow() || self.setup_required() {
            return Ok(());
        }
        let db = self.ledger()?;
        let life = db.snapshot()?.birth().life_id.to_string();
        self.settings()?.with_plugin_host(|c| {
            db.retire_turn_hooks(turn_grant(c, &life).as_deref())?;
            market::storage::cleanup(c, &db, &life)
        })
    }
}

fn finish_cleanup(app: &App) -> Result<StatusCode, HostError> {
    app.clean_plugin_storage()
        .map_err(|_| HostError::Bad("插件状态已更新，剩余数据将在下次启动时清理。"))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Discard {
    token: String,
    confirm: bool,
}

async fn discard(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<Discard>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        owner(&app, &who, |c, db, key| {
            if !data.confirm {
                return Err(HostError::Forbidden);
            }
            market::storage::Inventory::read(c, db, key)?.discard(c, key, &data.token)
        })?;
        finish_cleanup(&app)
    })
    .await
}

async fn manage(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<market::Manage>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        data.check_data_policy()?;
        let change = matches!(data.action.as_str(), "update" | "rollback");
        if data.review_id.is_some() && !change {
            return Err(HostError::Forbidden);
        }
        if data.action == "pin" {
            let item = owner(&app, &who, |c, _, key| {
                market::preview_candidate(c, key, &data)
            })?;
            let commit = catalog::pin_head(&item).map_err(HostError::PluginDirectory)?;
            owner(&app, &who, |c, _, key| market::pin(c, key, &data, &commit))?;
            return Ok(StatusCode::NO_CONTENT);
        }
        let fetched = if change {
            Some(owner(&app, &who, |_, _, life| {
                app.plugins.reviews.take(&who.login, life, &data)
            })?)
        } else if data.action == "install" {
            let download = owner(&app, &who, |c, _, key| {
                market::requested_release(c, key, &data)
            })?;
            download.map(|r| app.plugins.fetch(r)).transpose()?
        } else {
            None
        };
        // Download and resolve before the final compare-and-swap. No
        // settings transaction is held while the installer runs.
        let attempt = if matches!(data.action.as_str(), "reload" | "prepare" | "enable") {
            owner(&app, &who, |c, _, life| market::attempt(c, life, &data))?
        } else {
            None
        };
        let result = (|| -> Result<(), HostError> {
            let staged = if data.action == "prepare" {
                let package = owner(&app, &who, |c, _, key| {
                    market::for_dependencies(c, key, &data)
                })?;
                let python = app.plugins.python().ok_or(HostError::Bad(NO_PYTHON))?;
                Some(app.plugins.environments.stage(
                    &package,
                    python,
                    data.dependency_source.ok_or(HostError::Forbidden)?,
                )?)
            } else {
                None
            };
            let retired = owner(&app, &who, |c, db, key| {
                if matches!(data.action.as_str(), "enable" | "reload")
                    && db.snapshot()?.lifecycle() != Lifecycle::Active
                {
                    return Err(HostError::Forbidden);
                }
                let inventory = market::storage::Inventory::read(c, db, key)?;
                let (_, retired) = market::manage(
                    c,
                    key,
                    data,
                    fetched,
                    &app.plugins,
                    staged.as_ref().map(|s| s.record.clone()),
                    &inventory,
                )?;
                Ok(retired)
            })?;
            if let Some(staged) = staged {
                staged.commit();
            }
            app.plugins.environments.cleanup(retired);
            Ok(())
        })();
        if let Err(error) = result {
            app.plugins.log.record(attempt, Status::from_error(&error));
            return Err(error);
        }
        finish_cleanup(&app)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistorySample {
    role: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invoke {
    key: String,
    version_token: String,
    kind: String,
    name: String,
    text: String,
    #[serde(default)]
    history: Option<Vec<HistorySample>>,
    #[serde(default)]
    model_response: Option<String>,
}

async fn invoke(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<Invoke>,
) -> Result<Json<Value>, HostError> {
    // Queue previews alongside ordinary turns before reading the grant.
    // An operator's preview must not make live processing lose its execution slot.
    let turn = app.serial.clone().lock_owned().await;
    blocking(move || {
        let _turn = turn;
        let prepare = || {
            owner(&app, &who, |c, db, key| {
                if db.snapshot()?.lifecycle() != Lifecycle::Active {
                    return Err(HostError::Forbidden);
                }
                Ok((key.to_owned(),market::for_debug(c, key, &data.key, &data.version_token)?))
            })
        };
        let (life,install) = prepare()?;
        let storage = runner::Storage::new();
        let arguments = if install
            .package()
            .manifest
            .find_component(&data.kind, &data.name)
            .is_some_and(|c| c.parameters.is_some())
        {
            Some(if data.text.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&data.text).map_err(|_| runner::INVALID_ARGUMENTS)?
            })
        } else {
            None
        };
        let event = events::Notice::synthetic(&data.kind, &data.text)?;
        let candidates: Option<Vec<commands::Candidate>> = if package::candidate_filter(&data.kind)
        {
            if data.text.len() > 65536 {
                return Err(runner::INVALID_CANDIDATES);
            }
            Some(serde_json::from_str(&data.text).map_err(|_| runner::INVALID_CANDIDATES)?)
        } else {
            None
        };
        let history = data.kind == "filter_history";
        let roles = if history && !data.text.trim().is_empty() {
            let roles = data.text.split(',').map(str::trim).collect::<Vec<_>>();
            if roles.len() > 64
                || !roles
                    .iter()
                    .all(|role| matches!(*role, "user" | "assistant"))
            {
                return Err(HostError::Bad(
                    "请用英文逗号分隔 user 和 assistant，最多 64 条。",
                ));
            }
            roles
        } else {
            vec![]
        };
        // Preview services only see the operator's fixtures, never the active
        // transcript, the persistent plugin store or a provider connection.
        let permitted = |cap| data.kind == "command" && install.package().manifest.allows(cap);
        if data.history.as_ref().is_some_and(|rows| {
            !permitted("message.get_recent")
                || rows.len() > 32
                || rows.iter().any(|r| {
                    !matches!(r.role.as_str(), "user" | "assistant") || r.text.trim().is_empty()
                })
                || rows.iter().map(|r| r.text.len()).sum::<usize>() > 16384
        }) {
            return Err(HostError::Bad(
                "请填写最多 32 条 user 或 assistant 示例消息，合计不超过 16 KiB。",
            ));
        }
        if data.model_response.as_ref().is_some_and(|text| {
            !permitted("llm.generate") || text.trim().is_empty() || text.len() > 16384
        }) {
            return Err(HostError::Bad("请填写非空的模拟模型回答，最多 16 KiB。"));
        }
        let mut simulate = |request| match request {
            Service::Generate(_) => Ok(ServiceResult::Text(
                data.model_response
                    .clone()
                    .unwrap_or_else(|| "Simulated model response".to_string()),
            )),
            Service::Recent(query) => {
                let samples = data.history.as_deref().unwrap_or_default();
                let now = config::now();
                let mut messages: Vec<_> = samples
                    .iter()
                    .rev()
                    .enumerate()
                    .filter(|(i, r)| {
                        (*i as f64) * 60.0 <= query.hours * 3600.0
                            && (query.include_replies || r.role == "user")
                    })
                    .take(query.limit)
                    .map(|(i, r)| commands::Message {
                        role: if r.role == "user" {
                            "user"
                        } else {
                            "assistant"
                        },
                        at_ms: now - i as i64 * 60_000,
                        text: r.text.clone(),
                    })
                    .collect();
                messages.reverse();
                Ok(ServiceResult::History(messages))
            }
        };
        let record=Record::component(&life,&install,None,&data.kind,&data.name);
        let out = app.plugins.execute(
            &install,
            &storage,
            runner::Invocation {
                services: (data.kind == "command").then_some(runner::Services {
                    model: Some("simulated"),
                    call: &mut simulate,
                }),
                candidates: candidates.as_deref(),
                kind: &data.kind,
                name: &data.name,
                text: if history
                    || candidates.is_some()
                    || data.kind == "delivery_recorded"
                    || arguments.is_some()
                {
                    ""
                } else {
                    &data.text
                },
                arguments: arguments.as_ref(),
                roles: &roles,
                group_id: None,
                event: event.as_ref(),
            },
        ).and_then(|out|{
            let (_,fresh) = prepare()?;
            if fresh.generation != install.generation {
                return Err(StoreError::Stale.into());
            }
            Ok(out)
        });
        app.plugins.log.record(record,Status::outcome(&out));
        let out=out?;
        // Interactive trials leave storage and the outbound queue unchanged.
        let mut preview=json!({"text":out.text,"logs":out.logs,"blocked":out.blocked,"omit":out.omit});
        if let Some(image)=out.image {
            preview["image"]=json!({"mime":image.payload.media().mime,"data":STANDARD.encode(image.payload.bytes())});
        }
        Ok(Json(preview))
    })
    .await
}

/// Only the addressed plugin can request a bounded text window. The host
/// selects the chat from the consumed command, never from a worker argument.
pub(super) fn plan(
    app: &App,
    db: &mut Ledger,
    scope: &Scope,
    id: &str,
    plugin: &str,
    name: &str,
) -> Result<(), HostError> {
    let settings = app.settings()?;
    let admitted = settings.with_registry(db, None, |c, _, db| {
        let snap = db.snapshot()?;
        let life = snap.birth().life_id;
        let key = life.to_string();
        let pin = snap
            .model_binding(scope)?
            .target
            .filter(|p| p.provider != "local");
        let tuning = config::Settings::tuning_version(c, life)?;
        if scope.platform != "console" && !app.local_simulation && pin.is_none() {
            return Ok(None);
        }
        let Some(item) = market::resolve_command(c, &key, plugin, name)? else {
            return Ok(None);
        };
        let Some(claim) = db.claim_plugin_command(
            scope,
            id,
            item.id(),
            &item.generation,
            item.access(),
            &WallClock,
        )?
        else {
            return Ok(None);
        };
        Ok(Some((life, item, claim, pin, tuning)))
    })?;
    let Some((life, item, mut claim, pin, tuning)) = admitted else {
        db.skip_chat_decision(scope, id, &WallClock)?;
        return Ok(());
    };
    let key = life.to_string();
    let service = item.package().manifest.allows("llm.generate")
        || item.package().manifest.allows("llm.get_available_models");
    let check = |c: &Connection| -> Result<(), HostError> {
        let fresh = market::resolve_command(c, &key, plugin, name)?.ok_or(StoreError::Stale)?;
        if fresh.generation != item.generation {
            return Err(StoreError::Stale.into());
        }
        if let Some(target) = pin.as_ref().filter(|_| service) {
            if config::Settings::tuning_version(c, life)? != tuning
                || config::Settings::registry(c)?.get(&target.name) != Some(target)
            {
                return Err(StoreError::Stale.into());
            }
        }
        Ok(())
    };
    let text = claim.text.clone();
    let storage = claim.storage.clone();
    let mut dispatch = |request| {
        let params = match request {
            Service::Recent(query) => {
                return app.settings()?.with_plugin_host(|c| {
                    check(c)?;
                    Ok(ServiceResult::History(
                        db.recent_for_plugin(&mut claim, query, &WallClock)?,
                    ))
                });
            }
            Service::Generate(params) => params,
        };
        let target = pin.as_ref().ok_or(StoreError::Stale)?;
        let model = app.settings()?.with_plugin_host(|c| {
            check(c)?;
            let prompts = db.snapshot()?.model_prompts();
            config::Settings::connect_pin(c, life, target, scope, None)
                .map(|m| m.with_prompts(prompts))
        })?;
        let current = || {
            app.settings()
                .and_then(|mut s| s.with_plugin_host(check))
                .is_ok()
        };
        Ok(ServiceResult::Text(db.generate_for_plugin(
            &mut claim, target, model, params, &WallClock, current,
        )?))
    };
    let mut record = Record::component(&key, &item, Some(scope), "command", name);
    let result = app
        .plugins
        .execute(
            &item,
            &storage,
            runner::Invocation {
                services: Some(runner::Services {
                    model: pin.as_ref().map(|p| p.model.as_str()),
                    call: &mut dispatch,
                }),
                candidates: None,
                kind: "command",
                name,
                text: &text,
                arguments: None,
                roles: &[],
                group_id: None,
                event: None,
            },
        )
        .and_then(|result| {
            app.settings()?.with_plugin_host(|c| {
                check(c)?;
                Ok(db.commit_plugin_output(
                    claim,
                    result.text,
                    result.storage,
                    result.image.map(|i| i.payload),
                    &WallClock,
                )?)
            })
        });
    if service {
        if let Some(rec) = record.as_mut() {
            rec.meter(db, id, item.id());
        }
    }
    let status = result
        .as_ref()
        .map_or_else(Status::from_error, |_| Status::Ok);
    app.plugins.log.record(record, status);
    result
}

pub(super) fn suppressed(c: &Connection, db: &mut Ledger, id: &str) -> Result<bool, HostError> {
    let snap = db.snapshot()?;
    let Some(event) = snap.event(id) else {
        return Ok(false);
    };
    let Some((plugin, name, _)) = commands::command(&event.text) else {
        let generation = if snap.allows_planning_hooks(id) {
            hooks::generation(&market::hooks(c, &snap.birth().life_id.to_string())?)
        } else {
            None
        };
        return Ok(db.guard_plugin_handoff(id, generation.as_deref(), &WallClock)?);
    };
    let life = snap.birth().life_id.to_string();
    let active = market::resolve_command(c, &life, plugin, name)?;
    Ok(db.guard_plugin_handoff(
        id,
        active.as_ref().map(|p| p.generation.as_str()),
        &WallClock,
    )?)
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/plugins", get(list))
        .route("/api/plugins/docs", get(market::docs::read))
        .route("/api/plugins/refresh", post(refresh))
        .route("/api/plugins/registry", post(sync_registry))
        .route("/api/plugins/import", post(import))
        .route("/api/plugins/review", post(review::inspect))
        .route("/api/plugins/manage", post(manage))
        .route("/api/plugins/history", post(diagnostics::history))
        .route("/api/plugins/data/clear", post(discard))
        .route("/api/plugins/invoke", post(invoke))
        .layer(DefaultBodyLimit::max(512 * 1024))
}
