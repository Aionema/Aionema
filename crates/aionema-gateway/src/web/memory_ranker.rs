//! Life-bound rank policy. Installation is a separate, owner-only operation.
//! The operator database holds a local package pointer, never the consent.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::recall::rank_policy::{Saved, Setting};
use rusqlite::Connection;

#[cfg(feature = "ethos5m")]
mod first_use;
#[cfg(feature = "ethos5m")]
mod local;
#[cfg(feature = "ethos5m")]
pub(super) mod upload;
#[cfg(feature = "ethos5m")]
pub(super) use local::{Assets, prepare};
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    personality_version: i64,
    model_version: i64,
    mode: Setting,
    confirm: bool,
    #[serde(default)]
    download: bool,
    package_token: Option<String>,
}

fn learned(mode: &Setting) -> bool {
    matches!(mode, Setting::Observe | Setting::Apply)
}

fn owner(c: &Connection, who: &EditorIdentity) -> Result<bool, HostError> {
    Ok(c.query_row(
        "SELECT owner FROM operators WHERE name=?1",
        [&who.operator],
        |r| r.get(0),
    )?)
}

struct Package {
    status: &'static str,
    manual: bool,
    manifest: Option<String>,
    archive: Option<String>,
    revision: Option<String>,
}

impl Package {
    fn unavailable(status: &'static str, manual: bool) -> Self {
        Self {
            status,
            manual,
            manifest: None,
            archive: None,
            revision: None,
        }
    }
}

struct Capabilities {
    version: i64,
    model_version: i64,
    binding: Option<String>,
    availability: &'static str,
    package: Package,
}

impl Capabilities {
    fn read(app: &App, state: &Snapshot) -> Result<Self, HostError> {
        let scope = &state.grants().first().ok_or(HostError::Forbidden)?.scope;
        let personality = state.personality(scope)?;
        let model = state.model_binding(scope)?;
        let bound = personality::binding(app);
        let availability = if !cfg!(feature = "ethos5m") {
            "unsupported"
        } else if bound.is_none() {
            "assets_missing"
        } else if personality.enabled && personality.binding_sha256.as_deref() != bound {
            "binding_mismatch"
        } else if model.target.as_ref().is_none_or(|p| p.provider == "local") {
            "planner_missing"
        } else if !personality.enabled {
            "structured"
        } else if personality.observations == 0 {
            "waiting"
        } else {
            "ready"
        };
        #[cfg(feature = "ethos5m")]
        let package = app.ranker.status(state.birth().life_id, app.ethos.bundle());
        #[cfg(not(feature = "ethos5m"))]
        let package = Package::unavailable("unsupported", false);
        Ok(Self {
            version: personality.version,
            model_version: model.version,
            binding: bound.map(str::to_owned),
            availability,
            package,
        })
    }

    fn allows(&self, mode: &Setting) -> bool {
        match mode {
            Setting::Disabled => true,
            Setting::Rules => matches!(self.availability, "ready" | "waiting" | "cache_missing"),
            Setting::Observe | Setting::Apply => {
                matches!(
                    self.availability,
                    "ready" | "waiting" | "cache_missing" | "structured"
                ) && self.package.status == "ready"
                    && self.package.manifest.is_some()
                    && self.package.archive.is_some()
            }
        }
    }

    fn accepts(&self, value: &Saved) -> bool {
        self.allows(&value.mode)
            && value.binding == self.binding
            && value.personality_version == self.version
            && value.model_version == self.model_version
            && (!learned(&value.mode) || value.package == self.package.manifest)
    }

    fn change(
        &self,
        owner: bool,
        life: LifeId,
        current: &Saved,
        update: Update,
    ) -> Result<Saved, HostError> {
        if !owner || !update.confirm {
            return Err(HostError::Forbidden);
        }
        if update.life != life
            || update.version != current.version
            || update.personality_version != self.version
            || update.model_version != self.model_version
            || (learned(&update.mode) && self.package.archive != update.package_token)
        {
            return Err(StoreError::Stale.into());
        }
        if !self.allows(&update.mode) {
            return Err(HostError::Forbidden);
        }
        let binding = if update.mode == Setting::Disabled {
            None
        } else {
            self.binding.clone()
        };
        let package = if learned(&update.mode) {
            self.package.manifest.clone()
        } else {
            None
        };
        Ok(Saved {
            version: current.version.checked_add(1).ok_or(StoreError::Stale)?,
            mode: update.mode,
            personality_version: self.version,
            model_version: self.model_version,
            binding,
            package,
        })
    }

    fn view(&self, owner: bool, life: LifeId, saved: &Saved) -> Json<Value> {
        let stale = saved.mode != Setting::Disabled && !self.accepts(saved);
        let effective = if stale || !matches!(self.availability, "ready" | "structured") {
            &Setting::Disabled
        } else {
            &saved.mode
        };
        let package = &self.package;
        Json(
            json!({"life":life,"version":saved.version,"mode":saved.mode,"effective":effective,
            "personality_version":self.version,"model_version":self.model_version,
            "availability":self.availability,"weights":package.status,"stale":stale,"can_change":owner,
            "can_upload":owner && !package.manual && self.binding.is_some(),
            "managed":package.manual, "rules_ready":self.allows(&Setting::Rules),
            "ranker_ready":self.allows(&Setting::Observe),"package_token":package.archive,
            "manifest_sha256":package.manifest,"package_revision":package.revision}),
        )
    }
}

fn settings(
    app: &App,
    who: &EditorIdentity,
    update: Option<Update>,
) -> Result<Json<Value>, HostError> {
    #[cfg(not(feature = "ethos5m"))]
    if update.as_ref().is_some_and(|u| u.download) {
        return Err(HostError::Forbidden);
    }
    #[cfg(feature = "ethos5m")]
    let update = update
        .map(|mut u| {
            if u.download {
                first_use::prepare(app, who, &mut u)?;
            }
            Ok::<_, HostError>(u)
        })
        .transpose()?;
    let expected = update.as_ref().map(|u| u.life);
    #[cfg(feature = "ethos5m")]
    let _slot = {
        // Verify a configured or newly available package outside both database
        // transactions. Recheck the session, Life and versions before use.
        let life = model_tasks::with_operator(app, who, expected, |c, life| {
            if update.is_some() && !owner(c, who)? {
                return Err(HostError::Forbidden);
            }
            Ok(life)
        })?;
        let permit = app.ranker.acquire()?;
        if let Some(bundle) = app.ethos.bundle() {
            app.ranker.refresh(life, bundle);
        }
        permit
    };
    model_tasks::with_operator(app, who, expected, |c, life| {
        let owner = owner(c, who)?;
        if update.is_some() && !owner {
            return Err(HostError::Forbidden);
        }
        let mut db = app.ledger()?;
        let state = db.snapshot()?;
        if state.birth().life_id != life {
            return Err(StoreError::Stale.into());
        }
        let caps = Capabilities::read(app, &state)?;
        #[cfg(feature = "ethos5m")]
        let caps = local::check_cache(caps, app, &db, who, &state)?;
        let mut saved = db.read_rank_policy(life)?;
        if let Some(update) = update {
            let next = caps.change(owner, life, &saved, update)?;
            config::Settings::login_expiry(c, who)?;
            db.write_rank_policy(life, saved.version, &next)?;
            saved = next;
        }
        let view = caps.view(owner, life, &saved);
        #[cfg(feature = "ethos5m")]
        let view = first_use::offer(app, owner, &state, view);
        Ok(view)
    })
}

async fn get_settings(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || settings(&app, &who, None)).await
}

async fn set_settings(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(update): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || settings(&app, &who, Some(update))).await
}

pub(super) fn routes() -> Router<App> {
    let routes = Router::new().route("/api/memory-ranker", get(get_settings).post(set_settings));
    #[cfg(feature = "ethos5m")]
    let routes = routes
        .route("/api/memory-ranker/package", post(upload::install))
        .route("/api/memory-ranker/transfer", get(first_use::progress));
    routes
}
