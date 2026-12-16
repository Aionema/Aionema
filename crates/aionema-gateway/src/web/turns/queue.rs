//! One FIFO per live gateway. Reserve the position synchronously, before
//! awaiting a grant lookup, a provider, or any transport-specific work.
use super::*;
use futures_util::{FutureExt, future::BoxFuture};
use std::collections::VecDeque;
use tokio::sync::{OwnedMutexGuard, oneshot};

pub(in crate::web) type Inbox = Arc<Mutex<Queue>>;
pub(super) type Reply = oneshot::Sender<Result<Step, HostError>>;
type Receive = Box<dyn FnOnce(&App, sources::Arrival) -> Result<Step, HostError> + Send>;

#[derive(PartialEq, Eq)]
pub(in crate::web) enum Origin {
    Console(String, String),
    Platform(uuid::Uuid),
    Bridge,
}

struct Job {
    room: Option<String>,
    origin: Origin,
    slot: Option<BoxFuture<'static, OwnedMutexGuard<()>>>,
    arrival: BoxFuture<'static, Result<sources::Arrival, HostError>>,
    idle: bool,
    arrived: tokio::time::Instant,
    receive: Option<Receive>,
    reply: Reply,
}

#[derive(Default)]
pub(in crate::web) struct Queue {
    active: bool,
    wake: Arc<tokio::sync::Notify>,
    waiting: VecDeque<Job>,
}

impl Queue {
    // Freeze a prefix before doing any work. A later arrival can take part
    // only in the next pass, even if a media download takes a long time.
    fn prefix(&self, first: &Job) -> usize {
        if first.idle || first.room.is_none() {
            return 1;
        }
        1 + self
            .waiting
            .iter()
            .take(15)
            .take_while(|job| job.room == first.room && job.origin == first.origin)
            .count()
    }
}

// A Tokio FIFO slot is reserved on first poll, not at future creation.
// Start it now so a later settings change or receipt cannot pass an
// already queued chat. Starting the grant read here pins it at the same
// boundary. The owner polls again with its own waker when the job is due.
fn start<T: Send + 'static>(
    task: impl Future<Output = T> + Send + 'static,
) -> (BoxFuture<'static, T>, bool) {
    let mut waiting = task.boxed();
    match waiting.as_mut().now_or_never() {
        Some(value) => (std::future::ready(value).boxed(), true),
        None => (waiting, false),
    }
}

pub(in crate::web) fn run(
    app: App,
    room: Option<String>,
    origin: Origin,
    receive: impl FnOnce(&App, sources::Arrival) -> Result<Step, HostError> + Send + 'static,
) -> impl Future<Output = Result<Json<Value>, HostError>> + Send + 'static {
    let (reply, result) = oneshot::channel();
    {
        let mut queue = app.inbox.lock().unwrap_or_else(|e| e.into_inner());
        let (slot, idle) = start(app.serial.clone().lock_owned());
        let arrival = if idle {
            std::future::ready(Ok(sources::Arrival::Immediate)).boxed()
        } else {
            start(sources::arrival(life_path(&app.data), room.clone())).0
        };
        queue.waiting.push_back(Job {
            room,
            origin,
            slot: Some(slot),
            arrival,
            idle,
            arrived: tokio::time::Instant::now(),
            receive: Some(Box::new(receive)),
            reply,
        });
        queue.wake.notify_one();
        if !queue.active {
            queue.active = true;
            tokio::spawn(drain(app.clone()));
        }
    }
    async move {
        let step = result
            .await
            .map_err(|_| HostError::Bad("inbound worker stopped"))??;
        // A burst sleep belongs to this caller, never to the FIFO worker.
        finish(app, step).await
    }
}

/// Freeze a random target once. The deadline runs from the original
/// arrival, including time spent waiting for a previous model request.
/// A different room wakes this queue immediately. No periodic polling.
async fn collect(app: &App, head: &mut Job, limit: usize, wait_ms: u16) -> usize {
    if limit <= 1 {
        return 1;
    }
    let deadline = head.arrived + Duration::from_millis(u64::from(wait_ms));
    if wait_ms > 0 {
        head.idle = false;
    }
    loop {
        let wake = {
            let queue = app.inbox.lock().unwrap_or_else(|e| e.into_inner());
            let available = queue.prefix(head);
            if available >= limit
                || queue.waiting.len() >= available
                || tokio::time::Instant::now() >= deadline
            {
                return available.min(limit);
            }
            queue.wake.clone()
        };
        let _ = tokio::time::timeout_at(deadline, wake.notified()).await;
    }
}

async fn prepare(app: &App, job: &mut Job) -> Result<Step, HostError> {
    let prior = job.arrival.as_mut().await?;
    if job.reply.is_closed() {
        return Err(StoreError::Stale.into());
    }
    let receive = job.receive.take().ok_or(StoreError::Stale)?;
    let host = app.clone();
    blocking(move || receive(&host, prior)).await
}

async fn drain(app: App) {
    loop {
        let mut head = {
            let mut queue = app.inbox.lock().unwrap_or_else(|e| e.into_inner());
            let Some(job) = queue.waiting.pop_front() else {
                queue.active = false;
                return;
            };
            job
        };
        let turn = head.slot.take().expect("head owns its turn").await;
        let prepared = prepare(&app, &mut head).await;
        let planned = blocking(move || {
            let bounds = match &prepared {
                Ok(Step::Receive(msg)) => group_planning::window(msg)?,
                _ => (1, 0),
            };
            Ok((prepared, bounds))
        })
        .await;
        let (input, (limit, wait_ms)) = match planned {
            Ok(data) => data,
            Err(error) => {
                let _ = head.reply.send(Err(error));
                continue;
            }
        };
        let count = collect(&app, &mut head, limit, wait_ms).await;
        let mut first = Some((head.reply, input));
        let mut batch = batch::Batch::default();
        for index in 0..count {
            let (reply, input) = if let Some(value) = first.take() {
                value
            } else {
                let mut job = app
                    .inbox
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .waiting
                    .pop_front()
                    .expect("single consumer owns the prefix");
                drop(job.slot.take());
                let step = prepare(&app, &mut job).await;
                (job.reply, step)
            };
            let host = app.clone();
            let next = blocking(move || {
                let input = if reply.is_closed() {
                    Err(StoreError::Stale.into())
                } else {
                    input
                };
                Ok(batch.push(&host, reply, input, index + 1 < count))
            })
            .await;
            match next {
                Ok(Some(open)) => batch = open,
                _ => break,
            }
        }
        drop(turn);
    }
}

#[cfg(test)]
mod tests;
