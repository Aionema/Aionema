//! Read-only subscription delivery. The bounded queue contains references
//! only. A single worker preserves commit order without holding up chat.
use super::{market::Install, package::*, *};
use aionema_life::LifeId;
use std::collections::BTreeMap;
use std::sync::{Weak, mpsc};

const OBSERVED: &str = "message_observed";
const DELIVERY: &str = "delivery_recorded";
const BACKLOG: usize = 128;

#[derive(Serialize)]
pub(super) struct Notice {
    id: String,
    message_id: String,
    platform: String,
    audience: Audience,
    pub status: Option<&'static str>,
}

impl Notice {
    pub fn synthetic(kind: &str, text: &str) -> Result<Option<Self>, HostError> {
        let status = match kind {
            OBSERVED => None,
            DELIVERY => Some(match text {
                "delivered" => "delivered",
                "uncertain" => "uncertain",
                "rejected" => "rejected",
                "suppressed" => "suppressed",
                _ => return Err(HostError::Bad("请选择模拟回执状态。")),
            }),
            _ => return Ok(None),
        };
        Ok(Some(Self {
            id: sha("simulation/event"),
            message_id: sha("simulation/message"),
            platform: "local".into(),
            audience: Audience::Group,
            status,
        }))
    }
}

pub(super) struct Listener {
    pub key: String,
    pub version: String,
    pub plugin: String,
    pub generation: String,
    pub name: String,
    pub delivered_only: bool,
}

struct Job {
    room: String,
    life: LifeId,
    source: String,
    revision: i64,
    listener: Listener,
    kind: &'static str,
    status: Option<&'static str>,
}

#[derive(Default)]
pub(in crate::web) struct Batch {
    admission: Option<(LifeId, i64, Vec<Listener>)>,
}

impl Batch {
    fn capture(c: &Connection, db: &Ledger, kind: &str) -> Result<Self, HostError> {
        let s = db.snapshot()?;
        if s.is_shadow() || s.lifecycle() != Lifecycle::Active {
            return Ok(Self::default());
        }
        let life = s.birth().life_id;
        let listeners = market::subscribers(c, &life.to_string(), kind)?;
        Ok(Self {
            admission: (!listeners.is_empty()).then_some((life, s.revision(), listeners)),
        })
    }

    /// Take the participant list before the original write. A subsequent
    /// enable must not make a previous message visible to a new subscription.
    pub(in crate::web) fn incoming(app: &App, db: &Ledger) -> Self {
        app.settings()
            .and_then(|mut s| s.with_plugin_host(|c| Self::capture(c, db, OBSERVED)))
            .unwrap_or_default()
    }

    pub(in crate::web) fn receipt(c: &Connection, db: &Ledger) -> Self {
        Self::capture(c, db, DELIVERY).unwrap_or_default()
    }

    pub(in crate::web) fn observed(self, app: &App, db: &Ledger, id: &str) {
        self.queue(app, db, id, None);
    }

    fn queue(self, app: &App, db: &Ledger, id: &str, status: Option<&'static str>) {
        let Some((life, revision, listeners)) = self.admission else {
            return;
        };
        let Ok(state) = db.snapshot() else { return };
        if state.birth().life_id != life || !state.allows_subscription(id) {
            return;
        }
        let Some(event) = state.event(id) else { return };
        let room = diagnostics::room(&life.to_string(), &event.scope);
        let kind = if status.is_some() { DELIVERY } else { OBSERVED };
        for listener in listeners {
            if listener.delivered_only && status != Some("delivered") {
                continue;
            }
            let job = Job {
                room: room.clone(),
                life,
                source: id.to_owned(),
                revision,
                listener,
                kind,
                status,
            };
            app.plugins.observers.push(app, job);
        }
    }
}

/// Report a committed transition, never the transient dispatch reservation.
pub(in crate::web) fn delivery(
    app: &App,
    db: &Ledger,
    id: &str,
    batch: Batch,
    before: Option<&DeliveryStatus>,
    after: Option<&DeliveryStatus>,
) {
    if before == after {
        return;
    }
    let status = match after {
        Some(DeliveryStatus::Delivered(_)) => "delivered",
        Some(DeliveryStatus::Rejected(_)) => "rejected",
        Some(DeliveryStatus::Uncertain) => "uncertain",
        Some(DeliveryStatus::Suppressed) => "suppressed",
        None => return,
    };
    if matches!(after, Some(DeliveryStatus::Delivered(_))) {
        if let Ok(state) = db.snapshot() {
            if state.learner_pending(id) {
                learner::wake(app);
            }
        }
    }
    batch.queue(app, db, id, Some(status));
}

#[derive(Default, Serialize, Clone)]
struct Counters {
    completed: u64,
    failed: u64,
    dropped: u64,
    last_at: Option<i64>,
    last_status: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Observers {
    queue: OnceLock<Option<mpsc::SyncSender<Job>>>,
    stats: Mutex<BTreeMap<(String, String, String), Counters>>,
}

enum ResultKind {
    Completed,
    Failed,
    Dropped,
}

impl Observers {
    pub fn stats(&self, item: &Install) -> Value {
        let Ok(stats) = self.stats.lock() else {
            return json!([]);
        };
        Value::Array(
            item.package()
                .manifest
                .components
                .iter()
                .filter(|c| subscription(&c.kind))
                .map(|c| {
                    let record = stats
                        .get(&(item.generation.clone(), c.kind.clone(), c.name.clone()))
                        .cloned()
                        .unwrap_or_default();
                    let mut row = json!(record);
                    row["kind"] = json!(c.kind);
                    row["name"] = json!(c.name);
                    row
                })
                .collect(),
        )
    }

    fn record(&self, job: &Job, result: ResultKind) {
        let Ok(mut stats) = self.stats.lock() else {
            return;
        };
        let key = (
            job.listener.generation.clone(),
            job.kind.to_owned(),
            job.listener.name.clone(),
        );
        if stats.len() >= 4096 && !stats.contains_key(&key) {
            if let Some(old) = stats
                .iter()
                .min_by_key(|(_, s)| s.last_at)
                .map(|(k, _)| k.clone())
            {
                stats.remove(&old);
            }
        }
        let counters = stats.entry(key).or_default();
        match result {
            ResultKind::Completed => counters.completed += 1,
            ResultKind::Failed => counters.failed += 1,
            ResultKind::Dropped => counters.dropped += 1,
        }
        counters.last_at = Some(config::now());
        counters.last_status = job.status;
    }

    fn dropped(&self, app: &App, job: &Job) {
        self.record(job, ResultKind::Dropped);
        app.plugins.log.record(Some(job.record()), Status::Dropped);
    }
    fn push(&self, app: &App, job: Job) {
        let sender = self.queue.get_or_init(|| {
            let (send, recv) = mpsc::sync_channel(BACKLOG);
            let host = Arc::downgrade(&app.plugins);
            let data = app.data.clone();
            std::thread::Builder::new()
                .name("aionema-events".into())
                .spawn(move || worker(host, data, recv))
                .ok()?;
            Some(send)
        });
        if let Some(sender) = sender {
            if let Err(mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) =
                sender.try_send(job)
            {
                self.dropped(app, &job);
            }
        } else {
            self.dropped(app, &job);
        }
    }
}

impl Job {
    fn record(&self) -> Record {
        Record::subscriber(
            &self.life.to_string(),
            &self.listener,
            self.kind,
            &self.room,
        )
    }
}

fn worker(host: Weak<Host>, data: PathBuf, recv: mpsc::Receiver<Job>) {
    for job in recv {
        let Some(host) = host.upgrade() else { break };
        let record = job.record();
        let (result, status) = match observe(&host, &data, &job) {
            Ok(ResultKind::Completed) => (ResultKind::Completed, Status::Ok),
            Ok(ResultKind::Dropped) => (ResultKind::Dropped, Status::Stale),
            Ok(ResultKind::Failed) => (ResultKind::Failed, Status::Failed),
            Err(error) => (ResultKind::Failed, Status::from_error(&error)),
        };
        host.log.record(Some(record), status);
        host.observers.record(&job, result);
    }
}

fn observe(host: &Host, data: &Path, job: &Job) -> Result<ResultKind, HostError> {
    let python = host.python().ok_or(HostError::Bad(NO_PYTHON))?;
    let db = Ledger::open_read_only(life_path(data))?;
    let mut settings = config::Settings::open(&config::Settings::path(data))?;
    let listener = &job.listener;
    let prepared = settings.with_plugin_host(|c| {
        let Some(item) =
            market::installed(c, &job.life.to_string(), &listener.plugin)?.filter(|p| {
                p.enabled
                    && p.generation == listener.generation
                    && p.package().manifest.component(job.kind, &listener.name)
            })
        else {
            return Ok(None);
        };
        let Some(view) = db.plugin_observation(
            job.life,
            &job.source,
            job.revision,
            job.kind == OBSERVED,
            &WallClock,
        )?
        else {
            return Ok(None);
        };
        Ok(Some((item, view)))
    })?;
    let Some((item, view)) = prepared else {
        return Ok(ResultKind::Dropped);
    };
    let message_id = sha(serde_json::to_vec(&(
        job.life,
        &listener.plugin,
        &listener.generation,
        &job.source,
    ))?);
    let notice = Notice {
        id: sha(serde_json::to_vec(&(&message_id, job.kind, job.status))?),
        message_id,
        platform: view.platform,
        audience: view.audience,
        status: job.status,
    };
    // These workers never compete with command or hook execution slots.
    // Discard even valid logs after completion, keeping only aggregate counts.
    runner::run(
        python,
        host.environments.verify(&item, python)?.as_deref(),
        item.package(),
        item.config(),
        &runner::Storage::new(),
        runner::Invocation {
            services: None,
            candidates: None,
            arguments: None,
            kind: job.kind,
            name: &listener.name,
            text: &view.text,
            roles: &[],
            group_id: None,
            event: Some(&notice),
        },
    )?;
    Ok(ResultKind::Completed)
}
