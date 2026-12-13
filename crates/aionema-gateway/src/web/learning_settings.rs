//! A single learning policy for the active life, accessible without selecting a room.
use super::*;
use aionema_runtime::store::learning::{LearningSettings, LifeLearningSettings};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    version: i64,
    settings: LearningSettings,
}

fn entry_scope(db: &Ledger, room: Option<Route<String>>) -> Result<Scope, HostError> {
    if let Some(Route(id)) = room {
        return resolve(db, &id);
    }
    let state = db.snapshot()?;
    let grants = state.grants();
    // A restored life can have only platform rooms. The scope merely checks
    // membership in this ledger. All writes still require life-wide authority.
    grants
        .iter()
        .find(|grant| grant.scope.platform == "console" && grant.can_send)
        .or_else(|| grants.first())
        .map(|grant| grant.scope.clone())
        .ok_or(HostError::Forbidden)
}

async fn read(
    State(app): State<App>,
    room: Option<Route<String>>,
) -> Result<Json<LifeLearningSettings>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = entry_scope(&db, room)?;
        Ok(Json(db.snapshot()?.learning_settings(&scope)?))
    })
    .await
}

async fn write(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    room: Option<Route<String>>,
    Json(update): Json<Update>,
) -> Result<Json<LifeLearningSettings>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = entry_scope(&db, room)?;
        app.settings()?.with_login(&who, |_| {
            Ok(Json(db.set_learning_settings(
                &who,
                &scope,
                update.version,
                update.settings,
                &WallClock,
            )?))
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/learning-settings", get(read).post(write))
        .route("/api/rooms/{room}/learning-settings", get(read).post(write))
}
