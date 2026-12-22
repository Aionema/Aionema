//! Life-wide chat roles. Assignments pin the selected provider generation.
//! Optional synthetic tests and comparisons never grant source access.
use super::*;
use crate::config::Settings;
use aionema_life::LifeId;
use aionema_runtime::{
    provider::ApiModel,
    store::binding::{ModelRef, Registry},
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Role {
    Planner,
    Replyer,
    Learner,
}
impl Role {
    fn slot(self) -> &'static str {
        match self {
            Self::Planner => "chat_probe_planner",
            Self::Replyer => "chat_probe_replyer",
            Self::Learner => "chat_probe_learner",
        }
    }
    fn version(self, state: &Snapshot) -> i64 {
        match self {
            Self::Planner => state.global_model_binding().version,
            Self::Replyer => state.replyer().version,
            Self::Learner => state.learner().version,
        }
    }
}

fn view(c: &Connection, db: &Ledger, registry: &Registry) -> Result<Json<Value>, HostError> {
    let s = db.snapshot()?;
    let life = s.birth().life_id;
    let planner = s.global_model_binding();
    let writer = s.replyer();
    let learner = s.learner();
    let valid = |p: &ModelRef| p.provider != "local" && registry.get(&p.name) == Some(p);
    let planned = planner.target.as_ref().is_some_and(valid);
    let effective = writer.target.as_ref().or(planner.target.as_ref());
    Ok(Json(json!({
        "life":life,"tuning_version": Settings::tuning_version(c,life)?,
        "profiles":registry.values().collect::<Vec<_>>(),
        "planner":{"version":planner.version,"mode":if planned {"external"}else{"unbound"},
            "target":planner.target,"valid":planned},
        "learner":{"version":learner.version,"mode":if learner.target.is_some(){"explicit"}else{"planner"},
            "target":learner.target,"valid":planned && !learner.invalidated && learner.target.as_ref().is_some_and(valid),
            "today":s.learner_totals(config::now())},
        "replyer":{"version":writer.version,"mode":if writer.target.is_some(){"explicit"}else{"inherit"},
            "target":effective,"valid":planned && !writer.invalidated && effective.is_some_and(valid)}
    })))
}

fn authorized<T>(
    app: &App,
    who: &EditorIdentity,
    expected: Option<(LifeId, Role, i64)>,
    work: impl FnOnce(&Connection, &Registry, &mut Ledger, &Snapshot) -> Result<T, HostError>,
) -> Result<T, HostError> {
    if app.is_shadow() {
        return Err(HostError::Forbidden);
    }
    let mut db = app.ledger()?;
    app.settings()?
        .with_registry(&mut db, Some(who), |c, registry, db| {
            db.check_life_operator(who, &WallClock)?;
            let state = db.snapshot()?;
            if state.lifecycle() != Lifecycle::Active {
                return Err(HostError::Forbidden);
            }
            if expected.is_some_and(|(life, role, version)| {
                life != state.birth().life_id || role.version(&state) != version
            }) {
                return Err(StoreError::Stale.into());
            }
            let result = work(c, registry, db, &state)?;
            Settings::login_expiry(c, who)?;
            Ok(result)
        })
}

async fn list(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || authorized(&app, &who, None, |c, registry, db, _| view(c, db, registry))).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    life: LifeId,
    role: Role,
    version: i64,
    name: String,
    generation: String,
}

#[derive(Serialize, Deserialize)]
struct Ticket {
    id: Uuid,
    login: String,
    target: ModelRef,
    planner_version: i64,
    tuning_version: i64,
    expires: i64,
    ready: bool,
}

fn ticket(c: &Connection, life: LifeId, role: Role, version: i64) -> Result<Ticket, HostError> {
    let raw: String = c
        .query_row(
            "SELECT record FROM model_tasks WHERE life=?1 AND task=?2 AND version=?3",
            params![life.to_string(), role.slot(), version],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(StoreError::Stale)?;
    Ok(serde_json::from_str(&raw)?)
}

impl Ticket {
    fn verify(
        &self,
        id: Uuid,
        who: &EditorIdentity,
        registry: &Registry,
        c: &Connection,
        state: &Snapshot,
    ) -> Result<(), HostError> {
        if self.id != id
            || self.login != who.login
            || self.expires <= config::now()
            || self.tuning_version != Settings::tuning_version(c, state.birth().life_id)?
            || self.planner_version != state.global_model_binding().version
            || registry.get(&self.target.name) != Some(&self.target)
        {
            return Err(StoreError::Stale.into());
        }
        Ok(())
    }
}

async fn probe(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<Probe>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let expected = Some((x.life, x.role, x.version));
        let id = Uuid::new_v4();
        let model =
            authorized(&app, &who, expected, |c, registry, _, state| {
                let pin = registry
                    .get(&x.name)
                    .filter(|m| m.generation == x.generation)
                    .ok_or(StoreError::Stale)?;
                let model = match x.role {
                    Role::Planner => Settings::connect_scopes(c, x.life, pin, vec![], None, None)?,
                    Role::Replyer => Settings::connect_role("replyer", c, x.life, pin, vec![])?,
                    Role::Learner => Settings::connect_role("learner", c, x.life, pin, vec![])?,
                };
                let record = Ticket {
                    id,
                    login: who.login.clone(),
                    target: pin.clone(),
                    planner_version: state.global_model_binding().version,
                    tuning_version: Settings::tuning_version(c, x.life)?,
                    expires: config::now() + 900_000,
                    ready: false,
                };
                c.execute(
                "INSERT OR REPLACE INTO model_tasks(life,task,version,record) VALUES(?1,?2,?3,?4)",
                params![x.life.to_string(),x.role.slot(),x.version,serde_json::to_string(&record)?],
            )?;
                Ok(model.with_prompts(state.model_prompts()))
            })?;

        // No session lock, ledger transaction or conversation context during I/O.
        let start = std::time::Instant::now();
        let (preview, call) = if x.role == Role::Learner {
            model.probe_learner()
        } else {
            model.probe_chat(x.role == Role::Replyer)
        }
        .map_err(|_| HostError::Bad("模型试测失败。请检查服务、凭据和 JSON 回复格式。"))?;
        let latency = start.elapsed().as_millis() as u64;
        authorized(&app, &who, expected, |c, registry, _, state| {
            let mut t = ticket(c, x.life, x.role, x.version)?;
            t.verify(id, &who, registry, c, state)?;
            t.ready = true;
            c.execute(
                "UPDATE model_tasks SET record=?1 WHERE life=?2 AND task=?3",
                params![
                    serde_json::to_string(&t)?,
                    x.life.to_string(),
                    x.role.slot()
                ],
            )?;
            Ok(Json(json!({
                "life":x.life, "role":x.role, "version":x.version, "probe_id":id,
                "latency_ms":latency, "usage":call.usage, "returned_model":call.returned_model,
                "preview":preview
            })))
        })
    })
    .await
}

#[derive(Deserialize)]
struct Bind {
    life: LifeId,
    role: Role,
    version: i64,
    #[serde(flatten)]
    selection: Selection,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Selection {
    Direct {
        name: String,
        generation: String,
        planner_version: i64,
        tuning_version: i64,
    },
    // Preserve tested selections and explicit null (detach / inherit).
    Tested {
        #[serde(deserialize_with = "Option::deserialize")]
        probe_id: Option<Uuid>,
    },
}

async fn bind(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<Bind>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        authorized(
            &app,
            &who,
            Some((x.life, x.role, x.version)),
            |c, registry, db, state| {
                let planner = state.global_model_binding();
                let target = match x.selection {
                    Selection::Direct {
                        name,
                        generation,
                        planner_version,
                        tuning_version,
                    } => {
                        let pin = registry
                            .get(&name)
                            .filter(|m| m.provider != "local" && m.generation == generation)
                            .ok_or(StoreError::Stale)?;
                        if planner.version != planner_version
                            || Settings::tuning_version(c, x.life)? != tuning_version
                        {
                            return Err(StoreError::Stale.into());
                        }
                        // Validate the effective configuration locally without a provider call.
                        match x.role {
                            Role::Planner => {
                                Settings::connect_scopes(c, x.life, pin, vec![], None, None)?
                            }
                            Role::Replyer => {
                                Settings::connect_role("replyer", c, x.life, pin, vec![])?
                            }
                            Role::Learner => {
                                Settings::connect_role("learner", c, x.life, pin, vec![])?
                            }
                        };
                        Some(pin.clone())
                    }
                    Selection::Tested { probe_id: Some(id) } => {
                        let t = ticket(c, x.life, x.role, x.version)?;
                        t.verify(id, &who, registry, c, state)?;
                        if !t.ready {
                            return Err(StoreError::Stale.into());
                        }
                        Some(t.target)
                    }
                    Selection::Tested { probe_id: None } => None,
                };
                match x.role {
                    Role::Planner => {
                        let scope = &state.grants().first().ok_or(HostError::Forbidden)?.scope;
                        db.select_room_model_as(scope, x.version, target, &who, &WallClock)?;
                    }
                    Role::Learner => db.set_learner(
                        &who,
                        x.life,
                        x.version,
                        planner.version,
                        target,
                        &WallClock,
                    )?,
                    Role::Replyer => db.set_replyer(
                        &who,
                        x.life,
                        x.version,
                        planner.version,
                        target,
                        &WallClock,
                    )?,
                }
                c.execute(
                    "DELETE FROM model_tasks WHERE life=?1 AND task=?2",
                    params![x.life.to_string(), x.role.slot()],
                )?;
                visual_memory::synchronize(&app, c)?;
                view(c, db, registry)
            },
        )
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/model-tasks/chat", get(list))
        .route("/api/model-tasks/chat/probe", post(probe))
        .route("/api/model-tasks/chat/bind", post(bind))
}

/// Resolve both recipients in one settings transaction, before acquiring the
/// personality and visual inputs. Recheck the same pins before each request.
pub(super) fn resolve(
    app: &App,
    db: &mut Ledger,
    scope: &Scope,
) -> Result<(i64, Option<ApiModel>), HostError> {
    app.settings()?.with_registry(db, None, |c, registry, db| {
        let s = db.snapshot()?;
        let life = s.birth().life_id;
        let planner = s.model_binding(scope)?;
        let writer = s.replyer();
        let Some(pin) = planner.target else {
            if writer.target.is_some() {
                return Err(StoreError::Stale.into());
            }
            return Ok((planner.version, None));
        };
        let mut model = Settings::connect_pin(c, life, &pin, scope, None)?
            .with_prompts(s.model_prompts())
            .with_separate_learner(s.learner().target.is_some());
        if let Some(service) = search::resolve(app, c, &s, scope)? {
            model = model.with_search(service);
        }
        let platforms = app.platforms.clone();
        let source = scope.clone();
        let current = move || platforms.review_current(&source);
        let Some(target) = writer.target.clone() else {
            return Ok((planner.version, Some(model.with_chat_guard(current))));
        };
        if writer.invalidated || registry.get(&target.name) != Some(&target) {
            return Err(StoreError::Stale.into());
        }
        let second = Settings::connect_role("replyer", c, life, &target, vec![scope.clone()])?
            .with_prompts(s.model_prompts());
        model = model
            .with_replyer(writer.clone(), second)
            .map_err(|_| HostError::Forbidden)?;
        let tuning = config::ModelTuning::read(c, life)?;
        let planner_params = tuning.profile(c, &pin)?.effective(&tuning, None);
        let writer_params = tuning.profile(c, &target)?.chat_parameters(&tuning, true);
        let tuning_version = tuning.version;
        let dir = app.data.clone();
        let version = planner.version;
        let check = move || -> Result<bool, HostError> {
            Settings::open(&Settings::path(&dir))?.with_plugin_host(|c| {
                let s = Ledger::open_read_only(life_path(&dir))?.snapshot()?;
                let registered = Settings::registry(c)?;
                if s.birth().life_id != life
                    || s.global_model_binding().version != version
                    || s.replyer() != writer
                    || registered.get(&pin.name) != Some(&pin)
                    || registered.get(&target.name) != Some(&target)
                {
                    return Ok(false);
                }
                if Settings::tuning_version(c, life)? == tuning_version {
                    return Ok(true);
                }
                // A change to an unrelated service does not interrupt this turn.
                let current = config::ModelTuning::read(c, life)?;
                Ok(
                    current.profile(c, &pin)?.effective(&current, None) == planner_params
                        && current.profile(c, &target)?.chat_parameters(&current, true)
                            == writer_params,
                )
            })
        };
        Ok((
            version,
            Some(model.with_chat_guard(move || current() && check().unwrap_or(false))),
        ))
    })
}
