//! Deployment-owner controls for a Life-local numeric policy. Never resolve a
//! model provider or interpret uploaded data as a local path.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::recall::rerank::{Change, View};
use rusqlite::Connection;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    revision: String,
    change: Change,
}

fn owner(c: &Connection, who: &EditorIdentity) -> Result<(), HostError> {
    if c.query_row(
        "SELECT owner FROM operators WHERE name=?1",
        [&who.operator],
        |r| r.get::<_, bool>(0),
    )? {
        Ok(())
    } else {
        Err(HostError::Forbidden)
    }
}

async fn inspect(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<View>, HostError> {
    blocking(move || {
        model_tasks::with_operator(&app, &who, None, |c, life| {
            owner(c, &who)?;
            Ok(Json(app.ledger()?.local_reranker(life)?))
        })
    })
    .await
}

async fn save(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(update): Json<Update>,
) -> Result<Json<View>, HostError> {
    blocking(move || {
        model_tasks::with_operator(&app, &who, Some(update.life), |c, life| {
            owner(c, &who)?;
            let result = app
                .ledger()?
                .configure_reranker(life, &update.revision, update.change);
            match result {
                Ok(view) => Ok(Json(view)),
                Err(StoreError::Format) => {
                    Err(HostError::Bad("请核对本地重排模型的版本、字段和权重范围。"))
                }
                Err(error) => Err(error.into()),
            }
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/local-reranker", get(inspect).post(save))
        .layer(DefaultBodyLimit::max(32 * 1024))
}
