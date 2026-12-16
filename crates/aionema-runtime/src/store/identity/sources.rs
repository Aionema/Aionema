//! Resolve first-hand choices in trace order. A reaction attaches to a single
//! turn and never becomes another vote. No response text leaves this module.

use super::super::{Result, StoreError, archive, personality};
use crate::meaning::{Feedback as Report, Link, Meaning};
use crate::{Choice, Event, EventKind, LearnedKind, Receipt, ReplyRef, Stage, Subject, Trace};
use aionema_life::Scope;
use aionema_memory::identity::{Choice as Action, Evidence, Feedback};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Root {
    pub evidence: Evidence,
    pub dependencies: Vec<String>,
    pub digest: String,
}

// A digest prevents verbatim copies from creating new evidence. Only a
// reviewed planner proposal may classify pressure, a correction or a reply.
fn counter(m: &Meaning) -> bool {
    m.link == Link::Correction || matches!(m.feedback, Report::Counter | Report::BrokenPromise)
}
fn follow_up(m: &Meaning) -> bool {
    m.link == Link::Continuation
        && matches!(
            m.feedback,
            Report::FollowUp | Report::Helpful | Report::KeptPromise
        )
}

struct Turn<'a> {
    event: &'a Event,
    observed: i64,
    meaning: &'a Meaning,
    topic: Option<(i64, i64)>,
    request: Option<i64>,
    decision: Option<(&'a Trace, Action)>,
    dispatch: Option<i64>,
    delivered: Option<(i64, &'a str)>,
    reactions: Vec<(i64, &'a Event, &'a Meaning)>,
}

impl<'a> Turn<'a> {
    // The host checks a model call against the binding at decision time.
    // The current binding may be different or absent on an archived copy.
    fn advance(&mut self, row: &'a Trace, echoes: &mut BTreeSet<String>) -> bool {
        let own = row.evidence.first() == Some(&self.event.id);
        match &row.stage {
            // The budgeted path records the external reservation as a topic.
            // It only logs a separate request when hooks are in use.
            Stage::Topic {
                reason,
                ready_at,
                deadline,
                ..
            } if reason == "external_model" => {
                own && self.topic.replace((*ready_at, *deadline)).is_none()
            }
            Stage::GroupReview(read) => {
                self.request = None;
                own && read.result == crate::store::group_planning::Outcome::Focus
            }
            Stage::ModelRequested => {
                own && row.at >= self.observed && self.request.replace(row.at).is_none()
            }
            Stage::Decision {
                choice,
                model_call: Some(call),
                ..
            } if own
                && !row.outdated()
                && self.decision.is_none()
                && (self.request.is_some_and(|at| at <= row.at)
                    || self
                        .topic
                        .is_some_and(|(start, end)| (start..end).contains(&row.at)))
                && !call.profile.trim().is_empty()
                && !call.requested_model.trim().is_empty()
                && !call.provider.trim().is_empty()
                && !call.provider.trim().eq_ignore_ascii_case("local") =>
            {
                let action = match choice {
                    Choice::Reply(text) if !text.trim().is_empty() => Action::Reply,
                    Choice::Silence => Action::Silence,
                    Choice::Decline => Action::Decline,
                    Choice::Rest => Action::Rest,
                    _ => return false,
                };
                self.decision = Some((row, action));
                true
            }
            Stage::Dispatching => {
                own && self
                    .decision
                    .is_some_and(|(d, c)| c == Action::Reply && d.at <= row.at)
                    && self.dispatch.replace(row.at).is_none()
            }
            Stage::Receipt(Receipt::Delivered(reference))
                if own
                    && !reference.trim().is_empty()
                    && self.dispatch.is_some_and(|at| at <= row.at)
                    && self.delivered.is_none() =>
            {
                let Some((decision, Action::Reply)) = self.decision else {
                    return false;
                };
                let Stage::Decision {
                    choice: Choice::Reply(text),
                    ..
                } = &decision.stage
                else {
                    return false;
                };
                echoes.insert(archive::sha(text.as_bytes()));
                self.delivered = Some((row.at, reference));
                true
            }
            // A later reconciliation can confirm an initially unknown result.
            Stage::Receipt(Receipt::Unknown) => self.dispatch.is_some() && self.delivered.is_none(),
            Stage::Receipt(_)
            | Stage::Decision { .. }
            | Stage::Imported
            | Stage::PluginRequested
            | Stage::SendDenied
            | Stage::EvidenceChanged
            | Stage::Withdrawn
            | Stage::Cancelled
            | Stage::DecisionUnavailable
            | Stage::ParticipationHeld(_) => false,
            _ => true,
        }
    }

    fn react(&mut self, event: &'a Event, link: &ReplyRef, at: i64, meaning: &'a Meaning) {
        let Some((decision, action)) = self.decision else {
            return;
        };
        if link.platform_message.trim().is_empty() || at < decision.at {
            return;
        }
        // Only delivered replies have a subject-side line. For an explicit
        // non-sending action, require the speaker to revisit their own input.
        if action == Action::Reply {
            let Some((when, receipt)) = self.delivered else {
                return;
            };
            if !link.to_subject || at < when {
                return;
            }
            // Platform adapters stamp receipts with a room-specific prefix.
            // Local quotes and other adapters use opaque handles instead.
            let prefix = format!(
                "{}/{}/",
                event.scope.platform,
                crate::social::room_key(&event.scope)
            );
            if receipt
                .strip_prefix(&prefix)
                .is_some_and(|id| id != link.platform_message)
            {
                return;
            }
        } else if link.to_subject || self.event.speaker != event.speaker {
            return;
        }
        if counter(meaning)
            || meaning.link == Link::Induced
            || (follow_up(meaning)
                && !event.text.trim().is_empty()
                && event.text != self.event.text)
        {
            self.reactions.push((at, event, meaning));
        }
    }

    fn root(self, subject: &Subject) -> Result<Option<Root>> {
        // Track the model's confirmed replies to feedback for echo detection,
        // but never promote the feedback itself to a new experience.
        if matches!(
            self.event.kind,
            EventKind::Message {
                reply_to: Some(_),
                ..
            }
        ) {
            return Ok(None);
        }
        // An unlinked assertion is not a new independent choice unless
        // explicitly reviewed as such. Vetoes remain visible to the gate.
        if self.meaning.link != Link::Induced
            && !counter(self.meaning)
            && (self.meaning.link != Link::Independent || self.meaning.feedback != Report::None)
        {
            return Ok(None);
        }
        let Some((decision, choice)) = self.decision else {
            return Ok(None);
        };
        if choice == Action::Reply && self.delivered.is_none() {
            return Ok(None);
        }
        let origin = match &self.event.kind {
            EventKind::Message { media: Some(m), .. } => archive::digest(&("image", &m.digest))?,
            _ => archive::digest(&("text", &self.event.text))?,
        };
        let feedback = if counter(self.meaning) || self.reactions.iter().any(|(_, _, m)| counter(m))
        {
            Feedback::Counter
        } else if self.reactions.iter().any(|(_, _, m)| follow_up(m)) {
            Feedback::FollowUp
        } else {
            Feedback::None
        };
        let evidence = Evidence {
            root: self.event.id.clone(),
            origin,
            at_ms: decision.at,
            choice,
            delivered: self.delivered.is_some(),
            feedback,
            induced: self.meaning.link == Link::Induced
                || self
                    .reactions
                    .iter()
                    .any(|(_, _, m)| m.link == Link::Induced),
        };
        // Include only portable, directly used records. Do not copy prompt
        // history, transient permissions, current bindings or trace offsets.
        let digest = archive::digest(&(
            "identity-source-v2",
            subject.birth().life_id,
            &evidence,
            self.event,
            self.meaning,
            self.observed,
            self.topic,
            self.request,
            decision.at,
            &decision.stage,
            decision
                .picture_evidence
                .iter()
                .filter(|p| p.event == self.event.id)
                .collect::<Vec<_>>(),
            self.dispatch,
            self.delivered,
            &self.reactions,
        ))?;
        let dependencies = std::iter::once(self.event.id.clone())
            .chain(self.reactions.iter().map(|(_, e, _)| e.id.clone()))
            .collect();
        Ok(Some(Root {
            evidence,
            dependencies,
            digest,
        }))
    }
}

/// The owner supplies a fixed set of authorized observation IDs. Recheck
/// current exclusions even on historical reads. An unrelated later turn
/// cannot contribute a quote, a model echo or a dependency.
pub(super) fn resolve(
    subject: &Subject,
    scope: &Scope,
    authorized: &BTreeSet<String>,
    at: i64,
) -> Result<Vec<Root>> {
    if authorized.is_empty() || !scope.is_complete() || subject.grant(scope).is_none() {
        return Ok(vec![]);
    }
    // A proposal is attached to the observation on commit. Do not import
    // an annotation from a decision which was still in the future at this cut.
    let annotations = subject.meanings();
    let reviewed: BTreeSet<_> = subject
        .trace()
        .iter()
        .filter_map(|t| match &t.stage {
            Stage::Decision {
                model_call: Some(provider),
                ..
            } if t.at <= at
                && !t.outdated()
                && !provider.provider.trim().is_empty()
                && !provider.provider.trim().eq_ignore_ascii_case("local")
                && t.evidence.first() == Some(&t.event)
                && authorized.contains(&t.event) =>
            {
                Some(t.event.as_str())
            }
            _ => None,
        })
        .collect();
    let withdrawn: BTreeSet<_> = subject
        .events
        .values()
        .filter_map(|e| match &e.kind {
            EventKind::Withdraw { question } => Some(question),
            _ => None,
        })
        .collect();
    let shared: BTreeSet<_> = subject
        .social
        .uses
        .iter()
        .filter(|u| u.decision.permits())
        .map(|u| u.request.as_str())
        .collect();
    let life = subject.birth().life_id.to_string();
    let mut turns: BTreeMap<&str, Turn<'_>> = BTreeMap::new();
    let mut echoes = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for (position, row) in subject.trace().iter().enumerate() {
        if row.at > at || !authorized.contains(&row.event) {
            continue;
        }
        let id = row.event.as_str();
        if row.stage != Stage::Observed {
            if turns
                .get_mut(id)
                .is_some_and(|turn| !turn.advance(row, &mut echoes))
            {
                turns.remove(id);
            }
            continue;
        }
        let Some(e) = subject.event(id) else { continue };
        let EventKind::Message {
            reply_to,
            media,
            display,
            deadline,
            ..
        } = &e.kind
        else {
            continue;
        };
        if e.scope != *scope
            || id.trim().is_empty()
            || e.id != id
            || e.version != crate::EVENT_VERSION
            || row.evidence.first() != Some(&e.id)
            || row.at < subject.birth().at
            || row.at >= *deadline
            || row.receive_only
            || row.disabled_learning.contains(&LearnedKind::Memory)
            || e.speaker.trim().is_empty()
            || e.speaker == life
            || subject.trace().get(position + 1).is_some_and(|next| {
                next.event == id
                    && matches!(next.stage, Stage::SendDenied | Stage::DecisionUnavailable)
            })
            || display.trim().is_empty()
            || e.text.trim_start().starts_with('/')
            || withdrawn.contains(&e.id)
            || subject.social.holds.contains_key(id)
            || subject.social.superseded.contains_key(id)
            || !personality::ordinary_message(e)
            || !reviewed.contains(id)
        {
            continue;
        }
        if !seen.insert(id) {
            return Err(StoreError::Format);
        }
        let Some(&meaning) = annotations.get(id) else {
            continue;
        };
        if !counter(meaning)
            && meaning.link != Link::Induced
            && (echoes.contains(&archive::sha(e.text.as_bytes()))
                || (e.text.trim().is_empty() && media.is_none()))
        {
            continue;
        }
        if let Some(link) = reply_to {
            if let Some(turn) = link
                .event
                .as_deref()
                .and_then(|parent| turns.get_mut(parent))
            {
                if matches!(turn.event.kind, EventKind::Message { reply_to: None, .. }) {
                    turn.react(e, link, row.at, meaning);
                }
            }
        }
        if shared.contains(id) {
            continue;
        }
        turns.insert(
            id,
            Turn {
                event: e,
                meaning,
                observed: row.at,
                topic: None,
                request: None,
                decision: None,
                dispatch: None,
                delivered: None,
                reactions: vec![],
            },
        );
    }
    let mut result = Vec::new();
    for turn in turns.into_values() {
        if let Some(root) = turn.root(subject)? {
            result.push(root);
        }
    }
    result.sort_unstable_by(|a, b| {
        (a.evidence.at_ms, &a.evidence.root).cmp(&(b.evidence.at_ms, &b.evidence.root))
    });
    Ok(result)
}

#[cfg(test)]
mod tests;
