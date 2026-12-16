//! Consent and audit only. An HTTP request cannot manufacture a wake.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::identity::Action;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    token: String,
    change: Action,
}

impl App {
    /// An unset interval gives an explicitly enrolled Life an hourly window.
    /// Legacy consolidation is still opt-in. An explicit zero suspends both.
    pub fn maintenance_interval(&self) -> Result<(u64, bool), HostError> {
        if self.is_shadow() {
            return Ok((0, false));
        }
        match std::env::var("AIONEMA_REFLECTION_INTERVAL_SECONDS") {
            Ok(raw) => raw
                .parse::<u64>()
                .map(|n| (n, n > 0))
                .map_err(|_| HostError::Bad("invalid reflection interval")),
            Err(std::env::VarError::NotPresent) => {
                Ok((if cfg!(feature = "ethos5m") { 3600 } else { 0 }, false))
            }
            Err(_) => Err(HostError::Bad("invalid reflection interval")),
        }
    }

    pub fn maintenance_wake(&self, start: usize) -> Result<(), HostError> {
        let (every, consolidate) = self.maintenance_interval()?;
        if every == 0 || self.setup_required() {
            return Ok(());
        }
        #[cfg(feature = "ethos5m")]
        if let Some(bundle) = self.ethos.bundle() {
            let mut db = self.ledger()?;
            if !matches!(
                db.maintain_identity(bundle, start, &WallClock)?,
                aionema_runtime::store::identity::Maintenance::Idle
            ) {
                return Ok(());
            }
        }
        if consolidate {
            crate::maintenance(&self.data, start)?
        }
        Ok(())
    }
}

fn settings(
    app: &App,
    who: &EditorIdentity,
    update: Option<Update>,
) -> Result<Json<Value>, HostError> {
    let life = update.as_ref().map(|u| u.life);
    model_tasks::with_operator(app, who, life, |c, _| {
        let owner = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get::<_, bool>(0),
        )?;
        let mut db = app.ledger()?;
        if let Some(change) = update {
            if !owner {
                return Err(HostError::Forbidden);
            }
            db.set_identity(who, &change.token, change.change, &WallClock)?;
        }
        let s = db.snapshot()?;
        let mut body = serde_json::to_value(s.identity_view(&WallClock)?)?;
        body["can_change"] = json!(owner);
        body["interval_seconds"] = json!(app.maintenance_interval()?.0);
        #[cfg(feature = "ethos5m")]
        if let Some(bundle) = app.ethos.bundle() {
            if let Some(g) = s.grants().iter().find(|g| g.can_send) {
                let info = db.identity_signals(bundle, &g.scope)?;
                if info.watermark != s.revision() {
                    return Err(StoreError::Stale.into());
                }
                body["signals"] = serde_json::to_value(info)?;
            }
        }
        if body
            .get("signals")
            .is_none_or(|v| v["status"] == "unavailable")
        {
            body["ready"] = json!(false);
        }
        Ok(Json(body))
    })
}

async fn inspect(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || settings(&app, &who, None)).await
}
async fn change(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || settings(&app, &who, Some(data))).await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route("/api/personality/identity", get(inspect).post(change))
}
