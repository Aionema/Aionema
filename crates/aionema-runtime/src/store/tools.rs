//! A tool is an intermediate planning choice. Only this stack frame may
//! continue the already claimed turn. Never persist arguments or raw results.
use super::*;
use crate::{Choice, Context, DecisionPlan, ModelCall, Stage, ToolEvidence, ToolStatus};
use attention::Booking;

pub(crate) mod memory;

#[cfg(test)]
mod tests;

pub(super) enum Evidence {
    Plugin(ToolEvidence),
    Memory(Option<Box<recall::TurnRecall>>),
}

impl Evidence {
    pub(super) fn current(
        &self,
        db: &Connection,
        state: &Snapshot,
        ctx: &Context,
        at: i64,
    ) -> bool {
        match self {
            Self::Memory(Some(read)) => {
                recall::tool_current(db, state, ctx, read, at).unwrap_or(false)
            }
            Self::Memory(None) | Self::Plugin(_) => true,
        }
    }
}

pub(super) struct Continuation {
    pub revision: i64,
    pub booking: Option<Booking>,
    pub plan: DecisionPlan,
    pub evidence: Option<Evidence>,
}

pub(super) fn needs_continuation(plan: &DecisionPlan, model: &impl Model) -> bool {
    plan.tool.is_some()
        || (model.replyer().is_some()
            && plan.model.is_some()
            && plan.choice.message().is_some_and(|s| !s.trim().is_empty()))
}

fn current(model: &impl Model, tool: bool) -> bool {
    (model.hook_generation().is_none() && !tool || model.tool_current()) && model.chat_current()
}

fn stopped(tool: bool, status: ToolStatus) -> Stage {
    if tool {
        Stage::ToolStopped(status)
    } else {
        Stage::ReplyStopped(status)
    }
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
        if at >= deadline
            || !self.allows_planning_hooks(id)
            || !self.permits_replyer(model)
            || !self.initiative_valid(id, at)
        {
            return Ok(false);
        }
        if self.revision != revision {
            if !Ledger::plugin_revision_current(tx, revision, &ctx.question.scope)? {
                return Ok(false);
            }
            // A grant can be revoked and restored between two external calls.
            for source in ctx.knowledge.iter().flat_map(|k| &k.permit.evidence) {
                let Some(event) = self.event(source) else {
                    return Ok(false);
                };
                if !Ledger::plugin_revision_current(tx, revision, &event.scope)? {
                    return Ok(false);
                }
            }
        }
        if let Some(chat) = ctx.chat.as_ref() {
            if chat
                .recall
                .as_ref()
                .is_some_and(|read| !recall::tool_current(tx, self, ctx, read, at).unwrap_or(false))
            {
                return Ok(false);
            }
        }
        let fresh = self.subject.context(id, at);
        Ok(fresh.question == ctx.question
            && fresh.knowledge == ctx.knowledge
            && self.subject.closed(id, at).is_none()
            && !editor::locked(tx, &ctx.question.scope, at)?
            && self.visual_current(tx, &ctx.question.scope, model.visual_basis())?)
    }

    fn stop_tool(&mut self, id: &str, at: i64, tool: bool, reason: ToolStatus) {
        if let Some(attention) = &mut self.attention {
            attention.claimed_for_delivery(id);
        }
        if self.event(id).is_some() {
            self.subject
                .log(at, id, stopped(tool, reason), vec![id.into()]);
        }
    }

    /// The command history underlying a read-only snapshot remains an
    /// erasure and delivery dependency even if a later command clears it.
    pub(super) fn attach_tool(
        &mut self,
        tx: &Connection,
        id: &str,
        evidence: Option<Evidence>,
    ) -> Result<()> {
        let tool = match evidence {
            Some(Evidence::Memory(Some(read))) => {
                if self
                    .subject
                    .trace
                    .iter()
                    .rev()
                    .any(|r| r.event == id && matches!(r.stage, Stage::Decision { .. }))
                {
                    recall::record_tool(tx, self, id, &read)?;
                }
                return Ok(());
            }
            Some(Evidence::Plugin(tool)) => tool,
            _ => return Ok(()),
        };
        let Some(row) = self
            .subject
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.event == id && matches!(r.stage, Stage::Decision { .. }))
        else {
            return Ok(());
        };
        plugins::append_sources(&mut row.evidence, &tool.sources, &tool.history);
        plugins::append_answers(&mut row.reply_evidence, &tool.history);
        if let Some(queued) = self.subject.outbox.get_mut(id) {
            plugins::append_sources(&mut queued.evidence, &tool.sources, &tool.history);
            queued.plugin_history = tool.history;
            queued.plugin_id = Some(tool.plugin);
            queued.plugin_sources = tool.sources;
        }
        Ok(())
    }
}

impl Ledger {
    // A caller can revoke a source between any two callbacks, including
    // while a provider counts tokens. Recheck even for non-HTTP models.
    fn tool_current(
        &self,
        ctx: &Context,
        revision: i64,
        tool: bool,
        model: &impl Model,
        deadline: i64,
        clock: &impl Clock,
    ) -> bool {
        let allowed = || -> Result<bool> {
            let tx = self.connection.unchecked_transaction()?;
            Self::read(&tx)?.tool_allowed(&tx, ctx, revision, clock.now(), deadline, model)
        };
        clock.now() < deadline && current(model, tool) && allowed().unwrap_or(false)
    }

    // All Python and provider calls run outside writer transactions. The
    // grant generation is also checked in the gateway at delivery time.
    pub(super) fn continue_generation(
        &mut self,
        ctx: &Context,
        first: &mut DecisionPlan,
        model: &mut impl Model,
        clock: &impl Clock,
        revision: i64,
        booking: Option<Booking>,
        deadline: i64,
    ) -> Result<Option<Continuation>> {
        let id = &ctx.question.id;
        let scope = &ctx.question.scope;
        let call = first.model.as_ref().ok_or(StoreError::Stale)?;
        let request = first.tool.as_ref();
        let tool = request.is_some();
        let memory = request.and_then(|r| MemoryQuery::parse(ctx, r));
        let plugin_tool = tool && memory.is_none();
        let selected = request
            .filter(|_| plugin_tool)
            .and_then(|r| r.resolve(model.tool_menu()));
        let plugin = selected.map(|t| t.plugin.clone());
        let name = selected
            .map(|t| t.name.clone())
            .or_else(|| memory.as_ref().map(|q| q.operation.tool().into()));
        let valid = if memory.is_some() {
            model.memory_tools_enabled()
        } else if tool {
            selected.is_some() && ctx.allows_planner_tools() && model.hook_generation().is_some()
        } else {
            needs_continuation(first, model)
        };
        let first_current = valid && current(model, plugin_tool);
        let operation = if tool {
            "planner_tool"
        } else {
            "planner_reply"
        };
        let next = self.change_in_room(clock, operation, scope, |tx, state, at| {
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
            } else if !first_current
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
                if tool {
                    Stage::ToolCall {
                        plugin: plugin.clone(),
                        name: name.clone(),
                        status,
                        model_call: Box::new(call.clone()),
                    }
                } else {
                    Stage::PlannerCall(Box::new(call.clone()))
                },
                ctx.evidence(),
            );
            if status != ToolStatus::Requested {
                if !tool {
                    state
                        .subject
                        .log(at, id, stopped(false, status), vec![id.clone()]);
                }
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
        // Preserve the original context for settlement. Only this call sees
        // new results, which carry their own evidence and authority stamp.
        let mut answer = None;
        let prepared = (|| {
            if !self.tool_current(ctx, revision, plugin_tool, model, deadline, clock) {
                return Err(ToolStatus::Stale);
            }
            let evidence = if let Some(query) = &memory {
                let result = self.read_memory(ctx, query, revision, deadline, clock, model)?;
                if !self.tool_current(ctx, revision, false, model, deadline, clock)
                    || !self.tool_current(&result, revision, false, model, deadline, clock)
                {
                    return Err(ToolStatus::Stale);
                }
                let read = result
                    .chat
                    .as_ref()
                    .and_then(|chat| chat.recall.clone())
                    .map(Box::new);
                answer = Some(result);
                Some(Evidence::Memory(read))
            } else if let Some(request) = request {
                let evidence = model.read_tool(ctx, request)?;
                if Some(&evidence.plugin) != plugin.as_ref()
                    || Some(&evidence.name) != name.as_ref()
                    || evidence.sources.len() > 1024
                    || !self.tool_current(ctx, revision, plugin_tool, model, deadline, clock)
                {
                    return Err(ToolStatus::Stale);
                }
                Some(Evidence::Plugin(evidence))
            } else {
                None
            };
            if model.replyer().is_some() {
                model
                    .begin_reply(first.choice.message())
                    .map_err(|_| ToolStatus::Invalid)?;
            }
            if let Some(result) = &answer {
                if !self.tool_current(ctx, revision, false, model, deadline, clock)
                    || !self.tool_current(result, revision, false, model, deadline, clock)
                {
                    return Err(ToolStatus::Stale);
                }
            }
            let quote = if booking.is_some() {
                // Count the exact filtered request including the actual tool output.
                Some(
                    model
                        .token_quote(answer.as_ref().unwrap_or(ctx))
                        .map_err(|_| ToolStatus::Budget)?,
                )
            } else {
                None
            };
            Ok((evidence, quote))
        })();
        // The second model can depend on a ticket offered by the first
        // read even when the tool itself bypasses learned ranking.
        let original = answer.as_ref().map(|_| ctx);
        let ctx = answer.as_ref().unwrap_or(ctx);
        let current = current(model, plugin_tool);
        let reservation = self.change_in_room(
            clock,
            if tool {
                "reserve_tool_answer"
            } else {
                "reserve_reply"
            },
            scope,
            |tx, state, at| {
                if !current
                    || !state.tool_allowed(tx, ctx, revision, at, deadline, model)?
                    || original.is_some_and(|first| {
                        !state
                            .tool_allowed(tx, first, revision, at, deadline, model)
                            .unwrap_or(false)
                    })
                {
                    state.stop_tool(id, at, tool, ToolStatus::Stale);
                    return Ok((None, true));
                }
                let (evidence, quote) = match prepared {
                    Ok(data) => data,
                    Err(status) => {
                        state.stop_tool(id, at, tool, status);
                        return Ok((None, true));
                    }
                };
                if evidence.as_ref().is_some_and(|entry| {
                    let Evidence::Plugin(evidence) = entry else {
                        return false;
                    };
                    !plugins::history_valid(&state.subject, scope, &evidence.history)
                        || !evidence.sources.iter().all(|source| {
                            plugins::tool_source(&state.subject, scope, source, &evidence.plugin)
                        })
                }) {
                    state.stop_tool(id, at, tool, ToolStatus::Stale);
                    return Ok((None, true));
                }
                let booking = if let Some(quote) = quote {
                    let Some(b) = state
                        .attention
                        .as_mut()
                        .and_then(|a| a.book_generation(scope, at, quote, used))
                    else {
                        state.stop_tool(id, at, tool, ToolStatus::Budget);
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
            },
        )?;
        let Some((revision, booking, evidence)) = reservation else {
            return Ok(None);
        };
        model.planning_revision(revision);
        let allowed = original.is_none_or(|first| {
            self.tool_current(first, revision, plugin_tool, model, deadline, clock)
        }) && self.tool_current(ctx, revision, plugin_tool, model, deadline, clock);
        let second = allowed.then(|| model.plan(ctx).ok()).flatten();
        let status = if !allowed
            || original.is_some_and(|first| {
                !self.tool_current(first, revision, plugin_tool, model, deadline, clock)
            })
            || !self.tool_current(ctx, revision, plugin_tool, model, deadline, clock)
        {
            ToolStatus::Stale
        } else if let Some(reply) = &second {
            if reply.tool.as_ref().is_some_and(|request| request.tool == 0) {
                ToolStatus::Invalid
            } else if reply.tool.is_some() {
                ToolStatus::Repeated
            } else if reply
                .model
                .as_ref()
                .is_none_or(|m| !same_service(call, m, model))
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
            let mut plan = second.expect("accepted response");
            if !tool && matches!(plan.choice, Choice::Reply(_)) {
                if let Choice::Sticker { digest, .. } = &first.choice {
                    plan.choice = Choice::Sticker {
                        digest: digest.clone(),
                        text: plan.choice.message().unwrap().to_owned(),
                    };
                }
                plan.topic = first.topic.take();
                plan.commitments = std::mem::take(&mut first.commitments);
                plan.knowledge = first.knowledge.take();
                plan.learning = std::mem::take(&mut first.learning);
            }
            return Ok(Some(Continuation {
                revision,
                booking,
                plan,
                evidence,
            }));
        }
        self.change_in_room(
            clock,
            if tool { "stop_tool" } else { "stop_reply" },
            scope,
            |_, state, at| {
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
                    state.stop_tool(id, at, tool, status);
                }
                Ok((None, true))
            },
        )
    }
}

fn same_service(first: &ModelCall, second: &ModelCall, model: &impl Model) -> bool {
    if let Some(writer) = model.replyer() {
        return !writer.invalidated
            && writer.target.as_ref().is_some_and(|p| {
                p.name == second.profile
                    && p.provider == second.provider
                    && p.model == second.requested_model
            });
    }
    first.profile == second.profile
        && first.provider == second.provider
        && first.requested_model == second.requested_model
}
