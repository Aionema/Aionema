//! A single learning policy for the active life, accessible without selecting a room.
use super::*;
use aionema_runtime::store::learning::{CategorySettings, LearningSettings, LifeLearningSettings};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    version: i64,
    settings: Incoming,
}

// Older clients only submit three categories. Never turn learning back on
// when a client saves a form that could not display a disabled switch.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Incoming {
    expression: CategorySettings,
    jargon: CategorySettings,
    sticker: CategorySettings,
    person: Option<CategorySettings>,
    memory: Option<CategorySettings>,
}

pub(super) fn controls(settings: LearningSettings) -> Value {
    // The persisted encoding omits defaulted extensions. The UI needs every switch.
    json!({
        "expression": settings.expression, "jargon": settings.jargon,
        "sticker": settings.sticker, "person": settings.person, "memory": settings.memory,
    })
}

fn view(policy: LifeLearningSettings) -> Json<Value> {
    let mut row = json!(policy);
    row["settings"] = controls(policy.settings);
    Json(row)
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
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = entry_scope(&db, room)?;
        Ok(view(db.snapshot()?.learning_settings(&scope)?))
    })
    .await
}

async fn write(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    room: Option<Route<String>>,
    Json(update): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = entry_scope(&db, room)?;
        app.settings()?.with_login(&who, |_| {
            let previous = db.snapshot()?.learning_settings(&scope)?.settings;
            let fields = update.settings;
            let settings = LearningSettings {
                expression: fields.expression,
                jargon: fields.jargon,
                sticker: fields.sticker,
                person: fields.person.unwrap_or(previous.person),
                memory: fields.memory.unwrap_or(previous.memory),
            };
            Ok(view(db.set_learning_settings(
                &who,
                &scope,
                update.version,
                settings,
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
