//! Life-wide consent and chronological inputs for an optional personality readout.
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
    version: i64,
    pub(super) binding_sha256: Option<String>,
    operator: String,
    updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PersonalitySettings {
    pub life: LifeId,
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
        match (continuation::preview(&state.subject), self.continuation) {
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
    pub scope: Scope,
    pub id: String,
    pub text: String,
    pub at: i64,
    pub reply_to_self: bool,
}

#[cfg(feature = "ethos5m")]
impl PersonalityEvent {
    pub(super) fn from_observation((event, at): (&Event, i64)) -> Self {
        Self {
            scope: event.scope.clone(),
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
        && !crate::social::is_knowledge_command(&event.text)
        && !matches!(event.text.trim(), "/source" | "/源码")
        && plugins::command(&event.text).is_none()
}

pub(crate) fn model_turn(event: &Event) -> bool {
    ordinary_message(event) || matches!(event.kind, EventKind::Initiative { .. })
}

impl Subject {
    pub(crate) fn admission_failure(&self, event: &Event) -> Option<Stage> {
        if !self.grant(&event.scope).is_some_and(|g| g.can_send) {
            return Some(Stage::SendDenied);
        }
        if (matches!(event.kind, EventKind::Initiative { .. })
            || ordinary_message(event) && self.personality_enabled(&event.scope))
            && self.external_profile(&event.scope).is_none()
        {
            return Some(Stage::DecisionUnavailable);
        }
        None
    }

    pub(crate) fn personality_sources(&self, event: &Event) -> Vec<String> {
        if !model_turn(event) || !self.personality_enabled(&event.scope) {
            return Vec::new();
        }
        let through = ordinary_message(event).then_some(event.id.as_str());
        self.life_rows(through)
            .into_iter()
            .map(|(e, _)| e.id.clone())
            .collect()
    }

    pub(crate) fn check_model_call(
        &self,
        event: &Event,
        plan: &DecisionPlan,
    ) -> std::result::Result<(), Error> {
        if model_turn(event) {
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
            } else if matches!(event.kind, EventKind::Initiative { .. })
                || self.personality_enabled(&event.scope)
            {
                return Err(Error::Scope);
            }
        }
        Ok(())
    }

    fn personality_control(&self, _scope: &Scope) -> Option<&Control> {
        self.personality.as_ref()
    }

    pub(crate) fn personality_version(&self, scope: &Scope) -> i64 {
        self.personality_control(scope).map_or(0, |row| row.version)
    }

    pub(crate) fn personality_enabled(&self, scope: &Scope) -> bool {
        self.personality_control(scope)
            .is_some_and(|row| row.binding_sha256.is_some())
    }

    pub(crate) fn external_profile(&self, scope: &Scope) -> Option<&binding::ModelRef> {
        self.grant(scope)?;
        self.model_binding
            .as_ref()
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
        self.life_rows(through)
            .into_iter()
            .filter(|(event, _)| event.scope == *scope)
            .collect()
    }

    /// The one event stream for this life. Room filtering belongs to
    /// evidence lookup and research, never to the recurrent trajectory.
    pub(super) fn life_rows(&self, through: Option<&str>) -> Vec<(&Event, i64)> {
        let Some(control) = self
            .personality
            .as_ref()
            .filter(|row| row.binding_sha256.is_some())
        else {
            return Vec::new();
        };
        let version = control.version;
        let withdrawn: BTreeSet<_> = self
            .events
            .values()
            .filter_map(|event| match &event.kind {
                EventKind::Withdraw { question } => Some(question.as_str()),
                _ => None,
            })
            .collect();
        let mut rows = Vec::new();
        for (index, row) in self.trace.iter().enumerate() {
            if row.stage != Stage::Observed || row.personality_version != Some(version) {
                continue;
            }
            let Some(event) = self
                .event(&row.event)
                .filter(|e| self.grant(&e.scope).is_some())
            else {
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
    /// Number of originating rooms in the one pending trajectory.
    pub fn pending_personality_rooms(&self) -> usize {
        continuation::rooms(&self.subject)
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
        if !model_turn(event) || !self.subject.personality_enabled(scope) {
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
            || ordinary_message(event)
                && self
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
        self.subject.grant(scope).ok_or(Error::Scope)?;
        let row = self.subject.personality_control(scope);
        let enabled = self.subject.personality_enabled(scope);
        Ok(PersonalitySettings {
            continuation: continuation::preview(&self.subject),
            life: self.birth().life_id,
            version: self.subject.personality_version(scope),
            enabled,
            binding_sha256: row.and_then(|r| r.binding_sha256.clone()),
            operator: row.map(|r| r.operator.clone()),
            updated_at: row.map(|r| r.updated_at),
            observations: if enabled {
                self.subject.life_rows(None).len()
            } else {
                0
            },
        })
    }

    /// Return the authorized prefix for a message or the current trajectory
    /// for an initiative. Initiatives never enter the observation stream.
    #[cfg(feature = "ethos5m")]
    pub(super) fn personality_events(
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
        let event = self.event(through_event).ok_or(StoreError::Stale)?;
        if event.scope != *scope || !model_turn(event) {
            return Err(StoreError::Stale);
        }
        let through = ordinary_message(event).then_some(through_event);
        let rows = self.subject.life_rows(through);
        if through.is_some() && rows.last().is_none_or(|(e, _)| e.id != through_event) {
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
            let Some(event) = state.event(id).filter(|e| model_turn(e)) else {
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
                && (matches!(event.kind, EventKind::Initiative { .. })
                    || pin.is_some()
                    || (scope.platform != "console" && !local_simulation));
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
            if !state.event(id).is_some_and(|e| {
                e.scope == *scope
                    && matches!(
                        e.kind,
                        EventKind::Message { .. } | EventKind::Initiative { .. }
                    )
            }) {
                return Err(Error::Scope.into());
            }
            if state.subject.pending.remove(id) {
                state
                    .subject
                    .log(at, id, Stage::DecisionUnavailable, vec![id.to_owned()]);
                return Ok(((), true));
            }
            // The command claim already consumed its opportunity. A worker
            // failure before or after a successful service call still needs
            // a terminal outcome. Keep explicit budget and revocation results.
            if state
                .event(id)
                .is_some_and(|e| plugins::command(&e.text).is_some())
                && state
                    .trace()
                    .iter()
                    .rev()
                    .find(|row| row.event == id)
                    .is_some_and(|row| {
                        matches!(
                            row.stage,
                            Stage::PluginRequested
                                | Stage::PluginHistory { .. }
                                | Stage::PluginGeneration {
                                    status: crate::ToolStatus::Completed,
                                    ..
                                }
                        )
                    })
            {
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
        editor::life_operator(&tx, &state, who, at)?;
        consent.check(&state, scope, at)?;
        if !cfg!(feature = "ethos5m")
            || state.subject.grant(scope).is_none()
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
        self.change(clock, OPERATION, |tx, state, at| {
            state.active()?;
            consent.check(state, scope, at)?;
            editor::life_operator(tx, state, who, at)?;
            let old = state.personality(scope)?;
            let version = consent.version.checked_add(1).ok_or(StoreError::Stale)?;
            if let Some(choice) = consent.continuation {
                let resume = choice.mode == ContinuationMode::Resume;
                let digest = binding.ok_or(StoreError::Stale)?;
                if resume && choice.binding_sha256 != digest {
                    return Err(StoreError::Stale);
                }
                continuation::consume(&mut state.subject, resume, version)?;
            }
            if let Some(digest) = binding {
                if !cfg!(feature = "ethos5m")
                    || digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                    || state.subject.grant(scope).is_none()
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
            for grant in state.grants().to_vec() {
                state.cancel_room_decisions(&grant.scope, at);
            }
            state.invalidate_initiatives(None);
            state.identity.replace_personality(
                state.revision + 1,
                consent
                    .continuation
                    .is_some_and(|choice| choice.mode == ContinuationMode::Resume),
            );
            state.subject.personality = Some(Control {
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
