//! A language review is a second, bounded task for the *same* admitted input.
//! Its references survive a restart, but examples and credentials are rebuilt
//! from the authorized view. The catalog version prevents late overwrites.
use super::*;
use crate::{Event, Learned, provider::catalog::Prompt};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Target {
    id: String,
    version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Term {
    #[serde(skip)]
    target: Target,
    pub(super) kind: Kind,
    label: String,
    usage_count: u64,
    examples: Vec<usize>,
}

/// Only a validated proposal can create a use. Never scan incoming prose to
/// decide what is a word, a style, an example, or a request for a reply.
pub(super) fn due(subject: &Subject, event: &Event, before: usize) -> Vec<Target> {
    let threshold = u64::from(subject.library.settings().interpretation_threshold);
    subject
        .library
        .versions()
        .skip(before)
        .filter_map(|item| {
            if item.scope != event.scope
                || item.speaker != event.speaker
                || !matches!(item.kind, Kind::Jargon | Kind::Expression)
                || item.evidence.last() != Some(&event.id)
                || !event.text.contains(&item.label)
                || !matches!(
                    item.basis,
                    LearningBasis::Observation | LearningBasis::Inference
                )
            {
                return None;
            }
            let usage = item.language?;
            let additional = usage
                .count
                .saturating_sub(usage.interpreted_at.unwrap_or(0));
            // A declined or invalid inference must not cause another call on
            // every subsequent message. Wait for the next group of examples.
            (additional >= threshold && additional % threshold == 0).then(|| Target {
                id: item.id.clone(),
                version: item.version,
            })
        })
        .take(4)
        .collect()
}

impl Target {
    pub(super) fn evidence(&self, subject: &Subject, event: &Event, id: &str) -> bool {
        self.lookup(subject, event)
            .is_some_and(|item| item.evidence.iter().any(|e| e == id))
    }

    pub(super) fn focus(&self, subject: &Subject, current: &Event, prior: &Event) -> Option<usize> {
        let item = self.lookup(subject, current)?;
        let offset = prior.text.find(&item.label)?;
        Some(
            prior.text[..offset]
                .char_indices()
                .rev()
                .nth(126)
                .map_or(0, |(i, _)| i),
        )
    }

    fn lookup<'a>(&self, subject: &'a Subject, event: &Event) -> Option<&'a Learned> {
        let item = subject.library.get(&event.scope, &self.id)?;
        let usage = item.language?;
        let settings = subject.library.settings();
        (item.version == self.version
            && item.speaker == event.speaker
            && item.evidence.last() == Some(&event.id)
            && matches!(
                item.basis,
                LearningBasis::Observation | LearningBasis::Inference
            )
            && matches!(item.kind, Kind::Jargon | Kind::Expression)
            && settings.category(item.kind).learn
            && usage
                .count
                .saturating_sub(usage.interpreted_at.unwrap_or(0))
                >= u64::from(settings.interpretation_threshold))
        .then_some(item)
    }
}

impl Audit {
    pub(super) fn planner_review(&self) -> bool {
        !self.terms.is_empty() && self.first.is_none()
    }
    pub(super) fn prompt(&self) -> Prompt {
        if self.terms.is_empty() {
            Prompt::Learner
        } else {
            Prompt::LanguageReview
        }
    }
    pub(super) fn model<'a>(&self, subject: &'a Subject, scope: &Scope) -> Option<&'a ModelRef> {
        let role = subject.learner.as_ref();
        if self.role != role.map_or(0, |r| r.version) || role.is_some_and(|r| r.invalidated) {
            return None;
        }
        if self.planner_review() {
            if role.is_some_and(|r| r.target.is_some()) {
                return None;
            }
            subject.external_profile(scope)
        } else {
            role?.target.as_ref()
        }
    }

    pub(super) fn terms_for(
        &self,
        subject: &Subject,
        event: &Event,
        history: &[Line],
    ) -> Option<Vec<Term>> {
        self.terms
            .iter()
            .map(|target| {
                let item = target.lookup(subject, event)?;
                Some(Term {
                    target: target.clone(),
                    kind: item.kind,
                    label: item.label.clone(),
                    usage_count: item.language?.count,
                    examples: history
                        .iter()
                        .filter(|l| item.evidence.contains(&l.id))
                        .map(|l| l.position)
                        .collect(),
                })
            })
            .collect()
    }
    pub(super) fn allows_prior(&self, state: &Snapshot, id: &str) -> bool {
        if self.planner_review() {
            // The same planner already received this authorized history. Never
            // expose it to a newly configured service or a plugin-filtered view.
            state
                .event(id)
                .is_some_and(|e| state.subject.hint_permitted(e))
                && state.trace().iter().any(|r| {
                    r.event == id && r.stage == Stage::Observed && r.reviewed && !r.receive_only
                })
        } else {
            state.eligible_learner(id).is_some_and(|v| {
                (v.phase == Phase::Complete || v.first.is_some())
                    && v.role == self.role
                    && v.hooks == self.hooks
            })
        }
    }
}

impl Input {
    pub(super) fn interpretation<'a>(&'a self, proposal: &Proposal) -> Option<&'a Term> {
        let hint = &proposal.hint;
        if proposal.anchor.is_some()
            || hint.claim.is_some()
            || hint.quote.trim().is_empty()
            || hint.quote.chars().count() > 512
            || !self.current.contains(&hint.quote)
            || !hint.quote.contains(hint.label.trim())
            || hint.detail.trim().is_empty()
            || hint.detail.trim() == hint.label.trim()
            || !hint.kind.detail_fits(&hint.detail)
        {
            return None;
        }
        self.language_review
            .iter()
            .find(|t| t.kind == hint.kind && t.label == hint.label.trim())
    }
    pub(super) fn save_interpretation(
        &self,
        state: &mut Snapshot,
        proposal: &Proposal,
        at: i64,
    ) -> Result<bool> {
        let Some(term) = self.interpretation(proposal) else {
            return Ok(false);
        };
        state
            .subject
            .library
            .interpret_language(
                &self.scope,
                &term.target.id,
                term.target.version,
                &proposal.hint.detail,
                at,
            )
            .map_err(|_| StoreError::Stale)?;
        Ok(true)
    }
}
