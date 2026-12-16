//! Persist attachments and original observations in FIFO order. Only the
//! admitted ordinary groups share a short review. Every delivery stays local
//! to the request that acquired the opportunity.
use super::*;
use aionema_runtime::store::personality::ordinary_message;
use queue::Reply;

struct Entry {
    id: String,
    scope: Scope,
    target: Target,
    access: Access,
    observation: Option<plugins::Batch>,
    reply: Reply,
}

#[derive(Default)]
pub(super) struct Batch {
    entries: Vec<Entry>,
    limit: usize,
}

impl Target {
    fn verify(&self, app: &App, scope: &Scope) -> Result<(), HostError> {
        match self {
            Self::Console { who, .. } => app.settings()?.with_login(who, |_| Ok(())),
            Self::Platform {
                connection, permit, ..
            } if !platforms::current(app, scope, *connection)
                || !app.platforms.permits(scope, *permit) =>
            {
                Err(StoreError::Stale.into())
            }
            _ => Ok(()),
        }
    }

    fn observe(
        &self,
        app: &App,
        db: &mut Ledger,
        input: Option<ChatInput>,
        access: Access,
    ) -> Result<Option<plugins::Batch>, HostError> {
        let Some(input) = input else { return Ok(None) };
        let listeners = if access.mode == Mode::Active {
            plugins::Batch::incoming(app, db)
        } else {
            plugins::Batch::default()
        };
        let inserted = match self {
            Self::Console { who, .. } => app.settings()?.with_branch_operator(who, |identity| {
                Ok(db.receive_owned_chat_at_version(identity, input, access.version, &WallClock)?)
            })?,
            _ => {
                self.verify(app, &input.scope)?;
                db.receive_chat_at_version(input, access.version, &WallClock)?
            }
        };
        Ok(inserted.then_some(listeners))
    }
}

impl Batch {
    pub(super) fn push(
        mut self,
        app: &App,
        reply: Reply,
        step: Result<Step, HostError>,
        more: bool,
    ) -> Option<Self> {
        let incoming = match step {
            Ok(Step::Receive(value)) => *value,
            other => {
                if !self.entries.is_empty() {
                    match app.ledger() {
                        Ok(mut db) => self.flush(app, &mut db),
                        Err(error) => self.reject(error),
                    }
                }
                let _ = reply.send(other);
                return None;
            }
        };
        let Incoming {
            mut db,
            scope,
            id,
            target,
            input,
            access,
        } = incoming;
        let ordinary = input
            .as_ref()
            .is_some_and(|v| group_planning::batchable(&db, &scope, access, v));
        if !self.entries.is_empty()
            && (!ordinary || self.entries[0].scope != scope || self.entries[0].access != access)
        {
            self.flush(app, &mut db);
        }
        if ordinary && more && self.entries.is_empty() {
            self.limit = match group_planning::capacity(app, Some(&room_id(&scope))) {
                Ok(n @ 2..=16) => n,
                Ok(_) => 1,
                Err(error) => {
                    let _ = reply.send(Err(error));
                    return None;
                }
            };
        }
        let observation = match target.observe(app, &mut db, input, access) {
            Ok(listeners) => listeners,
            Err(error) => {
                self.flush(app, &mut db);
                let result = if !matches!(target, Target::Console { .. })
                    && matches!(error, HostError::Store(StoreError::Stale))
                {
                    Ok(Step::Complete(sources::ignored("source_changed")))
                } else {
                    Err(error)
                };
                let _ = reply.send(result);
                return None;
            }
        };
        self.entries.push(Entry {
            id,
            scope,
            target,
            access,
            observation,
            reply,
        });
        if ordinary && more && self.entries.len() < self.limit {
            return Some(self);
        }
        self.flush(app, &mut db);
        None
    }

    fn review(&self, app: &App, db: &mut Ledger) -> Result<(), HostError> {
        if self.entries.is_empty() || self.entries[0].scope.audience != Audience::Group {
            return Ok(());
        }
        let first = &self.entries[0];
        let state = db.snapshot()?;
        if state.source_access(&first.scope)? != first.access {
            return Err(StoreError::Stale.into());
        }
        for entry in &self.entries {
            entry.target.verify(app, &entry.scope)?;
        }
        let ids = self
            .entries
            .iter()
            .filter(|entry| {
                entry.observation.is_some()
                    && state.needs_plan(&entry.id)
                    && state
                        .event(&entry.id)
                        .is_some_and(|e| e.scope == entry.scope && ordinary_message(e))
            })
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>();
        drop(state);
        if !ids.is_empty() {
            let _grants = self
                .entries
                .iter()
                .filter(|e| e.observation.is_some())
                .filter_map(|e| e.target.pin(app, &e.scope, &e.id))
                .collect::<Vec<_>>();
            group_planning::review(app, db, &first.scope, &ids)?;
        }
        Ok(())
    }

    fn reject(&mut self, error: HostError) {
        let mut first = Some(error);
        for entry in self.entries.drain(..) {
            let _ = entry.reply.send(Err(first
                .take()
                .unwrap_or_else(|| StoreError::Stale.into())));
        }
    }

    fn flush(&mut self, app: &App, db: &mut Ledger) {
        if let Err(error) = self.review(app, db) {
            for entry in &self.entries {
                if entry.observation.is_some() {
                    let _ = db.skip_chat_decision(&entry.scope, &entry.id, &WallClock);
                }
            }
            self.reject(error);
            return;
        }
        for entry in self.entries.drain(..) {
            let Entry {
                id,
                scope,
                target,
                observation,
                reply,
                ..
            } = entry;
            let outcome = match target.verify(app, &scope) {
                Ok(()) => plan(app, db, scope, id, target, observation),
                Err(error) => {
                    if observation.is_some() {
                        let _ = db.skip_chat_decision(&scope, &id, &WallClock);
                    }
                    Err(error)
                }
            };
            let _ = reply.send(outcome);
        }
    }
}
