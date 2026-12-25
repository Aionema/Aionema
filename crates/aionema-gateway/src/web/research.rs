mod inspection;
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::editor::Edit;

async fn session(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        Ok(Json(
            json!({"session":db.editor_status(&who,&scope,&WallClock)?}),
        ))
    })
    .await
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Maintenance,
    Experiment,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    mode: Option<Mode>,
    experiment: Option<String>,
}
async fn start(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<Start>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        app.settings()?.with_login(&who, |_| {
            let until = config::now() + 1_800_000;
            let session = match (x.mode, x.experiment) {
                (None | Some(Mode::Maintenance), None) => {
                    db.enable_maintenance(&who, &scope, until, &WallClock)?
                }
                // Named requests from older clients must continue to save drafts.
                (None | Some(Mode::Experiment), Some(name)) => {
                    db.enable_editor(&who, &scope, &name, until, &WallClock)?
                }
                _ => return Err(HostError::Bad("请选择实时检修，或为独立实验填写名称。")),
            };
            Ok(Json(json!({"session":session})))
        })
    })
    .await
}
async fn close(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        db.disable_editor(&who, Some(&scope))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn catalog(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        Ok(Json(
            json!({"items":db.editor_catalog(&who,&scope,&WallClock)?.iter().map(catalog_item).collect::<Vec<_>>()}),
        ))
    })
    .await
}
async fn detail(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, id)): Route<(String, String)>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let mut detail = db.editor_detail(&who, &scope, &id, &WallClock)?;
        if let Some(item) = detail.get_mut("current") {
            if let Ok(learned) = serde_json::from_value::<aionema_runtime::Learned>(item.clone()) {
                *item = catalog_item(&learned);
            }
        }
        Ok(Json(detail))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    expected_version: u64,
    label: String,
    detail: String,
    reason: String,
    image: Option<String>,
}
async fn edit(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, id)): Route<(String, String)>,
    Json(x): Json<Patch>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let edit = Edit {
            expected_version: x.expected_version,
            label: x.label,
            detail: x.detail,
            reason: x.reason,
            image: decode(x.image)?,
        };
        app.settings()?.with_login(&who, |_| {
            let revision = db.edit_catalog(&who, &scope, &id, edit, &WallClock)?;
            let mut view = json!(revision);
            view["item"] = catalog_item(&revision.item);
            Ok(Json(view))
        })
    })
    .await
}
async fn media(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, id)): Route<(String, String)>,
) -> Result<Response, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let (mime, bytes) = db
            .edit_media(&who, &scope, &id, &WallClock)?
            .ok_or(HostError::NotFound)?;
        Ok(([(header::CONTENT_TYPE, mime)], Body::from(bytes)).into_response())
    })
    .await
}
#[derive(Deserialize)]
struct Prompt {
    text: String,
}
async fn context(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<Prompt>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let (input, trace) = db.preview_editor_input(&who, &scope, &x.text, &WallClock)?;
        Ok(Json(json!({"input":input,"assembly":trace})))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    text: String,
    id: String,
}
struct ResearchSender;
impl Sender for ResearchSender {
    fn send(&mut self, a: &Action) -> Receipt {
        Receipt::Delivered(format!("simulated/{}", a.idempotency_key()))
    }
}
impl aionema_runtime::SimulatedSender for ResearchSender {}
async fn trial(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<Probe>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let mut model = app
            .settings()?
            .model(&scope)?
            .ok_or(HostError::Bad("请先为当前会话选用模型服务"))?;
        Ok(Json(json!(db.editor_trial(
            &who,
            &scope,
            aionema_runtime::store::editor::Probe {
                sample: &x.id,
                invitation: &x.text
            },
            &WallClock,
            &mut model,
            &mut ResearchSender
        )?)))
    })
    .await
}
async fn preview(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, id)): Route<(String, String)>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        Ok(Json(json!(
            db.prepare_repair(&who, &scope, &id, &WallClock)?
        )))
    })
    .await
}
#[derive(Deserialize)]
struct Confirm {
    token: String,
    life_id: LifeId,
}
async fn apply(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, id)): Route<(String, String)>,
    Json(x): Json<Confirm>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        Ok(Json(json!(db.apply_repair(
            &who, &scope, &id, &x.token, x.life_id, &WallClock
        )?)))
    })
    .await
}
#[derive(Deserialize)]
struct CancelTicket {
    token: String,
}
async fn cancel(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(ticket): Json<CancelTicket>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        db.cancel_repair(&who, &scope, &ticket.token)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
fn prompts(
    app: &App,
    who: &EditorIdentity,
    room: &str,
    update: Option<aionema_runtime::store::prompts::Update>,
) -> Result<Json<Value>, HostError> {
    let mut db = app.ledger()?;
    let scope = resolve(&db, room)?;
    app.settings()?.with_login(who, |_| {
        Ok(Json(db.research_prompts(who, &scope, update, &WallClock)?))
    })
}
async fn prompt_view(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || prompts(&app, &who, &room, None)).await
}
async fn prompt_write(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(data): Json<aionema_runtime::store::prompts::Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || prompts(&app, &who, &room, Some(data))).await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/rooms/{room}/research", get(session))
        .route(
            "/api/rooms/{room}/research/prompts",
            get(prompt_view).post(prompt_write),
        )
        .route("/api/rooms/{room}/research/start", post(start))
        .route("/api/rooms/{room}/research/close", post(close))
        .route("/api/rooms/{room}/research/catalog", get(catalog))
        .route(
            "/api/rooms/{room}/research/catalog/{id}",
            get(detail).patch(edit),
        )
        .route("/api/rooms/{room}/research/media/{id}", get(media))
        .route("/api/rooms/{room}/research/context", post(context))
        .route(
            "/api/rooms/{room}/research/memory-inspection",
            get(inspection::bounds).post(inspection::run),
        )
        .route("/api/rooms/{room}/research/trial", post(trial))
        .route(
            "/api/rooms/{room}/research/repair/{id}/preview",
            post(preview),
        )
        .route("/api/rooms/{room}/research/repair/{id}/apply", post(apply))
        .route("/api/rooms/{room}/research/repair/cancel", post(cancel))
}
