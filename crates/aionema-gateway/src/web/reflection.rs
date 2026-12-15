use super::*;
use aionema_runtime::store::{
    reflection::{Kind, Spec},
    reflection_rules::RuleReflector,
};
use uuid::Uuid;

async fn list(
    State(app): State<App>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        Ok(Json(json!({"jobs":db.reflections(&scope,&WallClock)?})))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
    kind: Kind,
    topic: String,
    objects: Vec<String>,
    max_passages: Option<usize>,
}
fn daily(db: &mut Ledger, who: &EditorIdentity, scope: &Scope) -> Result<(), HostError> {
    if db
        .editor_status(who, scope, &WallClock)?
        .is_some_and(|session| session.mode == "experiment")
    {
        return Err(HostError::Bad("关闭研究分支后再调度日常反思任务"));
    }
    Ok(())
}
async fn queue(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<New>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        daily(&mut db, &who, &scope)?;
        let id = Uuid::new_v4().simple().to_string();
        db.queue_reflection(
            &scope,
            Spec {
                id: id.clone(),
                kind: x.kind,
                topic: x.topic,
                objects: x.objects,
                max_passages: x.max_passages.unwrap_or(2),
                expires_at: config::now() + 3_600_000,
            },
            &WallClock,
        )?;
        Ok(Json(json!({"id":id,"phase":"queued"})))
    })
    .await
}
#[derive(Deserialize)]
struct Run {
    provider: String,
}
async fn run_job(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, id)): Route<(String, String)>,
    Json(x): Json<Run>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        daily(&mut db, &who, &scope)?;
        let report = match x.provider.as_str() {
            "local" => {
                db.run_reflection(&scope, &id, &WallClock, &mut RuleReflector::Prioritized)?
            }
            "profile" => {
                let mut model = app
                    .settings()?
                    .model(&scope)?
                    .ok_or(HostError::Bad("请先为当前会话选用模型服务"))?;
                db.run_reflection(&scope, &id, &WallClock, &mut model)?
            }
            _ => return Err(HostError::Bad("unknown reflection provider")),
        };
        Ok(Json(json!(report)))
    })
    .await
}
async fn cancel(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, id)): Route<(String, String)>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        daily(&mut db, &who, &scope)?;
        Ok(Json(json!({"cancelled":db.cancel_reflection(&scope,&id)?})))
    })
    .await
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/rooms/{room}/reflections", get(list).post(queue))
        .route("/api/rooms/{room}/reflections/{id}/run", post(run_job))
        .route("/api/rooms/{room}/reflections/{id}/cancel", post(cancel))
}
