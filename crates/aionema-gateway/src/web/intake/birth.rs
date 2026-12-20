//! Login-bound MaiBot backup review before a Life exists.
use super::*;
use aionema_migration::birth::{self, Reviewed};
use std::time::Duration;

const TTL: Duration = Duration::from_secs(15 * 60);

struct Pending {
    login: String,
    ticket: String,
    expires_at: i64,
    reviewed: Reviewed,
}

// Keep at most one reviewed selection per uninitialized host. The original
// ZIP, service credentials and ignored directories never enter this slot.
type Slot = Arc<std::sync::Mutex<Option<Pending>>>;

fn take(slot: &Slot, who: &EditorIdentity, ticket: &str) -> Result<Reviewed, HostError> {
    let mut slot = slot.lock().map_err(|_| HostError::Forbidden)?;
    let Some(review) = slot.as_ref() else {
        return Err(StoreError::Stale.into());
    };
    if config::now() >= review.expires_at {
        *slot = None;
        return Err(StoreError::Stale.into());
    }
    if review.login != who.login || !bool::from(review.ticket.as_bytes().ct_eq(ticket.as_bytes())) {
        return Err(HostError::Forbidden);
    }
    Ok(slot.take().ok_or(StoreError::Stale)?.reviewed)
}

fn check(app: &App, op: &config::Operator) -> Result<(), HostError> {
    if !op.owner || app.is_shadow() {
        return Err(HostError::Forbidden);
    }
    if !app.setup_required() {
        return Err(HostError::AlreadyCreated);
    }
    Ok(())
}

// Read with backpressure into an anonymous file. The worker never parses a
// partial upload, and dropping the request closes the channel and the spool.
pub(super) async fn spool(request: Request) -> Result<birth::Upload, HostError> {
    use axum::body::Bytes;
    use futures_util::StreamExt;
    let tracker = request
        .extensions()
        .get::<progress::Tracker>()
        .cloned()
        .unwrap_or_default();
    const SIZE: HostError = HostError::Bad("备份文件长度无效。");
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .map(|h| {
            h.to_str()
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or(SIZE)
        })
        .transpose()?;
    tracker.report("upload", 0, declared.unwrap_or(0));
    let (send, mut input) = tokio::sync::mpsc::channel::<Bytes>(2);
    let worker = tokio::task::spawn_blocking(move || -> Result<_, HostError> {
        let mut upload = birth::Upload::new()?;
        while let Some(bytes) = input.blocking_recv() {
            upload.push(&bytes)?;
        }
        Ok(upload)
    });
    let mut received = 0u64;
    let mut stream = request.into_body().into_data_stream();
    while let Some(next) = tokio::time::timeout(Duration::from_secs(120), stream.next())
        .await
        .map_err(|_| HostError::Bad("上传超时，请重新选择 ZIP 文件。"))?
    {
        let mut data = next.map_err(|_| HostError::Bad("无法读取 ZIP 文件。"))?;
        received = received.checked_add(data.len() as u64).ok_or(SIZE)?;
        tracker.report("upload", received, declared.unwrap_or(0));
        while !data.is_empty() {
            let bytes = data.split_to(data.len().min(128 * 1024));
            send.send(bytes)
                .await
                .map_err(|_| HostError::Bad("无法暂存 ZIP，请检查临时目录空间。"))?;
        }
    }
    drop(send);
    if declared.is_some_and(|n| n != received) {
        return Err(HostError::Bad("上传不完整，请重新选择 ZIP 文件。"));
    }
    worker.await.map_err(|_| HostError::Bad("档案暂存失败。"))?
}

async fn inspect(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(op): Extension<config::Operator>,
    Extension(slot): Extension<Slot>,
    request: Request,
) -> Result<Json<Value>, HostError> {
    check(&app, &op)?;
    // Bound concurrent spools, independent of the upload length.
    let tracker = request
        .extensions()
        .get::<progress::Tracker>()
        .cloned()
        .unwrap_or_default();
    let permit = app
        .archive_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| HostError::Bad("已有档案正在检查，请稍后再试。"))?;
    let upload = spool(request).await?;
    let (review, permit) = blocking(move || {
        let reviewed = upload.inspect_with_progress(
            default_scope(),
            &WallClock,
            &mut |stage, done, total| tracker.report(stage, done, total),
        )?;
        Ok((reviewed, permit))
    })
    .await?;
    let _permit = permit;
    let app_for_check = app.clone();
    let identity = who.clone();
    blocking(move || app_for_check.settings()?.with_login(&identity, |_| Ok(()))).await?;
    check(&app, &op)?;
    let ticket = uuid::Uuid::new_v4().simple().to_string();
    let expires_at = config::now() + TTL.as_millis() as i64;
    let mut result = json!(review.summary());
    result["ticket"] = json!(ticket);
    result["expires_at"] = json!(expires_at);
    *slot.lock().map_err(|_| HostError::Forbidden)? = Some(Pending {
        login: who.login,
        ticket: ticket.clone(),
        expires_at,
        reviewed: review,
    });
    let slot = Arc::downgrade(&slot);
    tokio::spawn(async move {
        tokio::time::sleep(TTL).await;
        if let Some(slot) = slot.upgrade() {
            if let Ok(mut current) = slot.lock() {
                if current.as_ref().is_some_and(|r| r.ticket == ticket) {
                    *current = None;
                }
            }
        }
    });
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    ticket: String,
    name: String,
    confirm: bool,
}
async fn create(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(op): Extension<config::Operator>,
    Extension(slot): Extension<Slot>,
    Extension(tracker): Extension<progress::Tracker>,
    Json(input): Json<Confirm>,
) -> Result<StatusCode, HostError> {
    check(&app, &op)?;
    if !input.confirm {
        return Err(HostError::Bad("请先确认本次导入。"));
    }
    crate::life_name(&input.name)?;
    let lock = app.serial.clone().lock_owned().await;
    blocking(move || {
        let _lock = lock;
        app.settings()?.with_login(&who, |conn| {
            check(&app, &op)?;
            let owner: bool = conn.query_row(
                "SELECT owner FROM operators WHERE name=?1",
                [&who.operator],
                |r| r.get(0),
            )?;
            if !owner {
                return Err(HostError::Forbidden);
            }
            let reviewed = take(&slot, &who, &input.ticket)?;
            let marker = crate::create_reviewed_life(
                &app.data,
                &input.name,
                conn,
                Some(&reviewed),
                &mut |stage, done, total| tracker.report(stage, done, total),
            )?;
            app.instance_marker
                .set(marker)
                .map_err(|_| HostError::AlreadyCreated)?;
            Ok(())
        })?;
        app.initiative_ready.notify_one();
        app.rebuild_ready.notify_one();
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    ticket: String,
}

async fn cancel(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(op): Extension<config::Operator>,
    Extension(slot): Extension<Slot>,
    Json(input): Json<Cancel>,
) -> Result<StatusCode, HostError> {
    check(&app, &op)?;
    take(&slot, &who, &input.ticket)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/setup/maibot/inspect", post(inspect))
        .route("/api/setup/maibot/create", post(create))
        .route("/api/setup/maibot/cancel", post(cancel))
        .layer(Extension(Slot::default()))
}

#[cfg(test)]
mod tests;
