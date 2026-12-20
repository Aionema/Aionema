//! Local model-call diagnostics. Raw exchanges need a current owner login
//! and an explicit, versioned developer logging policy on this Life.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::{
    provider::diagnostics::capture,
    store::diagnostics::{Level, LogExport, LogFormat, Update},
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

async fn export(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(operator): Extension<config::Operator>,
    Json(query): Json<LogExport>,
) -> Result<Response, HostError> {
    use std::io::{BufWriter, Seek};
    if query.include_bodies && !operator.owner {
        return Err(HostError::Forbidden);
    }
    blocking(move || {
        let mut db = app.ledger()?;
        // Never put a diagnostic download in a public directory or the Life archive.
        let mut file = tempfile::tempfile()?;
        let count =
            db.write_log_export(&query, &who, &mut BufWriter::new(&mut file), &WallClock)?;
        app.settings()?.with_login(&who, |c| {
            if query.include_bodies {
                if !owner(c, &who)? {
                    return Err(HostError::Forbidden);
                }
                db.check_life_operator(&who, &WallClock)?;
            }
            Ok(())
        })?;
        if count == 0 {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let len = file.stream_position()?;
        file.rewind()?;
        let (mime, extension) = match query.format {
            LogFormat::Jsonl => ("application/x-ndjson; charset=utf-8", "jsonl"),
            LogFormat::Text => ("text/plain; charset=utf-8", "log"),
        };
        let suffix = if query.include_bodies { "-bodies" } else { "" };
        let name = format!(
            "attachment; filename=\"aionema-logs-{}{suffix}.{extension}\"",
            config::now()
        );
        let stream =
            tokio_util::io::ReaderStream::with_capacity(tokio::fs::File::from_std(file), 64 * 1024);
        let mut response = Body::from_stream(stream).into_response();
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&name).map_err(|_| HostError::Bad("invalid log filename"))?,
        );
        headers.insert(header::CONTENT_LENGTH, len.into());
        headers.insert("x-aionema-log-count", count.into());
        Ok(response)
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/logs", get(get_logs).post(settings))
        .route("/api/logs/export", post(export))
        .route("/api/logs/{id}", get(body))
}
