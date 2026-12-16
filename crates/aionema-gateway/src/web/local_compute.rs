//! Host-local device preference. Never export hardware, probe a device on a
//! GET, or hold the settings database open while a GPU driver is running.
use super::*;
#[cfg(feature = "ethos5m")]
use crate::config::Settings;
use aionema_life::{
    LifeId,
    compute::{self, ComputeReport, GpuBackend, GpuError},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    enabled: bool,
    backend: GpuBackend,
    version: i64,
}

impl Preference {
    fn read(db: &Connection, life: LifeId) -> Result<Self, HostError> {
        let data: Option<String> = db
            .query_row(
                "SELECT record FROM local_compute WHERE life=?1",
                [life.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(data) = data {
            return Ok(serde_json::from_str(&data)?);
        }
        // Deployment defaults are consulted only until the first operator edit.
        let backend = std::env::var("AIONEMA_GPU").ok().and_then(|s| {
            match s.trim().to_ascii_lowercase().as_str() {
                "1" | "on" | "true" | "auto" => Some(GpuBackend::Auto),
                "cuda" => Some(GpuBackend::Cuda),
                "rocm" => Some(GpuBackend::Rocm),
                "mps" => Some(GpuBackend::Mps),
                "opencl" => Some(GpuBackend::OpenCl),
                _ => None,
            }
        });
        Ok(Self {
            enabled: backend.is_some() && cfg!(feature = "ethos5m"),
            backend: backend.unwrap_or_default(),
            version: 0,
        })
    }

    fn set(&mut self, c: &Connection, update: &Update) -> Result<(), HostError> {
        if self.version != update.version {
            return Err(StoreError::Stale.into());
        }
        if update.enabled
            && (!cfg!(feature = "ethos5m")
                || update.backend != GpuBackend::Auto
                    && !compute::backends().any(|b| b == update.backend))
        {
            return Err(HostError::Bad("当前系统不支持所选推理设备。"));
        }
        self.version = self.version.checked_add(1).ok_or(StoreError::Stale)?;
        self.enabled = update.enabled;
        self.backend = update.backend;
        c.execute(
            "INSERT INTO local_compute(life,record) VALUES(?1,?2)
            ON CONFLICT(life) DO UPDATE SET record=excluded.record",
            params![update.life.to_string(), serde_json::to_string(self)?],
        )?;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    enabled: bool,
    backend: GpuBackend,
}

#[derive(Clone, Serialize)]
struct Probe {
    backend: Option<GpuBackend>,
    name: Option<String>,
    failure: Option<GpuError>,
}

#[derive(Clone, Copy, Serialize)]
struct Run {
    at: i64,
    #[serde(flatten)]
    report: ComputeReport,
}

#[derive(Default)]
pub(super) struct Monitor {
    probe: Mutex<Option<(LifeId, Preference, Probe)>>,
    last: Mutex<Option<(LifeId, Preference, Run)>>,
}

#[cfg(feature = "ethos5m")]
impl App {
    /// Enter only on the synchronous host thread performing local inference.
    /// Failing to read a preference must never block the language model.
    pub(super) fn local_inference<T>(&self, life: LifeId, work: impl FnOnce() -> T) -> T {
        let choice = (|| {
            let db = Connection::open_with_flags(
                Settings::path(&self.data),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .ok()?;
            db.busy_timeout(std::time::Duration::from_millis(10)).ok()?;
            Preference::read(&db, life).ok()
        })()
        .unwrap_or_default();
        let (output, report) = compute::with_backend(choice.enabled, choice.backend, work);
        if report.gpu_ops > 0 || report.fallback.is_some() {
            if let Ok(mut last) = self.compute.last.lock() {
                *last = Some((
                    life,
                    choice,
                    Run {
                        at: config::now(),
                        report,
                    },
                ));
            }
        }
        output
    }
}

fn settings(
    app: &App,
    who: &EditorIdentity,
    update: Option<Update>,
) -> Result<Json<Value>, HostError> {
    let id = update.as_ref().map(|u| u.life);
    let (life, choice, owner, canonical) = model_tasks::with_operator(app, who, id, |c, life| {
        let owner = c.query_row(
            "SELECT owner FROM operators WHERE name=?1",
            [&who.operator],
            |r| r.get::<_, bool>(0),
        )?;
        let mut choice = Preference::read(c, life)?;
        if let Some(update) = update.as_ref() {
            if !owner {
                return Err(HostError::Forbidden);
            }
            choice.set(c, update)?;
        }
        Ok((
            life,
            choice,
            owner,
            app.ledger()?.snapshot()?.identity_replay_required(),
        ))
    })?;
    if update.is_some() && choice.enabled {
        let probe = match compute::probe_for(choice.backend) {
            Ok((backend, name)) => Probe {
                backend: Some(backend),
                name: Some(name.chars().filter(|v| !v.is_control()).take(128).collect()),
                failure: None,
            },
            Err(error) => Probe {
                backend: None,
                name: None,
                failure: Some(error),
            },
        };
        // The probe owns no database lock. A concurrent logout or device
        // change invalidates this result before it can reach the console.
        model_tasks::with_operator(app, who, Some(life), |db, life| {
            if Preference::read(db, life)? != choice {
                return Err(StoreError::Stale.into());
            }
            if let Ok(mut value) = app.compute.probe.lock() {
                *value = Some((life, choice, probe));
            }
            Ok(())
        })?;
    }
    let probe = app.compute.probe.lock().ok().and_then(|r| {
        r.as_ref()
            .filter(|(id, p, _)| *id == life && *p == choice)
            .map(|(_, _, v)| v.clone())
    });
    let last = app.compute.last.lock().ok().and_then(|r| {
        r.as_ref()
            .filter(|(id, p, _)| *id == life && *p == choice)
            .map(|(_, _, v)| *v)
    });
    Ok(Json(json!({
        "life":life,"can_change":owner,"enabled":choice.enabled,
        "backend":choice.backend,"version":choice.version,"supported":cfg!(feature="ethos5m"),
        "backends":compute::backends().collect::<Vec<_>>(),
        "probe":probe,"last":last,"canonical_identity":canonical
    })))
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
    Router::new().route("/api/local-compute", get(inspect).post(change))
}
