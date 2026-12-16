//! Optional planner-initiated read of approved, impersonal propositions.
//! The destination is the current conversation. No source account, chat,
//! member, original message or permission identifier is provider-visible.
use super::*;
use crate::{
    ToolRequest, ToolResult,
    social::{Selection, Use},
};
use aionema_memory::knowledge::Purpose;
use serde_json::{Value, json};

const TOOL: usize = usize::MAX - 256;
const MARKER: &str = "@shared";
pub(crate) const NAME: &str = "knowledge.read";
pub(crate) const RULES: &str = r#"For a relevant general question you may instead request one read of shareable impersonal propositions with {"choice":"knowledge","purpose":"answer"} or {"choice":"knowledge","purpose":"explain"}. Never use this for personal details, private material or an ambiguous reference. The host checks consent and scope. No other fields or tools are allowed."#;

pub(crate) fn decode(value: Value) -> Option<ToolRequest> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        purpose: Purpose,
    }
    let request: Request = serde_json::from_value(value).ok()?;
    Some(ToolRequest {
        tool: TOOL,
        arguments: json!(request.purpose),
    })
}

pub(super) fn requested(ctx: &Context, req: &ToolRequest) -> Option<Purpose> {
    if req.tool != TOOL || !ctx.allows_planner_tools() || ctx.chat.as_ref()?.tool_result.is_some() {
        return None;
    }
    serde_json::from_value(req.arguments.clone()).ok()
}

pub(crate) fn is_shared(result: &ToolResult) -> bool {
    result.plugin == MARKER
}

pub(crate) fn valid_answer(ctx: &Context, result: &ToolResult) -> bool {
    is_shared(result)
        && result.name == NAME
        && result.scope == ctx.question.scope
        && result.arguments == json!({})
        && personality::ordinary_message(&ctx.question)
        && ctx
            .chat
            .as_ref()
            .is_some_and(|c| c.recall_target.is_none() && c.recall.is_none())
        && ctx.knowledge.len() <= 3
        && result.text
            == if ctx.knowledge.is_empty() {
                "empty"
            } else {
                "ok"
            }
}

pub(super) enum SelectionKind {
    Propositions(Purpose),
    Member,
}

pub(in crate::store) struct Read {
    pub(super) kind: SelectionKind,
    pub(super) observations: Vec<Use>,
    pub(super) sources: access::Outbound,
}

impl Read {
    pub(super) fn current(&self, state: &Snapshot, ctx: &Context, at: i64) -> bool {
        if !self.sources.current(state) {
            return false;
        }
        match self.kind {
            SelectionKind::Member => {
                state
                    .subject
                    .member_read_current(&ctx.question, &self.observations, at)
            }
            SelectionKind::Propositions(purpose) => state
                .subject
                .consider_knowledge(&ctx.question, at, purpose)
                .iter()
                .map(|s| &s.permit)
                .eq(&self.observations),
        }
    }

    pub(super) fn attach(self, state: &mut Snapshot, id: &str) {
        let subject = &mut state.subject;
        let Some(row) = subject
            .trace
            .iter_mut()
            .rev()
            .find(|t| t.event == id && matches!(t.stage, Stage::Decision { .. }))
        else {
            return;
        };
        let sources: Vec<_> = self
            .observations
            .iter()
            .filter(|v| v.decision.permits())
            .cloned()
            .collect();
        for event in sources.iter().flat_map(|u| &u.evidence) {
            if !row.evidence.contains(event) {
                row.evidence.push(event.clone());
            }
        }
        if let Some(queued) = subject.outbox.get_mut(id) {
            queued.knowledge = sources;
            queued.evidence.clone_from(&row.evidence);
        }
        subject.social.uses.extend(self.observations);
    }
}

pub(super) fn matches(state: &Snapshot, ctx: &Context, at: i64) -> bool {
    if let Some(first) = ctx.knowledge.first() {
        let now = state
            .subject
            .consider_knowledge(&ctx.question, at, first.permit.purpose);
        now.into_iter()
            .filter(|s| s.permit.decision.permits())
            .eq(ctx.knowledge.iter().cloned())
    } else {
        true
    }
}

impl Ledger {
    pub(super) fn read_shared(
        &self,
        ctx: &Context,
        purpose: Purpose,
        revision: i64,
        deadline: i64,
        clock: &impl Clock,
        model: &mut impl Model,
    ) -> std::result::Result<(Context, Read), ToolStatus> {
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|_| ToolStatus::Stale)?;
        let state = Self::read(&tx).map_err(|_| ToolStatus::Stale)?;
        let at = clock.now();
        if !state
            .tool_allowed(&tx, ctx, revision, at, deadline, model)
            .unwrap_or(false)
        {
            return Err(ToolStatus::Stale);
        }
        let items = state.subject.consider_knowledge(&ctx.question, at, purpose);
        let observations = items.iter().map(|s| s.permit.clone()).collect();
        let approved: Vec<Selection> = items
            .into_iter()
            .filter(|s| s.permit.decision.permits())
            .collect();
        let sources = state
            .outbound(&ctx.question.scope, approved.iter().map(|s| &s.permit))
            .map_err(|_| ToolStatus::Stale)?;
        drop(tx);
        let mut answer = ctx.clone();
        let chat = answer.chat.as_mut().ok_or(ToolStatus::Stale)?;
        chat.tools.clear();
        chat.commitments = None;
        chat.follow_up_seconds = None;
        chat.recall = None;
        chat.tool_result = Some(ToolResult {
            scope: ctx.question.scope.clone(),
            plugin: MARKER.into(),
            name: NAME.into(),
            arguments: json!({}),
            text: if approved.is_empty() { "empty" } else { "ok" }.into(),
        });
        answer.knowledge = approved;
        model.memory_answer(&answer)?;
        Ok((
            answer,
            Read {
                kind: SelectionKind::Propositions(purpose),
                observations,
                sources,
            },
        ))
    }
}
