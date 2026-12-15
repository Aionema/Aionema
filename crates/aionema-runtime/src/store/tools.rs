//! A tool is an intermediate planning choice. Only this stack frame may
//! continue the already claimed turn. Never persist arguments or raw results.
use super::*;
use crate::{Context, DecisionPlan, ModelCall, Stage, ToolEvidence, ToolRequest, ToolStatus};
use aionema_life::Scope;
use attention::Booking;

#[cfg(test)]
mod tests;

pub(super) struct Continuation {
    pub revision: i64,
    pub booking: Option<Booking>,
    pub plan: DecisionPlan,
    pub evidence: ToolEvidence,
}

impl Snapshot {
    fn tool_allowed(
        &self,
        tx: &Transaction<'_>,
        ctx: &Context,
        revision: i64,
        at: i64,
        deadline: i64,
        model: &impl Model,
    ) -> Result<bool> {
        let id = &ctx.question.id;
        Ok(at < deadline
            && self.allows_chat_hooks(id)
            && self.subject.context(id, at).question == ctx.question
            && (self.revision == revision
                || Ledger::plugin_revision_current(tx, revision, &ctx.question.scope)?)
            && self.subject.closed(id, at).is_none()
            && !editor::locked(tx, &ctx.question.scope, at)?
            && self.visual_current(tx, &ctx.question.scope, model.visual_basis())?)
    }

    fn stop_tool(&mut self, id: &str, at: i64, reason: ToolStatus) {
        if let Some(attention) = &mut self.attention {
            attention.claimed_for_delivery(id);
        }
        if self.event(id).is_some() {
            self.subject
                .log(at, id, Stage::ToolStopped(reason), vec![id.into()]);
        }
    }

    /// The command history underlying a read-only snapshot remains an
    /// erasure and delivery dependency even if a later command clears it.
    pub(super) fn attach_tool(&mut self, id: &str, evidence: Option<ToolEvidence>) {
        let Some(tool) = evidence else {
            return;
        };
        let Some(row) = self
            .subject
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.event == id && matches!(r.stage, Stage::Decision { .. }))
        else {
            return;
        };
        plugins::append_sources(&mut row.evidence, &tool.sources, &tool.history);
        plugins::append_answers(&mut row.reply_evidence, &tool.history);
        if let Some(queued) = self.subject.outbox.get_mut(id) {
            plugins::append_sources(&mut queued.evidence, &tool.sources, &tool.history);
            queued.plugin_history = tool.history;
            queued.plugin_id = Some(tool.plugin);
            queued.plugin_sources = tool.sources;
        }
    }
}

impl Ledger {
    // A caller can revoke a source between any two callbacks, including
    // while a provider counts tokens. Recheck even for non-HTTP models.
    fn tool_current(
        &self,
        scope: &Scope,
        revision: i64,
        model: &impl Model,
        deadline: i64,
        clock: &impl Clock,
    ) -> bool {
        clock.now() < deadline
            && model.tool_current()
            && self.head_revision().is_ok_and(|head| {
                head == revision
                    || Self::plugin_revision_current(&self.connection, revision, scope)
                        .unwrap_or(false)
            })
    }

    // All Python and provider calls run outside writer transactions. The
    // grant generation is also checked in the gateway at delivery time.
    pub(super) fn continue_tool(
        &mut self,
        ctx: &Context,
        first: &DecisionPlan,
        request: &ToolRequest,
        model: &mut impl Model,
        clock: &impl Clock,
        revision: i64,
        booking: Option<Booking>,
        deadline: i64,
    ) -> Result<Option<Continuation>> {
        let id = &ctx.question.id;
        let scope = &ctx.question.scope;
        let call = first.model.as_ref().ok_or(StoreError::Stale)?;
        let selected = request.resolve(model.tool_menu());
        let plugin = selected.map(|t| t.plugin.clone());
        let name = selected.map(|t| t.name.clone());
        let valid =
            selected.is_some() && ctx.allows_planner_tools() && model.hook_generation().is_some();
        let current = valid && model.tool_current();
        let next = self.change_in_room(clock, "planner_tool", scope, |tx, state, at| {
            let (mismatch, used) = if let Some(b) = booking {
                b.settle(
                    state.attention.as_mut().ok_or(StoreError::Stale)?,
                    scope,
                    Some(&call.usage),
                    true,
                )?
            } else {
                (false, 0)
            };
            if state.event(id).is_none() {
                return Ok((None, booking.is_some()));
            }
            let status = if mismatch {
                ToolStatus::Budget
            } else if !valid || state.subject.validate_plan(first, ctx).is_err() {
                ToolStatus::Invalid
            } else if !current
                || !state.tool_allowed(tx, ctx, revision, at, deadline, model)?
                || state.subject.external_profile(scope).is_none()
                || state
                    .subject
                    .check_model_call(&ctx.question, first)
                    .is_err()
            {
                ToolStatus::Stale
            } else {
                ToolStatus::Requested
            };
            state.subject.log(
                at,
                id,
                Stage::ToolCall {
                    plugin: plugin.clone(),
                    name: name.clone(),
                    status,
                    model_call: Box::new(call.clone()),
                },
                vec![id.clone()],
            );
            if status != ToolStatus::Requested {
                if let Some(a) = &mut state.attention {
                    a.claimed_for_delivery(id);
                }
                return Ok((None, true));
            }
            Ok((Some((state.revision + 1, used)), true))
        })?;
        let Some((revision, used)) = next else {
            return Ok(None);
        };
        model.planning_revision(revision);
        let prepared = (|| {
            if !self.tool_current(scope, revision, model, deadline, clock) {
                return Err(ToolStatus::Stale);
            }
            let evidence = model.read_tool(ctx, request)?;
            if Some(&evidence.plugin) != plugin.as_ref()
                || Some(&evidence.name) != name.as_ref()
                || evidence.sources.len() > 1024
                || !self.tool_current(scope, revision, model, deadline, clock)
            {
                return Err(ToolStatus::Stale);
            }
            let quote = if booking.is_some() {
                // Count the exact filtered request including the actual tool output.
                Some(model.token_quote(ctx).map_err(|_| ToolStatus::Budget)?)
            } else {
                None
            };
            Ok((evidence, quote))
        })();
        let current = model.tool_current();
        let reservation =
            self.change_in_room(clock, "reserve_tool_answer", scope, |tx, state, at| {
                if !current || !state.tool_allowed(tx, ctx, revision, at, deadline, model)? {
                    state.stop_tool(id, at, ToolStatus::Stale);
                    return Ok((None, true));
                }
                let (evidence, quote) = match prepared {
                    Ok(data) => data,
                    Err(status) => {
                        state.stop_tool(id, at, status);
                        return Ok((None, true));
                    }
                };
                if !plugins::history_valid(&state.subject, scope, &evidence.history)
                    || !evidence.sources.iter().all(|source| {
                        plugins::tool_source(&state.subject, scope, source, &evidence.plugin)
                    })
                {
                    state.stop_tool(id, at, ToolStatus::Stale);
                    return Ok((None, true));
                }
                let booking = if let Some(quote) = quote {
                    let Some(b) = state
                        .attention
                        .as_mut()
                        .and_then(|a| a.book_generation(scope, at, quote, used))
                    else {
                        state.stop_tool(id, at, ToolStatus::Budget);
                        return Ok((None, true));
                    };
                    Some(b)
                } else {
                    None
                };
                state
                    .subject
                    .log(at, id, Stage::ModelRequested, vec![id.clone()]);
                Ok((Some((state.revision + 1, booking, evidence)), true))
            })?;
        let Some((revision, booking, evidence)) = reservation else {
            return Ok(None);
        };
        model.planning_revision(revision);
        let allowed = self.tool_current(scope, revision, model, deadline, clock);
        let second = allowed.then(|| model.plan(ctx).ok()).flatten();
        let status = if !allowed || !self.tool_current(scope, revision, model, deadline, clock) {
            ToolStatus::Stale
        } else if let Some(reply) = &second {
            if reply.tool.as_ref().is_some_and(|request| request.tool == 0) {
                ToolStatus::Invalid
            } else if reply.tool.is_some() {
                ToolStatus::Repeated
            } else if reply.model.as_ref().is_none_or(|m| !same_service(call, m))
                || self.snapshot()?.subject.validate_plan(reply, ctx).is_err()
                || !reply.learning.is_empty()
                || reply.knowledge.is_some()
                || !reply.commitments.is_empty()
                || matches!(reply.choice, crate::Choice::Sticker { .. })
            {
                ToolStatus::Invalid
            } else {
                ToolStatus::Completed
            }
        } else {
            ToolStatus::Unavailable
        };
        if status == ToolStatus::Completed {
            return Ok(Some(Continuation {
                revision,
                booking,
                plan: second.expect("accepted response"),
                evidence,
            }));
        }
        self.change_in_room(clock, "stop_tool", scope, |_, state, at| {
            let meter = second.and_then(|plan| plan.model);
            if let Some(b) = booking {
                b.settle(
                    state.attention.as_mut().ok_or(StoreError::Stale)?,
                    scope,
                    meter.as_ref().map(|m| &m.usage),
                    allowed,
                )?;
            }
            if state.event(id).is_some() {
                if let Some(m) = meter {
                    state.subject.log(
                        at,
                        id,
                        Stage::DiscardedModelCall(Box::new(m)),
                        vec![id.clone()],
                    );
                }
                state.stop_tool(id, at, status);
            }
            Ok((None, true))
        })
    }
}

fn same_service(first: &ModelCall, second: &ModelCall) -> bool {
    first.profile == second.profile
        && first.provider == second.provider
        && first.requested_model == second.requested_model
}
