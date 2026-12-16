//! A deployment owner can authorize a frozen batch of historical pictures.
//! New messages keep using the normal turn path while the batch is staged.
mod worker;

use super::*;
use aionema_runtime::store::visual::rebuild::{GrantSpec, Job};

impl Policy {
    fn rebuild_grant(&self) -> Result<GrantSpec, HostError> {
        Ok(GrantSpec {
            generation: self
                .generation
                .clone()
                .ok_or(HostError::Bad("请先启用图文记忆。"))?,
            image_generation: self.image_generation().map(str::to_owned),
            semantic: self.semantic,
            daily_limit: self.daily_limit,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    version: i64,
    token: String,
    room: String,
    limit: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    id: String,
    version: i64,
    #[serde(default)]
    confirm: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    Preview(Selection),
    Start {
        #[serde(flatten)]
        selection: Selection,
        receipt: String,
        #[serde(default)]
        confirm: bool,
    },
    Pause(Control),
    Resume(Control),
    Cancel(Control),
    Retry(Control),
}

#[derive(Deserialize)]
struct Change {
    life: LifeId,
    #[serde(flatten)]
    action: Action,
}

fn view(
    db: &Ledger,
    policy: &Policy,
    life: LifeId,
    job: Option<Job>,
) -> Result<Json<Value>, HostError> {
    let job = job.map(|job| {
        json!({
            "id":job.id, "room":room_id(&job.scope), "limit":job.limit,
            "version":job.version, "status":job.status, "total":job.total,
            "done":job.done, "failed":job.failed, "skipped":job.skipped,
            "used":job.used, "error":job.error,
        })
    });
    let stats = db.visual_stats(policy.generation.as_deref().unwrap_or(""), &WallClock)?;
    Ok(Json(json!({"life":life,"job":job,"stats":stats})))
}

impl Selection {
    fn resolve(
        &self,
        db: &Ledger,
        policy: &Policy,
        services: &Services,
    ) -> Result<Scope, HostError> {
        if self.version != policy.version || self.token != services.token(true, true)? {
            return Err(StoreError::Stale.into());
        }
        if !(1..=1000).contains(&self.limit) {
            return Err(HostError::Bad("请选择最近 1 至 1000 张图片。"));
        }
        let scope = resolve(db, &self.room)?;
        if !policy.permits(&scope) {
            return Err(HostError::Forbidden);
        }
        Ok(scope)
    }
}

fn request(
    app: &App,
    who: &EditorIdentity,
    change: Option<Change>,
) -> Result<Json<Value>, HostError> {
    let expected = change.as_ref().map(|x| x.life);
    let response = model_tasks::with_operator(app, who, expected, |c, life| {
        require_owner(c, who)?;
        let mut db = app.ledger()?;
        let services = Services::read(app, c, &db)?;
        let policy = resolve_policy(c, &mut db, &services)?;
        let Some(change) = change else {
            return view(&db, &policy, life, db.rebuild_job()?);
        };
        let grant = policy.rebuild_grant()?;
        let job = match change.action {
            Action::Preview(selection) => {
                let scope = selection.resolve(&db, &policy, &services)?;
                let preview = db.rebuild_preview(&grant, &scope, selection.limit, &WallClock)?;
                let mut data = serde_json::to_value(preview)?;
                data["room"] = json!(selection.room);
                for (field, target) in [
                    ("vision", services.vision.as_ref()),
                    (
                        "embedding",
                        services.embedding.as_ref().filter(|_| policy.semantic),
                    ),
                    (
                        "image_embedding",
                        services
                            .image_embedding
                            .as_ref()
                            .filter(|_| policy.image.is_some()),
                    ),
                ] {
                    data[field] = json!(target.map(|t| &t.0.name));
                    data["models"][field] = json!(target.map(|t| &t.0.model));
                }
                return Ok(Json(json!({"life":life,"preview":data})));
            }
            Action::Start {
                selection,
                receipt,
                confirm,
            } => {
                if !confirm {
                    return Err(HostError::Forbidden);
                }
                let scope = selection.resolve(&db, &policy, &services)?;
                if receipt.is_empty() || receipt.len() > 256 {
                    return Err(HostError::Bad("请先预览要重建的图片。"));
                }
                db.start_rebuild(&grant, &scope, selection.limit, &receipt, &WallClock)?
            }
            other => {
                let (action, control) = match other {
                    Action::Pause(x) => ("pause", x),
                    Action::Resume(x) => ("resume", x),
                    Action::Cancel(x) => ("cancel", x),
                    Action::Retry(x) => ("retry", x),
                    _ => unreachable!(),
                };
                if !control.confirm {
                    return Err(HostError::Forbidden);
                }
                db.control_rebuild(&grant, &control.id, control.version, action, &WallClock)?
            }
        };
        view(&db, &policy, life, Some(job))
    })?;
    if expected.is_some() && response.0["job"]["status"] == "running" {
        app.rebuild_ready.notify_one();
    }
    Ok(response)
}

async fn get(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || request(&app, &who, None)).await
}

async fn change(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(change): Json<Change>,
) -> Result<Json<Value>, HostError> {
    blocking(move || request(&app, &who, Some(change))).await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route(
        "/api/visual-memory/rebuild",
        axum::routing::get(get).post(change),
    )
}
