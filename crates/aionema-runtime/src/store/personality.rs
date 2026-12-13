//! Room-scoped consent and causal inputs for an optional personality readout.
//! Consent history stores no text copies or tensors. Native observations remain
//! authoritative for the local derived state in [`super::personality_cache`].
pub mod continuation;

use super::*;
use crate::{DecisionPlan, EventKind, Stage};
use aionema_life::Scope;
use editor::EditorIdentity;
use std::collections::BTreeSet;

pub(super) const OPERATION: &str = "personality_settings";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Control {
    scope: Scope,
    version: i64,
    binding_sha256: Option<String>,
    operator: String,
    updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PersonalitySettings {
    pub life: LifeId,
    pub scope: Scope,
    pub version: i64,
    pub enabled: bool,
    pub binding_sha256: Option<String>,
    pub operator: Option<String>,
    pub updated_at: Option<i64>,
    pub observations: usize,
    pub continuation: Option<continuation::Preview>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ContinuationMode {
    Resume,
    Restart,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContinuationChoice {
    pub mode: ContinuationMode,
    pub binding_sha256: String,
    pub observations: usize,
    pub checksum: String,
}

/// Bind consent to the room's displayed versions and the authenticated operator's deadline.
#[derive(Clone, Copy, Debug)]
pub struct PersonalityConsent<'a> {
    pub life: LifeId,
    pub version: i64,
    pub model_version: i64,
    pub login_expires_at: i64,
    pub continuation: Option<&'a ContinuationChoice>,
}

impl PersonalityConsent<'_> {
    fn check(&self, state: &Snapshot, scope: &Scope, at: i64) -> Result<()> {
        if at >= self.login_expires_at
            || state.birth().life_id != self.life
            || state.subject.personality_version(scope) != self.version
            || state.subject.model_version(scope) != self.model_version
        {
            return Err(StoreError::Stale);
        }
        match (
            continuation::preview(&state.subject, scope),
            self.continuation,
        ) {
            (None, None) => {}
            (Some(pending), Some(choice))
                if pending.binding_sha256 == choice.binding_sha256
                    && pending.observations == choice.observations
                    && pending.checksum == choice.checksum => {}
            _ => return Err(StoreError::Stale),
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalityEvent {
    pub id: String,
    pub text: String,
    pub at: i64,
    pub reply_to_self: bool,
}

impl PersonalityEvent {
    pub(super) fn from_observation((event, at): (&Event, i64)) -> Self {
        Self {
            id: event.id.clone(),
            text: event.text.clone(),
            at,
            reply_to_self: matches!(&event.kind, EventKind::Message { reply_to: Some(link), .. } if link.to_subject),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalityBasis {
    pub life: LifeId,
    pub scope: Scope,
    pub event: String,
    pub revision: i64,
    pub version: i64,
    pub binding_sha256: String,
}

pub(crate) fn ordinary_message(event: &Event) -> bool {
    matches!(event.kind, EventKind::Message { .. })
        && !event.text.trim_start().starts_with("/knowledge")
        && !matches!(event.text.trim(), "/source" | "/源码")
}

impl Subject {
    pub(crate) fn admission_failure(&self, event: &Event) -> Option<Stage> {
        if !self.grant(&event.scope).is_some_and(|g| g.can_send) {
            return Some(Stage::SendDenied);
        }
        if ordinary_message(event)
            && self.personality_enabled(&event.scope)
            && self.external_profile(&event.scope).is_none()
        {
            return Some(Stage::DecisionUnavailable);
        }
        None
    }

    pub(crate) fn personality_sources(&self, event: &Event) -> Vec<String> {
        if !ordinary_message(event) || !self.personality_enabled(&event.scope) {
            return Vec::new();
        }
        self.personality_rows(&event.scope, Some(&event.id))
            .into_iter()
            .map(|(e, _)| e.id.clone())
            .collect()
    }

    pub(crate) fn check_model_call(
        &self,
        event: &Event,
        plan: &DecisionPlan,
    ) -> std::result::Result<(), Error> {
        if ordinary_message(event) {
            if let Some(target) = self.external_profile(&event.scope) {
                if !plan.model.as_ref().is_some_and(|call| {
                    call.profile == target.name
                        && call.provider == target.provider
                        && call.requested_model == target.model
                }) {
                    return Err(Error::Model(
                        "the decision lacks a matching provider call".into(),
                    ));
                }
            } else if self.personality_enabled(&event.scope) {
                return Err(Error::Scope);
            }
        }
        Ok(())
    }

    fn personality_control(&self, scope: &Scope) -> Option<&Control> {
        self.personalities.iter().find(|row| row.scope == *scope)
    }

    pub(crate) fn personality_version(&self, scope: &Scope) -> i64 {
        self.personality_control(scope).map_or(0, |row| row.version)
    }

    pub(crate) fn personality_enabled(&self, scope: &Scope) -> bool {
        self.personality_control(scope)
            .is_some_and(|row| row.binding_sha256.is_some())
    }

    pub(crate) fn external_profile(&self, scope: &Scope) -> Option<&binding::ModelRef> {
        self.bindings
            .iter()
            .find(|row| row.scope == *scope)
            .and_then(|row| row.target.as_ref())
            .filter(|pin| pin.provider != "local")
    }

    pub(crate) fn observed_generation(&self, event: &Event, at: i64) -> Option<i64> {
        let scope = &event.scope;
        if !ordinary_message(event)
            || !self.grant(scope).is_some_and(|g| g.can_send)
            || !matches!(&event.kind, EventKind::Message {deadline,..} if at < *deadline)
            || self.external_profile(scope).is_none()
        {
            return None;
        }
        self.personality_control(scope)
            .filter(|row| row.binding_sha256.is_some())
            .map(|row| row.version)
    }

    // Iterate in observation order. IDs and timestamps alone cannot distinguish
    // events on opposite sides of a settings change within one millisecond.
    pub(super) fn personality_rows<'a>(
        &'a self,
        scope: &Scope,
        through: Option<&str>,
    ) -> Vec<(&'a Event, i64)> {
        let version = self.personality_version(scope);
        let withdrawn: BTreeSet<_> = self
            .events
            .values()
            .filter_map(|event| match &event.kind {
                EventKind::Withdraw { question } if event.scope == *scope => {
                    Some(question.as_str())
                }
                _ => None,
            })
            .collect();
        let mut rows = Vec::new();
        for (index, row) in self.trace.iter().enumerate() {
            if row.stage != Stage::Observed || row.personality_version != Some(version) {
                continue;
            }
            let Some(event) = self.event(&row.event).filter(|e| e.scope == *scope) else {
                continue;
            };
            let current = through == Some(&row.event);
            let blocked = self.social.holds.get(&row.event).is_some_and(|source| {
                if !current {
                    return true;
                }
                if source == &row.event {
                    return false;
                }
                // A correction can inherit an older privacy marker at
                // ingestion. Process the correction once in its own room.
                // A later hold always wins, even within the same millisecond.
                let inherited = self.social.superseded.values().any(|new| new == &row.event)
                    && self.trace[..index].iter().any(|earlier| {
                        earlier.stage == Stage::Observed && &earlier.event == source
                    });
                !inherited
            });
            if ordinary_message(event)
                && !blocked
                && !withdrawn.contains(row.event.as_str())
                && !self.social.superseded.contains_key(&row.event)
            {
                rows.push((event, row.at));
            }
            if current {
                break;
            }
        }
        rows
    }
}

impl Snapshot {
    /// Archive trajectories awaiting local consent on this installation.
    pub fn pending_personality_rooms(&self) -> usize {
        self.subject.continuations.len()
    }

    /// Validate the readout before disclosing the context to a provider, including token counters.
    pub(super) fn check_personality_basis(
        &self,
        id: &str,
        expected: Option<i64>,
        basis: Option<&PersonalityBasis>,
    ) -> Result<()> {
        let event = self.event(id).ok_or(Error::InvalidEvent)?;
        let scope = &event.scope;
        if self.subject.admission_failure(event).is_some() {
            return Err(Error::Scope.into());
        }
        if !ordinary_message(event) || !self.subject.personality_enabled(scope) {
            return if basis.is_none() {
                Ok(())
            } else {
                Err(StoreError::Stale)
            };
        }
        let Some(basis) = basis else {
            return Err(StoreError::Research(
                "this room requires a verified personality readout",
            ));
        };
        if !cfg!(feature = "ethos5m")
            || basis.life != self.birth().life_id
            || basis.scope != *scope
            || basis.event != id
            || basis.revision != self.revision()
            || expected != Some(self.subject.model_version(scope))
            || !self.subject.personality_control(scope).is_some_and(|row| {
                row.version == basis.version
                    && row.binding_sha256.as_ref() == Some(&basis.binding_sha256)
            })
            || self
                .subject
                .personality_rows(scope, Some(id))
                .last()
                .is_none_or(|(e, _)| e.id != id)
        {
            return Err(StoreError::Stale);
        }
        Ok(())
    }

    /// A duplicate or completed turn needs no model or personality computation.
    pub fn needs_plan(&self, id: &str) -> bool {
        self.lifecycle == Lifecycle::Active
            && !self.shadow
            && (self.subject.pending.contains(id)
                || self.attention.as_ref().is_some_and(|a| a.needs_plan(id)))
    }

    pub fn personality(&self, scope: &Scope) -> Result<PersonalitySettings> {
        let grant = self.subject.grant(scope).ok_or(Error::Scope)?;
        let row = self.subject.personality_control(scope);
        let enabled = self.subject.personality_enabled(scope);
        Ok(PersonalitySettings {
            continuation: continuation::preview(&self.subject, scope),
            life: self.birth().life_id,
            scope: scope.clone(),
            version: self.subject.personality_version(scope),
            enabled,
            binding_sha256: row.and_then(|r| r.binding_sha256.clone()),
            operator: row.map(|r| r.operator.clone()),
            updated_at: row.map(|r| r.updated_at),
            observations: if enabled && grant.can_send {
                self.subject.personality_rows(scope, None).len()
            } else {
                0
            },
        })
    }

    /// Return the authorized prefix through one exact input, never a later observation.
    pub fn personality_events(
        &self,
        scope: &Scope,
        through_event: &str,
    ) -> Result<Vec<PersonalityEvent>> {
        self.active()?;
        if !self.subject.grant(scope).is_some_and(|g| g.can_send)
            || !self.subject.personality_enabled(scope)
            || self.subject.external_profile(scope).is_none()
        {
            return Err(Error::Scope.into());
        }
        let rows = self.subject.personality_rows(scope, Some(through_event));
        if rows.last().is_none_or(|(e, _)| e.id != through_event) {
            return Err(StoreError::Stale);
        }
        Ok(rows
            .into_iter()
            .map(PersonalityEvent::from_observation)
            .collect())
    }

    pub(super) fn cancel_room_decisions(&mut self, scope: &Scope, at: i64) {
        if let Some(attention) = self.attention.as_mut() {
            attention.cancel_room(&mut self.subject, scope, at);
        }
        self.cancel_room_outbox(scope, at);
        let pending: Vec<_> = self
            .subject
            .pending
            .iter()
            .filter(|id| self.event(id).is_some_and(|e| e.scope == *scope))
            .cloned()
            .collect();
        for id in pending {
            self.subject.pending.remove(&id);
            self.subject
                .log(at, &id, Stage::Cancelled, vec![id.clone()]);
        }
    }
}

impl Ledger {
    /// A process that cannot honor the original planner binding must not
    /// deliver its queued reply after a restart. Never alter a handed-off action.
    pub fn suppress_unavailable_chat(
        &mut self,
        id: &str,
        local_simulation: bool,
        installed_personality: Option<&str>,
        clock: &impl Clock,
    ) -> Result<bool> {
        self.change(clock, "verify_planner", |tx, state, at| {
            let Some(event) = state.event(id).filter(|e| ordinary_message(e)) else {
                return Ok((false, false));
            };
            if !state.subject.outbox.contains_key(id) {
                return Ok((false, false));
            }
            let scope = &event.scope;
            let pin = state
                .subject
                .personality_control(scope)
                .and_then(|r| r.binding_sha256.as_deref());
            let missing = pin.is_some() && pin != installed_personality;
            let unbound = state.subject.external_profile(scope).is_none()
                && (pin.is_some() || (scope.platform != "console" && !local_simulation));
            if !(missing || unbound) {
                return Ok((false, false));
            }
            let queued = state.subject.outbox.remove(id).expect("checked above");
            if let Some(attention) = &mut state.attention {
                attention.claimed_for_delivery(id);
            }
            state
                .subject
                .log(at, id, Stage::SendDenied, queued.evidence);
            Self::record_delivery(tx, id, &DeliveryStatus::Suppressed)?;
            Ok((true, true))
        })
    }

    /// Retire an unplanned chat event. Existing sends and unknown delivery receipts are untouched.
    pub fn skip_chat_decision(
        &mut self,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change_in_room(clock, "skip_chat_decision", scope, |_, state, at| {
            if !state
                .event(id)
                .is_some_and(|e| e.scope == *scope && matches!(e.kind, EventKind::Message { .. }))
            {
                return Err(Error::Scope.into());
            }
            if state.subject.pending.remove(id) {
                state
                    .subject
                    .log(at, id, Stage::DecisionUnavailable, vec![id.to_owned()]);
                return Ok(((), true));
            }
            let changed = state
                .attention
                .as_mut()
                .is_some_and(|a| a.skip(&mut state.subject, id, at));
            Ok(((), changed))
        })
    }

    /// Validate a proposed first-use installation without giving it any authority.
    /// The caller must release all transactions before a network transfer and
    /// independently check the full binding again when committing consent.
    pub fn check_personality_install(
        &self,
        who: &EditorIdentity,
        scope: &Scope,
        consent: PersonalityConsent<'_>,
        clock: &impl Clock,
    ) -> Result<()> {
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
        consent.check(&state, scope, at)?;
        if !cfg!(feature = "ethos5m")
            || !state.subject.grant(scope).is_some_and(|g| g.can_send)
            || state.subject.external_profile(scope).is_none()
        {
            return Err(Error::Scope.into());
        }
        Ok(())
    }

    /// Replace local consent. An actual change starts a fresh generation.
    pub fn set_personality(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        consent: PersonalityConsent<'_>,
        binding: Option<&str>,
        clock: &impl Clock,
    ) -> Result<PersonalitySettings> {
        self.change_in_room(clock, OPERATION, scope, |tx, state, at| {
            state.active()?;
            consent.check(state, scope, at)?;
            editor::daily_operator(tx, state, who, scope, at)?;
            let old = state.personality(scope)?;
            let version = consent.version.checked_add(1).ok_or(StoreError::Stale)?;
            if let Some(choice) = consent.continuation {
                let resume = choice.mode == ContinuationMode::Resume;
                let digest = binding.ok_or(StoreError::Stale)?;
                if resume && choice.binding_sha256 != digest {
                    return Err(StoreError::Stale);
                }
                continuation::consume(&mut state.subject, scope, resume, version)?;
            }
            if let Some(digest) = binding {
                if !cfg!(feature = "ethos5m")
                    || digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                    || !state.subject.grant(scope).is_some_and(|g| g.can_send)
                    || state.subject.external_profile(scope).is_none()
                {
                    return Err(StoreError::Research(
                        "a verified personality and a bound external model are required",
                    ));
                }
            }
            if old.binding_sha256.as_deref() == binding {
                return Ok((old, false));
            }
            state.cancel_room_decisions(scope, at);
            state
                .subject
                .personalities
                .retain(|row| row.scope != *scope);
            state.subject.personalities.push(Control {
                scope: scope.clone(),
                version,
                binding_sha256: binding.map(str::to_owned),
                operator: who.operator.clone(),
                updated_at: at,
            });
            Ok((state.personality(scope)?, true))
        })
    }
}

#[cfg(test)]
mod tests;
