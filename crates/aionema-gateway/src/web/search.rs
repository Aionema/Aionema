//! Optional public web search. Only the owner can bind credentials. Approval,
//! request counters and the secret live in local operator settings, per Life.
use super::*;
use crate::config::Settings;
use aionema_life::LifeId;
use aionema_runtime::provider::search::{SearchHit, SearchService};
use axum::extract::rejection::JsonRejection;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

#[cfg(test)]
mod tests;
mod transport;

const BAD: HostError = HostError::Bad("请检查搜索服务、密钥和使用限制。");
const LIMIT: HostError = HostError::Bad("今天的搜索次数已用完，额度按 UTC 日期更新。");

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Provider {
    Tavily,
    Keenable,
    DeepSeek,
}
impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::Tavily => "tavily",
            Self::Keenable => "keenable",
            Self::DeepSeek => "deepseek",
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    provider: Provider,
    max_results: u8,
    max_rounds: u8,
    daily_limit: u16,
}

#[derive(Serialize, Deserialize)]
struct Binding {
    policy: Policy,
    generation: String,
    key: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Task {
    #[serde(skip)]
    version: i64,
    binding: Option<Binding>,
    day: i64,
    used: u16,
}

impl Task {
    fn read(c: &Connection, life: LifeId, version: Option<i64>) -> Result<Self, HostError> {
        let row: Option<(i64, String)> = c
            .query_row(
                "SELECT version,record FROM model_tasks WHERE life=?1 AND task='web_search'",
                [life.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let mut task = match row {
            Some((version, data)) => Task {
                version,
                ..serde_json::from_str(&data)?
            },
            None => Task::default(),
        };
        if version.is_some_and(|expected| expected != task.version) {
            return Err(StoreError::Stale.into());
        }
        let day = config::now().div_euclid(86_400_000);
        if day > task.day {
            task.day = day;
            task.used = 0;
        }
        Ok(task)
    }

    fn view(&self, life: LifeId) -> Json<Value> {
        Json(json!({"life":life,"version":self.version,"used":self.used,
            "binding":self.binding.as_ref().map(|b| b.policy)}))
    }

    // Always invoked under the settings writer. Rotating a key, switching a
    // service and disabling it never replenish the daily allowance.
    fn persist(&self, c: &Connection, life: LifeId) -> Result<(), HostError> {
        c.execute(
            "INSERT INTO model_tasks(life,task,version,record) VALUES(?1,'web_search',?2,?3)
             ON CONFLICT(life,task) DO UPDATE SET version=excluded.version,record=excluded.record",
            params![life.to_string(), self.version, serde_json::to_string(self)?],
        )?;
        Ok(())
    }

    fn reserve(mut self, c: &Connection, life: LifeId) -> Result<Binding, HostError> {
        let b = self.binding.as_ref().ok_or(StoreError::Stale)?;
        if self.used >= b.policy.daily_limit {
            return Err(LIMIT);
        }
        self.used += 1;
        self.persist(c, life)?;
        self.binding.ok_or(StoreError::Stale.into())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    binding: Option<Policy>,
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    life: LifeId,
    version: i64,
}

async fn get_task(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        model_library::owner(&app, &who, None, |c, life| {
            Ok(Task::read(c, life, None)?.view(life))
        })
    })
    .await
}

async fn bind(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<Update>, JsonRejection>,
) -> Result<Json<Value>, HostError> {
    // A JSON error can contain a field value. Never echo user input here.
    let Json(update) = body.map_err(|_| BAD)?;
    blocking(move || {
        model_library::owner(&app, &who, Some(update.life), |c, life| {
            let mut task = Task::read(c, life, Some(update.version))?;
            task.binding = if let Some(policy) = update.binding {
                if !(1..=5).contains(&policy.max_results)
                    || !(1..=5).contains(&policy.max_rounds)
                    || !(1..=1000).contains(&policy.daily_limit)
                {
                    return Err(BAD);
                }
                let key = update
                    .key
                    .or_else(|| {
                        task.binding
                            .take()
                            .filter(|b| b.policy.provider == policy.provider)
                            .map(|b| b.key)
                    })
                    .ok_or(BAD)?;
                if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic())
                {
                    return Err(BAD);
                }
                Some(Binding {
                    policy,
                    generation: Uuid::new_v4().to_string(),
                    key,
                })
            } else {
                if update.key.is_some() {
                    return Err(BAD);
                }
                None
            };
            task.version = task.version.checked_add(1).ok_or(StoreError::Stale)?;
            task.persist(c, life)?;
            app.ledger()?
                .chat_parameters_changed(&who, life, &WallClock)?;
            Ok(task.view(life))
        })
    })
    .await
}

async fn probe(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<Probe>, JsonRejection>,
) -> Result<Json<Value>, HostError> {
    let Json(test) = body.map_err(|_| BAD)?;
    blocking(move || {
        let pin = Some(test.version);
        let (b, prompts) = model_library::owner(&app, &who, Some(test.life), |c, life| {
            let state = app.ledger()?.snapshot()?;
            if state.birth().life_id != life {
                return Err(StoreError::Stale.into());
            }
            Ok((
                Task::read(c, life, pin)?.reserve(c, life)?,
                state.model_prompts(),
            ))
        })?;
        let started = std::time::Instant::now();
        let reply = transport::search(&b, prompts.search_sample());
        let latency = started.elapsed().as_millis() as u64;
        model_library::owner(&app, &who, Some(test.life), |c, life| {
            let task = Task::read(c, life, pin)?;
            if task
                .binding
                .as_ref()
                .is_none_or(|current| current.generation != b.generation)
            {
                return Err(StoreError::Stale.into());
            }
            let mut view = task.view(life);
            view.0["probe"] = match reply {
                Ok(items) => json!({"results":items.len(),"latency_ms":latency}),
                Err(kind) => json!({"failure":kind}),
            };
            Ok(view)
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/model-tasks/search", get(get_task))
        .route("/api/model-tasks/search/bind", post(bind))
        .route("/api/model-tasks/search/probe", post(probe))
}

struct Service {
    data: PathBuf,
    life: LifeId,
    scope: Scope,
    access: Access,
    planner: i64,
    writer: i64,
    platforms: Arc<platforms::Platforms>,
    version: i64,
    generation: String,
    policy: Policy,
}

pub(super) fn resolve(
    app: &App,
    c: &Connection,
    state: &Snapshot,
    scope: &Scope,
) -> Result<Option<Arc<dyn SearchService>>, HostError> {
    let life = state.birth().life_id;
    let task = Task::read(c, life, None)?;
    let Some(b) = task.binding else {
        return Ok(None);
    };
    let access = state.source_access(scope)?;
    if state.is_shadow()
        || state.lifecycle() != Lifecycle::Active
        || access.mode != Mode::Active
        || task.used >= b.policy.daily_limit
    {
        return Ok(None);
    }
    Ok(Some(Arc::new(Service {
        data: app.data.clone(),
        life,
        scope: scope.clone(),
        access,
        platforms: app.platforms.clone(),
        planner: state.global_model_binding().version,
        writer: state.replyer().version,
        version: task.version,
        generation: b.generation,
        policy: b.policy,
    })))
}

impl Service {
    fn checked<T>(
        &self,
        work: impl FnOnce(&Connection, Task) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        Settings::open(&Settings::path(&self.data))?.with_plugin_host(|c| {
            let task = Task::read(c, self.life, Some(self.version))?;
            let state = Ledger::open_read_only(life_path(&self.data))?.snapshot()?;
            if task
                .binding
                .as_ref()
                .is_none_or(|b| b.generation != self.generation)
                || !self.platforms.review_current(&self.scope)
                || state.birth().life_id != self.life
                || state.is_shadow()
                || state.lifecycle() != Lifecycle::Active
                || state.source_access(&self.scope)? != self.access
                || state.global_model_binding().version != self.planner
                || state.replyer().version != self.writer
            {
                return Err(StoreError::Stale.into());
            }
            work(c, task)
        })
    }
}

impl SearchService for Service {
    fn current(&self) -> bool {
        self.checked(|_, _| Ok(())).is_ok()
    }
    fn provider(&self) -> &'static str {
        self.policy.provider.name()
    }
    fn generation(&self) -> &str {
        &self.generation
    }
    fn max_rounds(&self) -> u8 {
        self.policy.max_rounds
    }
    fn search(&self, query: &str) -> Result<Vec<SearchHit>, String> {
        // Keenable can treat a URL as a fetch. Only accept search text here.
        let query = query.trim();
        if !aionema_runtime::provider::search::safe_query(query) {
            return Err("invalid search text".into());
        }
        let b = self
            .checked(|c, task| task.reserve(c, self.life))
            .map_err(|_| "search authorization or allowance unavailable")?;
        let hits = transport::search(&b, query)?;
        if !self.current() {
            return Err("search authorization expired".into());
        }
        Ok(hits)
    }
}
