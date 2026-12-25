//! Per-turn hook pipeline. Only the derived model view and the proposed text
//! can change. Every call is made outside settings and ledger transactions.
use super::{market::Install, package::*, *};
use aionema_runtime::provider::search;
use aionema_runtime::{DecisionPlan, TokenQuote, store::personality::PersonalityBasis};
use aionema_runtime::{PlannerTool, ToolEvidence, ToolRequest, ToolResult, ToolStatus};
use std::cell::{Cell, OnceCell};

mod filters;

pub(super) fn generation(items: &[Install]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    for item in items {
        hash.update(item.id());
        hash.update([0]);
        hash.update(&item.generation);
        hash.update([0]);
    }
    Some(format!("{:x}", hash.finalize()))
}

struct Chain<'a> {
    app: &'a App,
    life: aionema_life::LifeId,
    id: &'a str,
    scope: &'a Scope,
    generation: String,
    items: Vec<Install>,
    shared: OnceCell<Vec<String>>,
    learning: Option<&'a aionema_runtime::store::learner::Reservation>,
    filters: Cell<commands::FilterReport>,
}

impl Chain<'_> {
    // All owners see the same stable order, independent of installation order.
    fn stage(&self, kind: &str) -> Vec<(&Install, &Component)> {
        let mut stage = self
            .items
            .iter()
            .flat_map(|owner| {
                owner
                    .package()
                    .manifest
                    .components
                    .iter()
                    .filter(|c| c.kind == kind)
                    .map(move |c| (owner, c))
            })
            .collect::<Vec<_>>();
        stage.sort_by_key(|(owner, c)| (c.order.unwrap_or_default(), owner.id(), c.name.as_str()));
        stage
    }

    fn check(&self, revision: i64) -> Result<(), HostError> {
        self.app.settings()?.with_plugin_host(|conn| {
            let db = Ledger::open_read_only(life_path(&self.app.data))?;
            let current = if let Some(reservation) = self.learning {
                db.learning_current(reservation, &WallClock)?
            } else {
                db.chat_hook_current(
                    self.life,
                    self.id,
                    revision,
                    self.shared.get().ok_or(StoreError::Stale)?,
                    &WallClock,
                )?
            };
            if !current
                || generation(&market::hooks(conn, &self.life.to_string())?).as_ref()
                    != Some(&self.generation)
            {
                return Err(StoreError::Stale.into());
            }
            Ok(())
        })
    }

    fn run(
        &self,
        revision: i64,
        owner: &Install,
        storage: &runner::Storage,
        call: runner::Invocation<'_>,
    ) -> Result<runner::Outcome, HostError> {
        let record = Record::component(
            &self.life.to_string(),
            owner,
            Some(self.scope),
            call.kind,
            call.name,
        );
        let tool = call.kind == "tool";
        let result = self
            .app
            .plugins
            .execute(owner, storage, call)
            .and_then(|output| {
                self.check(revision)?;
                if tool && output.text.trim().is_empty() {
                    return Err(runner::INVALID);
                }
                Ok(output)
            });
        self.app
            .plugins
            .log
            .record(record, Status::outcome(&result));
        result
    }

    fn invoke(
        &self,
        revision: i64,
        owner: &Install,
        c: &Component,
        text: &str,
        roles: &[&str],
        group_id: Option<&str>,
    ) -> Result<runner::Outcome, HostError> {
        self.check(revision)?;
        self.run(
            revision,
            owner,
            &runner::Storage::new(),
            runner::Invocation {
                services: None,
                candidates: None,
                arguments: None,
                kind: &c.kind,
                name: &c.name,
                text,
                roles,
                group_id,
                event: None,
            },
        )
    }

    fn prepare(
        &self,
        context: &Context,
        revision: i64,
        external: bool,
    ) -> Result<Context, HostError> {
        self.shared
            .set(
                context
                    .knowledge
                    .iter()
                    .flat_map(|k| k.permit.evidence.iter().cloned())
                    .collect(),
            )
            .map_err(|_| StoreError::Stale)?;
        let mut request = context.clone();
        let chat = request.chat.as_mut().ok_or(HostError::Forbidden)?;
        for (owner, c) in self.stage("filter_history") {
            let roles = chat
                .history
                .iter()
                .map(|line| {
                    if line.from_subject {
                        "assistant"
                    } else {
                        "user"
                    }
                })
                .collect::<Vec<_>>();
            // The SDK accepts 64 role positions per call. Translate each
            // page back to the original window before applying omissions.
            let mut omit = Vec::new();
            for offset in (0..roles.len().max(1)).step_by(64) {
                let slice = &roles[offset..roles.len().min(offset + 64)];
                let result = self.invoke(revision, owner, c, "", slice, None)?;
                omit.extend(result.omit.into_iter().map(|i| offset + i));
            }
            if !omit.is_empty() {
                chat.topic = None;
            }
            for index in omit.into_iter().rev() {
                let omitted = chat.history.remove(index);
                let points_to_omitted = |link: &aionema_runtime::LineRef| {
                    link.from_subject == omitted.from_subject && link.event == omitted.event
                };
                for line in chat.history.iter_mut().chain(&mut chat.referenced) {
                    if line.reply_to.as_ref().is_some_and(points_to_omitted) {
                        line.reply_to = None;
                    }
                }
                if let Some(thread) = &mut chat.thread {
                    thread.truncated = true;
                }
                if chat.referenced.as_ref().is_some_and(|r| {
                    r.from_subject == omitted.from_subject && r.event == omitted.event
                }) {
                    chat.referenced = None;
                    if let Some(thread) = &mut chat.thread {
                        thread.resolution = "unavailable".into();
                    }
                    if let EventKind::Message { reply_to, .. } = &mut request.question.kind {
                        *reply_to = None;
                    }
                }
            }
        }
        self.filter_recall(revision, chat, &mut request.consolidated)?;
        // Native search cannot reintroduce a source removed by a history
        // or recall filter. Never send new evidence to the plugin process.
        if context.chat.as_ref().is_some_and(|prior| {
            prior.history.len() != chat.history.len()
                || prior.learned.len() != chat.learned.len()
                || prior.recall != chat.recall
                || context.consolidated.len() != request.consolidated.len()
        }) {
            chat.recall = None;
        }
        if external && context.allows_planner_tools() {
            let mut bytes = 0;
            for (owner, component) in self.stage("tool") {
                let Some(parameters) = &component.parameters else {
                    continue;
                };
                let package = owner.package();
                if package.upstream.is_some() || !package.manifest.allows("planner_tool") {
                    return Err(HostError::Forbidden);
                }
                let tool = PlannerTool {
                    plugin: owner.id().into(),
                    name: component.name.clone(),
                    description: component.description.clone(),
                    parameters: parameters.clone(),
                };
                bytes += serde_json::to_vec(&tool)?.len();
                if chat.tools.len() >= 32 || bytes > 32768 {
                    break;
                }
                chat.tools.push(tool);
            }
        }
        if external {
            let mut size = 0;
            for (owner, c) in self.stage("before_plan") {
                let hint = self
                    .invoke(revision, owner, c, &request.question.text, &[], None)?
                    .text;
                if !hint.trim().is_empty() {
                    size += hint.len();
                    if size > 8192 {
                        return Err(HostError::Bad("插件提示合计超过 8 KiB。"));
                    }
                    chat.plugin_hints.push(hint);
                }
            }
        }
        self.check(revision)?;
        Ok(request)
    }

    fn edit(&self, ctx: &Context, plan: &mut DecisionPlan, revision: i64) -> Result<(), HostError> {
        self.check(revision)?;
        self.filter_learning(revision, ctx, plan)?;
        // A text hook can veto a proposed reply, never override silence, initiate
        // a send, select media, change the destination, or edit learning.
        let text = match &mut plan.choice {
            Choice::Reply(text) => text,
            Choice::Sticker { text, .. } => text,
            _ => return Ok(()),
        };
        let scope = &ctx.question.scope;
        for kind in ["after_reply", "before_send"] {
            let group = (kind == "before_send" && scope.audience == Audience::Group)
                .then_some(scope.conversation.as_str());
            for (owner, c) in self.stage(kind) {
                let out = self.invoke(revision, owner, c, text, &[], group)?;
                if out.blocked {
                    plan.choice = Choice::Silence;
                    return self.check(revision);
                }
                *text = out.text;
            }
        }
        self.check(revision)
    }
}

struct Planner<'a, M> {
    chain: Chain<'a>,
    model: M,
    external: bool,
    revision: Option<i64>,
    // Strict budget scheduling quotes and sends the identical request.
    prepared: OnceCell<Context>,
    writing: bool,
}

impl<M: Model> Planner<'_, M> {
    fn prepare(&self, input: &Context) -> Result<i64, String> {
        let check = || -> Result<i64, HostError> {
            if input.question.id != self.chain.id {
                return Err(StoreError::Stale.into());
            }
            let revision = self.revision.ok_or(StoreError::Stale)?;
            if self.prepared.get().is_none() {
                let ctx = self.chain.prepare(input, revision, self.external)?;
                self.prepared.set(ctx).map_err(|_| StoreError::Stale)?;
            } else {
                self.chain.check(revision)?;
            }
            Ok(revision)
        };
        check().map_err(|_| "plugin preparation failed or its grant changed".into())
    }
}

impl<M: Model> Model for Planner<'_, M> {
    fn planner_stopped(&self) -> bool {
        self.model.planner_stopped()
    }

    fn take_turn_notes(&mut self) -> Option<aionema_runtime::provider::turn_notes::Notes> {
        self.model.take_turn_notes()
    }

    fn replyer(&self) -> Option<&aionema_runtime::store::chat_roles::Replyer> {
        self.model.replyer()
    }
    fn begin_reply(&mut self, draft: Option<&str>) -> Result<(), String> {
        self.model.begin_reply(draft)?;
        self.writing = true;
        Ok(())
    }
    fn chat_current(&self) -> bool {
        self.model.chat_current()
    }

    fn search_service(&self) -> Option<&dyn search::SearchService> {
        self.model.search_service()
    }

    fn filter_report(&self) -> commands::FilterReport {
        self.chain.filters.get()
    }

    fn tool_current(&self) -> bool {
        self.revision
            .is_some_and(|revision| self.chain.check(revision).is_ok())
    }

    fn tool_menu(&self) -> &[PlannerTool] {
        self.prepared
            .get()
            .and_then(|ctx| ctx.chat.as_ref())
            .map_or(&[], |chat| chat.tools.as_slice())
    }

    fn memory_tools_enabled(&self) -> bool {
        self.external
            && self
                .prepared
                .get()
                .and_then(|ctx| ctx.chat.as_ref())
                .is_some_and(|chat| chat.recall.is_some() && chat.tool_result.is_none())
    }

    fn memory_answer(&mut self, input: &Context) -> Result<(), ToolStatus> {
        self.prepare(input).map_err(|_| ToolStatus::Stale)?;
        let answer = input.chat.as_ref().ok_or(ToolStatus::Stale)?;
        let result = answer.tool_result.as_ref().ok_or(ToolStatus::Stale)?;
        if result.scope != input.question.scope || result.scope != *self.chain.scope {
            return Err(ToolStatus::Stale);
        }
        let web = search::is_result(result);
        if web {
            if !self.external || self.writing || self.search_service().is_none() {
                return Err(ToolStatus::Stale);
            }
        } else if !self.memory_tools_enabled() {
            return Err(ToolStatus::Stale);
        }
        let prepared = self.prepared.get_mut().ok_or(ToolStatus::Stale)?;
        let cached = prepared.chat.as_mut().ok_or(ToolStatus::Stale)?;
        if cached
            .tool_result
            .as_ref()
            .is_some_and(|prior| !web || !search::is_result(prior))
        {
            return Err(ToolStatus::Stale);
        }
        // Keep the filtered history. Online follow-ups replace the preceding
        // result and cannot restore a filtered private recall or shared read.
        if web {
            prepared.knowledge.clear();
            cached.recall = None;
        } else {
            prepared.knowledge.clone_from(&input.knowledge);
            cached.recall.clone_from(&answer.recall);
        }
        cached.tools.clear();
        cached.commitments = None;
        cached.follow_up_seconds = None;
        cached.tool_result.clone_from(&answer.tool_result);
        Ok(())
    }

    fn read_tool(
        &mut self,
        input: &Context,
        request: &ToolRequest,
    ) -> Result<ToolEvidence, ToolStatus> {
        let revision = self.prepare(input).map_err(|_| ToolStatus::Stale)?;
        let tool = request
            .resolve(self.tool_menu())
            .ok_or(ToolStatus::Invalid)?;
        let owner = self
            .chain
            .items
            .iter()
            .find(|i| {
                i.id() == tool.plugin
                    && i.enabled
                    && i.package().upstream.is_none()
                    && i.package().manifest.allows("planner_tool")
            })
            .ok_or(ToolStatus::Stale)?;
        let (storage, sources, history) = if let Some(access) = owner.access() {
            Ledger::open_read_only(life_path(&self.chain.app.data))
                .and_then(|db| {
                    db.planner_tool_storage(
                        self.chain.life,
                        self.chain.id,
                        revision,
                        owner.id(),
                        access,
                        &WallClock,
                    )
                })
                .map_err(|_| ToolStatus::Stale)?
        } else {
            (runner::Storage::new(), vec![], vec![])
        };
        self.chain.check(revision).map_err(|_| ToolStatus::Stale)?;
        let started = std::time::Instant::now();
        let response = self.chain.run(
            revision,
            owner,
            &storage,
            runner::Invocation {
                services: None,
                candidates: None,
                kind: "tool",
                name: &tool.name,
                arguments: Some(&request.arguments),
                text: "",
                roles: &[],
                group_id: None,
                event: None,
            },
        );
        aionema_runtime::provider::diagnostics::record_tool(
            &format!("{}.{}", tool.plugin, tool.name),
            started.elapsed().as_millis() as u64,
            response.is_ok(),
            &request.arguments,
            response.as_ref().map_or("", |v| v.text.as_str()),
        );
        let out = response.map_err(|error| match error {
            HostError::Store(StoreError::Stale) => ToolStatus::Stale,
            _ => ToolStatus::Failed,
        })?;
        let evidence = ToolEvidence {
            plugin: tool.plugin.clone(),
            name: tool.name.clone(),
            sources,
            history,
        };
        let result = ToolResult {
            scope: input.question.scope.clone(),
            plugin: tool.plugin.clone(),
            name: tool.name.clone(),
            arguments: request.arguments.clone(),
            text: out.text,
        };
        // Reuse the filtered view without running any pre-plan hook again.
        let chat = self
            .prepared
            .get_mut()
            .and_then(|c| c.chat.as_mut())
            .ok_or(ToolStatus::Stale)?;
        chat.tools.clear();
        chat.tool_result = Some(result);
        chat.commitments = None;
        chat.follow_up_seconds = None;
        Ok(evidence)
    }

    fn visual_basis(&self) -> Option<&aionema_runtime::VisualBasis> {
        self.model.visual_basis()
    }
    fn planning_revision(&mut self, revision: i64) {
        self.revision = Some(revision);
        self.model.planning_revision(revision);
    }
    fn learning_history(&self) -> Option<&[aionema_runtime::DialogueLine]> {
        Some(&self.prepared.get()?.chat.as_ref()?.history)
    }
    fn hook_generation(&self) -> Option<&str> {
        Some(&self.chain.generation)
    }
    fn personality_basis(&self) -> Option<&PersonalityBasis> {
        self.model.personality_basis()
    }
    fn token_quote(&self, input: &Context) -> Result<TokenQuote, String> {
        self.prepare(input)?;
        let cached = self.prepared.get().expect("prepared");
        if input.chat.as_ref().is_some_and(|c| c.required_retry) {
            let mut view = cached.clone();
            if let Some(chat) = view.chat.as_mut() {
                chat.required_retry = true;
                chat.tools.clear();
            }
            self.model.token_quote(&view)
        } else {
            self.model.token_quote(cached)
        }
    }
    fn decide(&mut self, input: &Context) -> Result<Choice, String> {
        self.plan(input).map(|p| p.choice)
    }
    fn plan(&mut self, input: &Context) -> Result<DecisionPlan, String> {
        let revision = self.prepare(input)?;
        if input.chat.as_ref().is_some_and(|c| c.required_retry) {
            if let Some(chat) = self.prepared.get_mut().and_then(|c| c.chat.as_mut()) {
                chat.required_retry = true;
                chat.tools.clear();
            }
        }
        let prepared = self.prepared.get().expect("prepared");
        let mut plan = self.model.plan(prepared)?;
        if plan.tool.is_some() {
            // The ledger reserves a separate generation before any final reply.
            return Ok(plan);
        }
        if prepared
            .chat
            .as_ref()
            .is_none_or(|chat| chat.topic.is_none())
        {
            plan.topic = None;
        }
        // An omitted sticker might still appear in the raw chat history.
        // Its digest must be present in the filtered catalog to send it.
        if let Choice::Sticker { digest, .. } = &plan.choice {
            if self.chain.filters.get().recall.is_some()
                && !prepared
                    .chat
                    .iter()
                    .flat_map(|chat| &chat.learned)
                    .any(|item| {
                        item.kind == LearnedKind::Sticker
                            && item.media.as_ref().is_some_and(|m| m.digest == *digest)
                    })
            {
                plan.choice = Choice::Silence;
            }
        }
        if plan.meaning.as_ref().is_some_and(|m| m.privacy.private()) {
            plan.learning.clear();
            plan.knowledge = None;
            plan.commitments.clear();
            return Ok(plan);
        }
        // Filter proposals while they still belong to the planner. Text hooks
        // run only on the final answer and never see the intermediate draft.
        let result = if self.replyer().is_some()
            && !self.writing
            && plan.choice.message().is_some_and(|s| !s.trim().is_empty())
        {
            self.chain
                .check(revision)
                .and_then(|_| self.chain.filter_learning(revision, input, &mut plan))
        } else {
            self.chain.edit(input, &mut plan, revision)
        };
        if result.is_err() {
            // Keep the provider's meter. Never send the raw draft as fallback
            // when an authorized filter could not finish or was revoked.
            plan.choice = Choice::Silence;
            plan.learning.clear();
            plan.knowledge = None;
            plan.commitments.clear();
            plan.topic = None;
        }
        Ok(plan)
    }
}

pub(in crate::web) fn decide(
    app: &App,
    db: &mut Ledger,
    id: &str,
    version: i64,
    mut model: impl Model,
    external: bool,
) -> Result<(), HostError> {
    let snap = db.snapshot()?;
    let life = snap.birth().life_id;
    let items = if snap.allows_planning_hooks(id) {
        app.settings()?
            .with_plugin_host(|c| market::hooks(c, &life.to_string()))?
    } else {
        Vec::new()
    };
    if let Some(generation) = generation(&items) {
        let chain = Chain {
            app,
            scope: &snap.event(id).ok_or(StoreError::Stale)?.scope,
            id,
            life,
            items,
            shared: OnceCell::new(),
            learning: None,
            filters: Cell::default(),
            generation,
        };
        let mut planner = Planner {
            chain,
            model,
            external,
            prepared: OnceCell::new(),
            writing: false,
            revision: None,
        };
        db.decide_with_binding(id, Some(version), &WallClock, &mut planner)?;
    } else {
        db.decide_with_binding(id, Some(version), &WallClock, &mut model)?;
    }
    Ok(())
}

pub(in crate::web) fn learner_grant(
    c: &Connection,
    life: aionema_life::LifeId,
) -> Result<Option<String>, HostError> {
    Ok(generation(&market::hooks(c, &life.to_string())?))
}

pub(in crate::web) fn filter_learner(
    app: &App,
    db: &Ledger,
    reservation: &aionema_runtime::store::learner::Reservation,
    report: &aionema_runtime::store::learner::Report,
) -> Result<Vec<usize>, HostError> {
    let input = reservation.input();
    let life = input.life();
    let items = app
        .settings()?
        .with_plugin_host(|c| market::hooks(c, &life.to_string()))?;
    if generation(&items).as_deref() != input.hooks() {
        return Err(StoreError::Stale.into());
    }
    let (positions, candidates): (Vec<_>, Vec<_>) = db
        .learner_candidates(reservation, report, &WallClock)?
        .into_iter()
        .unzip();
    let Some(current) = input.hooks() else {
        return Ok(positions);
    };
    let chain = Chain {
        app,
        life,
        id: input.event(),
        scope: input.scope(),
        generation: current.to_owned(),
        items,
        shared: OnceCell::new(),
        learning: Some(reservation),
        filters: Cell::default(),
    };
    let kept = chain.keep_positions(db.snapshot()?.revision(), "filter_learning", &candidates)?;
    Ok(kept.into_iter().map(|i| positions[i]).collect())
}
