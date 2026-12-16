//! A single bounded binary body. Do not accept client filenames or unpack
//! anything to disk. A successful upload always leaves the policy disabled.
use super::*;
use aionema_runtime::ethos::memory_ranking::{MAX_ARCHIVE, Verified, read_package};
use std::io::Write;
use tempfile::NamedTempFile;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    life: LifeId,
    version: i64,
    sha256: String,
}

fn authorized(app: &App, who: &EditorIdentity, request: &Install) -> Result<(), HostError> {
    model_tasks::with_operator(app, who, Some(request.life), |c, life| {
        if !owner(c, who)? || app.ranker.manual() {
            return Err(HostError::Forbidden);
        }
        if app.ledger()?.read_rank_policy(life)?.version != request.version {
            return Err(StoreError::Stale.into());
        }
        Ok(())
    })
}

struct Staged {
    path: PathBuf,
    file: Option<NamedTempFile>,
    existing: Option<local::Stamp>,
}

impl Staged {
    fn new(data: &Path, bytes: &[u8], sum: &str) -> Result<Self, HostError> {
        if !local::digest(sum) {
            return Err(HostError::Bad("ranker4m_digest"));
        }
        let dir = data.join("ranker4m");
        if !dir.try_exists()? {
            config::private_dir(&dir)?;
        }
        if !local::metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return Err(HostError::Bad("ranker4m_directory"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let path = dir.join(format!("{sum}.zip"));
        if path.try_exists()? {
            let existing = local::stamp(&path).map_err(|_| HostError::Bad("ranker4m_directory"))?;
            let old = read_package(&path).map_err(|_| HostError::Bad("ranker4m_directory"))?;
            if old != bytes {
                return Err(HostError::Bad("ranker4m_conflict"));
            }
            return Ok(Self {
                path,
                file: None,
                existing: Some(existing),
            });
        }
        let mut file = NamedTempFile::new_in(&dir)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        Ok(Self {
            path,
            file: Some(file),
            existing: None,
        })
    }

    fn publish(self) -> Result<(), HostError> {
        if let Some(file) = self.file {
            file.persist_noclobber(&self.path).map_err(|e| e.error)?;
        } else if local::stamp(&self.path).ok() != self.existing {
            return Err(StoreError::Stale.into());
        }
        Ok(())
    }
}

fn commit(
    app: &App,
    who: &EditorIdentity,
    request: &Install,
    file: Staged,
) -> Result<(), HostError> {
    model_tasks::with_operator(app, who, Some(request.life), |c, life| {
        if !owner(c, who)? || app.ranker.manual() {
            return Err(HostError::Forbidden);
        }
        let mut db = app.ledger()?;
        let saved = db.read_rank_policy(life)?;
        if saved.version != request.version {
            return Err(StoreError::Stale.into());
        }
        let state = db.snapshot()?;
        if state.birth().life_id != life {
            return Err(StoreError::Stale.into());
        }
        let scope = &state.grants().first().ok_or(HostError::Forbidden)?.scope;
        let off = Saved {
            version: saved.version.checked_add(1).ok_or(StoreError::Stale)?,
            personality_version: state.personality(scope)?.version,
            model_version: state.model_binding(scope)?.version,
            ..Saved::default()
        };
        config::Settings::login_expiry(c, who)?;
        file.publish()?;
        // A crash before commit can only leave an unselected immutable file.
        // Revoke the old policy before publishing the new host pointer.
        c.execute(
            "INSERT INTO ranker4m_install(life,digest) VALUES(?1,?2)
            ON CONFLICT(life) DO UPDATE SET digest=excluded.digest",
            rusqlite::params![life.to_string(), request.sha256],
        )?;
        db.write_rank_policy(life, saved.version, &off)?;
        Ok(())
    })
}

/// A short-lived reservation shared by uploads and the host's pinned
/// downloader. Keep it across transfer, never a transaction or ledger lock.
/// Both begin and finish perform blocking work.
pub(in crate::web) struct Pending {
    app: App,
    who: EditorIdentity,
    options: Install,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Pending {
    pub(in crate::web) fn begin(
        app: &App,
        who: &EditorIdentity,
        life: LifeId,
        version: i64,
        sha256: &str,
    ) -> Result<Self, HostError> {
        if app.is_shadow() || app.ranker.manual() {
            return Err(HostError::Forbidden);
        }
        if !local::digest(sha256) {
            return Err(HostError::Bad("ranker4m_digest"));
        }
        let options = Install {
            life,
            version,
            sha256: sha256.to_ascii_lowercase(),
        };
        let permit = app.ranker.acquire()?;
        authorized(app, who, &options)?;
        Ok(Self {
            app: app.clone(),
            who: who.clone(),
            options,
            _permit: permit,
        })
    }

    pub(in crate::web) fn finish(self, bytes: &[u8]) -> Result<Json<Value>, HostError> {
        let Self {
            app,
            who,
            options,
            _permit,
        } = self;
        let bundle = app
            .ethos
            .bundle()
            .ok_or(HostError::Bad("ranker4m_assets"))?;
        let model = Arc::new(
            Verified::from_zip(bytes, &options.sha256, bundle)
                .map_err(|e| HostError::Bad(local::reason(e)))?,
        );
        let stage = Staged::new(&app.data, bytes, &model.report().zip_sha256)?;
        commit(&app, &who, &options, stage)?;
        app.ranker.installed(options.life, bundle, model)?;
        Ok(Json(
            json!({"installed":true,"activated":false,"life":options.life,
            "version":options.version+1,"sha256":options.sha256}),
        ))
    }
}

pub(super) async fn install(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(operator): Extension<config::Operator>,
    request: Request,
) -> Result<Response, HostError> {
    // Check both the authenticated role and the live account before reading
    // a single body byte. The permit also covers cancelled blocking workers.
    if !operator.owner || app.is_shadow() || app.ranker.manual() {
        return Err(HostError::Forbidden);
    }
    let Query(options) = Query::<Install>::try_from_uri(request.uri())
        .map_err(|_| HostError::Bad("ranker4m_request"))?;
    let pending = blocking({
        let app = app.clone();
        move || Pending::begin(&app, &who, options.life, options.version, &options.sha256)
    })
    .await?;
    let headers = request.headers();
    if !matches!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream" | "application/zip")
    ) || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(HostError::Bad("ranker4m_format"));
    }
    let too_large = || {
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({"error":"ranker4m_limit"})),
        )
            .into_response()
    };
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|size| size > MAX_ARCHIVE as u64)
    {
        return Ok(too_large());
    }
    if app.ethos.bundle().is_none() {
        return Err(HostError::Bad("ranker4m_assets"));
    }
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        axum::body::to_bytes(request.into_body(), MAX_ARCHIVE),
    )
    .await
    .map_err(|_| HostError::Bad("ranker4m_timeout"))?;
    let Ok(bytes) = body else {
        return Ok(too_large());
    };
    blocking(move || pending.finish(&bytes).map(IntoResponse::into_response)).await
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    #[tokio::test]
    async fn reject_admin_and_excess_before_reading_upload_body() {
        let f = fixture();
        let request = || {
            Request::builder()
                .uri(format!(
                    "/api/memory-ranker/package?life={}&version=0&sha256={}",
                    f.life,
                    "b".repeat(64)
                ))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .header(header::CONTENT_LENGTH, (MAX_ARCHIVE + 1).to_string())
                .body(Body::from_stream(futures_util::stream::poll_fn(
                    |_| -> std::task::Poll<Option<Result<axum::body::Bytes, std::io::Error>>> {
                        panic!("must not read the body")
                    },
                )))
                .unwrap()
        };
        let submit = |who: EditorIdentity, owner: bool| {
            let operator = config::Operator {
                name: who.operator.clone(),
                owner,
            };
            install(
                State(f.app.clone()),
                Extension(who),
                Extension(operator),
                request(),
            )
        };
        assert!(matches!(
            submit(f.admin.clone(), false).await,
            Err(HostError::Forbidden)
        ));
        // A stale middleware snapshot must not override actual ownership.
        assert!(matches!(
            submit(f.admin.clone(), true).await,
            Err(HostError::Forbidden)
        ));
        let permit = f.app.ranker.acquire().unwrap();
        assert!(matches!(
            submit(f.owner.clone(), true).await,
            Err(HostError::Store(StoreError::Stale))
        ));
        drop(permit);
        assert_eq!(
            submit(f.owner.clone(), true).await.unwrap().status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert!(!f.app.data.join("ranker4m").exists());
    }

    #[test]
    fn immutable_content_paths_and_rechecked_consent() {
        let f = fixture();
        let content = b"synthetic staging test only";
        let sum = format!("{:x}", Sha256::digest(content));
        let options = Install {
            life: f.life,
            version: 0,
            sha256: sum.clone(),
        };
        let path = f.app.data.join("ranker4m").join(format!("{sum}.zip"));
        let stage = || Staged::new(&f.app.data, content, &sum).unwrap();
        let first = stage();
        assert!(!path.exists());
        assert!(matches!(
            commit(&f.app, &f.admin, &options, first),
            Err(HostError::Forbidden)
        ));
        assert!(!path.exists());
        commit(&f.app, &f.owner, &options, stage()).unwrap();
        let saved = f.app.ledger().unwrap().read_rank_policy(f.life).unwrap();
        assert!(saved.mode == Setting::Disabled && saved.version == 1 && saved.package.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), content);
        assert!(Staged::new(&f.app.data, b"different", &sum).is_err());
        assert!(Staged::new(&f.app.data, b"invalid", "../replace").is_err());
        assert!(commit(&f.app, &f.owner, &options, stage()).is_err());
        f.app.settings().unwrap().logout(&f.session).unwrap();
        let next = Install {
            version: 1,
            ..options
        };
        assert!(matches!(
            commit(&f.app, &f.owner, &next, stage()),
            Err(HostError::Unauthorized)
        ));
        assert_eq!(
            f.app
                .ledger()
                .unwrap()
                .read_rank_policy(f.life)
                .unwrap()
                .version,
            1
        );
    }
}
