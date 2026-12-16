//! Research-only picture edits. The preview assembles a local sample and
//! never invokes the chat model, the vector services, plugins or a sender.
use super::*;
use aionema_runtime::{EVENT_VERSION, Event, provider::tasks::Picture};

fn authorized<T>(
    app: &App,
    who: &EditorIdentity,
    room: &str,
    run: impl FnOnce(&mut Ledger, &Scope, LifeId) -> Result<T, HostError>,
) -> Result<T, HostError> {
    if who.expected_branch.is_none() || app.is_shadow() {
        return Err(HostError::Forbidden);
    }
    let mut db = app.ledger()?;
    let scope = resolve(&db, room)?;
    app.settings()?.with_login(who, |c| {
        let services = Services::read(app, c, &db)?;
        let policy = resolve_policy(c, &mut db, &services)?;
        if !policy.permits(&scope) {
            return Err(HostError::Forbidden);
        }
        run(&mut db, &scope, services.life)
    })
}

fn check_event(id: &str) -> Result<(), HostError> {
    if id.trim().is_empty() || id.len() > 512 {
        return Err(HostError::Bad("请选择一条图片消息。"));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    q: Option<String>,
    event: Option<String>,
}

fn detail(life: LifeId, value: impl Serialize) -> Result<Json<Value>, HostError> {
    let mut data = serde_json::to_value(value)?;
    data["life"] = json!(life);
    data["items"] = json!([data["item"]]);
    Ok(Json(data))
}

async fn pictures(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Query(query): Query<Search>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        authorized(&app, &who, &room, |db, scope, life| {
            let filter = query.q.as_deref().unwrap_or_default();
            if filter.len() > 512 {
                return Err(HostError::Bad("图片检索条件过长。"));
            }
            if let Some(id) = query.event {
                check_event(&id)?;
                if !filter.is_empty() {
                    return Err(HostError::Bad("请选择一条图片消息。"));
                }
                return detail(life, db.editor_picture(&who, scope, &id, &WallClock)?);
            }
            let items = db.editor_pictures(&who, scope, filter, &WallClock)?;
            Ok(Json(json!({"life":life,"items":items})))
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    event: String,
    expected_version: u64,
    picture: Picture,
    reason: String,
}

async fn edit(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(data): Json<Revision>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        authorized(&app, &who, &room, |db, scope, life| {
            check_event(&data.event)?;
            let revision = db.edit_picture(
                &who,
                scope,
                &data.event,
                data.expected_version,
                data.picture,
                &data.reason,
                &WallClock,
            )?;
            detail(life, revision)
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    event: String,
    expected_version: u64,
    text: String,
}

async fn context(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(data): Json<Sample>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        authorized(&app, &who, &room, |db, scope, life| {
            check_event(&data.event)?;
            if data.text.trim().is_empty() || data.text.len() > 2048 {
                return Err(HostError::Bad("请填写模拟问题，最多 2048 个 UTF-8 字节。"));
            }
            let revision = db.editor_picture(&who, scope, &data.event, &WallClock)?;
            if revision.item.version != data.expected_version {
                return Err(StoreError::Stale.into());
            }
            // Keep the sample to the selected observation. A branch draft must
            // never draw in other live messages or disclose its audit history.
            let input = Context {
                question: Event {
                    version: EVENT_VERSION,
                    id: format!("preview/{}", uuid::Uuid::new_v4()),
                    scope: scope.clone(),
                    speaker: "research".into(),
                    platform_time: None,
                    text: data.text,
                    kind: EventKind::Message {
                        interaction: None,
                        display: "Research".into(),
                        addressed: true,
                        reply_to: None,
                        deadline: WallClock.now().saturating_add(60_000),
                        media: None,
                    },
                },
                chat: Some(ChatView {
                    required_retry: false,
                    instructions: Default::default(),
                    aliases: vec![],
                    group_mode: None,
                    observed_at_ms: None,
                    offset_minutes: None,
                    room_prompt: String::new(),
                    subject_name: db.snapshot()?.birth().profile.name.clone(),
                    tools: vec![],
                    tool_result: None,
                    recall: None,
                    commitments: None,
                    topic: None,
                    follow_up_seconds: None,
                    thread: None,
                    pictures: vec![revision.item],
                    plugin_hints: vec![],
                    history: vec![],
                    learned: vec![],
                    referenced: None,
                    recall_target: None,
                }),
                persona: None,
                knowledge: vec![],
                consolidated: vec![],
                fact: None,
                dispositions: vec![],
                related: vec![],
            };
            Ok(Json(json!({"life":life,"input":input})))
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    event: String,
    expected_version: u64,
}

async fn preview(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(data): Json<Preview>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        authorized(&app, &who, &room, |db, scope, _| {
            check_event(&data.event)?;
            Ok(Json(json!(db.prepare_picture_repair(
                &who,
                scope,
                &data.event,
                data.expected_version,
                &WallClock,
            )?)))
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    event: String,
    token: String,
    life_id: LifeId,
}

async fn apply(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(data): Json<Confirmation>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        authorized(&app, &who, &room, |db, scope, life| {
            check_event(&data.event)?;
            let item = db.apply_picture_repair(
                &who,
                scope,
                &data.event,
                &data.token,
                data.life_id,
                &WallClock,
            )?;
            Ok(Json(json!({"life":life,"item":item})))
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/api/rooms/{room}/research/pictures",
            axum::routing::get(pictures).patch(edit),
        )
        .route("/api/rooms/{room}/research/pictures/context", post(context))
        .route("/api/rooms/{room}/research/pictures/preview", post(preview))
        .route("/api/rooms/{room}/research/pictures/apply", post(apply))
}
