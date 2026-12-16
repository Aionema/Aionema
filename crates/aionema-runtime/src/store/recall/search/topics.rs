//! Turn-local references selected explicitly by the authorized planner.
//! Text contributes to retrieval scores only after reference resolution.
use super::*;
use crate::store::tools::memory::PersonSelector;
use crate::{DialogueLine, LineRef};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::store::recall) struct Proof {
    pub line: LineRef,
    stamp: String,
}

impl Proof {
    fn capture(state: &Snapshot, line: &DialogueLine) -> Result<Self> {
        let event = state.event(&line.event).ok_or(StoreError::Stale)?;
        let key = LineRef {
            event: line.event.clone(),
            from_subject: line.from_subject,
        };
        let stamp = archive::digest(&(
            &key,
            event.version,
            &line.scope,
            &line.speaker,
            line.at,
            &line.text,
        ))?;
        Ok(Self { line: key, stamp })
    }

    pub(in crate::store::recall) fn current(
        &self,
        state: &Snapshot,
        view: &Transcript<'_>,
        scope: &Scope,
        known_at: i64,
    ) -> bool {
        let Some(event) = state.event(&self.line.event).filter(|e| e.scope == *scope) else {
            return false;
        };
        let Some((_, at, text)) = view.recent_text().find(|(line, _, _)| *line == self.line) else {
            return false;
        };
        let speaker = if self.line.from_subject {
            state.birth().life_id.to_string()
        } else {
            event.speaker.clone()
        };
        at <= known_at
            && !state.subject.social.holds.contains_key(&event.id)
            && !state.subject.social.superseded.contains_key(&event.id)
            && !state.subject.withdrawn(&event.id)
            && archive::digest(&(&self.line, event.version, scope, &speaker, at, text))
                .is_ok_and(|hash| hash == self.stamp)
    }
}

/// Keep positional bindings in the current planning stack only. Do not copy
/// the entire history or pin unselected lines to the resulting delivery.
pub(super) fn offer(state: &Snapshot, ctx: &Context) -> Result<Vec<Proof>> {
    let chat = ctx.chat.as_ref().ok_or(StoreError::Stale)?;
    if chat.history.len() > state.subject.history_limit(&ctx.question.scope) {
        return Err(StoreError::Stale);
    }
    chat.history
        .iter()
        .map(|line| Proof::capture(state, line))
        .collect()
}

#[derive(Default)]
pub(super) struct Selection {
    pub target: Option<String>,
    pub proofs: Vec<Proof>,
    pub cues: Vec<Cue>,
}

pub(super) struct Cue {
    pub line: LineRef,
    pub text: String,
}

impl Selection {
    pub fn resolve(
        state: &Snapshot,
        view: &Transcript<'_>,
        ctx: &Context,
        tool: &MemoryQuery,
        known_at: i64,
    ) -> Result<Self> {
        let chat = ctx.chat.as_ref().ok_or(StoreError::Stale)?;
        let automatic = chat.recall.as_ref().ok_or(StoreError::Stale)?;
        let (history, person) = tool.selections(ctx).ok_or(StoreError::Stale)?;
        let mut selected = Self::default();
        if history.is_empty() && person.is_none() {
            if tool.person == Some(PersonSelector::SelfSpeaker) {
                selected.target = Some(ctx.question.speaker.clone());
            }
            return Ok(selected);
        }
        let offered = &automatic.meta.offered;
        if offered.len() != chat.history.len()
            || offered.len() > state.subject.history_limit(&ctx.question.scope)
        {
            return Err(StoreError::Stale);
        }
        let mut bind = |line: &DialogueLine, expected: Option<usize>| -> Result<LineRef> {
            let proof = Proof::capture(state, line)?;
            let index = expected
                .or_else(|| offered.iter().position(|v| v == &proof))
                .ok_or(StoreError::Stale)?;
            if offered.get(index) != Some(&proof)
                || chat.history.get(index) != Some(line)
                || line.quote_unavailable
                || line.scope != ctx.question.scope
                || !proof.current(state, view, &ctx.question.scope, known_at)
                || !state
                    .trace()
                    .iter()
                    .take(automatic.trace.authority.watermark as usize)
                    .any(|t| {
                        t.event == line.event
                            && t.stage == crate::Stage::Observed
                            && !t.receive_only
                            && !t.disabled_learning.contains(&LearnedKind::Memory)
                    })
            {
                return Err(StoreError::Stale);
            }
            if !selected.proofs.contains(&proof) {
                selected.proofs.push(proof.clone());
            }
            Ok(proof.line)
        };
        for (line, &position) in history.iter().zip(&tool.history) {
            let key = bind(line, position.checked_sub(1))?;
            selected.cues.push(Cue {
                line: key,
                text: line.text.clone(),
            });
        }
        selected.target = match tool.person {
            None => None,
            Some(PersonSelector::SelfSpeaker) => Some(ctx.question.speaker.clone()),
            Some(selector) => {
                let line = person.ok_or(StoreError::Stale)?;
                let position = match selector {
                    PersonSelector::History(index) => index.checked_sub(1),
                    _ => None,
                };
                bind(line, position)?;
                Some(line.speaker.clone())
            }
        };
        Ok(selected)
    }
}

impl Cue {
    pub fn source(&self, doc: &Document) -> bool {
        let row = &doc.record;
        row.evidence.iter().any(|e| {
            e.event == self.line.event
                && (e.direction == Direction::Delivery) == self.line.from_subject
        })
    }
}
