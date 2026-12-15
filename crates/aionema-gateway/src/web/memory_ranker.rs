//! Host-local, life-specific memory ranking. No grant, model or derived
//! state in this module is part of a portable Life archive.
use super::*;
use aionema_life::LifeId;
use rusqlite::{Connection, OptionalExtension, params};

#[cfg(feature = "ethos5m")]
mod local;
#[cfg(feature = "ethos5m")]
pub(super) use local::{Assets, prepare};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Setting {
    #[default]
    Disabled,
    Rules,
    Observe,
}

#[derive(Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: i64,
    mode: Setting,
    personality_version: i64,
    model_version: i64,
    binding: Option<String>,
    package: Option<String>,
}

impl Saved {
    fn read(c: &Connection, life: LifeId) -> Result<Self, HostError> {
        let row: Option<String> = c
            .query_row(
                "SELECT record FROM memory_ranker_policy WHERE life=?1",
                [life.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        match row {
            Some(data) => Ok(serde_json::from_str(&data)?),
            None => Ok(Self::default()),
        }
    }

    fn save(&self, c: &Connection, life: LifeId) -> Result<(), HostError> {
        c.execute(
            "INSERT INTO memory_ranker_policy(life,record) VALUES(?1,?2)
            ON CONFLICT(life) DO UPDATE SET record=excluded.record",
            params![life.to_string(), serde_json::to_string(self)?],
        )?;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    personality_version: i64,
    model_version: i64,
    mode: Setting,
    confirm: bool,
    package_token: Option<String>,
}

struct Capabilities {
    version: i64,
    model_version: i64,
    binding: Option<String>,
    package: Option<String>,
    availability: &'static str,
    weights: &'static str,
}

impl Capabilities {
    fn read(app: &App, state: &Snapshot) -> Result<Self, HostError> {
        let scope = &state.grants().first().ok_or(HostError::Forbidden)?.scope;
        let personality = state.personality(scope)?;
        let model = state.model_binding(scope)?;
        let bound = personality::binding(app);
        let availability = if !cfg!(feature = "ethos5m") {
            "unsupported"
        } else if !personality.enabled {
            "structured"
        } else if bound.is_none() {
            "assets_missing"
        } else if personality.binding_sha256.as_deref() != bound {
            "binding_mismatch"
        } else if !model.target.as_ref().is_some_and(|p| p.provider != "local") {
            "planner_missing"
        } else if personality.observations == 0 {
            "waiting"
        } else {
            "ready"
        };
        #[cfg(feature = "ethos5m")]
        let (weights, package) = app.ranker.status(app.ethos.bundle());
        #[cfg(not(feature = "ethos5m"))]
        let (weights, package) = ("unsupported", None);
        Ok(Self {
            version: personality.version,
            model_version: model.version,
            binding: personality.binding_sha256,
            availability,
            weights,
            package,
        })
    }

    // Bind an observation offer to the installed package across restarts.
    fn package_token(&self) -> Option<String> {
        self.package
            .as_ref()
            .map(|p| format!("{:x}", Sha256::digest(p.as_bytes())))
    }

    fn ready(&self) -> bool {
        matches!(self.availability, "ready" | "waiting" | "cache_missing")
    }

    fn accepts(&self, value: &Saved) -> bool {
        self.ready()
            && value.binding == self.binding
            && value.personality_version == self.version
            && value.model_version == self.model_version
            && (value.mode != Setting::Observe
                || self.package.is_some() && self.package == value.package)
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
            || (update.mode == Setting::Observe && self.package_token() != update.package_token)
        {
            return Err(StoreError::Stale.into());
        }
        if (update.mode != Setting::Disabled && !self.ready())
            || (update.mode == Setting::Observe && self.package.is_none())
        {
            return Err(HostError::Forbidden);
        }
        Ok(Saved {
            version: current.version.checked_add(1).ok_or(StoreError::Stale)?,
            mode: update.mode,
            personality_version: self.version,
            model_version: self.model_version,
            binding: self.binding.clone(),
            package: if update.mode == Setting::Observe {
                self.package.clone()
            } else {
                None
            },
        })
    }

    fn view(&self, owner: bool, life: LifeId, saved: &Saved) -> Json<Value> {
        let stale = saved.mode != Setting::Disabled && !self.accepts(saved);
        let effective = if stale || self.availability != "ready" {
            Setting::Disabled
        } else {
            saved.mode
        };
        Json(
            json!({"life":life,"version":saved.version,"mode":saved.mode,"effective":effective,
            "personality_version":self.version,"model_version":self.model_version,
            "availability":self.availability,"weights":self.weights,"stale":stale,"can_change":owner,
            "package_token":self.package_token()}),
        )
    }
}

fn settings(
    app: &App,
    who: &EditorIdentity,
    update: Option<Update>,
) -> Result<Json<Value>, HostError> {
    model_tasks::with_operator(app, who, update.as_ref().map(|u| u.life), |c, life| {
        let owner: bool = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get(0),
        )?;
        let db = app.ledger()?;
        let state = db.snapshot()?;
        if state.birth().life_id != life {
            return Err(StoreError::Stale.into());
        }
        let caps = Capabilities::read(app, &state)?;
        #[cfg(feature = "ethos5m")]
        let caps = local::check_cache(caps, app, &db, who, &state)?;
        let mut saved = Saved::read(c, life)?;
        if let Some(update) = update {
            saved = caps.change(owner, life, &saved, update)?;
            saved.save(c, life)?;
            if db.head_revision()? != state.revision() {
                return Err(StoreError::Stale.into());
            }
        }
        Ok(caps.view(owner, life, &saved))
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
    Router::new().route("/api/memory-ranker", get(get_settings).post(set_settings))
}
