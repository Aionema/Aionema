//! An optional final writer is a local Life-wide grant. A revoked explicit
//! selection remains visible and unusable until the operator changes it.
use super::*;
use binding::{ModelRef, Registry};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replyer {
    pub version: i64,
    pub target: Option<ModelRef>,
    pub invalidated: bool,
}

impl Snapshot {
    pub fn replyer(&self) -> Replyer {
        self.replyer.clone().unwrap_or_default()
    }

    pub(super) fn permits_replyer(&self, model: &impl Model) -> bool {
        match self.replyer.as_ref().filter(|r| r.target.is_some()) {
            Some(r) => !r.invalidated && Some(r) == model.replyer(),
            None => model.replyer().is_none(),
        }
    }

    pub(super) fn fence_chat_work(&mut self, at: i64) {
        self.invalidate_initiatives(None);
        if let Some(attention) = &mut self.attention {
            attention.stop(&mut self.subject, at);
        }
        self.subject.cancel_work(at);
    }

    pub(super) fn retire_changed_replyer(&mut self, registry: &Registry, at: i64) -> Result<bool> {
        let Some(binding) = self.replyer.as_mut().filter(|r| !r.invalidated) else {
            return Ok(false);
        };
        if !binding
            .target
            .as_ref()
            .is_some_and(|p| registry.get(&p.name) != Some(p))
        {
            return Ok(false);
        }
        binding.invalidated = true;
        binding.version = binding.version.checked_add(1).ok_or(StoreError::Stale)?;
        self.fence_chat_work(at);
        Ok(true)
    }
}

impl Ledger {
    pub fn set_replyer(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        version: i64,
        planner_version: i64,
        target: Option<ModelRef>,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, "chat_replyer", |tx, s, at| {
            s.active()?;
            editor::life_operator(tx, s, who, at)?;
            let previous = s.replyer();
            let planner = s.global_model_binding();
            if s.birth().life_id != life
                || previous.version != version
                || planner.version != planner_version
            {
                return Err(StoreError::Stale);
            }
            if let Some(pin) = &target {
                if pin.provider == "local"
                    || pin.generation.is_empty()
                    || pin.model.is_empty()
                    || planner.target.is_none_or(|p| p.provider == "local")
                {
                    return Err(Error::Scope.into());
                }
            }
            if !previous.invalidated && previous.target == target {
                return Ok(((), false));
            }
            s.replyer = Some(Replyer {
                version: version.checked_add(1).ok_or(StoreError::Stale)?,
                target,
                invalidated: false,
            });
            s.fence_chat_work(at);
            Ok(((), true))
        })
    }

    /// Reject pending sends produced under the former generation parameters.
    pub fn chat_parameters_changed(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, "chat_parameters", |tx, s, at| {
            s.active()?;
            editor::life_operator(tx, s, who, at)?;
            if s.birth().life_id != life {
                return Err(StoreError::Stale);
            }
            s.fence_chat_work(at);
            Ok(((), true))
        })
    }
}
