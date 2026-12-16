//! Private acceleration of the daily personality state machine. This table is
//! never an authority, a research input, or part of a portable life archive.
use super::*;
use aionema_life::Scope;

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS personality_cache(
        life TEXT PRIMARY KEY, generation INTEGER NOT NULL,
        binding TEXT NOT NULL, last_event TEXT NOT NULL, frame_count INTEGER NOT NULL,
        payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 33554432)
    );",
    )?;
    Ok(())
}

/// Only private derivatives live in this table. Older blobs are read once
/// through the original codec and promoted when the next frame is committed.
pub(super) fn migrate_pages(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS personality_cache_pages(
            life TEXT NOT NULL REFERENCES personality_cache(life) ON DELETE CASCADE,
            page INTEGER NOT NULL CHECK(page>=0),
            digest BLOB NOT NULL CHECK(length(digest)=32),
            payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1544 AND 395264),
            PRIMARY KEY(life,page)
        ) WITHOUT ROWID;",
    )?;
    Ok(())
}

#[cfg(feature = "ethos5m")]
mod pages;
#[cfg(feature = "ethos5m")]
mod pending;
#[cfg(feature = "ethos5m")]
pub(super) use pending::{Pending, settle};

#[cfg(feature = "ethos5m")]
pub(super) use pages::{load_checkpoint, save_checkpoint};

/// Remove invalidated derivatives atomically with the operation on the
/// original evidence. Ordinary appends can reuse the previous prefix.
pub(super) fn retire(
    tx: &Transaction<'_>,
    state: &Snapshot,
    operation: &str,
    room: Option<&Scope>,
) -> Result<()> {
    if state.lifecycle() != Lifecycle::Active {
        tx.execute("DELETE FROM personality_cache", [])?;
        return Ok(());
    }
    match operation {
        // Adding a room never changes the life trajectory. Explicit grant
        // withdrawal still invalidates derived data.
        "grant_chat_scope"
            if room.is_some_and(|scope| state.subject.grant(scope).is_some_and(|g| g.can_send)) => {
        }
        "chat_observe" | "observe" => {
            let previous: Option<(String, i64)> = tx
                .query_row(
                    "SELECT last_event,frame_count FROM personality_cache WHERE life=?1",
                    [state.birth().life_id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((id, count)) = previous {
                let rows = state.subject.life_rows(None);
                let matches = if count == 0 {
                    id.is_empty()
                } else {
                    usize::try_from(count)
                        .ok()
                        .and_then(|n| rows.get(n - 1))
                        .is_some_and(|(e, _)| e.id == id)
                };
                if !matches {
                    tx.execute("DELETE FROM personality_cache", [])?;
                }
            }
        }
        personality::OPERATION
        | "chat_recall"
        | "catalog_repair"
        | "grant_chat_scope"
        | "erase_evidence"
        | "review_archive_entry"
        | "import_archive"
        | "knowledge_revocation"
        | "terminate" => {
            tx.execute("DELETE FROM personality_cache", [])?;
        }
        _ => {}
    }
    Ok(())
}

/// The same eight uncalibrated readings used by the daily planner.
#[cfg(feature = "ethos5m")]
#[derive(Serialize)]
pub struct ObservationReadout {
    pub observations: usize,
    pub at: i64,
    pub affect: [f32; 8],
    pub change: [f32; 8],
}

/// A read-only operator view. An absent checkpoint is not a zero-valued state.
#[cfg(feature = "ethos5m")]
#[derive(Serialize)]
pub struct PersonalityView {
    pub life: LifeId,
    pub version: i64,
    pub model_version: i64,
    pub observations: usize,
    pub readout: Option<ObservationReadout>,
}

#[cfg(feature = "ethos5m")]
impl Snapshot {
    /// Prefix-only binding. Never substitute it for the model asset fingerprint.
    pub(in crate::store) fn initial_persona(
        &self,
        binding: &str,
    ) -> Result<crate::ethos::daily::identity::Seed> {
        crate::ethos::daily::identity::Seed::new(binding, self.subject.persona_seed().as_deref())
            .map_err(|_| Error::Model("invalid initial persona".into()).into())
    }
}

#[cfg(feature = "ethos5m")]
impl Ledger {
    /// Warm a newly authorized, restored trajectory without scheduling a
    /// decision or repeating a delivery. A concurrent change discards the cache.
    pub fn warm_personality(
        &mut self,
        bundle: &aionema_life::ethos::e5::Bundle,
        scope: &Scope,
        expected_version: i64,
    ) -> Result<bool> {
        let state = self.snapshot()?;
        state.active()?;
        let settings = state.personality(scope)?;
        if settings.version != expected_version
            || settings.binding_sha256.as_ref() != Some(&bundle.descriptor.binding_sha256)
            || state.subject.external_profile(scope).is_none()
        {
            return Ok(false);
        }
        let events: Vec<_> = state
            .subject
            .life_rows(None)
            .into_iter()
            .map(personality::PersonalityEvent::from_observation)
            .collect();
        let initial = state.initial_persona(&bundle.descriptor.binding_sha256)?;
        if events.is_empty() && !initial.present() {
            return Ok(false);
        }
        let last = events.last().map_or("", |e| e.id.as_str());
        let frames = state.identity_frames(&events)?;
        if let Some(cache) = load_checkpoint(&self.connection, &settings, &events)? {
            if crate::ethos::daily::identity::cached_signal(
                bundle, scope, &events, &frames, &cache, &initial,
            )
            .is_some()
            {
                return Ok(self.snapshot()?.revision() == state.revision());
            }
        }
        let payload =
            crate::ethos::daily::identity::advance(bundle, scope, &events, &frames, None, &initial)
                .map_err(|_| Error::Model("人格状态重放失败，原观察仍保留。".into()))?
                .checkpoint;
        if payload.is_empty() {
            return Ok(false);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = Self::read(&tx)?;
        if current.birth().life_id != settings.life || current.revision() != state.revision() {
            return Ok(false);
        }
        save_checkpoint(&tx, &settings, last, events.len(), &payload)?;
        tx.commit()?;
        Ok(true)
    }

    /// Read only a complete, still-authorized observation prefix. Viewing the
    /// panel must never create a checkpoint or trigger text encoding or planning.
    pub fn personality_view(
        &self,
        who: &editor::EditorIdentity,
        scope: &Scope,
        bundle: &aionema_life::ethos::e5::Bundle,
        clock: &impl Clock,
    ) -> Result<PersonalityView> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        state.active()?;
        let at = clock.now();
        state.check_time(at)?;
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
        if at < floor {
            return Err(Error::Clock.into());
        }
        editor::life_operator(&tx, &state, who, at)?;
        let settings = state.personality(scope)?;
        let binding = &bundle.descriptor.binding_sha256;
        if settings.binding_sha256.as_ref() != Some(binding)
            || state.subject.external_profile(scope).is_none()
        {
            return Err(Error::Scope.into());
        }
        let mut view = PersonalityView {
            life: settings.life,
            version: settings.version,
            model_version: state.subject.model_version(scope),
            observations: settings.observations,
            readout: None,
        };
        let initial = state.initial_persona(binding)?;
        if settings.observations == 0 && !initial.present() {
            return Ok(view);
        }
        let events: Vec<_> = state
            .subject
            .life_rows(None)
            .into_iter()
            .map(personality::PersonalityEvent::from_observation)
            .collect();
        if let Some(bytes) = load_checkpoint(&tx, &settings, &events)? {
            if let Some((affect, change)) = crate::ethos::daily::identity::cached_signal(
                bundle,
                scope,
                &events,
                &state.identity_frames(&events)?,
                &bytes,
                &initial,
            ) {
                view.readout = Some(ObservationReadout {
                    observations: events.len(),
                    at: events.last().map_or(state.birth().at, |e| e.at),
                    affect,
                    change,
                });
            }
        }
        Ok(view)
    }

    /// Read the approved prefix through a message or the latest approved
    /// state for a timer. Only an immutable digest-bound prefix can be reused.
    pub fn personality_readout(
        &mut self,
        bundle: &aionema_life::ethos::e5::Bundle,
        scope: &Scope,
        id: &str,
        expected_revision: i64,
    ) -> Result<(personality::PersonalityBasis, crate::ethos::daily::Readout)> {
        self.pending_personality = None;
        let state = self.snapshot()?;
        let settings = state.personality(scope)?;
        let binding = &bundle.descriptor.binding_sha256;
        if !state.needs_plan(id)
            || (state.revision() != expected_revision
                && !Self::participation_only(&self.connection, expected_revision)?)
            || settings.binding_sha256.as_ref() != Some(binding)
        {
            return Err(StoreError::Stale);
        }
        let events = state.personality_events(scope, id)?;
        let frames = state.identity_frames(&events)?;
        let initial = state.initial_persona(binding)?;
        let current = if state
            .event(id)
            .is_some_and(|event| matches!(event.kind, crate::EventKind::Initiative { .. }))
        {
            let cache = load_checkpoint(&self.connection, &settings, &events)?;
            crate::ethos::daily::identity::current_readout(
                bundle,
                scope,
                &events,
                &frames,
                cache.as_deref(),
                &initial,
            )
            .map_err(|_| Error::Model("人格状态计算失败，未请求外部模型。".into()))?
        } else {
            None
        };
        let (signal, checkpoint) = if let Some(signal) = current {
            (signal, None)
        } else {
            let prefix = events.split_last().map_or(&[][..], |(_, prefix)| prefix);
            let old = pages::load_prefix(&self.connection, &settings, prefix)?;
            let advanced = crate::ethos::daily::identity::advance(
                bundle,
                scope,
                &events,
                &frames,
                old.as_deref(),
                &initial,
            )
            .map_err(|_| Error::Model("人格状态计算失败，未请求外部模型。".into()))?;
            (
                advanced.readout,
                Some((advanced.checkpoint, advanced.prefix)),
            )
        };
        // Never keep a derivative of a one-turn confidential observation.
        // Another connection can revoke permission while the encoder works.
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let live = Self::read(&tx)?;
        if (live.revision() != state.revision()
            && !Self::participation_only(&tx, state.revision())?)
            || live.birth().life_id != settings.life
            || !live.needs_plan(id)
        {
            return Err(StoreError::Stale);
        }
        let basis = personality::PersonalityBasis {
            life: settings.life,
            scope: scope.clone(),
            event: id.to_owned(),
            revision: live.revision(),
            version: settings.version,
            binding_sha256: binding.clone(),
        };
        // The current message is tentative until a metered decision commits.
        // An initiative can only repair a prefix that was already approved.
        let mut pending = None;
        if let Some((checkpoint, prefix)) = checkpoint.filter(|(checkpoint, _)| {
            !checkpoint.is_empty() && !live.subject.social.holds.contains_key(id)
        }) {
            if events.last().is_some_and(|e| e.id == id) {
                pending = Some(Pending::new(
                    &tx,
                    &live,
                    &basis,
                    checkpoint,
                    prefix,
                    signal.change,
                ));
            } else {
                let last = events.last().map_or("", |e| e.id.as_str());
                save_checkpoint(&tx, &settings, last, events.len(), &checkpoint)?;
            }
        }
        tx.commit()?;
        self.pending_personality = pending;
        Ok((basis, signal))
    }
}

#[cfg(feature = "ethos5m")]
impl Ledger {
    /// Prepare a single-use ordering context after the normal daily readout.
    /// A Life using structured personality can select sets without exposing
    /// any neural token. Unavailable authorized state preserves base ranking.
    #[allow(clippy::too_many_arguments)]
    pub fn memory_ranking(
        &self,
        bundle: std::sync::Arc<aionema_life::ethos::e5::Bundle>,
        scope: &Scope,
        id: &str,
        basis: Option<&personality::PersonalityBasis>,
        saved: &recall::rank_policy::Saved,
        model: Option<std::sync::Arc<crate::ethos::memory_ranking::Verified>>,
        now: fn() -> i64,
    ) -> Result<Option<crate::ethos::memory_ranking::MemoryRanking>> {
        use crate::ethos::memory_ranking::{MemoryRanking, Selector, input};
        use recall::rank_policy::{self, Setting};
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let life = state.birth().life_id;
        let access = state.source_access(scope)?;
        if !state.needs_plan(id)
            || state.subject.social.holds.contains_key(id)
            || !state
                .event(id)
                .is_some_and(|e| e.scope == *scope && personality::model_turn(e))
            || access.mode != access::Mode::Active
            || !saved.matches(&state)
            || rank_policy::read(&tx, life)? != *saved
            || saved.binding.as_ref() != Some(&bundle.descriptor.binding_sha256)
            || matches!(saved.mode, Setting::Observe | Setting::Apply) != model.is_some()
            || model.as_ref().is_some_and(|m| {
                !m.matches(&bundle) || saved.package.as_deref() != Some(m.manifest_sha256())
            })
        {
            return Ok(None);
        }
        let Some(watermark) = state
            .trace()
            .iter()
            .position(|row| row.event == id && row.stage == crate::Stage::Observed)
        else {
            return Ok(None);
        };
        state.check_personality_basis(id, Some(state.subject.model_version(scope)), basis)?;
        let (frozen, signals) = if let Some(basis) = basis {
            let settings = state.personality(scope)?;
            let events = state.personality_events(scope, id)?;
            let initial = state.initial_persona(&basis.binding_sha256)?;
            if events.last().map_or(!initial.present(), |last| {
                !state.trace()[..=watermark]
                    .iter()
                    .any(|row| row.event == last.id && row.stage == crate::Stage::Observed)
            }) {
                return Ok(None);
            }
            use crate::ethos::daily::identity as neural;
            let frames = state.identity_frames(&events)?;
            let access = if model.is_some() {
                let lease =
                    state.signal_access(&settings, &bundle, scope, &events, &frames, Some(id))?;
                if !matches!(
                    lease.status,
                    neural::Status::Frozen | neural::Status::Controlled
                ) {
                    return Ok(None);
                }
                Some(lease)
            } else {
                None
            };
            let saved_head;
            let bytes = if events.last().is_some_and(|event| event.id == id) {
                let Some(candidate) = self
                    .pending_personality
                    .as_ref()
                    .and_then(|p| p.for_ranking(basis))
                else {
                    return Ok(None);
                };
                candidate
            } else {
                saved_head = load_checkpoint(&tx, &settings, &events)?;
                let Some(head) = saved_head.as_deref() else {
                    return Ok(None);
                };
                head
            };
            let model = bundle.core.model();
            if let Some(lease) = access {
                let Some((cache, Some(value))) = neural::with_frozen_signals(
                    (model, initial.binding()),
                    scope,
                    &events,
                    &frames,
                    bytes,
                    lease,
                    |signal| input::State::from_signals(&signal).ok(),
                ) else {
                    return Ok(None);
                };
                (Some(cache), Some(value))
            } else {
                let Some(cache) = neural::frozen_ranking(
                    model,
                    initial.binding(),
                    scope,
                    &events,
                    &frames,
                    bytes,
                    false,
                ) else {
                    return Ok(None);
                };
                (Some(cache), None)
            }
        } else {
            (None, None)
        };
        let selector = model.map(|model| Selector {
            model,
            encoder: bundle,
            policy: saved.clone(),
            signals,
        });
        let Some(guard) = rank_policy::guard(&tx, life, saved.clone()) else {
            return Ok(None);
        };
        Ok(Some(MemoryRanking::new(
            (life, scope.clone(), id.into()),
            watermark as u64,
            access.version as u64,
            frozen,
            selector,
            guard,
            now,
        )))
    }
}
