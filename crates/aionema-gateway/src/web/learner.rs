//! The ledger holds the queue. Wait for any active turn before
//! changing its ledger, but keep service and plugin I/O outside that lock.
use super::*;
use crate::config::Settings;
use aionema_life::LifeId;
use aionema_runtime::store::learner::Input;
use rusqlite::Connection;
use std::sync::{OnceLock, mpsc};

struct Job {
    app: App,
    life: LifeId,
    scope: Scope,
    id: String,
    admitted: i64,
}

#[derive(Default)]
pub(super) struct Queue(OnceLock<Option<mpsc::SyncSender<App>>>);

impl App {
    /// Called by the server only after it owns the listener. Reuse the same
    /// worker and receipt checks as live turns, without replaying a generation.
    pub fn resume_learning(&self) -> Result<(), HostError> {
        if !self.is_shadow() && !self.setup_required() {
            let state = Ledger::open_read_only(life_path(&self.data))?.snapshot()?;
            if !state.pending_learning(&WallClock).is_empty() {
                wake(self);
            }
        }
        Ok(())
    }
}

pub(super) fn wake(app: &App) {
    let queue = app.learner.0.get_or_init(|| {
        let (send, recv) = mpsc::sync_channel::<App>(1);
        std::thread::Builder::new()
            .name("aionema-learner".into())
            .spawn(move || {
                for app in recv {
                    if drain(&app).is_err() {
                        eprintln!("The learning queue could not be read.");
                    }
                }
            })
            .ok()?;
        Some(send)
    });
    if let Some(send) = queue {
        // A full channel already holds a wake for the next snapshot. Every
        // caller signals after its decision or receipt has been committed.
        let _ = send.try_send(app.clone());
    }
}

fn drain(app: &App) -> Result<(), HostError> {
    let mut db = app.ledger()?;
    let state = db.snapshot()?;
    let life = state.birth().life_id;
    let pending = state.pending_learning(&WallClock);
    drop(state);
    for (id, scope, admitted) in pending {
        let job = Job {
            app: app.clone(),
            life,
            scope,
            id,
            admitted,
        };
        // An organizer may have queued one interpretation of the uses it
        // just accepted. Both stages independently reserve and settle costs.
        for stage in 0..2 {
            if stage == 1 && !db.snapshot()?.learner_pending(&job.id) {
                break;
            }
            if job.run(&mut db).is_err() {
                let _turn = app.serial.blocking_lock();
                if db
                    .skip_pending_learning(life, &job.id, admitted, &WallClock)
                    .is_err()
                {
                    eprintln!("A pending learner task could not be retired.");
                }
                break;
            }
        }
    }
    Ok(())
}

impl Job {
    fn active(&self, c: &Connection, input: &Input, tuning: i64) -> Result<bool, HostError> {
        Ok(input.life() == self.life
            && input.scope() == &self.scope
            && input.event() == self.id
            && input.admitted() == self.admitted
            && self.app.platforms.review_current(&self.scope)
            && Settings::tuning_version(c, self.life)? == tuning
            && plugins::learner_grant(c, self.life)?.as_deref() == input.hooks())
    }

    fn run(&self, db: &mut Ledger) -> Result<(), HostError> {
        logging::around(db, &self.scope, std::slice::from_ref(&self.id), |db| {
            self.organize(db)
        })
    }

    fn organize(&self, db: &mut Ledger) -> Result<(), HostError> {
        let (input, model, tuning, metered) = {
            let _turn = self.app.serial.blocking_lock();
            self.app.settings()?.with_registry(db, None, |c, _, db| {
                let generation = visual_memory::learner_generation(&self.app, c, db, &self.scope)?;
                let input = db
                    .learner_input(&self.id, generation.as_deref(), &WallClock)?
                    .ok_or(StoreError::Stale)?;
                let tuning = Settings::tuning_version(c, self.life)?;
                if !self.active(c, &input, tuning)? {
                    return Err(StoreError::Stale.into());
                }
                let model = Settings::connect_role(
                    if input.uses_planner() {
                        "chat"
                    } else {
                        "learner"
                    },
                    c,
                    self.life,
                    input.target(),
                    vec![self.scope.clone()],
                )?;
                Ok((input, model, tuning, db.snapshot()?.budget()?.is_some()))
            })?
        };
        let quote = if metered {
            Some(
                model
                    .learner_quote(&input)
                    .map_err(|_| StoreError::Budget("learner quote"))?,
            )
        } else {
            None
        };
        let reservation = {
            let _turn = self.app.serial.blocking_lock();
            self.app.settings()?.with_registry(db, None, |c, _, db| {
                if !self.active(c, &input, tuning)? {
                    return Err(StoreError::Stale.into());
                }
                Ok(db.reserve_learning(input, quote, &WallClock)?)
            })?
        };
        let report = model.learn_catalog(&reservation).ok();
        let kept = match &report {
            Some(r) => plugins::filter_learner(&self.app, db, &reservation, r).ok(),
            None => Some(Vec::new()),
        };
        let _turn = self.app.serial.blocking_lock();
        self.app.settings()?.with_registry(db, None, |c, _, db| {
            let kept =
                kept.filter(|_| self.active(c, reservation.input(), tuning).unwrap_or(false));
            Ok(db.finish_learning(reservation, report, kept.as_deref(), &WallClock)?)
        })
    }
}
