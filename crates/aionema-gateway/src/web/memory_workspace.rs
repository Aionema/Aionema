//! Scoped local review. Neither a search nor an index rebuild calls a provider.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::recall::{Browse, Erase};

fn access<T>(
    app: &App,
    who: &EditorIdentity,
    room: &str,
    owner: bool,
    work: impl FnOnce(&mut Ledger, &aionema_life::Scope, &rusqlite::Connection) -> Result<T, HostError>,
) -> Result<T, HostError> {
    if app.is_shadow() {
        return Err(HostError::Forbidden);
    }
    let mut db = app.ledger()?;
    app.settings()?.with_login(who, |c| {
        if owner
            && !c.query_row(
                "SELECT owner FROM operators WHERE name=?1",
                [&who.operator],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(HostError::Forbidden);
        }
        let scope = resolve(&db, room)?;
        let result = work(&mut db, &scope, c)?;
        config::Settings::login_expiry(c, who)?;
        Ok(result)
    })
}
async fn browse(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Query(query): Query<Browse>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
) -> Result<Json<Value>, HostError> {
    let graph = uri.path().ends_with("/graph");
    blocking(move || {
        access(&app, &who, &room, false, |db, scope, c| {
            db.check_life_operator(&who, &WallClock)?;
            let generation = visual_memory::workspace_generation(&app, c, db, scope)?;
            let mut page = db.browse_memory_with_visual(
                scope,
                &query,
                graph,
                generation.as_deref(),
                &WallClock,
            )?;
            page["room"] = json!(room);
            if db.head_revision()? != page["revision"].as_i64().ok_or(StoreError::Format)? {
                return Err(StoreError::Stale.into());
            }
            Ok(Json(page))
        })
    })
    .await
}

async fn media_status(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        access(&app, &who, &room, false, |db, scope, c| {
            db.check_life_operator(&who, &WallClock)?;
            let generation = visual_memory::workspace_generation(&app, c, db, scope)?;
            let token = db.workspace_media_token(scope, generation.as_deref(), &WallClock)?;
            Ok(Json(json!({"media_token":token})))
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    life: LifeId,
    revision: i64,
}

async fn rebuild(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(data): Json<Revision>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        access(&app, &who, &room, true, |db, scope, _| {
            db.check_life_operator(&who, &WallClock)?;
            db.rebuild_room_memory(scope, data.life, data.revision)?;
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}
async fn erase(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(data): Json<Erase>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        access(&app, &who, &room, true, |db, scope, c| {
            if data.id.starts_with("picture-")
                && visual_memory::workspace_generation(&app, c, db, scope)?.is_none()
            {
                return Err(StoreError::Stale.into());
            }
            db.erase_memory_source(&who, scope, &data, &WallClock)?;
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/rooms/{room}/long-term", get(browse))
        .route("/api/rooms/{room}/long-term/graph", get(browse))
        .route(
            "/api/rooms/{room}/long-term/media-status",
            get(media_status),
        )
        .route("/api/rooms/{room}/long-term/rebuild", post(rebuild))
        .route("/api/rooms/{room}/long-term/erase", post(erase))
}
