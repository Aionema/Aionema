//! Keep observation and planning in life order. A draft can then wait for
//! follow-ups without holding either the life lock or a database connection.
use super::*;
mod batch;
mod queue;
use aionema_life::LifeId;
use aionema_runtime::Stage;
pub(super) use queue::{Inbox, Origin, run};
use std::{collections::HashSet, sync::Mutex, time::Duration};

type Key = (LifeId, String);
pub(super) type Waiters = Arc<Mutex<HashSet<Key>>>;

// The ledger is authoritative. This reservation only ensures that a concurrent
// retry cannot take the original HTTP request's handoff while it sleeps.
struct Reservation {
    waiters: Waiters,
    key: Key,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

pub(super) enum Target {
    Console {
        who: EditorIdentity,
        receipt_only: bool,
    },
    Bridge,
    Platform {
        remote: String,
        media: &'static str,
        connection: uuid::Uuid,
        permit: Option<platforms::Permit>,
    },
}

pub(super) enum Step {
    Receive(Box<Incoming>),
    Complete(Json<Value>),
    Waiting(Box<Pending>),
}

pub(super) struct Pending {
    owner: Reservation,
    scope: Scope,
    target: Target,
    wait_ms: u64,
}

async fn finish(app: App, step: Step) -> Result<Json<Value>, HostError> {
    let pending = match step {
        Step::Complete(response) => return Ok(response),
        Step::Receive(_) => return Err(StoreError::Stale.into()),
        Step::Waiting(pending) => pending,
    };
    tokio::time::sleep(Duration::from_millis(pending.wait_ms)).await;
    let turn = app.serial.clone().lock_owned().await;
    blocking(move || {
        let _turn = turn;
        let mut ledger = app.ledger()?;
        let (life, id) = &pending.owner.key;
        let state = ledger.snapshot()?;
        if state.birth().life_id != *life
            || state.event(id).is_none_or(|e| e.scope != pending.scope)
        {
            return Err(StoreError::Stale.into());
        }
        if let Target::Console { who, .. } = &pending.target {
            app.settings()?.with_login(who, |_| Ok(()))?;
        }
        // Never re-run planning, even after a policy change or a failed model.
        let result = pending.target.finish(
            &app,
            &mut ledger,
            &pending.scope,
            id,
            state.queued_action(id),
            false,
        );
        if state.initiative_enabled() {
            app.initiative_ready.notify_one();
        }
        result
    })
    .await
}

fn plan(
    app: &App,
    ledger: &mut Ledger,
    scope: Scope,
    id: String,
    target: Target,
    observation: Option<plugins::Batch>,
) -> Result<Step, HostError> {
    // Redelivery may pick up a previously committed draft after a cancelled
    // waiter. Never re-open a lost planning context or repeat a model call.
    let state = if observation.is_some() {
        let _grant = target.pin(app, &scope, &id);
        match plan_chat(app, ledger, &scope, &id) {
            Err(HostError::Store(StoreError::Stale)) if !app.platforms.review_current(&scope) => {
                ledger.snapshot()?
            }
            other => other?,
        }
    } else {
        let state = ledger.snapshot()?;
        if state.needs_plan(&id) {
            ledger.skip_chat_decision(&scope, &id, &WallClock)?;
        }
        state
    };
    // Capture subscriptions at arrival. Release only after the current
    // planner's authority, decision and confidentiality have settled.
    if let Some(listeners) = observation {
        listeners.observed(app, ledger, &id);
    }
    if state.learner_pending(&id) {
        learner::wake(app);
    }
    let action = state.queued_action(&id);
    if let Some(action) = action {
        let key = (action.life_id, id.clone());
        let wait_ms = state.reply_wait_ms(&id, config::now());
        let mut slots = app.waiters.lock().unwrap_or_else(|e| e.into_inner());
        if slots.contains(&key) {
            drop(slots);
            return target
                .finish(app, ledger, &scope, &id, None, true)
                .map(Step::Complete);
        }
        if wait_ms > 0 {
            slots.insert(key.clone());
            let owner = Reservation {
                waiters: app.waiters.clone(),
                key,
            };
            return Ok(Step::Waiting(Box::new(Pending {
                owner,
                scope,
                target,
                wait_ms,
            })));
        }
    }
    let result = target.finish(app, ledger, &scope, &id, action, false);
    // An opening is armed by a confirmed receipt. A notification before
    // handoff could let the worker see an empty queue and go back to sleep.
    if state.initiative_enabled() {
        app.initiative_ready.notify_one();
    }
    result.map(Step::Complete)
}

impl Target {
    fn pin(&self, app: &App, scope: &Scope, id: &str) -> Option<platforms::Pin> {
        if let Self::Platform {
            connection, permit, ..
        } = self
        {
            return app.platforms.pin(scope, id, *connection, *permit);
        }
        None
    }

    fn finish(
        self,
        app: &App,
        ledger: &mut Ledger,
        scope: &Scope,
        id: &str,
        action: Option<&Action>,
        waiting: bool,
    ) -> Result<Json<Value>, HostError> {
        match self {
            Self::Console { receipt_only, .. } => {
                let delivery = if action.is_some() {
                    handoff(app, ledger, id, &mut ConsoleSender)?
                } else {
                    ledger.delivery_status(id)?
                };
                let snap = ledger.snapshot()?;
                // A cancellation can retire a draft while this request sleeps.
                // Never expose an unsent reply through a decision or its retry.
                let decision = snap.trace().iter().rev().find_map(|t| match &t.stage {
                    aionema_runtime::Stage::Decision { choice, .. }
                        if t.event == id
                            && (choice.message().is_none()
                                || matches!(delivery, Some(DeliveryStatus::Delivered(_)))) =>
                    {
                        Some(choice)
                    }
                    _ => None,
                });
                if receipt_only {
                    // A fresh dialogue read controls visibility. A queued send
                    // never needs to project or retain an entire transcript.
                    let unavailable = decision.is_none()
                        && !waiting
                        && snap.trace().iter().rev().any(|t| {
                            t.event == id
                                && matches!(
                                    t.stage,
                                    Stage::DecisionUnavailable
                                        | Stage::ReplyStopped(_)
                                        | Stage::ToolStopped(_)
                                )
                        });
                    return Ok(Json(
                        json!({"decision":decision, "waiting":waiting, "unavailable":unavailable, "revision":snap.revision()}),
                    ));
                }
                Ok(Json(
                    json!({"decision":decision, "delivery":delivery, "waiting":waiting,
                               "messages":snap.dialogue(scope)}),
                ))
            }
            Self::Bridge => {
                let mut sender = Handoff::default();
                let status = if action.is_some() {
                    handoff(app, ledger, id, &mut sender)?
                } else {
                    ledger.delivery_status(id)?
                };
                let attachment = sender
                    .0
                    .as_ref()
                    .and_then(|a| a.media.as_ref())
                    .map(|m| ledger.chat_media(scope, &m.digest))
                    .transpose()?
                    .flatten()
                    .map(|(mime, b)| json!({"mime":mime,"data":STANDARD.encode(b)}));
                Ok(Json(
                    json!({"event":id, "action":sender.0, "attachment":attachment,
                               "status":status, "waiting":waiting}),
                ))
            }
            Self::Platform {
                remote,
                media,
                connection,
                permit,
            } => {
                let status = if let Some(action) = action {
                    let _grant = app.platforms.pin(scope, id, connection, permit);
                    platforms::deliver_on(
                        app,
                        ledger,
                        action,
                        (!remote.is_empty()).then_some(remote.as_str()),
                        Some(connection),
                    )?
                } else {
                    ledger.delivery_status(id)?
                };
                Ok(Json(json!({"accepted":true, "event":id, "media":media,
                               "status":status, "waiting":waiting})))
            }
        }
    }
}

pub(super) struct Incoming {
    pub(super) db: Ledger,
    pub(super) scope: Scope,
    id: String,
    target: Target,
    pub(super) access: Access,
    pub(super) input: Option<ChatInput>,
}

impl Step {
    pub(super) fn receive(db: Ledger, input: ChatInput, access: Access, target: Target) -> Self {
        Self::Receive(Box::new(Incoming {
            db,
            scope: input.scope.clone(),
            id: input.id.clone(),
            target,
            access,
            input: Some(input),
        }))
    }

    pub(super) fn duplicate(
        db: Ledger,
        scope: Scope,
        id: String,
        access: Access,
        target: Target,
    ) -> Self {
        Self::Receive(Box::new(Incoming {
            db,
            scope,
            id,
            target,
            access,
            input: None,
        }))
    }
}
