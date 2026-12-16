//! Explicit, room-specific text embedding grants. The task registry supplies
//! the only possible recipient. A service probe never authorizes chat text.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::{
    provider::tasks::{ModelTask, TaskInput, TaskOutput, TaskProbe},
    store::{
        binding::ModelRef,
        recall::dense::{self, Binding, Call, Work},
    },
};
use rusqlite::Connection;
use std::{sync::mpsc, time::Duration};

const TASK: ModelTask = ModelTask::TextEmbedding;

struct Service {
    binding: Binding,
    pin: ModelRef,
    probe: TaskProbe,
}

impl Service {
    fn read(app: &App, c: &Connection, state: &Snapshot) -> Result<Option<Self>, HostError> {
        let life = state.birth().life_id;
        let tasks = model_tasks::TaskBindings::for_app(app, c, state)?;
        let Some((pin, probe)) = tasks.verified(TASK) else {
            return Ok(None);
        };
        let digest = serde_json::to_vec(&(
            life,
            pin,
            &probe.fingerprint,
            &probe.returned_model,
            probe.dimensions,
            state.global_model_binding(),
            state.replyer().target,
        ))?;
        Ok(Some(Self {
            binding: Binding {
                service: format!("{:x}", Sha256::digest(digest)),
                model: pin.model.clone(),
                dimensions: probe.dimensions.ok_or(StoreError::Stale)?,
            },
            pin: pin.clone(),
            probe: probe.clone(),
        }))
    }
}

pub(super) fn synchronize(app: &App, db: &mut Ledger, c: &Connection) -> Result<(), HostError> {
    let service = Service::read(app, c, &db.snapshot()?)?;
    db.retain_dense_binding(service.as_ref().map(|s| &s.binding))?;
    Ok(())
}

struct Prepared {
    call: Call,
    model: local_e5::Runner,
    query: bool,
    service: Service,
    scope: Scope,
}

fn claim(
    app: &App,
    c: &Connection,
    scope: &Scope,
    work: Work<'_>,
) -> Result<Option<Prepared>, HostError> {
    let mut db = app.ledger()?;
    let state = db.snapshot()?;
    let Some(service) = Service::read(app, c, &state)? else {
        return Ok(None);
    };
    let model = local_e5::Runner::connect(
        app,
        c,
        state.birth().life_id,
        &service.pin,
        TASK,
        Some(scope),
    )?;
    let query = matches!(work, Work::Question(_));
    let Some(call) = db.claim_dense(scope, &service.binding, work, &WallClock)? else {
        return Ok(None);
    };
    Ok(Some(Prepared {
        call,
        query,
        model,
        service,
        scope: scope.clone(),
    }))
}

impl Prepared {
    fn perform(self, app: &App) -> Result<Option<dense::Query>, HostError> {
        // No host or ledger transaction is held across an external call.
        let response = self.model.run_task(
            &self.scope,
            &self.service.probe,
            TaskInput::TextEmbedding(self.call.text()),
            self.query,
        );
        let values = match response.map(|r| r.output) {
            Ok(TaskOutput::Embedding(values)) => Some(values),
            _ => None,
        };
        app.settings()?.with_plugin_host(|c| {
            let mut db = app.ledger()?;
            let current = Service::read(app, c, &db.snapshot()?)?.ok_or(StoreError::Stale)?;
            if self.service.binding != current.binding {
                return Err(StoreError::Stale.into());
            }
            Ok(db.finish_dense(self.call, &current.binding, values, &WallClock)?)
        })
    }
}

/// Fresh questions have a short planning window. A late worker may finish
/// one incremental index job, but cannot resubmit a question or send a reply.
pub(super) fn query(app: &App, db: &Ledger, scope: &Scope, id: &str) -> Option<dense::Query> {
    if app.is_shadow() || !db.dense_enabled(scope).ok()? {
        return None;
    }
    let slot = app.dense_slots.clone().try_acquire_owned().ok()?;
    let (send, recv) = mpsc::sync_channel(1);
    let (app, scope, id) = (app.clone(), scope.clone(), id.to_owned());
    let log = aionema_runtime::provider::diagnostics::collector();
    std::thread::Builder::new()
        .name("aionema-text-memory".into())
        .spawn(move || {
            let _slot = slot;
            let run = |work: Work<'_>| -> Result<_, HostError> {
                let next = app
                    .settings()?
                    .with_plugin_host(|c| claim(&app, c, &scope, work))?;
                match next {
                    Some(task) => task.perform(&app),
                    None => Ok(None),
                }
            };
            let _ = send.send(log.run(|| run(Work::Question(&id))).ok().flatten());
            let _ = run(Work::Recent);
        })
        .ok()?;
    recv.recv_timeout(Duration::from_millis(900)).ok().flatten()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    token: String,
    confirm: bool,
    change: dense::Action,
}

fn view(
    app: &App,
    who: &EditorIdentity,
    room: &str,
    change: Option<Update>,
) -> Result<Json<Value>, HostError> {
    model_tasks::with_operator(app, who, change.as_ref().map(|v| v.life), |c, life| {
        visual_memory::require_owner(c, who)?;
        let mut db = app.ledger()?;
        let scope = resolve(&db, room)?;
        let state = db.snapshot()?;
        let service = Service::read(app, c, &state)?;
        let binding = service.as_ref().map(|s| &s.binding);
        let status = if let Some(x) = change {
            if !x.confirm && !matches!(x.change, dense::Action::Preview { .. }) {
                return Err(HostError::Forbidden);
            }
            db.dense_control(&scope, binding, &x.token, x.change, &WallClock)?
        } else {
            db.dense_status(&scope, binding, &WallClock)?
        };
        let origin = if let Some(s) = service
            .as_ref()
            .filter(|s| s.pin.provider != local_e5::PROVIDER)
        {
            let url: Option<String> = c.query_row(
                "SELECT json_extract(config,'$.base_url') FROM profiles WHERE name=?1",
                [&s.pin.name],
                |r| r.get(0),
            )?;
            url.and_then(|s| reqwest::Url::parse(&s).ok())
                .map(|url| url.origin().ascii_serialization())
        } else {
            None
        };
        let recipient = service.as_ref().map(|s| {
            json!({
                "name":s.pin.name,"provider":s.pin.provider,"model":s.pin.model,"origin":origin,
                "dimensions":s.binding.dimensions,"returned_model":s.probe.returned_model,
            })
        });
        Ok(Json(
            json!({"life":life,"room":room,"status":status,"service":recipient,
            "active":state.source_access(&scope)?.mode==Mode::Active}),
        ))
    })
}

async fn inspect(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || view(&app, &who, &room, None)).await
}

async fn update(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<Update>,
) -> Result<Json<Value>, HostError> {
    blocking(move || view(&app, &who, &room, Some(x))).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    life: LifeId,
    token: String,
    confirm: bool,
}

async fn step(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(step): Json<Step>,
) -> Result<Json<Value>, HostError> {
    if !step.confirm {
        return Err(HostError::Forbidden);
    }
    let _slot = app
        .dense_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| StoreError::Budget("text embedding workers busy"))?;
    blocking(move || {
        let _permit = _slot;
        let next = model_tasks::with_operator(&app, &who, Some(step.life), |c, _| {
            visual_memory::require_owner(c, &who)?;
            let scope = resolve(&app.ledger()?, &room)?;
            claim(&app, c, &scope, Work::Manual(&step.token))
        })?;
        if let Some(task) = next {
            task.perform(&app)?;
        }
        view(&app, &who, &room, None)
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/rooms/{room}/text-memory", get(inspect).post(update))
        .route("/api/rooms/{room}/text-memory/step", post(step))
}
