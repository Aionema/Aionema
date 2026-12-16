//! Deployer-only, two-step conversation erasure. The path is never enough
//! to authorize a write. The runtime verifies the exact preview in the transaction.
use super::*;
use aionema_runtime::store::room_cleanup::{Preview, Report};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Intent {
    Clear,
    Delete,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    action: Intent,
    preview: Preview,
}

fn owned<T>(
    app: &App,
    who: &EditorIdentity,
    id: &str,
    work: impl FnOnce(&mut Ledger, &Scope) -> Result<T, HostError>,
) -> Result<T, HostError> {
    if app.is_shadow() || who.expected_branch.is_some() {
        return Err(HostError::Forbidden);
    }
    app.settings()?.with_login(who, |tx| {
        let owner: bool = tx.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get(0),
        )?;
        if !owner {
            return Err(HostError::Forbidden);
        }
        let mut db = app.ledger()?;
        let scope = resolve(&db, id)?;
        work(&mut db, &scope)
    })
}

async fn preview(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(id): Route<String>,
) -> Result<Json<Preview>, HostError> {
    blocking(move || {
        owned(&app, &who, &id, |db, scope| {
            Ok(Json(db.preview_room_cleanup(&who, scope, &WallClock)?))
        })
    })
    .await
}

async fn confirm(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(id): Route<String>,
    Json(data): Json<Confirm>,
) -> Result<Json<Report>, HostError> {
    blocking(move || {
        let report = owned(&app, &who, &id, |db, scope| {
            if scope != &data.preview.scope {
                return Err(StoreError::Stale.into());
            }
            Ok(db.clean_room(
                &who,
                &data.preview,
                matches!(data.action, Intent::Delete),
                &WallClock,
            )?)
        })?;
        app.submissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, entry| !entry.retired_by(&id, data.preview.life, report.source_version));
        app.initiative_ready.notify_one();
        app.rebuild_ready.notify_one();
        Ok(Json(report))
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route("/api/rooms/{room}/cleanup", get(preview).post(confirm))
}
