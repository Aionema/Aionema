//! Only the planner handling this exact readout can promote its provisional
//! checkpoint. Inspection, crash recovery and other connections see the last
//! approved prefix throughout the turn. No text or model handles are retained.
use super::*;
use crate::ethos::daily::{checkpoint::Checkpoint, identity};
use personality::{PersonalityBasis, PersonalityEvent};
use recall::rank_policy::{self, Saved, Setting};

pub(in crate::store) struct Pending {
    basis: PersonalityBasis,
    claimed: bool,
    prefix: [u8; 32],
    checkpoint: Checkpoint,
    policy: Option<Saved>,
    change: [f32; 8],
}

impl Pending {
    pub(super) fn new(
        tx: &Transaction<'_>,
        state: &Snapshot,
        basis: &PersonalityBasis,
        checkpoint: Checkpoint,
        prefix: [u8; 32],
        change: [f32; 8],
    ) -> Self {
        let policy = rank_policy::read(tx, basis.life)
            .ok()
            .filter(|v| v.mode == Setting::Apply && v.matches(state));
        Self {
            basis: basis.clone(),
            claimed: false,
            prefix,
            checkpoint,
            policy,
            change,
        }
    }

    pub(super) fn for_ranking(&self, basis: &PersonalityBasis) -> Option<&Checkpoint> {
        (!self.claimed && self.basis == *basis).then_some(&self.checkpoint)
    }
}

impl Ledger {
    pub(in crate::store) fn claim_personality(&mut self, id: &str, model: &impl Model) {
        if let Some(mut pending) = self.pending_personality.take() {
            if pending.basis.event == id && model.personality_basis() == Some(&pending.basis) {
                pending.claimed = true;
                self.pending_personality = Some(pending);
            }
        }
    }
}

/// A model reservation, tool result or writer handoff cannot commit a frame.
/// Validate the full approved sequence again inside the decision transaction.
pub(in crate::store) fn settle(
    slot: &mut Option<Pending>,
    tx: &Transaction<'_>,
    state: &Snapshot,
    operation: &str,
) -> Result<()> {
    let Some(pending) = slot.as_ref() else {
        return Ok(());
    };
    if !pending.claimed {
        if !state.needs_plan(&pending.basis.event) {
            *slot = None;
        }
        return Ok(());
    }
    if !matches!(operation, "decision" | "settle_model") {
        return Ok(());
    }
    let Some(pending) = slot.take() else {
        return Ok(());
    };
    let basis = &pending.basis;
    if state.lifecycle() != Lifecycle::Active
        || state.birth().life_id != basis.life
        || state.subject.external_profile(&basis.scope).is_none()
        || state.source_access(&basis.scope)?.mode != access::Mode::Active
        || !state.trace().iter().rev().any(|row| {
            row.event == basis.event
                && matches!(
                    row.stage,
                    crate::Stage::Decision {
                        model_call: Some(_),
                        ..
                    }
                )
        })
    {
        return Ok(());
    }
    let settings = state.personality(&basis.scope)?;
    if settings.version != basis.version
        || settings.binding_sha256.as_ref() != Some(&basis.binding_sha256)
    {
        return Ok(());
    }
    let events: Vec<_> = state
        .subject
        .life_rows(None)
        .into_iter()
        .map(PersonalityEvent::from_observation)
        .collect();
    let Some(last) = events
        .last()
        .filter(|last| last.id == basis.event && last.scope == basis.scope)
    else {
        return Ok(());
    };
    let initial = state.initial_persona(&basis.binding_sha256)?;
    let frames = state.identity_frames(&events)?;
    if identity::prefix(initial.binding(), &basis.scope, &events, &frames).ok()
        != Some(pending.prefix)
    {
        return Ok(());
    }
    save_checkpoint(tx, &settings, &last.id, events.len(), &pending.checkpoint)?;
    if pending
        .policy
        .is_some_and(|v| rank_policy::read(tx, basis.life).is_ok_and(|now| now == v))
    {
        let _ = rank_policy::remember(tx, state, last, pending.change);
    }
    Ok(())
}
