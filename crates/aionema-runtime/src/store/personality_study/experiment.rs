//! Operator-bound paired trials. Authorization is checked on both sides of CPU work.
use super::*;
use crate::{
    ethos::daily::intervention::{Comparison, Treatment, compare},
    store::{editor::EditorIdentity, personality::PersonalityEvent},
};
use aionema_life::ethos::e5::Bundle;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_TRIALS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub life: LifeId,
    pub scope: Scope,
    pub experiment: String,
    pub checkpoint: i64,
    pub version: i64,
    pub model_version: i64,
    pub observations: usize,
    pub binding_sha256: String,
}

#[derive(Serialize)]
pub struct Experiment {
    #[serde(flatten)]
    pub offer: Offer,
    pub branch: String,
    pub trials: Vec<Trial>,
}

pub struct Intervention {
    pub id: Uuid,
    pub offer: Offer,
    pub treatment: Treatment,
    pub sample: String,
    pub reason: String,
    pub confirm: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trial {
    pub id: Uuid,
    pub operator: String,
    pub at: i64,
    pub reason: String,
    pub treatment: Treatment,
    pub sample_sha256: String,
    pub comparison: Comparison,
}

struct Authorized {
    offer: Offer,
    branch: String,
    events: Vec<PersonalityEvent>,
}

fn authorize(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    binding: &str,
    at: i64,
    expires_at: i64,
) -> Result<Authorized> {
    if at >= expires_at || who.expected_branch.is_none() {
        return Err(Error::Scope.into());
    }
    editor::writable(tx, scope, at)?;
    let (branch, spec) = editor::editor(tx, state, who, scope, at)?;
    let frozen = study::load_checkpoint(tx, spec.checkpoint)?;
    let version = frozen.subject.personality_version(scope);
    if state.birth().life_id != frozen.birth().life_id || frozen.revision() != spec.checkpoint {
        return Err(StoreError::Stale);
    }
    for snapshot in [&frozen, state] {
        snapshot.active()?;
        if !snapshot.subject.grant(scope).is_some_and(|g| g.can_send)
            || snapshot.subject.external_profile(scope).is_none()
            || snapshot.subject.personality_version(scope) != version
            || snapshot.personality(scope)?.binding_sha256.as_deref() != Some(binding)
        {
            return Err(Error::Scope.into());
        }
    }

    // No current-turn exception for confidential material. New observations
    // may follow the checkpoint but cannot enter the frozen prefix.
    let rows = frozen.subject.personality_rows(scope, None);
    if !state
        .subject
        .personality_rows(scope, None)
        .starts_with(&rows)
    {
        return Err(StoreError::Stale);
    }
    let offer = Offer {
        life: frozen.birth().life_id,
        scope: scope.clone(),
        experiment: spec.experiment,
        checkpoint: spec.checkpoint,
        version,
        model_version: state.subject.model_version(scope),
        observations: rows.len(),
        binding_sha256: binding.into(),
    };
    let events = rows
        .into_iter()
        .map(PersonalityEvent::from_observation)
        .collect();
    Ok(Authorized {
        offer,
        branch: branch.id().into(),
        events,
    })
}

fn find_trial(tx: &Transaction<'_>, branch: &str, request: &Intervention) -> Result<Option<Trial>> {
    let saved: Option<String> = tx
        .query_row(
            "SELECT record FROM personality_trials WHERE branch=?1 AND id=?2",
            params![branch, request.id.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(record) = saved {
        let trial: Trial = serde_json::from_str(&record)?;
        if trial.id != request.id
            || trial.reason != request.reason
            || trial.treatment != request.treatment
            || trial.sample_sha256 != sample_hash(&request.sample)
        {
            return Err(StoreError::Stale);
        }
        return Ok(Some(trial));
    }
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM personality_trials WHERE branch=?1",
        [branch],
        |r| r.get(0),
    )?;
    if count >= MAX_TRIALS as i64 {
        return Err(StoreError::Budget(
            "this branch already has 32 personality comparisons",
        ));
    }
    Ok(None)
}

fn sample_hash(sample: &str) -> String {
    format!("{:x}", Sha256::digest(sample.as_bytes()))
}

/// This value holds the authorized inputs only during one local request.
pub struct Prepared {
    allowed: Authorized,
    request: Intervention,
    existing: Option<Trial>,
}

/// Only the paired computation can construct a completed trial.
pub struct Completed {
    prepared: Prepared,
    comparison: Comparison,
}

impl Prepared {
    pub fn evaluate(self, bundle: &Bundle, cancelled: impl Fn() -> bool) -> Result<Completed> {
        if self.allowed.offer.binding_sha256 != bundle.descriptor.binding_sha256 || cancelled() {
            return Err(StoreError::Stale);
        }
        let comparison = if let Some(existing) = &self.existing {
            existing.comparison.clone()
        } else {
            compare(
                bundle,
                &self.allowed.offer.scope,
                &self.allowed.events,
                &self.request.sample,
                self.request.treatment,
                cancelled,
            )
            .map_err(|_| {
                StoreError::Research("could not replay the authorized personality history")
            })?
        };
        Ok(Completed {
            prepared: self,
            comparison,
        })
    }
}

fn save_trial(tx: &Transaction<'_>, live: &Authorized, trial: &Trial) -> Result<()> {
    // A catalog can cover only a subset of the observations in a trajectory.
    // Register the full dependency set for source withdrawal and erasure.
    let (session, dependencies): (String, String) = tx.query_row(
        "SELECT s.id,s.basis FROM research_sessions s JOIN research_branches b
         ON b.session=s.id WHERE b.id=?1",
        [&live.branch],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut basis: BTreeSet<String> = serde_json::from_str(&dependencies)?;
    let previous = basis.len();
    basis.extend(live.events.iter().map(|e| e.id.clone()));
    if basis.len() != previous {
        tx.execute(
            "UPDATE research_sessions SET basis=?1 WHERE id=?2",
            params![serde_json::to_string(&basis)?, session],
        )?;
    }
    tx.execute(
        "INSERT INTO personality_trials(branch,id,room,generation,observations,last_event,record)
         VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            live.branch,
            trial.id.to_string(),
            serde_json::to_string(&live.offer.scope)?,
            live.offer.version,
            live.offer.observations as i64,
            live.events.last().ok_or(StoreError::Stale)?.id,
            serde_json::to_string(trial)?,
        ],
    )?;
    Ok(())
}

impl Ledger {
    pub fn personality_experiment(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        binding: &str,
        expires_at: i64,
        clock: &impl Clock,
    ) -> Result<Experiment> {
        self.change(clock, "personality_experiment", |tx, state, at| {
            let allowed = authorize(tx, state, who, scope, binding, at, expires_at)?;
            let mut query = tx.prepare(
                "SELECT record FROM personality_trials WHERE branch=?1 ORDER BY rowid DESC",
            )?;
            let trials = query
                .query_map([&allowed.branch], |r| r.get::<_, String>(0))?
                .map(|r| Ok(serde_json::from_str(&r?)?))
                .collect::<Result<Vec<Trial>>>()?;
            Ok((
                Experiment {
                    offer: allowed.offer,
                    branch: allowed.branch,
                    trials,
                },
                false,
            ))
        })
    }

    pub fn prepare_personality_trial(
        &mut self,
        who: &EditorIdentity,
        request: Intervention,
        expires_at: i64,
        clock: &impl Clock,
    ) -> Result<Prepared> {
        if !request.confirm
            || request.id.is_nil()
            || request.sample.trim().is_empty()
            || request.sample.len() > 1024
            || request.reason.trim().is_empty()
            || request.reason.chars().count() > 160
            || request.offer.observations == 0
            || matches!(request.treatment,Treatment::SwapEarlier{after} if !(1..request.offer.observations).contains(&after))
        {
            return Err(Error::InvalidEvent.into());
        }
        self.change(clock, "prepare_personality_trial", |tx, state, at| {
            let allowed = authorize(
                tx,
                state,
                who,
                &request.offer.scope,
                &request.offer.binding_sha256,
                at,
                expires_at,
            )?;
            if request.offer != allowed.offer {
                return Err(StoreError::Stale);
            }
            let existing = find_trial(tx, &allowed.branch, &request)?;
            Ok((
                Prepared {
                    allowed,
                    request,
                    existing,
                },
                false,
            ))
        })
    }

    pub fn record_personality_trial(
        &mut self,
        who: &EditorIdentity,
        done: Completed,
        expires_at: i64,
        clock: &impl Clock,
        cancelled: impl Fn() -> bool,
    ) -> Result<Trial> {
        self.change(clock, "record_personality_trial", |tx, state, at| {
            let Prepared {
                allowed,
                request,
                existing,
            } = done.prepared;
            let offer = &allowed.offer;
            let live = authorize(
                tx,
                state,
                who,
                &offer.scope,
                &offer.binding_sha256,
                at,
                expires_at,
            )?;
            if live.branch != allowed.branch
                || live.offer != *offer
                || live.events != allowed.events
                || cancelled()
            {
                return Err(StoreError::Stale);
            }
            if let Some(saved) = find_trial(tx, &live.branch, &request)? {
                return Ok((saved, false));
            }
            // A retry never re-inserts a record that was retired in flight.
            if existing.is_some() {
                return Err(StoreError::Stale);
            }
            let trial = Trial {
                operator: who.operator.clone(),
                at,
                id: request.id,
                treatment: request.treatment,
                sample_sha256: sample_hash(&request.sample),
                reason: request.reason,
                comparison: done.comparison,
            };
            save_trial(tx, &live, &trial)?;
            if cancelled() {
                return Err(StoreError::Stale);
            }
            // Branch audit only. Do not advance the daily revision, invalidate
            // queued plans, change the cache or grant sending authority.
            Ok((trial, false))
        })
    }
}
