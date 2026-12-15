use super::*;
use aionema_runtime::{social::Mode, store::social::Purpose};

async fn list(
    State(app): State<App>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let snapshot = db.snapshot()?;
        Ok(Json(json!(snapshot.social_view(&scope)?)))
    })
    .await
}
#[derive(Deserialize)]
struct ChangeMode {
    mode: Mode,
}
async fn change_mode(
    State(app): State<App>,
    Route(room): Route<String>,
    Json(x): Json<ChangeMode>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        db.sharing_mode(&scope, x.mode, &WallClock)?;
        Ok(Json(json!({"mode":x.mode})))
    })
    .await
}
#[derive(Deserialize)]
struct Revoke {
    source: String,
    target: String,
    purpose: Purpose,
}
async fn revoke(
    State(app): State<App>,
    Route(room): Route<String>,
    Json(x): Json<Revoke>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let target = resolve(&db, &x.target)?;
        db.revoke_knowledge(&scope, &x.source, &target, x.purpose, &WallClock)?;
        Ok(Json(json!({"revoked":true})))
    })
    .await
}
#[derive(Deserialize)]
struct Forecast {
    source: String,
}
async fn predict(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<Forecast>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        if db
            .editor_status(&who, &scope, &WallClock)?
            .is_some_and(|session| session.mode == "experiment")
        {
            return Err(HostError::Bad("关闭研究分支后再预测日常会话"));
        }
        let id = db.predict_next(&scope, &x.source, config::now() + 3_600_000, &WallClock)?;
        Ok(Json(json!({"prediction":id})))
    })
    .await
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/rooms/{room}/social", get(list))
        .route("/api/rooms/{room}/social/mode", post(change_mode))
        .route("/api/rooms/{room}/social/revoke", post(revoke))
        .route("/api/rooms/{room}/social/predict", post(predict))
}
