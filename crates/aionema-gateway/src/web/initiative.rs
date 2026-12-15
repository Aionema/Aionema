//! An operator grants destinations independently of the Life's timing policy.
//! Automatic wakes serve native adapters. A bridge collects work by polling.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::{InitiativeKind, store::initiative::Policy};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Update {
    Configure {
        life: LifeId,
        version: i64,
        policy: Policy,
    },
    Authorize {
        life: LifeId,
        version: i64,
        enabled: bool,
    },
    Dismiss {
        life: LifeId,
        version: i64,
        key: String,
    },
}

pub(super) fn available(app: &App, scope: &Scope) -> bool {
    match scope.platform.as_str() {
        "console" => true,
        "bridge" => app.bridge.is_some(),
        _ => app.platforms.ready_for(scope),
    }
}

fn settings(app: &App, db: &Ledger, scope: &Scope) -> Result<Json<Value>, HostError> {
    let mut view = db.initiative_view(scope, &WallClock)?;
    if view.authorized && !available(app, scope) {
        view.blocked = Some("adapter_unavailable".into());
    }
    let mut body = serde_json::to_value(view)?;
    body["room"] = json!(room_id(scope));
    body["now"] = json!(config::now());
    Ok(Json(body))
}

async fn get_settings(
    State(app): State<App>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        let scope = resolve(&db, &room)?;
        settings(&app, &db, &scope)
    })
    .await
}

async fn change(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    Json(update): Json<Update>,
) -> Result<Json<Value>, HostError> {
    // Revocation must be possible even while the model owns the planning lock.
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        app.settings()?.with_login(&who, |_| {
            match update {
                Update::Configure {
                    life,
                    version,
                    policy,
                } => {
                    db.set_initiative(&who, life, version, policy, &WallClock)?;
                }
                Update::Authorize {
                    life,
                    version,
                    enabled,
                } => {
                    db.authorize_initiative(&who, life, version, &scope, enabled, &WallClock)?;
                }
                Update::Dismiss { life, version, key } => {
                    db.dismiss_commitment(&who, life, version, &scope, &key, &WallClock)?;
                }
            }
            app.initiative_ready.notify_one();
            settings(&app, &db, &scope)
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route(
        "/api/rooms/{room}/initiative",
        get(get_settings).post(change),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Poll {
    room: String,
}

pub(super) async fn poll(
    State(app): State<App>,
    headers: HeaderMap,
    Json(request): Json<Poll>,
) -> Result<Json<Value>, HostError> {
    bridge_auth(&app, &headers)?;
    let host = app.clone();
    let scope = blocking(move || {
        let scope = resolve(&host.ledger()?, &request.room)?;
        if scope.platform != "bridge" {
            return Err(HostError::Forbidden);
        }
        Ok(scope)
    })
    .await?;
    run(&app, scope).await
}

struct Attempt {
    life: LifeId,
    id: String,
    scope: Scope,
}

async fn run(app: &App, scope: Scope) -> Result<Json<Value>, HostError> {
    let host = app.clone();
    let turn = host.serial.clone().lock_owned().await;
    let attempt = blocking(move || {
        let _turn = turn;
        if !available(&host, &scope) {
            return Ok(None);
        }
        let mut db = host.ledger()?;
        let Some(id) = db.claim_initiative(&scope, &WallClock)? else {
            return Ok(None);
        };
        let state = plan_chat(&host, &mut db, &scope, &id)?;
        Ok(Some(Attempt {
            life: state.birth().life_id,
            id,
            scope,
        }))
    })
    .await?;
    let Some(attempt) = attempt else {
        return Ok(Json(json!({"event":null, "action":null, "status":null})));
    };
    // Yield to inbound messages queued during inference. The ledger validates
    // the anchor again under the same lock as the actual platform invocation.
    let turn = app.serial.clone().lock_owned().await;
    let host = app.clone();
    blocking(move || {
        let _turn = turn;
        let mut db = host.ledger()?;
        let state = db.snapshot()?;
        let Attempt { life, scope, id } = attempt;
        if life != state.birth().life_id {
            return Err(StoreError::Stale.into());
        }
        let event = state
            .event(&id)
            .filter(|e| e.scope == scope)
            .ok_or(StoreError::Stale)?;
        let EventKind::Initiative { reason, anchor, .. } = &event.kind else {
            return Err(HostError::Forbidden);
        };
        let mut sender = Handoff::default();
        let status = if let Some(action) = state.queued_action(&id) {
            match scope.platform.as_str() {
                "console" => handoff(&host, &mut db, &id, &mut ConsoleSender)?,
                "bridge" => handoff(&host, &mut db, &id, &mut sender)?,
                _ => {
                    let original = match reason {
                        InitiativeKind::Opening => None,
                        InitiativeKind::FollowUp | InitiativeKind::Commitment => Some(
                            anchor
                                .strip_prefix(&format!("chat/{}/", room_id(&scope)))
                                .ok_or(HostError::Forbidden)?,
                        ),
                    };
                    platforms::deliver(&host, &mut db, action, original)?
                }
            }
        } else {
            db.delivery_status(&id)?
        };
        Ok(Json(json!({"event":id,"anchor":anchor,"reason":reason,
                      "action":sender.0,"status":status})))
    })
    .await
}

enum Next {
    Due(Scope),
    Sleep(Duration),
    Idle,
}

fn next(app: &App) -> Result<Next, HostError> {
    let db = Ledger::open_read_only(life_path(&app.data))?;
    let mut due = Vec::new();
    let mut delay = None;
    for (scope, view) in db.initiative_candidates(&WallClock)? {
        if scope.platform == "bridge" || !available(app, &scope) {
            continue;
        }
        let ms = match (view.blocked.as_deref(), view.candidate) {
            (None, Some(candidate)) => {
                due.push((candidate.expires_at, scope));
                continue;
            }
            (Some("not_due"), Some(candidate)) => {
                candidate.due_at.saturating_sub(config::now()).max(1) as u64
            }
            (
                Some(
                    "cooldown" | "quiet_hours" | "paused" | "research_locked" | "daily_limit"
                    | "group_daily_limit",
                ),
                _,
            ) => 1_000,
            _ => continue,
        };
        delay = Some(ms.min(delay.unwrap_or(60_000)));
    }
    if let Some((_, scope)) = due.into_iter().min_by_key(|(expiry, _)| *expiry) {
        return Ok(Next::Due(scope));
    }
    Ok(delay.map_or(Next::Idle, |ms| Next::Sleep(Duration::from_millis(ms))))
}

impl App {
    /// Sleep until a new message or policy change when no timer is armed.
    /// A restart evaluates persisted deadlines without replaying a claimed call.
    pub fn start_initiative_worker(&self) -> Option<tokio::task::JoinHandle<()>> {
        if self.is_shadow() {
            return None;
        }
        let app = self.clone();
        Some(tokio::spawn(async move {
            while app.setup_required() {
                app.initiative_ready.notified().await;
            }
            loop {
                let reader = app.clone();
                let delay = match blocking(move || next(&reader)).await {
                    Ok(Next::Idle) => {
                        app.initiative_ready.notified().await;
                        continue;
                    }
                    Ok(Next::Sleep(d)) => d,
                    Ok(Next::Due(scope)) => {
                        if run(&app, scope).await.is_ok() {
                            continue;
                        }
                        eprintln!("An initiative could not complete. Check the reply log.");
                        Duration::from_secs(1)
                    }
                    Err(_) => Duration::from_secs(5),
                };
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {},
                    _ = app.initiative_ready.notified() => {},
                }
            }
        }))
    }
}
