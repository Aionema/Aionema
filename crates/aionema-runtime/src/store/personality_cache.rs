//! Private acceleration of the daily personality state machine. This table is
//! never an authority, a research input, or part of a portable life archive.
use super::*;
use aionema_life::Scope;

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS personality_cache(
        room TEXT PRIMARY KEY, life TEXT NOT NULL, generation INTEGER NOT NULL,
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
        "chat_observe" | "observe" => {
            // A new observation can also contain a hold or correction. Verify
            // that the previous entry still has every one of its sources.
            let Some(scope) = room else {
                tx.execute("DELETE FROM personality_cache", [])?;
                return Ok(());
            };
            let key = serde_json::to_string(scope)?;
            let previous: Option<(String, i64)> = tx
                .query_row(
                    "SELECT last_event,frame_count FROM personality_cache WHERE room=?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((id, count)) = previous {
                let current = state.personality_events(scope, &id);
                let admissible = current.is_ok_and(|rows| rows.len() as i64 == count)
                    && !state.subject.social.holds.contains_key(&id);
                if !admissible {
                    tx.execute("DELETE FROM personality_cache WHERE room=?1", [&key])?;
                }
            }
        }
        personality::OPERATION | "chat_recall" | "catalog_repair" | "grant_chat_scope" => {
            if let Some(scope) = room {
                tx.execute(
                    "DELETE FROM personality_cache WHERE room=?1",
                    [serde_json::to_string(scope)?],
                )?;
            } else {
                tx.execute("DELETE FROM personality_cache", [])?;
            }
        }
        // Multi-scope changes can invalidate derived state in more than one room.
        "erase_evidence"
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
    pub scope: Scope,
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
            .personality_rows(scope, None)
            .into_iter()
            .map(personality::PersonalityEvent::from_observation)
            .collect();
        let Some(last) = events.last() else {
            return Ok(false);
        };
        let (_, payload) = crate::ethos::daily::advance(bundle, scope, &events, None)
            .map_err(|_| Error::Model("人格状态重放失败，原观察仍保留。".into()))?;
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
        editor::daily_operator(&tx, &state, who, scope, at)?;
        let settings = state.personality(scope)?;
        let binding = &bundle.descriptor.binding_sha256;
        if settings.binding_sha256.as_ref() != Some(binding)
            || !state.subject.grant(scope).is_some_and(|g| g.can_send)
            || state.subject.external_profile(scope).is_none()
        {
            return Err(Error::Scope.into());
        }
        let mut view = PersonalityView {
            life: settings.life,
            scope: scope.clone(),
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
             WHERE room=?1 AND life=?2 AND generation=?3 AND binding=?4 AND frame_count=?5
             AND typeof(last_event)='text' AND typeof(payload)='blob'
             AND length(payload) BETWEEN 1 AND 33554432",
                params![
                    serde_json::to_string(scope)?,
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
            let events = match state.personality_events(scope, &id) {
                Ok(events) if events.len() == settings.observations => events,
                Ok(_) | Err(StoreError::Stale) => return Ok(view),
                Err(error) => return Err(error),
            };
            if let Some((affect, change)) =
                crate::ethos::daily::cached_signal(bundle, scope, &events, &bytes)
            {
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

    /// Advance exactly the approved prefix through this message. Only an
    /// immutable digest-bound prefix can be reused. No network calls are made.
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
            || state.revision() != expected_revision
            || settings.binding_sha256.as_ref() != Some(binding)
        {
            return Err(StoreError::Stale);
        }
        let events = state.personality_events(scope, id)?;
        let room = serde_json::to_string(scope)?;
        let life = settings.life.to_string();
        let count = events.len() as i64;
        let old: Option<Vec<u8>> = if events.len() > 1 {
            let previous = &events[events.len() - 2].id;
            self.connection.query_row(
                "SELECT payload FROM personality_cache WHERE room=?1 AND life=?2 AND generation=?3
                AND binding=?4 AND last_event=?5 AND frame_count=?6 AND typeof(payload)='blob'
                AND length(payload) BETWEEN 1 AND 33554432",
                params![room,life,settings.version,binding,previous,count-1],|row| row.get(0),
            ).optional()?
        } else {
            None
        };
        let (signal, checkpoint) =
            crate::ethos::daily::advance(bundle, scope, &events, old.as_deref())
                .map_err(|_| Error::Model("人格状态计算失败，未请求外部模型。".into()))?;
        // Never keep a derivative of a one-turn confidential observation.
        // Another connection can revoke permission while the encoder works.
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let live = Self::read(&tx)?;
        if live.revision() != state.revision()
            || live.birth().life_id != settings.life
            || !live.needs_plan(id)
        {
            return Err(StoreError::Stale);
        }
        if !checkpoint.is_empty() && !state.subject.social.holds.contains_key(id) {
            save_checkpoint(&tx, &settings, id, events.len(), &checkpoint)?;
        } else {
            tx.execute("DELETE FROM personality_cache WHERE room=?1", [&room])?;
        }
        tx.commit()?;
        let basis = personality::PersonalityBasis {
            life: settings.life,
            scope: scope.clone(),
            event: id.to_owned(),
            revision: expected_revision,
            version: settings.version,
            binding_sha256: binding.clone(),
        };
        Ok((basis, signal))
    }
}

#[cfg(feature = "ethos5m")]
fn save_checkpoint(
    tx: &Transaction<'_>,
    settings: &personality::PersonalitySettings,
    last: &str,
    count: usize,
    payload: &[u8],
) -> Result<()> {
    tx.execute(
        "INSERT INTO personality_cache(room,life,generation,binding,last_event,frame_count,payload)
         VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(room) DO UPDATE SET life=excluded.life,generation=excluded.generation,
         binding=excluded.binding,last_event=excluded.last_event,frame_count=excluded.frame_count,payload=excluded.payload",
        params![serde_json::to_string(&settings.scope)?,settings.life.to_string(),settings.version,
                settings.binding_sha256,last,count as i64,payload],
    )?;
    Ok(())
}
