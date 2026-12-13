//! Local administrator export and file-only restoration of native life archives.
use super::*;
use aionema_life::LifeId;
use aionema_migration::lifebundle;
use axum::body::Bytes;
use std::io::ErrorKind;
use std::path::Path;

const UPLOAD_LIMIT: usize = 32 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 64 * 1024 * 1024;
const BUSY: &str = "另一个生命档案操作正在运行，请稍后重试。";

fn private_directory(path: &Path, create: bool) -> Result<(), HostError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(HostError::Bad("invalid local archive directory")),
        Err(e) if e.kind() == ErrorKind::NotFound && create => config::private_dir(path),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(HostError::NotFound),
        Err(e) => Err(e.into()),
    }
}

fn directory(app: &App, life: LifeId, create: bool) -> Result<(PathBuf, bool), HostError> {
    let current = Ledger::open_read_only(life_path(&app.data))?
        .snapshot()?
        .birth()
        .life_id;
    if life == current {
        return Ok((app.data.clone(), true));
    }
    let root = app.data.join("recovered");
    private_directory(&root, create)?;
    let dir = root.join(life.to_string());
    private_directory(&dir, create)?;
    Ok((dir, false))
}

fn read_registered(path: &Path, life: LifeId) -> Result<Ledger, HostError> {
    let ledger_path = life_path(path);
    if !lifebundle::checked_ledger_path(&ledger_path)? {
        return Err(HostError::NotFound);
    }
    let db = Ledger::open_read_only(ledger_path)?;
    if db.snapshot()?.birth().life_id != life {
        return Err(HostError::Forbidden);
    }
    Ok(db)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportOptions {
    #[serde(default)]
    personality: bool,
}

async fn export(
    State(app): State<App>,
    headers: HeaderMap,
    Query(options): Query<ExportOptions>,
) -> Result<Response, HostError> {
    let token = cookie(&headers).ok_or(HostError::Unauthorized)?.to_owned();
    let _slot = app
        .archive_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| HostError::Bad(BUSY))?;
    blocking(move || {
        let path = life_path(&app.data);
        let (manifest, bytes) = if options.personality {
            lifebundle::encode_with_personality(&path)?
        } else {
            lifebundle::encode(&path)?
        };
        if bytes.len() > UPLOAD_LIMIT || manifest.expanded_size()? > EXPANDED_LIMIT {
            return Err(HostError::Bad(
                "档案超过网页传输上限，请使用本机 life-export。",
            ));
        }
        app.settings()?.session(&token)?;
        let name = format!(
            "attachment; filename=\"aionema-{}.lifebundle\"",
            manifest.archive.life
        );
        Ok((
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                ),
                (
                    header::CONTENT_DISPOSITION,
                    HeaderValue::from_str(&name)
                        .map_err(|_| HostError::Bad("invalid archive filename"))?,
                ),
            ],
            bytes,
        )
            .into_response())
    })
    .await
}

async fn restore(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Bytes,
) -> Result<Json<Value>, HostError> {
    if app.is_shadow() {
        return Err(HostError::Forbidden);
    }
    let _slot = app
        .archive_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| HostError::Bad(BUSY))?;
    blocking(move || {
        let bundle = lifebundle::open_bounded(&body, EXPANDED_LIMIT)?;
        let life = bundle.life();
        let mut settings = app.settings()?;
        settings.with_operator(&who, || {
            let (dir, current) = directory(&app, life, true)?;
            let result = bundle.install(&dir)?;
            let db = read_registered(&dir, life)?;
            let s = db.snapshot()?;
            Ok(Json(json!({
                "life": life, "name": s.birth().profile.name, "directory": result.data_directory,
                "disposition": result.disposition, "snapshot_at_ms": s.committed_at(),
                "revision": s.revision(), "current": current, "shadow": s.is_shadow(),
                "personality_rooms":s.pending_personality_rooms()
            })))
        })
    })
    .await
}

async fn info(
    State(app): State<App>,
    Route(life): Route<LifeId>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let (dir, current) = directory(&app, life, false)?;
        let db = read_registered(&dir, life)?;
        let s = db.snapshot()?;
        let rooms: Vec<_> = s
            .grants()
            .iter()
            .map(|g| {
                json!({
                    "id": room_id(&g.scope), "scope": g.scope,
                    "items": s.catalog(&g.scope).len(), "messages": s.dialogue(&g.scope).len()
                })
            })
            .collect();
        Ok(Json(json!({
            "life": life, "name": s.birth().profile.name, "directory": dir.canonicalize()?,
            "snapshot_at_ms": s.committed_at(), "revision": s.revision(), "current": current,
            "shadow": s.is_shadow(), "rooms": rooms, "personality_rooms":s.pending_personality_rooms()
        })))
    })
    .await
}

async fn catalog(
    State(app): State<App>,
    Route((life, room)): Route<(LifeId, String)>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let (dir, _) = directory(&app, life, false)?;
        let db = read_registered(&dir, life)?;
        let scope = resolve(&db, &room)?;
        Ok(Json(json!({"items":db.snapshot()?.catalog(&scope)})))
    })
    .await
}

pub(super) fn routes(shadow: bool) -> Router<App> {
    let read = Router::new().route("/api/life-archive/export", get(export));
    if shadow {
        return read;
    }
    read.route(
        "/api/life-archive/restore",
        post(restore).layer(DefaultBodyLimit::max(UPLOAD_LIMIT)),
    )
    .route("/api/life-archive/restored/{life}", get(info))
    .route(
        "/api/life-archive/restored/{life}/rooms/{room}/catalog",
        get(catalog),
    )
}
