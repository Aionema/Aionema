//! A command can spend one generation against this Life's current planner.
//! Reserve before I/O, then settle the meter even if the answer is no longer
//! admissible. A failed operation never restores the plugin command claim.
use super::*;
use crate::{
    ToolStatus,
    provider::{
        ApiModel,
        plugin::{Generate, Request},
    },
};

impl CommandClaim {
    pub(super) fn live(
        &self,
        tx: &Connection,
        state: &Snapshot,
        at: i64,
        pin: Option<&binding::ModelRef>,
    ) -> Result<bool> {
        if self.life != state.birth().life_id
            || state.shadow
            || state.lifecycle != Lifecycle::Active
            || pin.is_some_and(|p| state.subject.external_profile(&self.scope) != Some(p))
            || !self.storage_current(tx)?
            || !history_valid(&state.subject, &self.scope, &self.history)
            || (self.revision != state.revision()
                && !Ledger::plugin_revision_current(tx, self.revision, &self.scope)?)
            || !tool_source(&state.subject, &self.scope, &self.event, &self.plugin)
            || self
                .basis
                .iter()
                .any(|id| !tool_source(&state.subject, &self.scope, id, &self.plugin))
            || state.subject.closed(&self.event, at).is_some()
            || editor::locked(tx, &self.scope, at)?
        {
            return Ok(false);
        }
        Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM plugin_command_calls WHERE event=?1 AND room=?2 AND plugin=?3 AND generation=?4)",
            params![self.event,serde_json::to_string(&self.scope)?,self.plugin,self.generation],|r|r.get(0))?)
    }
}

impl Ledger {
    pub fn generate_for_plugin(
        &mut self,
        claim: &mut CommandClaim,
        pin: &binding::ModelRef,
        model: ApiModel,
        params: Generate,
        clock: &impl Clock,
        authorized: impl Fn() -> bool,
    ) -> Result<String> {
        let request = Request::new(model, &claim.scope, params).map_err(|_| Error::InvalidEvent)?;
        if !request.matches(pin) || !authorized() {
            return Err(StoreError::Stale);
        }
        let strict = {
            let tx = self.connection.unchecked_transaction()?;
            let s = Self::read(&tx)?;
            if !claim.live(&tx, &s, clock.now(), Some(pin))?
                || s.trace().iter().any(|row| {
                    row.event == claim.event
                        && matches!(row.stage, Stage::ModelRequested | Stage::Decision { .. })
                })
            {
                return Err(StoreError::Stale);
            }
            s.attention.is_some()
        };
        let quote = if strict {
            Some(
                request
                    .quote()
                    .map_err(|_| StoreError::Budget("plugin token count unavailable"))?,
            )
        } else {
            None
        };
        if !authorized() {
            return Err(StoreError::Stale);
        }
        let id = claim.event.clone();
        let scope = claim.scope.clone();
        let booked = self.change_in_room(clock, "reserve_plugin_model", &scope, |tx, s, at| {
            if !claim.live(tx, s, at, Some(pin))? || s.attention.is_some() != strict {
                return Err(StoreError::Stale);
            }
            let booking = if let Some(quote) = quote {
                let Some(b) = s
                    .attention
                    .as_mut()
                    .and_then(|a| a.book_generation(&scope, at, quote, 0))
                else {
                    s.subject.log(
                        at,
                        &id,
                        Stage::Budget("plugin_model".into()),
                        vec![id.clone()],
                    );
                    return Ok((None, true));
                };
                Some(b)
            } else {
                None
            };
            s.subject
                .log(at, &id, Stage::ModelRequested, vec![id.clone()]);
            Ok((Some((s.revision + 1, booking)), true))
        })?;
        let Some((revision, booking)) = booked else {
            return Err(StoreError::Budget("plugin generation allowance"));
        };
        claim.revision = revision;
        let allowed = authorized() && {
            let tx = self.connection.unchecked_transaction()?;
            let s = Self::read(&tx)?;
            claim.live(&tx, &s, clock.now(), Some(pin))?
        };
        let generated = allowed.then(|| request.run().ok()).flatten();
        let granted = allowed && authorized();
        let (reply, call) = match generated {
            Some((text, call)) => (
                (!text.trim().is_empty() && text.len() <= 16384).then_some(text),
                Some(call),
            ),
            None => (None, None),
        };
        let (revision, status) =
            self.change_in_room(clock, "settle_plugin_model", &scope, |tx, s, at| {
                let mismatch = if let Some(b) = booking {
                    b.settle(
                        s.attention.as_mut().ok_or(StoreError::Stale)?,
                        &scope,
                        call.as_ref().map(|m| &m.usage),
                        allowed,
                    )?
                    .0
                } else {
                    false
                };
                let status = if !granted || !claim.live(tx, s, at, Some(pin))? {
                    ToolStatus::Stale
                } else if mismatch {
                    ToolStatus::Budget
                } else if reply.is_some() {
                    ToolStatus::Completed
                } else {
                    ToolStatus::Unavailable
                };
                if s.event(&id).is_some() {
                    s.subject.log(
                        at,
                        &id,
                        Stage::PluginGeneration {
                            plugin: claim.plugin.clone(),
                            attempted: allowed,
                            status,
                            model_call: call.map(Box::new),
                        },
                        vec![id.clone()],
                    );
                }
                Ok(((s.revision + 1, status), true))
            })?;
        match status {
            ToolStatus::Completed => {
                claim.revision = revision;
                Ok(reply.expect("accepted plugin generation"))
            }
            ToolStatus::Budget => Err(StoreError::Budget("plugin model usage mismatch")),
            ToolStatus::Stale => Err(StoreError::Stale),
            _ => Err(Error::Model("plugin model unavailable".into()).into()),
        }
    }
}
