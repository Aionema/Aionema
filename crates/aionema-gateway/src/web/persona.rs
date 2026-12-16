//! Authenticated Life-wide persona. The preset never contains conversation
//! identifiers, internal preference evidence or model credentials.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::persona::Profile;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    profile: Profile,
}

pub(super) fn profile(value: Profile) -> Result<Profile, HostError> {
    value
        .normalized()
        .map_err(|_| HostError::Bad("请检查人设长度、偏好条数和重复项。"))
}

fn view(
    app: &App,
    who: &EditorIdentity,
    expected: Option<LifeId>,
) -> Result<Json<Value>, HostError> {
    app.settings()?.with_login(who, |c| {
        let db = app.ledger()?;
        let state = db.snapshot()?;
        if expected.is_some_and(|id| id != state.birth().life_id) {
            return Err(StoreError::Stale.into());
        }
        let mut v = serde_json::to_value(state.persona()?)?;
        let owner: bool = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get(0),
        )?;
        v["can_change"] = json!(
            owner
                && state.lifecycle() == Lifecycle::Active
                && db.check_life_operator(who, &WallClock).is_ok()
        );
        Ok(Json(v))
    })
}

async fn read(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || view(&app, &who, None)).await
}

async fn write(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(data): Json<Update>,
) -> Result<Json<Value>, HostError> {
    let guard = app.serial.clone().lock_owned().await;
    blocking(move || {
        let _guard = guard;
        let profile = profile(data.profile)?;
        let mut db = app.ledger()?;
        let changed = app.settings()?.with_login(&who, |c| {
            let owner: bool = c.query_row(
                "SELECT owner FROM operators WHERE name=?1",
                [&who.operator],
                |r| r.get(0),
            )?;
            if !owner {
                return Err(HostError::Forbidden);
            }
            db.update_persona(&who, data.life, data.version, profile, &WallClock)?;
            Ok(db.snapshot()?.persona()?.version != data.version)
        })?;
        // Never start a download or activate a personality engine as a side
        // effect of editing text. Warming a previously granted model is local.
        #[cfg(feature = "ethos5m")]
        if changed {
            let state = db.snapshot()?;
            if let Some(grant) = state.grants().iter().find(|g| g.can_send) {
                let status = state.personality(&grant.scope)?;
                if status.enabled && status.observations == 0 {
                    if let Some(bundle) = app.ethos.bundle() {
                        let _ = db.warm_personality(bundle, &grant.scope, status.version);
                    }
                }
            }
        }
        #[cfg(not(feature = "ethos5m"))]
        let _ = changed;
        view(&app, &who, Some(data.life))
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route("/api/persona", get(read).post(write))
}
