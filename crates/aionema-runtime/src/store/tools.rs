//! A tool is an intermediate planning choice. Only this stack frame may
//! continue the already claimed turn. Never persist arguments or raw results.
use super::*;
use crate::provider::search;
use crate::{Choice, Context, DecisionPlan, ModelCall, Stage, ToolEvidence, ToolStatus};
use attention::Booking;

pub(crate) mod memory;
pub(crate) mod people;
pub(crate) mod shared;

#[cfg(test)]
mod tests;

pub(super) enum Evidence {
    Plugin(ToolEvidence),
    Shared(shared::Read),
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
            Self::Shared(read) => read.current(state, ctx, at),
            Self::Memory(Some(read)) => {
                recall::tool_current(db, state, ctx, read, at).unwrap_or(false)
            }
            Self::Memory(None) | Self::Plugin(_) => true,
        }
    }
}

/// Only a planner's accepted reply can enter the writing phase. Keep the
/// original authority and the read proof alive across the extra call.
struct AfterRead<'a> {
    original: &'a Context,
    evidence: Option<Evidence>,
    spent: u64,
    rounds: u8,
}

pub(super) struct Continuation {
    pub revision: i64,
    pub booking: Option<Booking>,
    pub plan: DecisionPlan,
    pub evidence: Option<Evidence>,
}

fn addressed(ctx: &Context, plan: &DecisionPlan) -> bool {
    let crate::EventKind::Message {
        addressed,
        reply_to,
        ..
    } = &ctx.question.kind
    else {
        return false;
    };
    *addressed
        || reply_to.as_ref().is_some_and(|r| r.to_subject)
        || plan
            .meaning
            .clone()
            .and_then(|v| v.checked(&ctx.question))
            .is_some_and(|v| v.mention.is_some())
}

fn retry_duty(ctx: &Context, plan: &DecisionPlan, model: &impl Model) -> bool {
    ctx.chat
        .as_ref()
        .is_some_and(|c| !c.required_retry && c.group_mode.is_some_and(|m| m.requires_reply()))
        && personality::ordinary_message(&ctx.question)
        && plan.model.is_some()
        && plan.tool.is_none()
        && plan.choice.message().is_none()
        && !model.planner_stopped()
        && !plan.meaning.as_ref().is_some_and(|m| m.privacy.private())
        && addressed(ctx, plan)
}

pub(super) fn needs_continuation(plan: &DecisionPlan, model: &impl Model, ctx: &Context) -> bool {
    let mode = ctx.chat.as_ref().and_then(|c| c.group_mode);
    plan.tool.is_some()
        || retry_duty(ctx, plan, model)
        || (model.replyer().is_some()
            && plan.model.is_some()
            && plan.choice.message().is_some_and(|s| !s.trim().is_empty())
            && !mode.is_some_and(|mode| mode.only_when_addressed() && !addressed(ctx, plan)))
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
            && shared::matches(self, ctx, at)
            && self.subject.closed(id, at).is_none()
            && !editor::locked(tx, &ctx.question.scope, at)?
            && self.turn_visual_current(tx, &ctx.question.scope, id, model.visual_basis())?)
    }

    /// A writer format error cannot undo a completed input review. Retain
    /// the incoming assessment only, never a draft or a promised action.
    fn keep_input_review(
        &mut self,
        ctx: &Context,
        first: &mut DecisionPlan,
        at: i64,
        model: &impl Model,
    ) {
        let id = &ctx.question.id;
        let Some(index) = self
            .subject
            .trace
            .iter()
            .rposition(|row| row.event == *id && matches!(row.stage, Stage::PlannerCall(_)))
        else {
            return;
        };
        let _ = self
            .subject
            .record_interpretation(ctx, first.meaning.take(), &first.learning, at);
        let learner = if self.subject.hint_permitted(&ctx.question) {
            self.subject.learn_input(ctx, &first.learning, at)
        } else {
            None
        };
        let row = &mut self.subject.trace[index];
        if let Stage::PlannerCall(call) = &row.stage {
            row.stage = Stage::ReviewedInput(call.clone());
            row.learner = learner;
        }
        self.pin_learning_sources(id, model);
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
            Some(Evidence::Shared(read)) => {
                read.attach(self, id);
                return Ok(());
            }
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
        evidence: Option<&Evidence>,
        revision: i64,
        tool: bool,
        model: &impl Model,
        deadline: i64,
        clock: &impl Clock,
    ) -> bool {
        let allowed = || -> Result<bool> {
            let tx = self.connection.unchecked_transaction()?;
            let state = Self::read(&tx)?;
            let at = clock.now();
            Ok(state.tool_allowed(&tx, ctx, revision, at, deadline, model)?
                && evidence.is_none_or(|read| read.current(&tx, &state, ctx, at)))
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
        self.generate_stage(ctx, first, model, clock, revision, booking, deadline, None)
    }

    fn generate_stage(
        &mut self,
        ctx: &Context,
        first: &mut DecisionPlan,
        model: &mut impl Model,
        clock: &impl Clock,
        revision: i64,
        booking: Option<Booking>,
        deadline: i64,
        after: Option<AfterRead<'_>>,
    ) -> Result<Option<Continuation>> {
        let id = &ctx.question.id;
        let scope = &ctx.question.scope;
        let call = first.model.as_ref().ok_or(StoreError::Stale)?;
        let request = first.tool.as_ref();
        let tool = request.is_some();
        let memory = request.and_then(|r| MemoryQuery::parse(ctx, r));
        let shared = request.and_then(|r| shared::requested(ctx, r));
        let web = request.filter(|r| search::is_request(r));
        let plugin_tool = tool && memory.is_none() && shared.is_none() && web.is_none();
        let initial = after.as_ref().map(|r| r.original);
        let spent = after.as_ref().map_or(0, |r| r.spent);
        let retry = retry_duty(ctx, first, model);
        if after.is_some()
            && (if tool {
                web.is_none() || !search::prior(ctx)
            } else {
                !retry && (model.replyer().is_none() || first.choice.message().is_none())
            })
        {
            return Err(StoreError::Stale);
        }
        let selected = request
            .filter(|_| plugin_tool)
            .and_then(|r| r.resolve(model.tool_menu()));
        let plugin = selected.map(|t| t.plugin.clone());
        let name = selected
            .map(|t| t.name.clone())
            .or_else(|| {
                memory.as_ref().map(|q| {
                    if q.across_chats {
                        people::NAME
                    } else {
                        q.operation.tool()
                    }
                    .into()
                })
            })
            .or_else(|| shared.map(|_| shared::NAME.to_owned()))
            .or_else(|| web.map(|_| search::NAME.to_owned()));
        let search_error = web.and_then(|r| search::next(ctx, r, model.search_service()).err());
        let valid = if web.is_some() {
            search_error.is_none()
        } else if memory.is_some() || shared.is_some() {
            model.memory_tools_enabled()
        } else if tool {
            selected.is_some() && ctx.allows_planner_tools() && model.hook_generation().is_some()
        } else {
            needs_continuation(first, model, ctx)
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
            // Each continuation enters here with a completed planner call.
            // A compact group read counted for every focused message, even
            // though only one item holds the shared provider meter.
            let rounds = after.as_ref().map_or_else(
                || 1 + u8::from(state.subject.group_review_tokens(id).is_some()),
                |prior| prior.rounds + 1,
            );
            let limit = state.subject.library.settings().planning_round_limit;
            let status = if mismatch {
                ToolStatus::Budget
            } else if let Some(reason) = search_error {
                reason
            } else if !valid || state.subject.validate_plan(first, ctx).is_err() {
                ToolStatus::Invalid
            } else if !first_current
                || after.as_ref().is_some_and(|read| {
                    read.evidence
                        .as_ref()
                        .is_some_and(|e| !e.current(tx, state, read.original, at))
                        || !state
                            .tool_allowed(tx, read.original, revision, at, deadline, model)
                            .unwrap_or(false)
                })
                || !state.tool_allowed(tx, ctx, revision, at, deadline, model)?
                || state.subject.external_profile(scope).is_none()
                || state
                    .subject
                    .check_model_call(&ctx.question, first)
                    .is_err()
            {
                ToolStatus::Stale
            } else if (tool || retry) && rounds >= limit {
                // Settle the completed request above. Do not book a quote,
                // run a tool, or manufacture a silence decision for learning.
                state.subject.log(
                    at,
                    id,
                    Stage::DiscardedModelCall(Box::new(call.clone())),
                    vec![id.clone()],
                );
                state.stop_tool(id, at, tool, ToolStatus::PlanningRoundLimit);
                return Ok((None, true));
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
                } else if retry {
                    Stage::RequiredRetry(Box::new(call.clone()))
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
            Ok((
                Some((
                    state.revision + 1,
                    spent.saturating_add(used),
                    rounds,
                    limit,
                )),
                true,
            ))
        })?;
        let Some((revision, used, rounds, limit)) = next else {
            return Ok(None);
        };
        model.planning_revision(revision);
        // Preserve the original context for settlement. Only this call sees
        // new results, which carry their own evidence and authority stamp.
        let mut answer = None;
        let prepared = (|| {
            if !self.tool_current(ctx, None, revision, plugin_tool, model, deadline, clock)
                || initial.is_some_and(|prior| {
                    !self.tool_current(
                        prior,
                        after.as_ref().and_then(|r| r.evidence.as_ref()),
                        revision,
                        false,
                        model,
                        deadline,
                        clock,
                    )
                })
            {
                return Err(ToolStatus::Stale);
            }
            let started = std::time::Instant::now();
            let evidence = if let Some(request) = web {
                let fresh = search::execute(
                    ctx,
                    request,
                    model.search_service().ok_or(ToolStatus::Unavailable)?,
                    limit.saturating_sub(rounds),
                )?;
                if !self.tool_current(ctx, None, revision, false, model, deadline, clock) {
                    return Err(ToolStatus::Stale);
                }
                model.memory_answer(&fresh)?;
                answer = Some(fresh);
                None
            } else if let Some(prior) = after {
                prior.evidence
            } else if let Some(purpose) = shared {
                let (result, read) =
                    self.read_shared(ctx, purpose, revision, deadline, clock, model)?;
                answer = Some(result);
                Some(Evidence::Shared(read))
            } else if let Some(query) = memory.as_ref().filter(|query| query.across_chats) {
                let (result, read) =
                    self.read_member(ctx, query, revision, deadline, clock, model)?;
                answer = Some(result);
                Some(Evidence::Shared(read))
            } else if let Some(query) = &memory {
                let result = self.read_memory(ctx, query, revision, deadline, clock, model)?;
                if !self.tool_current(ctx, None, revision, false, model, deadline, clock)
                    || !self.tool_current(&result, None, revision, false, model, deadline, clock)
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
                    || !self.tool_current(ctx, None, revision, plugin_tool, model, deadline, clock)
                {
                    return Err(ToolStatus::Stale);
                }
                Some(Evidence::Plugin(evidence))
            } else {
                None
            };
            if let (Some(request), Some(context), Some(name)) =
                (request.filter(|_| web.is_none()), &answer, name.as_deref())
            {
                let chat = context.chat.as_ref().ok_or(ToolStatus::Invalid)?;
                let status = chat.tool_result.as_ref().map(|r| {
                    if people::is_member_read(r) {
                        "read"
                    } else {
                        r.text.as_str()
                    }
                });
                let payload = serde_json::json!({"status":status,"items":chat.recall.iter()
                    .flat_map(|r|r.results.iter().map(|v|&v.item)).collect::<Vec<_>>(),
                    "propositions":context.knowledge.iter().map(|s|&s.view).collect::<Vec<_>>()});
                crate::provider::diagnostics::record_tool(
                    name,
                    started.elapsed().as_millis() as u64,
                    status != Some("unavailable"),
                    &request.arguments,
                    &payload.to_string(),
                );
            }
            if retry {
                // The retry is a separately reserved planner call, with the
                // same approved inputs. It cannot request a second read.
                let mut next = ctx.clone();
                let chat = next.chat.as_mut().ok_or(ToolStatus::Invalid)?;
                chat.required_retry = true;
                chat.tools.clear();
                answer = Some(next);
            }
            if !tool && !retry && model.replyer().is_some() {
                model
                    .begin_reply(first.choice.message())
                    .map_err(|_| ToolStatus::Invalid)?;
            }
            if let Some(result) = &answer {
                if !self.tool_current(ctx, None, revision, false, model, deadline, clock)
                    || !self.tool_current(result, None, revision, false, model, deadline, clock)
                {
                    return Err(ToolStatus::Stale);
                }
            }
            let quote = if booking.is_some() {
                // Token counting can itself use an external service. Recheck
                // the source grants for the read, including a member lookup.
                if !self.tool_current(
                    initial.unwrap_or(ctx),
                    evidence.as_ref(),
                    revision,
                    plugin_tool,
                    model,
                    deadline,
                    clock,
                ) {
                    return Err(ToolStatus::Stale);
                }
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
        let original = initial.or_else(|| answer.as_ref().map(|_| ctx));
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
                    if !entry.current(tx, state, original.unwrap_or(ctx), at) {
                        return true;
                    }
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
        let allowed =
            original.is_none_or(|first| {
                self.tool_current(
                    first,
                    evidence.as_ref(),
                    revision,
                    plugin_tool,
                    model,
                    deadline,
                    clock,
                )
            }) && self.tool_current(ctx, None, revision, plugin_tool, model, deadline, clock);
        let second = allowed.then(|| model.plan(ctx).ok()).flatten();
        let writer_error = second.as_ref().and_then(|reply| {
            if tool
                || retry
                || model.replyer().is_none()
                || !reply
                    .model
                    .as_ref()
                    .is_some_and(|m| same_service(call, m, model, false))
            {
                return None;
            }
            reply.tool.as_ref()?.reply_error()
        });
        let status = if !allowed
            || original.is_some_and(|first| {
                !self.tool_current(
                    first,
                    evidence.as_ref(),
                    revision,
                    plugin_tool,
                    model,
                    deadline,
                    clock,
                )
            })
            || !self.tool_current(ctx, None, revision, plugin_tool, model, deadline, clock)
        {
            ToolStatus::Stale
        } else if let Some(reason) = writer_error {
            reason
        } else if let Some(reply) = &second {
            if reply.tool.as_ref().is_some_and(|request| request.tool == 0) {
                ToolStatus::Invalid
            } else if (tool || retry)
                && rounds + 1 >= limit
                && (reply.tool.is_some()
                    || (retry && reply.choice.message().is_none() && !model.planner_stopped()))
            {
                ToolStatus::PlanningRoundLimit
            } else if reply.tool.is_some()
                && (web.is_none() || !reply.tool.as_ref().is_some_and(search::is_request))
            {
                ToolStatus::Repeated
            } else if let Some(error) = reply
                .tool
                .as_ref()
                .and_then(|next| search::next(ctx, next, model.search_service()).err())
            {
                error
            } else if reply
                .model
                .as_ref()
                .is_none_or(|m| !same_service(call, m, model, tool || retry))
                || (!tool && !retry && !reply.reply_to.is_default())
                || self.snapshot()?.subject.validate_plan(reply, ctx).is_err()
                || (retry
                    && !model.planner_stopped()
                    && !matches!(&reply.choice,Choice::Reply(text) if !text.trim().is_empty()))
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
            // Only the first, source-facing planner may interpret the input.
            plan.meaning = first.meaning.take();
            if (tool || retry) && needs_continuation(&plan, model, ctx) {
                // A read is a request for evidence. It does not authorize
                // speaking. Ask the same planner first, then book a writer
                // only for a valid reply with the remaining turn budget.
                let read = AfterRead {
                    original: original.unwrap_or(ctx),
                    evidence,
                    spent: used,
                    rounds,
                };
                return self.generate_stage(
                    ctx,
                    &mut plan,
                    model,
                    clock,
                    revision,
                    booking,
                    deadline,
                    Some(read),
                );
            }
            if !tool && !retry && matches!(plan.choice, Choice::Reply(_)) {
                if let Choice::Sticker { digest, .. } = &first.choice {
                    plan.choice = Choice::Sticker {
                        digest: digest.clone(),
                        text: plan.choice.message().unwrap().to_owned(),
                    };
                }
                plan.reply_to = std::mem::take(&mut first.reply_to);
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
            |tx, state, at| {
                let meter = second.and_then(|plan| plan.model);
                let mut mismatch = false;
                if let Some(b) = booking {
                    mismatch = b
                        .settle(
                            state.attention.as_mut().ok_or(StoreError::Stale)?,
                            scope,
                            meter.as_ref().map(|m| &m.usage),
                            allowed,
                        )?
                        .0;
                }
                if state.event(id).is_some() {
                    // Only an ordinary, source-facing text plan is independent
                    // of the rejected writer. Recheck the reservation under the
                    // same transaction before admitting any input evidence.
                    if writer_error == Some(status)
                        && !mismatch
                        && original.is_none()
                        && state.revision == revision
                        && ctx.allows_planner_tools()
                        && model.visual_basis().is_none()
                        && matches!(
                            ctx.question.kind,
                            crate::EventKind::Message { media: None, .. }
                        )
                        && state.tool_allowed(tx, ctx, revision, at, deadline, model)?
                    {
                        state.keep_input_review(ctx, first, at, model);
                    }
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

fn same_service(first: &ModelCall, second: &ModelCall, model: &impl Model, reading: bool) -> bool {
    if let Some(writer) = model.replyer().filter(|_| !reading) {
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
