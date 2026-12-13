//! Reconstruct one authorized trajectory using the same clock and retrieval
//! policy as daily chat, with no parent cache access or external inference.
use super::*;
use crate::{ethos::daily, store::personality::PersonalityEvent};
use aionema_life::ethos::e5::Bundle;

#[derive(PartialEq, Eq)]
pub struct Input {
    scope: Scope,
    life: LifeId,
    revision: i64,
    owner: String,
    login: String,
    summary: Summary,
    inherited: Vec<PersonalityEvent>,
    own: Vec<PersonalityEvent>,
}

#[derive(Serialize)]
pub struct Report {
    life: LifeId,
    revision: i64,
    #[serde(flatten)]
    summary: Summary,
    own: usize,
    initial: [f32; 8],
    current: [f32; 8],
    delta: [f32; 8],
}

pub struct Computed {
    basis: Input,
    report: Report,
}

impl Input {
    pub fn compute(self, bundle: &Bundle, cancelled: impl Fn() -> bool) -> Result<Computed> {
        if self.summary.binding_sha256 != bundle.descriptor.binding_sha256 {
            return Err(StoreError::Stale);
        }
        let (initial, current, delta) =
            daily::branch_readout(bundle, &self.scope, &self.inherited, &self.own, cancelled)
                .map_err(|_| denied("the child personality replay could not be completed"))?;
        let report = Report {
            life: self.life,
            revision: self.revision,
            summary: self.summary.clone(),
            own: self.own.len(),
            initial,
            current,
            delta,
        };
        Ok(Computed {
            basis: self,
            report,
        })
    }
}

impl Ledger {
    pub fn branch_personality_input(
        &self,
        who: &BranchIdentity,
        scope: &Scope,
        life: LifeId,
        clock: &impl Clock,
    ) -> Result<Input> {
        let (tx, parent, _) = self.branch_access(who, scope, clock, false)?;
        let record = Record::load(&tx, &parent, scope, who, &life.to_string())?;
        let owner = who.owner()?;
        record.validate(&tx, &parent, &owner)?;
        let summary = record.info.personality.ok_or(Error::Scope)?;
        let origin = record.origin.ok_or(StoreError::Format)?;
        let mut inherited = Vec::with_capacity(origin.ids.len());
        if !origin.ids.is_empty() {
            let index = continuation::eligible(&parent.subject);
            let mut last = None;
            for id in &origin.ids {
                let &(position, at, event) = index.get(id.as_str()).ok_or(StoreError::Stale)?;
                if event.scope != *scope
                    || last.is_some_and(|p| p >= position)
                    || at > record.info.created_at
                {
                    return Err(StoreError::Stale);
                }
                inherited.push(PersonalityEvent::from_observation((event, at)));
                last = Some(position);
            }
        }
        let mut events: Vec<_> = continuation::eligible(&record.subject)
            .into_values()
            .collect();
        events.sort_unstable_by_key(|row| row.0);
        let mut own = Vec::with_capacity(events.len());
        for (_, at, event) in events {
            if event.scope != *scope
                || at < record.info.created_at
                || event.speaker != format!("operator/{}", record.info.operator)
            {
                return Err(StoreError::Format);
            }
            own.push(PersonalityEvent::from_observation((event, at)));
        }
        Ok(Input {
            scope: scope.clone(),
            life,
            revision: record.info.revision,
            owner,
            login: who.editor.login.clone(),
            summary,
            inherited,
            own,
        })
    }

    /// Reject changes of account, room, evidence, child revision or permissions
    /// that occurred while the encoder ran outside both database transactions.
    pub fn finish_branch_personality(
        &self,
        who: &BranchIdentity,
        result: Computed,
        clock: &impl Clock,
    ) -> Result<Report> {
        let fresh =
            self.branch_personality_input(who, &result.basis.scope, result.basis.life, clock)?;
        if fresh != result.basis {
            return Err(StoreError::Stale);
        }
        Ok(result.report)
    }
}
