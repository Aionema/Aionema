//! Life-wide consent for new images. Verification of a model with a synthetic
//! probe alone never authorizes disclosure of a real message or attachment.
mod turn;

use super::*;
use aionema_life::LifeId;
use aionema_runtime::{
    provider::tasks::{ModelTask, TaskProbe},
    store::{binding::ModelRef, visual::VisualItem},
};
use model_tasks::TaskBindings;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub(super) use turn::{ImageJobs, plan};

#[derive(Serialize, Deserialize)]
struct Policy {
    version: i64,
    generation: Option<String>,
    services: String,
    semantic: bool,
    allow_direct: bool,
    daily_limit: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            version: 0,
            generation: None,
            services: String::new(),
            semantic: false,
            allow_direct: false,
            daily_limit: 100,
        }
    }
}

impl Policy {
    fn read(c: &Connection, life: LifeId) -> Result<Self, HostError> {
        let row: Option<String> = c
            .query_row(
                "SELECT record FROM visual_grants WHERE life=?1",
                [life.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(row
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default())
    }
    fn save(&mut self, c: &Connection, life: LifeId) -> Result<(), HostError> {
        self.version = self.version.checked_add(1).ok_or(StoreError::Stale)?;
        c.execute(
            "INSERT OR REPLACE INTO visual_grants VALUES(?1,?2)",
            params![life.to_string(), serde_json::to_string(self)?],
        )?;
        Ok(())
    }
    fn permits(&self, scope: &Scope) -> bool {
        self.generation.is_some() && (self.allow_direct || scope.audience == Audience::Group)
    }
}

type Target = (ModelRef, TaskProbe);

struct Services {
    life: LifeId,
    planner: Option<ModelRef>,
    planner_version: i64,
    vision: Option<Target>,
    embedding: Option<Target>,
}

impl Services {
    fn read(c: &Connection, db: &Ledger) -> Result<Self, HostError> {
        let state = db.snapshot()?;
        let life = state.birth().life_id;
        let binding = state.global_model_binding();
        let registry = config::Settings::registry(c)?;
        let planner = binding
            .target
            .filter(|t| t.provider != "local" && registry.get(&t.name) == Some(t));
        let tasks = TaskBindings::read(c, life)?;
        let target = |task| {
            tasks
                .verified(task)
                .map(|(pin, probe)| (pin.clone(), probe.clone()))
        };
        Ok(Self {
            life,
            planner,
            planner_version: binding.version,
            vision: target(ModelTask::Vision),
            embedding: target(ModelTask::TextEmbedding),
        })
    }
    fn token(&self, semantic: bool) -> Result<String, HostError> {
        // Exclude the preview, request time and usage: re-testing an unchanged
        // service does not change the approved recipients.
        let key = |target: &Target| {
            json!([
                target.0,
                target.1.fingerprint,
                target.1.returned_model,
                target.1.dimensions
            ])
        };
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([
                self.life,
                self.planner,
                self.planner_version,
                self.vision.as_ref().map(key),
                semantic.then(|| self.embedding.as_ref().map(key))
            ]))?)
        ))
    }
    fn current(&self, policy: &Policy) -> Result<bool, HostError> {
        Ok(self.planner.is_some()
            && self.vision.is_some()
            && (!policy.semantic || self.embedding.is_some())
            && self.token(policy.semantic)? == policy.services)
    }
    fn view(&self, db: &Ledger, policy: &Policy) -> Result<Json<Value>, HostError> {
        let stats = db.visual_stats(policy.generation.as_deref().unwrap_or(""), &WallClock)?;
        Ok(Json(
            json!({"life":self.life,"version":policy.version,"token":self.token(true)?,
            "enabled":policy.generation.is_some(),"semantic":policy.semantic,"allow_direct":policy.allow_direct,
            "daily_limit":policy.daily_limit,"vision":self.vision.as_ref().map(|t|&t.0.name),
            "embedding":self.embedding.as_ref().map(|t|&t.0.name),
            "planner":self.planner.as_ref().map(|p|&p.name),"stats":stats}),
        ))
    }
}

fn resolve_policy(
    c: &Connection,
    db: &mut Ledger,
    services: &Services,
) -> Result<Policy, HostError> {
    let mut policy = Policy::read(c, services.life)?;
    if policy.generation.is_some() && !services.current(&policy)? {
        db.reset_visual(None, &WallClock)?;
        policy.generation = None;
        policy.services.clear();
        policy.save(c, services.life)?;
    }
    Ok(policy)
}

/// Called in the same settings transaction as a service or binding change.
pub(super) fn synchronize(app: &App, c: &Connection) -> Result<(), HostError> {
    let mut db = app.ledger()?;
    let services = Services::read(c, &db)?;
    resolve_policy(c, &mut db, &services)?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    token: String,
    enabled: bool,
    semantic: bool,
    allow_direct: bool,
    daily_limit: u32,
    confirm: bool,
}

fn policy_view(
    app: &App,
    who: &EditorIdentity,
    update: Option<Update>,
) -> Result<Json<Value>, HostError> {
    model_tasks::with_operator(app, who, update.as_ref().map(|x| x.life), |c, _| {
        let owner: bool = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get(0),
        )?;
        if !owner {
            return Err(HostError::Forbidden);
        }
        let mut db = app.ledger()?;
        let services = Services::read(c, &db)?;
        let mut policy = resolve_policy(c, &mut db, &services)?;
        if let Some(x) = update {
            if x.version != policy.version || x.token != services.token(true)? {
                return Err(StoreError::Stale.into());
            }
            if !x.confirm {
                return Err(HostError::Forbidden);
            }
            if !(1..=10000).contains(&x.daily_limit) {
                return Err(HostError::Bad("每日调用上限应为 1 至 10000。"));
            }
            let enabled = policy.generation.is_some();
            if enabled == x.enabled
                && (!enabled
                    || (x.semantic == policy.semantic && x.allow_direct == policy.allow_direct))
            {
                if enabled && policy.daily_limit != x.daily_limit {
                    policy.daily_limit = x.daily_limit;
                    policy.save(c, services.life)?;
                }
                return services.view(&db, &policy);
            }
            policy.semantic = x.enabled && x.semantic;
            policy.allow_direct = x.enabled && x.allow_direct;
            policy.daily_limit = x.daily_limit;
            policy.services = services.token(policy.semantic)?;
            if x.enabled && !services.current(&policy)? {
                return Err(HostError::Bad(
                    "请先绑定规划模型，并试测和应用所需的视觉或文字向量服务。",
                ));
            }
            policy.generation = x.enabled.then(|| {
                format!(
                    "{}{}",
                    if policy.allow_direct { "" } else { "groups:" },
                    uuid::Uuid::new_v4()
                )
            });
            db.reset_visual(policy.generation.as_deref(), &WallClock)?;
            policy.save(c, services.life)?;
        }
        services.view(&db, &policy)
    })
}

async fn get(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || policy_view(&app, &who, None)).await
}
async fn update(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || policy_view(&app, &who, Some(data))).await
}

#[derive(Deserialize)]
struct Search {
    q: Option<String>,
    event: Option<String>,
}
async fn pictures(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Query(query): Query<Search>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let search = query.q.unwrap_or_default();
        if search.len() > 512 || query.event.as_ref().is_some_and(|s| s.len() > 512) {
            return Err(HostError::Bad("图片检索条件过长。"));
        }
        app.settings()?.with_login(&who, |c| {
            let services = Services::read(c, &db)?;
            let policy = resolve_policy(c, &mut db, &services)?;
            let mut rows: Vec<VisualItem> = vec![];
            if let Some(g) = policy
                .generation
                .as_deref()
                .filter(|_| policy.permits(&scope))
            {
                rows = if let Some(id) = query.event.as_deref().filter(|s| !s.is_empty()) {
                    db.lookup_picture(g, &scope, id)?.into_iter().collect()
                } else {
                    db.list_pictures(g, &scope, &search)?
                };
            }
            Ok(Json(json!({"life":services.life,"items":rows})))
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/visual-memory", axum::routing::get(get).post(update))
        .route("/api/rooms/{room}/pictures", axum::routing::get(pictures))
}
