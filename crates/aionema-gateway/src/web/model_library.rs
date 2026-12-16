//! Owner-managed model library. The current registry remains the only source
//! of service pins for chat, probes, visual memory, comparisons and plugins.
use super::*;
use crate::config::{Settings, library};
use aionema_life::LifeId;
use aionema_runtime::provider::tasks::ModelTask;
use axum::extract::rejection::JsonRejection;
use rusqlite::Connection;
use std::collections::BTreeMap;

const INVALID: HostError = HostError::Bad("请检查供应商和模型字段。");

pub(super) fn owner<T>(
    app: &App,
    who: &EditorIdentity,
    expected: Option<LifeId>,
    op: impl FnOnce(&Connection, LifeId) -> Result<T, HostError>,
) -> Result<T, HostError> {
    model_tasks::with_operator(app, who, expected, |c, life| {
        let owner: bool = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get(0),
        )?;
        if !owner {
            return Err(HostError::Forbidden);
        }
        op(c, life)
    })
}

fn view(app: &App, c: &Connection, db: &Ledger, life: LifeId) -> Result<Json<Value>, HostError> {
    let state = db.snapshot()?;
    if state.birth().life_id != life {
        return Err(StoreError::Stale.into());
    }
    let registry = Settings::registry(c)?;
    let planner = state
        .global_model_binding()
        .target
        .filter(|m| registry.get(&m.name) == Some(m));
    let writer = state.replyer();
    let mut assigned = BTreeMap::<String, Vec<&str>>::new();
    if let Some(pin) = &planner {
        assigned
            .entry(pin.name.clone())
            .or_default()
            .push("planner");
        let learner = state.learner();
        if let Some(target) = learner
            .target
            .filter(|m| !learner.invalidated && registry.get(&m.name) == Some(m))
        {
            assigned.entry(target.name).or_default().push("learner");
        }
        if !writer.invalidated {
            let target = writer.target.as_ref().unwrap_or(pin);
            if registry.get(&target.name) == Some(target) {
                assigned
                    .entry(target.name.clone())
                    .or_default()
                    .push("replyer");
            }
        }
    }
    let tasks = model_tasks::TaskBindings::for_app(app, c, &state)?;
    for task in ModelTask::ALL {
        if let Some((pin, _)) = tasks.verified(task) {
            assigned
                .entry(pin.name.clone())
                .or_default()
                .push(task.as_str());
        }
    }
    let mut result = library::view(c, life, &assigned)?;
    result["local_e5"] = json!(tasks.local_model());
    Ok(Json(result))
}

async fn list(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        owner(&app, &who, None, |c, life| {
            view(&app, c, &app.ledger()?, life)
        })
    })
    .await
}

async fn edit(
    app: App,
    who: EditorIdentity,
    life: LifeId,
    update: impl FnOnce(&Connection) -> Result<(), HostError> + Send + 'static,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        owner(&app, &who, Some(life), |c, life| {
            let before = model_tasks::TaskBindings::read(c, life)?;
            update(c)?;
            before.invalidate_changed(c)?;
            let mut db = app.ledger()?;
            db.sync_model_registry(&Settings::registry(c)?, &WallClock)?;
            visual_memory::synchronize(&app, c)?;
            view(&app, c, &db, life)
        })
    })
    .await
}

async fn save_provider(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<library::ProviderEdit>, JsonRejection>,
) -> Result<Json<Value>, HostError> {
    let Json(input) = body.map_err(|_| INVALID)?;
    edit(app, who, input.life, move |c| {
        library::save_provider(c, input)
    })
    .await
}

async fn save_model(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<library::ModelEdit>, JsonRejection>,
) -> Result<Json<Value>, HostError> {
    let Json(input) = body.map_err(|_| INVALID)?;
    edit(app, who, input.life, move |c| library::save_model(c, input)).await
}

async fn remove_provider(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<library::RemoveProvider>, JsonRejection>,
) -> Result<Json<Value>, HostError> {
    let Json(input) = body.map_err(|_| INVALID)?;
    edit(app, who, input.life, move |c| {
        library::remove_provider(c, input)
    })
    .await
}

async fn remove_model(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<library::RemoveModel>, JsonRejection>,
) -> Result<Json<Value>, HostError> {
    let Json(input) = body.map_err(|_| INVALID)?;
    edit(app, who, input.life, move |c| {
        library::remove_model(c, input)
    })
    .await
}

async fn discover(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<library::Discover>, JsonRejection>,
) -> Result<Json<Value>, HostError> {
    let Json(input) = body.map_err(|_| INVALID)?;
    blocking(move || {
        let checked = || {
            owner(&app, &who, Some(input.life), |c, _| {
                library::account(c, &input.id, &input.generation)
            })
        };
        let account = checked()?;
        let mut result = account.discover()?;
        // Never hold a database lock across provider I/O. Reject a response
        // from a superseded credential or an expired owner session.
        checked()?;
        result["id"] = json!(input.id);
        result["generation"] = json!(input.generation);
        Ok(Json(result))
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/model-library", get(list))
        .route("/api/model-library/provider", post(save_provider))
        .route("/api/model-library/provider/remove", post(remove_provider))
        .route("/api/model-library/model", post(save_model))
        .route("/api/model-library/model/remove", post(remove_model))
        .route("/api/model-library/discover", post(discover))
        .layer(DefaultBodyLimit::max(32 * 1024))
}
