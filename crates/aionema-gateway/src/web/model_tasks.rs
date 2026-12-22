//! Life-wide model assignments. Network probes use fixed synthetic inputs.

use super::*;
use crate::config::{ModelTuning, Settings};
use aionema_life::LifeId;
use aionema_runtime::{
    provider::{
        ProviderError,
        tasks::{ModelTask, TaskProbe},
    },
    store::binding::ModelRef,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
struct Binding {
    name: String,
    generation: String,
    probe: TaskProbe,
    #[serde(default)]
    invalidated: bool,
}

#[derive(Serialize, Deserialize)]
struct Attempt {
    id: Uuid,
    name: String,
    generation: String,
    at: i64,
    probe: Option<TaskProbe>,
    error: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Item {
    #[serde(skip)]
    version: i64,
    binding: Option<Binding>,
    last: Option<Attempt>,
}

struct Service {
    pin: ModelRef,
    fingerprints: BTreeMap<ModelTask, String>,
}

/// Read inside the host settings transaction for the active native life.
pub(super) struct TaskBindings {
    life: LifeId,
    services: BTreeMap<String, Service>,
    items: BTreeMap<ModelTask, Item>,
    local_e5: Option<local_e5::Profile>,
}

impl TaskBindings {
    pub(super) fn read(c: &Connection, life: LifeId) -> Result<Self, HostError> {
        let mut services = BTreeMap::new();
        let tuning = ModelTuning::read(c, life)?;
        for (name, pin) in Settings::registry(c)? {
            let profile = tuning.profile(c, &pin)?;
            let mut fingerprints = BTreeMap::new();
            for task in ModelTask::ALL {
                if let Some(hash) = profile.fingerprint(&tuning, task)? {
                    fingerprints.insert(task, hash);
                }
            }
            services.insert(name, Service { pin, fingerprints });
        }
        let mut items = BTreeMap::new();
        let mut query =
            c.prepare("SELECT version,record FROM model_tasks WHERE life=?1 AND task=?2")?;
        for task in ModelTask::ALL {
            let row: Option<(i64, String)> = query
                .query_row(params![life.to_string(), task.as_str()], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            let item = match row {
                Some((version, record)) => Item {
                    version,
                    ..serde_json::from_str(&record)?
                },
                None => Item::default(),
            };
            items.insert(task, item);
        }
        Ok(Self {
            life,
            services,
            items,
            local_e5: None,
        })
    }

    pub(super) fn for_app(app: &App, c: &Connection, state: &Snapshot) -> Result<Self, HostError> {
        let mut tasks = Self::read(c, state.birth().life_id)?;
        if let Some(mut local) = local_e5::available(app, state) {
            // Profile names are user-defined. Never replace or mask a real
            // provider, even if its display label matches the built-in model.
            let name = local.pin.name.clone();
            for suffix in 2.. {
                if !tasks.services.contains_key(&local.pin.name) {
                    break;
                }
                local.pin.name = format!("{name} ({suffix})");
            }
            tasks.services.insert(
                local.pin.name.clone(),
                Service {
                    pin: local.pin.clone(),
                    fingerprints: BTreeMap::from([(
                        ModelTask::TextEmbedding,
                        local.fingerprint.clone(),
                    )]),
                },
            );
            tasks.local_e5 = Some(local);
        }
        Ok(tasks)
    }

    pub(super) fn local_model(&self) -> Option<Value> {
        let local = self.local_e5.as_ref()?;
        let mut model = json!(local);
        model["assigned"] = json!(
            self.verified(ModelTask::TextEmbedding)
                .is_some_and(|(pin, _)| pin == &local.pin)
        );
        Some(model)
    }

    fn service(
        &self,
        task: ModelTask,
        name: &str,
        generation: &str,
    ) -> Result<&Service, HostError> {
        let service = self
            .services
            .get(name)
            .filter(|s| s.pin.generation == generation)
            .ok_or(StoreError::Stale)?;
        if !service.fingerprints.contains_key(&task) {
            return Err(HostError::Bad("请选择支持这项任务的模型接口。"));
        }
        Ok(service)
    }

    fn matches(&self, task: ModelTask, binding: &Binding) -> Option<&ModelRef> {
        if binding.invalidated {
            return None;
        }
        let service = self
            .service(task, &binding.name, &binding.generation)
            .ok()?;
        if service.pin.provider == local_e5::PROVIDER
            && (binding.probe.dimensions != Some(local_e5::DIMENSIONS)
                || binding.probe.returned_model.as_ref() != Some(&service.pin.model))
        {
            return None;
        }
        binding
            .probe
            .matches(task, service.fingerprints.get(&task)?)
            .then_some(&service.pin)
    }

    /// Retire only affected assignments and attempts, even if a later edit restores
    /// the old values. An in-flight probe cannot publish a result for an old revision.
    pub(super) fn invalidate_changed(mut self, c: &Connection) -> Result<(), HostError> {
        let after = Self::read(c, self.life)?;
        for task in ModelTask::ALL {
            let changed = |name: &str| {
                self.services
                    .get(name)
                    .map(|s| (&s.pin.generation, s.fingerprints.get(&task)))
                    != after
                        .services
                        .get(name)
                        .map(|s| (&s.pin.generation, s.fingerprints.get(&task)))
            };
            let Some(item) = self.items.get_mut(&task) else {
                continue;
            };
            let mut dirty = false;
            if let Some(binding) = &mut item.binding {
                if !binding.invalidated && changed(&binding.name) {
                    binding.invalidated = true;
                    dirty = true;
                }
            }
            if let Some(last) = &mut item.last {
                if last.error.is_none() && (changed(&last.name) || (dirty && last.probe.is_none()))
                {
                    last.probe = None;
                    last.error = Some("任务参数已变化，请重新测试。".into());
                    dirty = true;
                }
            }
            if dirty {
                item.version = item.version.checked_add(1).ok_or(StoreError::Stale)?;
                self.persist(c, task)?;
            }
        }
        Ok(())
    }

    /// Only a current, tested profile can be resolved. The host checks evidence access
    /// and disclosure permission separately for each source before connecting it.
    pub(super) fn verified(&self, task: ModelTask) -> Option<(&ModelRef, &TaskProbe)> {
        let binding = self.items.get(&task)?.binding.as_ref()?;
        Some((self.matches(task, binding)?, &binding.probe))
    }

    fn edit(&mut self, task: ModelTask, expected: i64) -> Result<&mut Item, HostError> {
        let item = self
            .items
            .get_mut(&task)
            .filter(|item| item.version == expected)
            .ok_or(StoreError::Stale)?;
        item.version = expected.checked_add(1).ok_or(StoreError::Stale)?;
        Ok(item)
    }

    // Both the version check and this write run in the same IMMEDIATE transaction.
    fn persist(&self, c: &Connection, task: ModelTask) -> Result<(), HostError> {
        let item = &self.items[&task];
        c.execute(
            "INSERT INTO model_tasks(life,task,version,record) VALUES (?1,?2,?3,?4)
             ON CONFLICT(life,task) DO UPDATE SET version=excluded.version,record=excluded.record",
            params![
                self.life.to_string(),
                task.as_str(),
                item.version,
                serde_json::to_string(item)?
            ],
        )?;
        Ok(())
    }

    fn view(&self) -> Json<Value> {
        let profiles: Vec<_> = self
            .services
            .values()
            .map(|s| {
                json!({
                    "name":s.pin.name,"generation":s.pin.generation,"model":s.pin.model,
                    "provider":s.pin.provider,"tasks":s.fingerprints.keys().collect::<Vec<_>>()
                })
            })
            .collect();
        let items: Vec<_> = self
            .items
            .iter()
            .map(|(&task, item)| {
                let binding = item.binding.as_ref().map(|b| {
                    json!({
                        "name":b.name, "generation":b.generation, "probe":b.probe,
                        "valid":self.verified(task).is_some()
                    })
                });
                json!({"task":task,"version":item.version,"binding":binding,"last":item.last})
            })
            .collect();
        Json(
            json!({"life":self.life,"profiles":profiles,"items":items,"local_e5":self.local_model()}),
        )
    }
}

fn authorized<T>(
    app: &App,
    who: &EditorIdentity,
    expected: Option<LifeId>,
    work: impl FnOnce(&Connection, &mut TaskBindings) -> Result<T, HostError>,
) -> Result<T, HostError> {
    with_operator(app, who, expected, |c, life| {
        let state = app.ledger()?.snapshot()?;
        if state.birth().life_id != life {
            return Err(StoreError::Stale.into());
        }
        work(c, &mut TaskBindings::for_app(app, c, &state)?)
    })
}

pub(super) fn with_operator<T>(
    app: &App,
    who: &EditorIdentity,
    expected: Option<LifeId>,
    work: impl FnOnce(&Connection, LifeId) -> Result<T, HostError>,
) -> Result<T, HostError> {
    if app.is_shadow() {
        return Err(HostError::Forbidden);
    }
    let db = app.ledger()?;
    app.settings()?.with_login(who, |c| {
        let check = || -> Result<LifeId, HostError> {
            db.check_life_operator(who, &WallClock)?;
            let state = db.snapshot()?;
            if state.is_shadow() || state.lifecycle() != Lifecycle::Active {
                return Err(HostError::Forbidden);
            }
            let life = state.birth().life_id;
            if expected.is_some_and(|id| id != life) {
                return Err(StoreError::Stale.into());
            }
            Ok(life)
        };
        let result = work(c, check()?)?;
        if expected.is_some() {
            Settings::login_expiry(c, who)?;
            check()?;
        }
        Ok(result)
    })
}

async fn list(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || authorized(&app, &who, None, |_, tasks| Ok(tasks.view()))).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    life: LifeId,
    task: ModelTask,
    version: i64,
    name: String,
    generation: String,
}

fn diagnostic(task: ModelTask, error: ProviderError) -> String {
    match error {
        ProviderError::Timeout => "测试超时，请检查模型服务或延长超时时间。".into(),
        ProviderError::Transport => "连接失败，请检查服务地址和网络。".into(),
        ProviderError::Http(401 | 403) | ProviderError::Credential(_) => {
            "请检查密钥和模型访问权限。".into()
        }
        ProviderError::Http(429) => "服务限流，请稍后再试或检查账户额度。".into(),
        ProviderError::Http(status) => {
            format!("模型服务返回 HTTP {status}，请检查接口地址和模型名称。")
        }
        ProviderError::TooLarge => "服务响应超过大小上限。".into(),
        ProviderError::Response(_) if task == ModelTask::Vision => {
            "未收到有效描述，请检查模型是否支持图片输入和文字输出。".into()
        }
        ProviderError::Response(_) => "未收到有效向量，请检查嵌入模型和接口格式。".into(),
        ProviderError::Refused => "模型拒绝了测试样本。".into(),
        ProviderError::Incomplete => "模型输出中断，请检查输出长度限制。".into(),
        _ => "请检查模型服务配置和任务类型。".into(),
    }
}

async fn probe(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<Probe>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let id = Uuid::new_v4();
        let (model, version) = authorized(&app, &who, Some(x.life), |c, tasks| {
            let pin = tasks.service(x.task, &x.name, &x.generation)?.pin.clone();
            let item = tasks.edit(x.task, x.version)?;
            let state = app.ledger()?.snapshot()?;
            if state.birth().life_id != x.life {
                return Err(StoreError::Stale.into());
            }
            let model = local_e5::Runner::connect(&app, c, x.life, &pin, x.task, None)?
                .with_instructions(
                    state.model_prompts(),
                    visual_memory::vision_output_tokens(c, x.life)?,
                );
            item.last = Some(Attempt {
                id,
                name: x.name.clone(),
                generation: x.generation.clone(),
                at: config::now(),
                probe: None,
                error: None,
            });
            let version = item.version;
            tasks.persist(c, x.task)?;
            Ok((model, version))
        })?;

        // The claim is durable. Release both databases while waiting for the provider.
        let outcome = model.probe_task(x.task);
        authorized(&app, &who, Some(x.life), |c, tasks| {
            let service = tasks.service(x.task, &x.name, &x.generation)?;
            if outcome
                .as_ref()
                .is_ok_and(|probe| service.fingerprints.get(&x.task) != Some(&probe.fingerprint))
            {
                return Err(StoreError::Stale.into());
            }
            let attempt = tasks
                .items
                .get_mut(&x.task)
                .filter(|item| item.version == version)
                .and_then(|item| item.last.as_mut())
                .filter(|a| {
                    a.id == id
                        && a.name == x.name
                        && a.generation == x.generation
                        && a.probe.is_none()
                        && a.error.is_none()
                })
                .ok_or(StoreError::Stale)?;
            attempt.at = config::now();
            match outcome {
                Ok(probe) => attempt.probe = Some(probe),
                Err(_) if x.generation.starts_with("local-e5/") => {
                    attempt.error =
                        Some("本机 E5 试测失败，请核对 Ethos5M 授权、模型文件和推理设备。".into());
                }
                Err(error) => attempt.error = Some(diagnostic(x.task, error)),
            }
            tasks.persist(c, x.task)?;
            Ok(tasks.view())
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bind {
    life: LifeId,
    task: ModelTask,
    version: i64,
    // Clearing an assignment requires an explicit null.
    #[serde(deserialize_with = "Option::deserialize")]
    probe_id: Option<Uuid>,
}

async fn bind(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<Bind>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        authorized(&app, &who, Some(x.life), |c, tasks| {
            let binding = if let Some(id) = x.probe_id {
                let last = tasks.items[&x.task]
                    .last
                    .as_ref()
                    .filter(|a| a.id == id && a.error.is_none())
                    .ok_or(StoreError::Stale)?;
                let binding = Binding {
                    name: last.name.clone(),
                    generation: last.generation.clone(),
                    probe: last.probe.clone().ok_or(StoreError::Stale)?,
                    invalidated: false,
                };
                tasks.matches(x.task, &binding).ok_or(StoreError::Stale)?;
                Some(binding)
            } else {
                None
            };
            let item = tasks.edit(x.task, x.version)?;
            item.binding = binding;
            if let Some(pending) = item
                .last
                .as_mut()
                .filter(|a| a.probe.is_none() && a.error.is_none())
            {
                pending.error = Some("本次测试已取消。".into());
            }
            tasks.persist(c, x.task)?;
            visual_memory::synchronize(&app, c)?;
            Ok(tasks.view())
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/model-tasks", get(list))
        .route("/api/model-tasks/probe", post(probe))
        .route("/api/model-tasks/bind", post(bind))
}
