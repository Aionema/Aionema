//! Local model-call diagnostics. Raw exchanges need a current owner login
//! and an explicit, versioned developer logging policy on this Life.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::{
    provider::diagnostics::capture,
    store::diagnostics::{Level, Update},
};

pub(super) fn around<T>(
    db: &mut Ledger,
    scope: &Scope,
    ids: &[String],
    run: impl FnOnce(&mut Ledger) -> T,
) -> T {
    let Ok(policy) = db.log_settings(&WallClock) else {
        return run(db);
    };
    if policy.level == Level::Off {
        return run(db);
    }
    let (result, calls) = capture(
        policy.level == Level::Developer,
        usize::from(policy.max_mib) * 1024 * 1024,
        || run(db),
    );
    // A diagnostic failure cannot change the approved action or cause a retry.
    if !matches!(
        db.append_log(&policy, scope, ids, calls, &WallClock),
        Ok(()) | Err(StoreError::Stale)
    ) {
        eprintln!("Aionema could not store local call diagnostics");
    }
    result
}

fn owner(c: &rusqlite::Connection, who: &EditorIdentity) -> Result<bool, HostError> {
    Ok(c.query_row(
        "SELECT owner FROM operators WHERE name=?1",
        [&who.operator],
        |r| r.get(0),
    )?)
}

fn overview(
    app: &App,
    who: &EditorIdentity,
    update: Option<Update>,
) -> Result<Json<Value>, HostError> {
    app.settings()?.with_login(who, |c| {
        let mut db = app.ledger()?;
        let state = db.snapshot()?;
        if state.is_shadow() {
            return Err(HostError::Forbidden);
        }
        let allowed = owner(c, who)?
            && state.lifecycle() == Lifecycle::Active
            && db.check_life_operator(who, &WallClock).is_ok();
        if let Some(update) = update {
            if !allowed {
                return Err(HostError::Forbidden);
            }
            db.update_log_settings(who, update, &WallClock)?;
        }
        let mut data = db.log_overview(&WallClock)?;
        data["can_change"] = json!(allowed);
        data["can_read_bodies"] = json!(allowed && data["level"] == "developer");
        Ok(Json(data))
    })
}

async fn get_logs(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || overview(&app, &who, None)).await
}

async fn settings(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || overview(&app, &who, Some(data))).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Life {
    life: LifeId,
}

async fn body(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(id): Route<i64>,
    Query(life): Query<Life>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        app.settings()?.with_login(&who, |c| {
            if !owner(c, &who)? {
                return Err(HostError::Forbidden);
            }
            let mut db = app.ledger()?;
            db.check_life_operator(&who, &WallClock)?;
            let data = db.log_body(life.life, id, &WallClock)?;
            db.check_life_operator(&who, &WallClock)?;
            Ok(Json(data))
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/logs", get(get_logs).post(settings))
        .route("/api/logs/{id}", get(body))
}
