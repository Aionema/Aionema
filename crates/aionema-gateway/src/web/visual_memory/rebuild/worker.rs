//! Only a confirmed batch can claim work. The worker has no sender and no
//! authority to extend its selected sources, obtain new grants or raise a cap.
use super::*;
use aionema_runtime::{
    provider::tasks::{Picture, TaskInput, TaskOutput},
    store::visual::rebuild::{Input, Output, Work},
};
use rusqlite::OpenFlags;
use std::time::Duration;

impl App {
    /// Wake on startup and operator actions. Sleeping hosts and idle consoles
    /// issue no provider requests. Only one batch call runs at a time.
    pub fn start_visual_rebuild_worker(&self) -> Option<tokio::task::JoinHandle<()>> {
        if self.is_shadow() {
            return None;
        }
        let app = self.clone();
        Some(tokio::spawn(async move {
            while app.setup_required() {
                app.rebuild_ready.notified().await;
            }
            let startup = app.clone();
            if blocking(move || {
                startup.ledger()?.retire_expired_visual(&WallClock)?;
                Ok(())
            })
            .await
            .is_err()
            {
                eprintln!("Could not clear interrupted visual preparations.");
            }
            loop {
                let host = app.clone();
                let step = blocking(move || advance(&host)).await;
                let delay = match step {
                    Ok(Next::Idle) => {
                        app.rebuild_ready.notified().await;
                        continue;
                    }
                    Ok(Next::More) => Duration::from_millis(30),
                    Ok(Next::Busy) => Duration::from_millis(500),
                    // A storage error can leave an outstanding claim. Recovery
                    // classifies it before another request can be issued.
                    Err(_) => {
                        eprintln!("The historical index worker could not advance its local batch.");
                        Duration::from_secs(3)
                    }
                };
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {},
                    _ = app.rebuild_ready.notified() => {},
                }
            }
        }))
    }
}

enum Next {
    Idle,
    More,
    Busy,
}

struct Attempt {
    work: Work,
    model: local_e5::Runner,
    probe: TaskProbe,
}

impl Attempt {
    fn prepare(
        app: &App,
        connection: &Connection,
        services: &Services,
        policy: &Policy,
        work: &Work,
    ) -> Result<(local_e5::Runner, TaskProbe), HostError> {
        if !policy.permits(&work.scope) {
            return Err(HostError::Forbidden);
        }
        let (task, target) = match &work.input {
            Input::Describe(_) => (ModelTask::Vision, &services.vision),
            Input::Image(_) if policy.image.is_some() => {
                (ModelTask::ImageEmbedding, &services.image_embedding)
            }
            Input::Text(_) if policy.semantic => (ModelTask::TextEmbedding, &services.embedding),
            _ => return Err(HostError::Forbidden),
        };
        let (pin, probe) = target.as_ref().ok_or(StoreError::Stale)?;
        let model = local_e5::Runner::connect(
            app,
            connection,
            services.life,
            pin,
            task,
            Some(&work.scope),
        )?
        .with_instructions(services.prompts.clone(), policy.vision_output_tokens);
        Ok((model, probe.clone()))
    }

    fn send(&self) -> Output {
        let input = match &self.work.input {
            Input::Describe(bytes) => TaskInput::Vision(bytes),
            Input::Image(bytes) => TaskInput::ImageEmbedding(bytes),
            Input::Text(text) => TaskInput::TextEmbedding(text),
        };
        match self
            .model
            .run_task(&self.work.scope, &self.probe, input, false)
            .map(|result| result.output)
        {
            Ok(TaskOutput::Description(raw)) => {
                Picture::parse(&raw).map_or(Output::Failed, Output::Picture)
            }
            Ok(TaskOutput::Embedding(values)) => Output::Vector(values),
            Err(_) => Output::Failed,
        }
    }
}

fn advance(app: &App) -> Result<Next, HostError> {
    let mut db = app.ledger()?;
    let Some(job) = db.rebuild_job()? else {
        return Ok(Next::Idle);
    };
    if !matches!(job.status.as_str(), "running" | "paused") {
        return Ok(Next::Idle);
    }
    let Ok(_slot) = app.vision_slots.clone().try_acquire_owned() else {
        return Ok(Next::Busy);
    };
    // A second host opening the same directory must not mistake a slow call
    // for an interrupted one. This empty, dedicated SQLite file is used only
    // for its process lock. No life or settings transaction spans network I/O.
    let mut lock = Connection::open_with_flags(
        app.data.canonicalize()?.join("visual-rebuild.lock"),
        OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    lock.busy_timeout(Duration::ZERO)?;
    let _guard = match lock.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) {
        Ok(lock) => lock,
        Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) => {
            return Ok(Next::Busy);
        }
        Err(e) => return Err(e.into()),
    };
    db.recover_rebuild()?;
    let mut settings = app.settings()?;
    let attempt = settings.with_plugin_host(|c| {
        let services = Services::read(app, c, &db)?;
        let policy = resolve_policy(c, &mut db, &services)?;
        if policy.generation.is_none() || db.rebuild_job()?.is_none_or(|j| j.status != "running") {
            return Ok(None);
        }
        let grant = policy.rebuild_grant()?;
        let Some(work) = db.claim_rebuild(&grant, &WallClock)? else {
            return Ok(None);
        };
        match Attempt::prepare(app, c, &services, &policy, &work) {
            Ok((model, probe)) => Ok(Some(Attempt { work, model, probe })),
            Err(_) => {
                db.finish_rebuild(&grant, &work, Output::Failed, &WallClock)?;
                Ok(None)
            }
        }
    })?;
    if let Some(ref attempt) = attempt {
        let output = attempt.send();
        settings.with_plugin_host(|c| {
            let services = Services::read(app, c, &db)?;
            let policy = resolve_policy(c, &mut db, &services)?;
            if policy.permits(&attempt.work.scope) {
                match db.finish_rebuild(&policy.rebuild_grant()?, &attempt.work, output, &WallClock)
                {
                    Ok(()) | Err(StoreError::Stale) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Ok(())
        })?;
    }
    if db.rebuild_job()?.is_some_and(|job| job.status == "running") {
        Ok(if attempt.is_some() {
            Next::More
        } else {
            Next::Busy
        })
    } else {
        Ok(Next::Idle)
    }
}
