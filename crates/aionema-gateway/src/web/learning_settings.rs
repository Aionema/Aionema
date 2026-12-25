//! A single learning policy for the active life, accessible without selecting a room.
use super::*;
use aionema_runtime::store::learning::{
    CategorySettings, GroupPlanning, LearningSettings, LifeLearningSettings, MemoryPreferences,
};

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
    #[serde(default, deserialize_with = "limit")]
    planning_round_limit: Option<u8>,
    #[serde(default, deserialize_with = "limit")]
    interpretation_threshold: Option<u8>,
    expression: CategorySettings,
    jargon: CategorySettings,
    sticker: CategorySettings,
    person: Option<CategorySettings>,
    memory: Option<CategorySettings>,
    preferences: Option<MemoryPreferences>,
    #[serde(default, deserialize_with = "planning")]
    group_planning: Option<GroupPlanning>,
}

// An omitted field belongs to an older form. An explicit null is not a policy.
fn limit<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<u8>, D::Error> {
    u8::deserialize(input).map(Some)
}
fn planning<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<GroupPlanning>, D::Error> {
    GroupPlanning::deserialize(input).map(Some)
}

pub(super) fn controls(settings: LearningSettings) -> Value {
    // The persisted encoding omits defaulted extensions. The UI needs every switch.
    json!({
        "expression": settings.expression, "jargon": settings.jargon,
        "sticker": settings.sticker, "person": settings.person, "memory": settings.memory,
        "preferences":settings.preferences,
        "group_planning":settings.group_planning,
        "planning_round_limit":settings.planning_round_limit,
        "interpretation_threshold":settings.interpretation_threshold,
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
                planning_round_limit: fields
                    .planning_round_limit
                    .unwrap_or(previous.planning_round_limit),
                interpretation_threshold: fields
                    .interpretation_threshold
                    .unwrap_or(previous.interpretation_threshold),
                expression: fields.expression,
                jargon: fields.jargon,
                sticker: fields.sticker,
                person: fields.person.unwrap_or(previous.person),
                memory: fields.memory.unwrap_or(previous.memory),
                preferences: fields.preferences.unwrap_or(previous.preferences),
                group_planning: fields.group_planning.unwrap_or(previous.group_planning),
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
