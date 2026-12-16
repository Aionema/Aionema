//! A separately identified child can converse locally without a provider, lease or platform sender.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::branches::{
    BranchIdentity, BranchPreview, BranchSpec, BranchTurn, BranchView, personality::Selection,
};

fn check_binding(app: &App, selection: Option<&Selection>) -> Result<(), HostError> {
    if let Some(selected) = selection {
        if personality::binding(app) != Some(selected.binding_sha256.as_str()) {
            return Err(HostError::Bad(
                "本机 Ethos5M 与 E5 版本不匹配，请重新核对分支起点。",
            ));
        }
    }
    Ok(())
}

/// Recheck the login after reading the request, and keep account revocation ordered
/// with the native transaction. The native store checks ownership and scope again.
async fn access<T: Send + 'static>(
    app: App,
    who: EditorIdentity,
    room: String,
    operation: impl FnOnce(&mut Ledger, &BranchIdentity, &Scope) -> Result<T, HostError>
    + Send
    + 'static,
) -> Result<T, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        if scope.platform != "console" {
            return Err(HostError::Forbidden);
        }
        app.settings()?
            .with_branch_operator(&who, |identity| operation(&mut db, identity, &scope))
    })
    .await
}

async fn list(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    let binding = personality::binding(&app).map(str::to_owned);
    access(app, who, room, move |db, who, scope| {
        let before = db.snapshot()?;
        let sources = db.branch_candidates(who, scope, &WallClock)?;
        let branches = db.branches(who, scope, &WallClock)?;
        let personality = binding
            .as_deref()
            .map(|hash| before.branch_personality_options(scope, &sources, hash))
            .transpose()?;
        if before.revision() != db.snapshot()?.revision() {
            return Err(StoreError::Stale.into());
        }
        Ok(Json(json!({
            "parent": before.birth().life_id, "revision": before.revision(),
            "sources": sources, "branches": branches, "personality":personality
        })))
    })
    .await
}

async fn preview(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(spec): Json<BranchSpec>,
) -> Result<Json<BranchPreview>, HostError> {
    check_binding(&app, spec.personality.as_ref())?;
    access(app, who, room, move |db, who, scope| {
        Ok(Json(db.preview_branch(who, scope, &spec, &WallClock)?))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    name: String,
    items: Vec<String>,
    receipt: String,
    personality: Option<Selection>,
}

async fn create(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(input): Json<Confirm>,
) -> Result<Json<BranchView>, HostError> {
    check_binding(&app, input.personality.as_ref())?;
    access(app, who, room, move |db, who, scope| {
        let spec = BranchSpec {
            name: input.name,
            items: input.items,
            personality: input.personality,
        };
        Ok(Json(db.create_branch(
            who,
            scope,
            &spec,
            &input.receipt,
            &WallClock,
        )?))
    })
    .await
}

async fn detail(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, life)): Route<(String, LifeId)>,
) -> Result<Json<BranchView>, HostError> {
    access(app, who, room, move |db, who, scope| {
        Ok(Json(db.branch(who, scope, life, &WallClock)?))
    })
    .await
}

async fn media(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, life, digest)): Route<(String, LifeId, String)>,
) -> Result<Response, HostError> {
    access(app, who, room, move |db, who, scope| {
        let (mime, bytes) = db
            .branch_media(who, scope, life, &digest, &WallClock)?
            .ok_or(HostError::NotFound)?;
        Ok(([(header::CONTENT_TYPE, mime)], Body::from(bytes)).into_response())
    })
    .await
}

async fn message(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, life)): Route<(String, LifeId)>,
    Json(turn): Json<BranchTurn>,
) -> Result<Json<BranchView>, HostError> {
    access(app, who, room, move |db, who, scope| {
        Ok(Json(db.branch_turn(
            who,
            scope,
            life,
            &turn,
            &WallClock,
            &mut OfflineObserver,
        )?))
    })
    .await
}

#[cfg(feature = "ethos5m")]
async fn child_signal(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, life)): Route<(String, LifeId)>,
) -> Result<Response, HostError> {
    ethos::bounded(ethos::TIME_LIMIT, move |cancel| {
        let bundle = app
            .ethos
            .bundle()
            .ok_or(HostError::Bad("请恢复创建分支时使用的本机模型。"))?;
        let Ok(_permit) = app.ethos.slot.try_acquire() else {
            return Ok((
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"error":"本机正在运行其他人格试验，请稍后重试。"})),
            )
                .into_response());
        };
        let inputs = {
            let db = Ledger::open_read_only(life_path(&app.data))?;
            let scope = resolve(&db, &room)?;
            app.settings()?.with_branch_operator(&who, |identity| {
                Ok(db.branch_personality_input(identity, &scope, life, &WallClock)?)
            })?
        };
        let result = inputs.compute(bundle, || cancel.is_cancelled())?;
        let db = Ledger::open_read_only(life_path(&app.data))?;
        app.settings()?.with_branch_operator(&who, |identity| {
            if cancel.is_cancelled() {
                return Err(StoreError::Stale.into());
            }
            Ok(Json(db.finish_branch_personality(identity, result, &WallClock)?).into_response())
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    let routes = Router::new()
        .route("/api/rooms/{room}/branches", get(list).post(create))
        .route("/api/rooms/{room}/branches/preview", post(preview))
        .route("/api/rooms/{room}/branches/{life}", get(detail))
        .route(
            "/api/rooms/{room}/branches/{life}/media/{digest}",
            get(media),
        )
        .route("/api/rooms/{room}/branches/{life}/messages", post(message))
        .layer(DefaultBodyLimit::max(128 * 1024));
    #[cfg(feature = "ethos5m")]
    let routes = routes.route(
        "/api/rooms/{room}/branches/{life}/personality",
        get(child_signal),
    );
    routes
}
