//! Life-wide automatic learning and recommendation controls. Scope remains
//! an access boundary for the individual catalog entries and their evidence.
use super::*;
use aionema_life::Scope;
pub use aionema_memory::learning::{
    CategorySettings, GroupPlanning, LearningSettings, LifeLearningSettings, MemoryPreferences,
};

pub(super) const OPERATION: &str = "learning_settings";

impl Snapshot {
    /// A room identifies an authorized entry point, never a separate policy.
    pub fn learning_settings(&self, scope: &Scope) -> Result<LifeLearningSettings> {
        if self.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        self.validate_learning_settings()?;
        Ok(self
            .subject
            .library
            .life_settings()
            .cloned()
            .unwrap_or_else(|| LifeLearningSettings {
                life: self.birth().life_id,
                version: 0,
                settings: LearningSettings::default(),
                operator: None,
                updated_at: None,
            }))
    }

    pub(super) fn validate_learning_settings(&self) -> Result<()> {
        if let Some(policy) = self.subject.library.life_settings() {
            if self.shadow
                || !policy.settings.valid()
                || policy.life != self.birth().life_id
                || !(1..self.revision).contains(&policy.version)
                || policy
                    .operator
                    .as_ref()
                    .is_none_or(|name| name.trim().is_empty())
                || policy
                    .updated_at
                    .is_none_or(|at| !(self.birth().at..=self.committed_at).contains(&at))
            {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }
}

impl Subject {
    pub(crate) fn learning_version(&self) -> i64 {
        self.library.life_settings().map_or(0, |row| row.version)
    }
}

impl Ledger {
    pub fn set_learning_settings(
        &mut self,
        who: &editor::EditorIdentity,
        scope: &Scope,
        expected_version: i64,
        settings: LearningSettings,
        clock: &impl Clock,
    ) -> Result<LifeLearningSettings> {
        self.change(clock, OPERATION, |tx, state, at| {
            state.active()?;
            let old = state.learning_settings(scope)?;
            editor::life_operator(tx, state, who, at)?;
            if !settings.valid() {
                return Err(Error::InvalidEvent.into());
            }
            if old.version != expected_version {
                return Err(StoreError::Stale);
            }
            if old.settings == settings {
                return Ok((old, false));
            }
            let row = LifeLearningSettings {
                life: old.life,
                version: old.version.checked_add(1).ok_or(StoreError::Stale)?,
                settings,
                operator: Some(who.operator.clone()),
                updated_at: Some(at),
            };
            if old.settings.group_planning != settings.group_planning
                || old.settings.planning_round_limit != settings.planning_round_limit
            {
                state.fence_chat_work(at);
            }
            state.subject.library.set_life_settings(row.clone());
            state.clear_commitment_menus(None);
            // Cancel drafts in every room. An already claimed copy is checked
            // against the same global version at the delivery boundary.
            for grant in state.grants().to_vec() {
                state.cancel_room_outbox(&grant.scope, at);
            }
            Ok((row, true))
        })
    }
}

#[cfg(test)]
mod tests;
