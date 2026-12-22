//! Life-wide consent for new images and explicit, bounded historical grants.
//! A synthetic probe alone never authorizes disclosure of real attachments.
mod corrections;
mod rebuild;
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
use std::num::NonZeroU32;

pub(super) use turn::plan;

#[derive(Serialize, Deserialize)]
struct ImageGrant {
    generation: String,
    services: String,
}

pub(super) fn vision_output_tokens(
    c: &Connection,
    life: LifeId,
) -> Result<Option<NonZeroU32>, HostError> {
    Ok(Policy::read(c, life)?.vision_output_tokens)
}

#[derive(Serialize, Deserialize)]
struct Policy {
    #[serde(default)]
    vision_output_tokens: Option<NonZeroU32>,
    version: i64,
    generation: Option<String>,
    services: String,
    #[serde(default)]
    image: Option<ImageGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    learner: Option<(i64, ModelRef)>,
    semantic: bool,
    allow_direct: bool,
    #[serde(default)]
    first_frame: bool,
    daily_limit: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            version: 0,
            vision_output_tokens: None,
            generation: None,
            services: String::new(),
            image: None,
            learner: None,
            semantic: false,
            allow_direct: false,
            first_frame: false,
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
    fn image_generation(&self) -> Option<&str> {
        self.image.as_ref().map(|grant| grant.generation.as_str())
    }

    fn clear(&mut self) {
        self.generation = None;
        self.services.clear();
        self.image = None;
        self.learner = None;
        self.semantic = false;
        self.allow_direct = false;
        self.first_frame = false;
    }
}

type Target = (ModelRef, TaskProbe);

struct Services {
    prompts: aionema_runtime::store::prompts::Instructions,
    life: LifeId,
    planner: Option<ModelRef>,
    planner_version: i64,
    replyer: Option<ModelRef>,
    learner: Option<(i64, ModelRef)>,
    vision: Option<Target>,
    embedding: Option<Target>,
    image_embedding: Option<Target>,
}

impl Services {
    fn read(app: &App, c: &Connection, db: &Ledger) -> Result<Self, HostError> {
        let state = db.snapshot()?;
        Self::from_state(app, c, &state)
    }

    fn from_state(app: &App, c: &Connection, state: &Snapshot) -> Result<Self, HostError> {
        let life = state.birth().life_id;
        let binding = state.global_model_binding();
        let registry = config::Settings::registry(c)?;
        let planner = binding
            .target
            .filter(|t| t.provider != "local" && registry.get(&t.name) == Some(t));
        let learner = state.learner();
        let tasks = TaskBindings::for_app(app, c, state)?;
        let target = |task| {
            tasks
                .verified(task)
                .map(|(pin, probe)| (pin.clone(), probe.clone()))
        };
        Ok(Self {
            life,
            planner,
            planner_version: binding.version,
            prompts: state.model_prompts(),
            learner: learner
                .target
                .filter(|m| !learner.invalidated && registry.get(&m.name) == Some(m))
                .map(|m| (learner.version, m)),
            replyer: state
                .replyer()
                .target
                .filter(|pin| registry.get(&pin.name) == Some(pin)),
            vision: target(ModelTask::Vision),
            embedding: target(ModelTask::TextEmbedding),
            image_embedding: target(ModelTask::ImageEmbedding),
        })
    }
    fn token(&self, semantic: bool, image: bool) -> Result<String, HostError> {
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
        let mut recipients = vec![
            json!(self.life),
            json!(self.planner),
            json!(self.planner_version),
            json!(self.vision.as_ref().map(key)),
            json!(semantic.then(|| self.embedding.as_ref().map(key))),
            json!(image.then(|| self.image_embedding.as_ref().map(key))),
        ];
        // The full token protects the owner's preview. The learner gets its
        // own grant so changing it preserves the original visual index.
        if semantic && image {
            if let Some(learner) = &self.learner {
                recipients.push(json!({"learner":learner}));
            }
        }
        if image
            && self
                .image_embedding
                .as_ref()
                .is_some_and(|(pin, _)| pin.provider == "openai_compatible")
        {
            if let Some(query) = self.prompts.image_embedding_override() {
                recipients.push(json!({"image_query":query}));
            }
        }
        if let Some(writer) = &self.replyer {
            recipients.push(json!(writer));
        }
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&recipients)?)
        ))
    }
    fn current(&self, policy: &Policy) -> Result<bool, HostError> {
        Ok(self.planner.is_some()
            && self.vision.is_some()
            && (!policy.semantic || self.embedding.is_some())
            && self.token(policy.semantic, false)? == policy.services)
    }
    fn view(&self, c: &Connection, db: &Ledger, policy: &Policy) -> Result<Json<Value>, HostError> {
        let tuning = config::ModelTuning::read(c, self.life)?;
        let inherited = self
            .vision
            .as_ref()
            .map(|(pin, _)| tuning.vision_output_tokens(c, pin))
            .transpose()?;
        let stats = db.visual_stats(policy.generation.as_deref().unwrap_or(""), &WallClock)?;
        Ok(Json(
            json!({"life":self.life,"version":policy.version,"token":self.token(true,true)?,
            "enabled":policy.generation.is_some(),"semantic":policy.semantic,"allow_direct":policy.allow_direct,"first_frame":policy.first_frame,
            "daily_limit":policy.daily_limit,
            "vision_output_tokens":policy.vision_output_tokens,
            "inherited_vision_output_tokens":inherited,
            "vision":self.vision.as_ref().map(|t|&t.0.name),
            "embedding":self.embedding.as_ref().map(|t|&t.0.name),
            "local_embedding": self.embedding.as_ref().is_some_and(|t|t.0.provider == local_e5::PROVIDER),
            "image_embedding":self.image_embedding.as_ref().map(|t|&t.0.name),
            "image_semantic":policy.image.is_some(),
            "learner":self.learner.as_ref().map(|(_,p)|&p.name),
            "learner_current":self.learner==policy.learner,
            "planner":self.planner.as_ref().map(|p|&p.name),"replyer":self.replyer.as_ref().map(|p|&p.name),"stats":stats}),
        ))
    }
}

/// Only an intact visual grant and matching services can enrich a local
/// workspace. A stale policy is never repaired as a side effect of a read.
pub(super) fn workspace_generation(
    app: &App,
    c: &Connection,
    db: &Ledger,
    scope: &Scope,
) -> Result<Option<String>, HostError> {
    let Some(active) = db.visual_generations()?.0 else {
        return Ok(None);
    };
    let services = Services::read(app, c, db)?;
    let policy = Policy::read(c, services.life)?;
    Ok((policy.generation.as_ref() == Some(&active)
        && policy.permits(scope)
        && services.current(&policy)?)
    .then_some(active))
}

/// A newly assigned learning service needs its own visual recipient grant.
pub(super) fn learner_generation(
    app: &App,
    c: &Connection,
    db: &Ledger,
    scope: &Scope,
) -> Result<Option<String>, HostError> {
    let Some(active) = workspace_generation(app, c, db, scope)? else {
        return Ok(None);
    };
    let state = db.snapshot()?;
    let binding = state.learner();
    let approved = Policy::read(c, state.birth().life_id)?.learner;
    Ok(approved
        .filter(|(version, pin)| {
            !binding.invalidated
                && *version == binding.version
                && binding.target.as_ref() == Some(pin)
        })
        .map(|_| active))
}

/// Inspect the current allowance without resolving service credentials or
/// changing a stale grant. The usage row survives service and policy changes.
pub(super) fn budget(
    app: &App,
    c: &Connection,
    db: &Ledger,
    state: &Snapshot,
    clock: &impl Clock,
) -> Result<Value, HostError> {
    let policy = Policy::read(c, state.birth().life_id)?;
    let active = policy.generation.is_some()
        && db.visual_generations()?.0 == policy.generation
        && Services::from_state(app, c, state)?.current(&policy)?;
    let stats = db.visual_stats(policy.generation.as_deref().unwrap_or(""), clock)?;
    Ok(json!({"used":stats.today, "limit":policy.daily_limit, "enabled":active}))
}

fn resolve_policy(
    c: &Connection,
    db: &mut Ledger,
    services: &Services,
) -> Result<Policy, HostError> {
    let mut policy = Policy::read(c, services.life)?;
    // Settings and the ledger can be interrupted between local commits.
    // Resolve mismatches by retiring the narrower permission where possible.
    let (active, image) = db.visual_generations()?;
    if active != policy.generation || (active.is_some() && !services.current(&policy)?) {
        db.reset_visual(None, &WallClock)?;
        policy.clear();
        policy.save(c, services.life)?;
    } else if let Some(generation) = active.filter(|_| image.is_some() || policy.image.is_some()) {
        let token = services.token(false, true)?;
        if image.as_deref() == policy.image_generation()
            && services.image_embedding.is_some()
            && policy
                .image
                .as_ref()
                .is_some_and(|grant| grant.services == token)
        {
            return Ok(policy);
        }
        db.reset_image_index(&generation, None, &WallClock)?;
        policy.image = None;
        policy.save(c, services.life)?;
    }
    Ok(policy)
}

/// Called in the same settings transaction as a service or binding change.
pub(super) fn synchronize(app: &App, c: &Connection) -> Result<(), HostError> {
    let mut db = app.ledger()?;
    let services = Services::read(app, c, &db)?;
    resolve_policy(c, &mut db, &services)?;
    dense_memory::synchronize(app, &mut db, c)
}

fn token_update<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<u32>>, D::Error> {
    Option::<u32>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    // Omission preserves the current override. Explicit null restores inheritance.
    #[serde(default, deserialize_with = "token_update")]
    vision_output_tokens: Option<Option<u32>>,
    life: LifeId,
    version: i64,
    token: String,
    enabled: bool,
    semantic: bool,
    #[serde(default)]
    image_semantic: bool,
    first_frame: Option<bool>,
    allow_direct: bool,
    daily_limit: u32,
    confirm: bool,
}

pub(super) fn require_owner(c: &Connection, who: &EditorIdentity) -> Result<(), HostError> {
    let owner: bool = c.query_row(
        "SELECT owner FROM operators WHERE name=?1",
        [&who.operator],
        |r| r.get(0),
    )?;
    if !owner {
        return Err(HostError::Forbidden);
    }
    Ok(())
}

fn policy_view(
    app: &App,
    who: &EditorIdentity,
    update: Option<Update>,
) -> Result<Json<Value>, HostError> {
    model_tasks::with_operator(app, who, update.as_ref().map(|x| x.life), |c, _| {
        require_owner(c, who)?;
        let mut db = app.ledger()?;
        let services = Services::read(app, c, &db)?;
        let mut policy = resolve_policy(c, &mut db, &services)?;
        if let Some(x) = update {
            if x.version != policy.version || x.token != services.token(true, true)? {
                return Err(StoreError::Stale.into());
            }
            if !(1..=10000).contains(&x.daily_limit) {
                return Err(HostError::Bad("每日调用上限应为 1 至 10000。"));
            }
            let output_tokens = match x.vision_output_tokens {
                None => policy.vision_output_tokens,
                Some(None) => None,
                Some(Some(n @ 1..=131072)) => NonZeroU32::new(n),
                Some(Some(_)) => {
                    return Err(HostError::Bad(
                        "图片理解输出上限应为 1 至 131072 个 Token。",
                    ));
                }
            };
            let enabled = policy.generation.is_some();
            let first_frame = x.enabled && x.first_frame.unwrap_or(policy.first_frame);
            // A budget edit must never renew a grant, add a recipient, or
            // discard an index. All changes to access still need confirmation.
            if x.vision_output_tokens.is_some()
                && x.enabled == enabled
                && x.semantic == policy.semantic
                && x.image_semantic == policy.image.is_some()
                && x.allow_direct == policy.allow_direct
                && first_frame == policy.first_frame
                && x.daily_limit == policy.daily_limit
                && !x.confirm
            {
                if policy.vision_output_tokens != output_tokens {
                    policy.vision_output_tokens = output_tokens;
                    policy.save(c, services.life)?;
                }
                return services.view(c, &db, &policy);
            }
            if !x.confirm {
                return Err(HostError::Forbidden);
            }
            let reset = enabled != x.enabled
                || (policy.first_frame && !first_frame)
                || (enabled
                    && (x.semantic != policy.semantic || x.allow_direct != policy.allow_direct));
            let image_changed = x.image_semantic != policy.image.is_some();
            if !reset
                && output_tokens == policy.vision_output_tokens
                && (!enabled
                    || (!image_changed
                        && policy.learner == services.learner
                        && policy.daily_limit == x.daily_limit
                        && first_frame == policy.first_frame))
            {
                return services.view(c, &db, &policy);
            }
            if x.enabled && x.image_semantic && services.image_embedding.is_none() {
                return Err(HostError::Bad("请先试测并应用图片向量服务。"));
            }
            policy.semantic = x.enabled && x.semantic;
            policy.allow_direct = x.enabled && x.allow_direct;
            policy.first_frame = first_frame;
            policy.daily_limit = x.daily_limit;
            policy.vision_output_tokens = output_tokens;
            policy.learner = services.learner.clone();
            policy.services = services.token(policy.semantic, false)?;
            if x.enabled && !services.current(&policy)? {
                return Err(HostError::Bad(
                    "请先绑定规划模型，并试测和应用所需的视觉或文字向量服务。",
                ));
            }
            if reset {
                policy.generation = x.enabled.then(|| {
                    format!(
                        "{}{}",
                        if policy.allow_direct { "" } else { "groups:" },
                        uuid::Uuid::new_v4()
                    )
                });
                db.reset_visual(policy.generation.as_deref(), &WallClock)?;
            }
            if !x.enabled {
                policy.clear();
            } else if reset || image_changed {
                policy.image = if x.image_semantic {
                    Some(ImageGrant {
                        services: services.token(false, true)?,
                        generation: uuid::Uuid::new_v4().to_string(),
                    })
                } else {
                    None
                };
                if image_changed || policy.image.is_some() {
                    db.reset_image_index(
                        policy.generation.as_deref().ok_or(StoreError::Stale)?,
                        policy.image_generation(),
                        &WallClock,
                    )?;
                }
            }
            policy.save(c, services.life)?;
        }
        services.view(c, &db, &policy)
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
#[serde(deny_unknown_fields)]
struct Description {
    life: LifeId,
    source_version: i64,
    event: String,
    from_subject: bool,
    digest: String,
}

/// Read only the current, authorized observation for this line. A reply
/// and its incoming message can share an event but carry different media.
async fn description(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    Query(q): Query<Description>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        app.settings()?.with_login(&who, |c| {
            let state = db.snapshot()?;
            let scope = resolve_state(&state, &room)?;
            let access = state.source_access(&scope)?;
            if q.life != state.birth().life_id || q.source_version != access.version {
                return Err(StoreError::Stale.into());
            }
            if state.is_shadow()
                || state.lifecycle() == Lifecycle::Terminated
                || access.mode == Mode::Disabled
                || state.room_deleted(&scope)
            {
                return Err(HostError::Forbidden);
            }
            let visible = state.dialogue(&scope).iter().any(|line| {
                line.event == q.event
                    && line.from_subject == q.from_subject
                    && !line.quote_unavailable
                    && line.media.as_ref().is_some_and(|m| m.digest == q.digest)
            });
            if !visible {
                return Err(HostError::NotFound);
            }
            let sticker = state.catalog(&scope).into_iter().find(|item| {
                access.mode == Mode::Active
                    && item.kind == aionema_runtime::LearnedKind::Sticker
                    && item
                        .media
                        .as_ref()
                        .is_some_and(|media| media.digest == q.digest)
                    && (q.from_subject || item.evidence.contains(&q.event))
            });
            let mut observed = None;
            if let Some(generation) = workspace_generation(&app, c, &db, &scope)? {
                let events: &[String] = if q.from_subject {
                    sticker.as_ref().map_or(&[], |item| &item.evidence)
                } else {
                    std::slice::from_ref(&q.event)
                };
                for event in events {
                    if let Some(item) = db
                        .lookup_picture(&generation, &scope, event)?
                        .filter(|item| item.digest == q.digest)
                    {
                        observed = Some(json!({"picture": item.picture, "version": item.version}));
                        break;
                    }
                }
            }
            if db.head_revision()? != state.revision() {
                return Err(StoreError::Stale.into());
            }
            Ok(Json(json!({
                "life":q.life, "room":room, "source_version":q.source_version,
                "event":q.event, "from_subject":q.from_subject, "digest":q.digest,
                "observation":observed,
                "sticker":sticker.map(|s| json!({"label":s.label,"detail":s.detail}))
            })))
        })
    })
    .await
}

#[derive(Deserialize)]
struct Search {
    q: Option<String>,
    event: Option<String>,
    similar: Option<String>,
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
        if search.len() > 512
            || query.event.as_ref().is_some_and(|s| s.len() > 512)
            || query.similar.as_ref().is_some_and(|s| s.len() > 512)
        {
            return Err(HostError::Bad("图片检索条件过长。"));
        }
        if query
            .similar
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || query.event.is_some() || !search.is_empty())
        {
            return Err(HostError::Bad("请单独选择一张图片进行检索。"));
        }
        app.settings()?.with_login(&who, |c| {
            let services = Services::read(&app, c, &db)?;
            let policy = resolve_policy(c, &mut db, &services)?;
            let mut rows: Vec<VisualItem> = vec![];
            if let Some(g) = policy
                .generation
                .as_deref()
                .filter(|_| policy.permits(&scope))
            {
                rows = if let Some(id) = query.similar.as_deref() {
                    db.similar_pictures(g, &scope, id)?
                } else if let Some(id) = query.event.as_deref().filter(|s| !s.is_empty()) {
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
        .merge(corrections::routes())
        .merge(rebuild::routes())
        .route("/api/visual-memory", axum::routing::get(get).post(update))
        .route(
            "/api/rooms/{room}/media-description",
            axum::routing::get(description),
        )
        .route("/api/rooms/{room}/pictures", axum::routing::get(pictures))
}
