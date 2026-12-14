//! Per-turn hook pipeline. Only the derived model view and the proposed text
//! can change. Every call is made outside settings and ledger transactions.
use super::{market::Install, package::*, *};
use aionema_runtime::{DecisionPlan, TokenQuote, store::personality::PersonalityBasis};
use std::cell::OnceCell;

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
    generation: String,
    items: Vec<Install>,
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
            if !db.chat_hook_current(self.life, self.id, revision, &WallClock)?
                || generation(&market::hooks(conn, &self.life.to_string())?).as_ref()
                    != Some(&self.generation)
            {
                return Err(StoreError::Stale.into());
            }
            Ok(())
        })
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
        self.app.plugins.execute(
            owner,
            &runner::Storage::new(),
            runner::Invocation {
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
            let result = self.invoke(revision, owner, c, "", &roles, None)?;
            // Removing even a non-anchor can change the meaning of a thread.
            if !result.omit.is_empty() {
                chat.topic = None;
            }
            for index in result.omit.into_iter().rev() {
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
        // A hook can veto a proposed reply, never override silence, initiate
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
    fn visual_basis(&self) -> Option<&aionema_runtime::VisualBasis> {
        self.model.visual_basis()
    }
    fn planning_revision(&mut self, revision: i64) {
        self.revision = Some(revision);
        self.model.planning_revision(revision);
    }
    fn hook_generation(&self) -> Option<&str> {
        Some(&self.chain.generation)
    }
    fn personality_basis(&self) -> Option<&PersonalityBasis> {
        self.model.personality_basis()
    }
    fn token_quote(&self, input: &Context) -> Result<TokenQuote, String> {
        self.prepare(input)?;
        self.model
            .token_quote(self.prepared.get().expect("prepared"))
    }
    fn decide(&mut self, input: &Context) -> Result<Choice, String> {
        self.plan(input).map(|p| p.choice)
    }
    fn plan(&mut self, input: &Context) -> Result<DecisionPlan, String> {
        let revision = self.prepare(input)?;
        let prepared = self.prepared.get().expect("prepared");
        let mut plan = self.model.plan(prepared)?;
        if prepared
            .chat
            .as_ref()
            .is_none_or(|chat| chat.topic.is_none())
        {
            plan.topic = None;
        }
        if self.chain.edit(input, &mut plan, revision).is_err() {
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
            id,
            life,
            items,
            generation,
        };
        let mut planner = Planner {
            chain,
            model,
            external,
            prepared: OnceCell::new(),
            revision: None,
        };
        db.decide_with_binding(id, Some(version), &WallClock, &mut planner)?;
    } else {
        db.decide_with_binding(id, Some(version), &WallClock, &mut model)?;
    }
    Ok(())
}
