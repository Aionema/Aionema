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
                if count < 1
                    || rows
                        .get((count - 1) as usize)
                        .is_none_or(|(e, _)| e.id != id)
                {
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
            || settings.observations == 0
        {
            return Ok(false);
        }
        let events: Vec<_> = state
            .subject
            .life_rows(None)
            .into_iter()
            .map(personality::PersonalityEvent::from_observation)
            .collect();
        let Some(last) = events.last() else {
            return Ok(false);
        };
        let frames = state.identity_frames(&events)?;
        let payload = crate::ethos::daily::identity::advance(bundle, scope, &events, &frames, None)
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
        save_checkpoint(&tx, &settings, &last.id, events.len(), &payload)?;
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
        if settings.observations == 0 {
            return Ok(view);
        }
        let cached: Option<(String, Vec<u8>)> = tx
            .query_row(
                "SELECT last_event,payload FROM personality_cache
             WHERE life=?1 AND generation=?2 AND binding=?3 AND frame_count=?4
             AND typeof(last_event)='text' AND typeof(payload)='blob'
             AND length(payload) BETWEEN 1 AND 33554432",
                params![
                    settings.life.to_string(),
                    settings.version,
                    binding,
                    settings.observations as i64
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, bytes)) = cached {
            if state.subject.social.holds.contains_key(&id) {
                return Ok(view);
            }
            let events: Vec<_> = state
                .subject
                .life_rows(None)
                .into_iter()
                .map(personality::PersonalityEvent::from_observation)
                .collect();
            if events.last().is_none_or(|e| e.id != id) {
                return Ok(view);
            }
            if let Some((affect, change)) = crate::ethos::daily::identity::cached_signal(
                bundle,
                scope,
                &events,
                &state.identity_frames(&events)?,
                &bytes,
            ) {
                view.readout = Some(ObservationReadout {
                    observations: events.len(),
                    at: events.last().ok_or(StoreError::Stale)?.at,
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
        let life = settings.life.to_string();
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
            )
            .map_err(|_| Error::Model("人格状态计算失败，未请求外部模型。".into()))?
        } else {
            None
        };
        let (signal, checkpoint) = if let Some(signal) = current {
            (signal, None)
        } else {
            let (_, prefix) = events.split_last().ok_or(StoreError::Stale)?;
            let old = load_checkpoint(&self.connection, &settings, prefix)?;
            let advanced = crate::ethos::daily::identity::advance(
                bundle,
                scope,
                &events,
                &frames,
                old.as_deref(),
            )
            .map_err(|_| Error::Model("人格状态计算失败，未请求外部模型。".into()))?;
            (advanced.readout, Some(advanced.checkpoint))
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
        // A confidential turn cannot replace the last valid checkpoint.
        // retire() already removed it if the hold affected an earlier source.
        if let Some(checkpoint) =
            checkpoint.filter(|_| !state.subject.social.holds.contains_key(id))
        {
            if checkpoint.is_empty() {
                tx.execute("DELETE FROM personality_cache WHERE life=?1", [&life])?;
            } else {
                let last = events.last().ok_or(StoreError::Stale)?;
                save_checkpoint(&tx, &settings, &last.id, events.len(), &checkpoint)?;
            }
        }
        tx.commit()?;
        let basis = personality::PersonalityBasis {
            life: settings.life,
            scope: scope.clone(),
            event: id.to_owned(),
            revision: live.revision(),
            version: settings.version,
            binding_sha256: binding.clone(),
        };
        Ok((basis, signal))
    }
}

#[cfg(feature = "ethos5m")]
pub(super) fn load_checkpoint(
    connection: &Connection,
    settings: &personality::PersonalitySettings,
    events: &[personality::PersonalityEvent],
) -> Result<Option<Vec<u8>>> {
    let Some(last) = events.last() else {
        return Ok(None);
    };
    Ok(connection
        .query_row(
            "SELECT payload FROM personality_cache WHERE life=?1 AND generation=?2
             AND binding=?3 AND last_event=?4 AND frame_count=?5 AND typeof(payload)='blob'
             AND length(payload) BETWEEN 1 AND 33554432",
            params![
                settings.life.to_string(),
                settings.version,
                settings.binding_sha256,
                last.id,
                events.len() as i64
            ],
            |row| row.get(0),
        )
        .optional()?)
}

#[cfg(feature = "ethos5m")]
pub(super) fn save_checkpoint(
    tx: &Transaction<'_>,
    settings: &personality::PersonalitySettings,
    last: &str,
    count: usize,
    payload: &[u8],
) -> Result<()> {
    tx.execute(
        "INSERT INTO personality_cache(life,generation,binding,last_event,frame_count,payload)
         VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(life) DO UPDATE SET generation=excluded.generation,
         binding=excluded.binding,last_event=excluded.last_event,frame_count=excluded.frame_count,payload=excluded.payload",
        params![settings.life.to_string(),settings.version,
                settings.binding_sha256,last,count as i64,payload],
    )?;
    Ok(())
}

#[cfg(feature = "ethos5m")]
impl Ledger {
    /// Prepare a single-use ranking context after the normal daily readout.
    /// No cache, incomplete history and one-turn confidential inputs all
    /// preserve the base ordering. The caller owns the local control lease.
    pub fn memory_ranking(
        &self,
        bundle: &aionema_life::ethos::e5::Bundle,
        basis: &personality::PersonalityBasis,
        observe: Option<std::sync::Arc<crate::ethos::memory_ranking::Verified>>,
        current: impl Fn() -> bool + Send + Sync + 'static,
        now: fn() -> i64,
    ) -> Result<Option<crate::ethos::memory_ranking::MemoryRanking>> {
        use crate::ethos::memory_ranking::MemoryRanking;
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let scope = &basis.scope;
        let id = &basis.event;
        let access = state.source_access(scope)?;
        if !state.needs_plan(id)
            || state.subject.social.holds.contains_key(id)
            || access.mode != access::Mode::Active
            || basis.binding_sha256 != bundle.descriptor.binding_sha256
            || observe.as_ref().is_some_and(|model| !model.matches(bundle))
        {
            return Ok(None);
        }
        state.check_personality_basis(id, Some(state.subject.model_version(scope)), Some(basis))?;
        let settings = state.personality(scope)?;
        let events = state.personality_events(scope, id)?;
        let Some(watermark) = state
            .trace()
            .iter()
            .position(|row| row.event == *id && row.stage == crate::Stage::Observed)
        else {
            return Ok(None);
        };
        // A timer uses the latest cache without adding a frame. Never bind a
        // later observation to an earlier timer, even at an identical clock tick.
        if events.last().is_none_or(|last| {
            !state.trace()[..=watermark]
                .iter()
                .any(|row| row.event == last.id && row.stage == crate::Stage::Observed)
        }) {
            return Ok(None);
        }
        let Some(bytes) = load_checkpoint(&tx, &settings, &events)? else {
            return Ok(None);
        };
        let Some(frozen) = crate::ethos::daily::identity::frozen_ranking(
            bundle.core.model(),
            &basis.binding_sha256,
            scope,
            &events,
            &state.identity_frames(&events)?,
            &bytes,
            observe.is_some(),
        ) else {
            return Ok(None);
        };
        Ok(Some(MemoryRanking::new(
            basis.clone(),
            watermark as u64,
            access.version as u64,
            frozen,
            observe,
            Box::new(current),
            now,
        )))
    }
}
