//! Single-checkpoint inspection. This path never opens the Life for writes.
use super::*;
use aionema_runtime::store::recall::inspect::{Inspection, InspectionRequest, InspectionScope};

async fn inspect<T: Send + 'static>(
    app: App,
    who: EditorIdentity,
    room: String,
    operation: impl FnOnce(&Ledger, &EditorIdentity, &Scope) -> Result<T, StoreError> + Send + 'static,
) -> Result<Json<T>, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        let scope = resolve(&db, &room)?;
        let result = operation(&db, &who, &scope)?;
        // The middleware checked the original login. Recheck before returning
        // text without holding a settings lock across the scratch query.
        app.settings()?.with_login(&who, |_| Ok(Json(result)))
    })
    .await
}

pub(super) async fn bounds(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<Json<InspectionScope>, HostError> {
    inspect(app, who, room, |db, who, scope| {
        db.inspection_scope(who, scope, &WallClock)
    })
    .await
}

pub(super) async fn run(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(input): Json<InspectionRequest>,
) -> Result<Json<Inspection>, HostError> {
    inspect(app, who, room, move |db, who, scope| {
        db.inspect_memory(who, scope, &input, &WallClock)
    })
    .await
}
