//! Stream an existing Life's WebUI archive once. Inspection, isolated replay
//! and confirmed application share one immutable selection until it expires.
use super::*;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default, Clone)]
pub(super) struct Backups(Arc<Mutex<Option<Pending>>>);
struct Pending {
    id: String,
    login: String,
    life: aionema_life::LifeId,
    expires: i64,
    source: Arc<Intake>,
}
impl Backups {
    pub fn read(
        &self,
        id: &str,
        who: &EditorIdentity,
        life: aionema_life::LifeId,
    ) -> Result<Arc<Intake>, HostError> {
        let hold = self.0.lock().map_err(|_| HostError::Forbidden)?;
        let row = hold
            .as_ref()
            .filter(|v| v.expires > config::now())
            .ok_or(StoreError::Stale)?;
        if row.life != life
            || row.login != who.login
            || !bool::from(row.id.as_bytes().ct_eq(id.as_bytes()))
        {
            return Err(HostError::Forbidden);
        }
        Ok(row.source.clone())
    }
    pub fn discard(&self, id: &str, who: &EditorIdentity) {
        let deleted = self.0.lock().ok().and_then(|mut slot| {
            if slot
                .as_ref()
                .is_some_and(|row| row.id == id && row.login == who.login)
            {
                slot.take()
            } else {
                None
            }
        });
        drop(deleted);
    }
}

pub(super) async fn upload(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(backups): Extension<Backups>,
    Extension(tracker): Extension<progress::Tracker>,
    request: Request,
) -> Result<Json<Value>, HostError> {
    if app.is_shadow() || app.setup_required() {
        return Err(HostError::Forbidden);
    }
    let permit = app
        .archive_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| HostError::Bad("已有档案正在检查，请稍后再试。"))?;
    let before = app.clone();
    let life = blocking(move || {
        Ok(Ledger::open_read_only(life_path(&before.data))?
            .snapshot()?
            .birth()
            .life_id)
    })
    .await?;
    let upload = birth::spool(request).await?;
    let (result, ticket) = blocking(move || {
        let _permit = permit;
        let (source, summary) =
            upload.scan_browser(&mut |stage, done, total| tracker.report(stage, done, total))?;
        app.settings()?.with_login(&who, |_| {
            if app.ledger()?.snapshot()?.birth().life_id != life {
                return Err(StoreError::Stale.into());
            }
            Ok(())
        })?;
        let source = source.for_chat_import();
        let mut view = listing(&source, true);
        let id = uuid::Uuid::new_v4().simple().to_string();
        let expires = config::now() + 15 * 60 * 1000;
        view["upload"] = json!(id);
        view["expires_at"] = json!(expires);
        view["summary"] = json!(summary);
        let row = Pending {
            id: id.clone(),
            login: who.login,
            life,
            expires,
            source: Arc::new(source),
        };
        let mut slot = backups.0.lock().map_err(|_| HostError::Forbidden)?;
        if slot
            .as_ref()
            .is_some_and(|v| v.login != row.login && v.expires > config::now())
        {
            return Err(HostError::Bad("已有档案正在检查，请稍后再试。"));
        }
        let prior = slot.replace(row);
        drop(slot);
        drop(prior);
        Ok((Json(view), (Arc::downgrade(&backups.0), id)))
    })
    .await?;
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(900)).await;
        if let Some(slot) = ticket.0.upgrade() {
            let _ = tokio::task::spawn_blocking(move || {
                let prior = slot.lock().ok().and_then(|mut v| {
                    if v.as_ref().is_some_and(|p| p.id == ticket.1) {
                        v.take()
                    } else {
                        None
                    }
                });
                drop(prior);
            })
            .await;
        }
    });
    Ok(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cancel {
    upload: String,
}

pub(super) async fn cancel(
    Extension(who): Extension<EditorIdentity>,
    Extension(backups): Extension<Backups>,
    Json(input): Json<Cancel>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        backups.discard(&input.upload, &who);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
