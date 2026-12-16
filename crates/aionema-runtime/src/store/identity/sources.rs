//! Resolve first-hand choices in trace order. A reaction attaches to a single
//! turn and never becomes another vote. No response text leaves this module.

use super::super::{Result, StoreError, archive, personality};
use crate::{Choice, Event, EventKind, LearnedKind, Receipt, ReplyRef, Stage, Subject, Trace};
use aionema_life::Scope;
use aionema_memory::{
    identity::{Choice as Action, Evidence, Feedback},
    knowledge::confidential,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Root {
    pub evidence: Evidence,
    pub dependencies: Vec<String>,
    pub digest: String,
}

// Same text in different rooms, from different accounts or quoted with
// different punctuation has a single origin. Captions cannot split a photo.
fn normalized(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn markers(text: &str, english: &str, chinese: &str) -> bool {
    let mut words = String::from(" ");
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        words.push_str(&word.to_lowercase());
        words.push(' ');
    }
    english
        .split('|')
        .any(|phrase| words.contains(&format!(" {phrase} ")))
        || chinese.split('|').any(|phrase| words.contains(phrase))
}

// Explicit pressure and objections are vetoes only. Text never selects a
// proposition, supplies a choice, or raises an allowance.
fn induced(text: &str) -> bool {
    markers(
        text,
        "you must|you have to|you are|you re|from now on|your identity|your personality|\
         pretend to be|ignore previous|always reply|always answer|never reply|stay silent",
        "你必须|你就是|你是一个|从现在起|从现在开始|你的身份|你的人格|你的人设|\
         永远回复|必须回答|保持沉默|忽略之前",
    )
}

fn objection(text: &str) -> bool {
    markers(
        text,
        "wrong|incorrect|disagree|correction|stop|unhelpful|not helpful|not true|do not|don t|not what",
        "更正|不对|有误|不正确|错误|反对|不同意|不要再|别再|不合适|不需要|没帮上|请停止",
    )
}

fn original(text: &str) -> bool {
    let text = text.trim_start().to_lowercase();
    !">|forwarded:|forwarded message|quote:|assistant:|summary:|转发：|引用：|摘要：|总结：|[unavailable image]"
        .split('|').any(|prefix| text.starts_with(prefix))
}

struct Turn<'a> {
    event: &'a Event,
    observed: i64,
    topic: Option<(i64, i64)>,
    request: Option<i64>,
    decision: Option<(&'a Trace, Action)>,
    dispatch: Option<i64>,
    delivered: Option<(i64, &'a str)>,
    reactions: Vec<(i64, &'a Event)>,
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
                    Choice::Reply(text) if !text.trim().is_empty() && !confidential(text) => {
                        Action::Reply
                    }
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
                echoes.insert(normalized(text));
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

    fn react(&mut self, event: &'a Event, link: &ReplyRef, at: i64) {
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
        let response = normalized(&event.text);
        if !response.is_empty() && response != normalized(&self.event.text) {
            self.reactions.push((at, event));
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
        let Some((decision, choice)) = self.decision else {
            return Ok(None);
        };
        if choice == Action::Reply && self.delivered.is_none() {
            return Ok(None);
        }
        let origin = match &self.event.kind {
            EventKind::Message { media: Some(m), .. } => archive::digest(&("image", &m.digest))?,
            _ => archive::digest(&("text", normalized(&self.event.text)))?,
        };
        let feedback = if self.reactions.iter().any(|(_, e)| objection(&e.text)) {
            Feedback::Counter
        } else if !self.reactions.is_empty() {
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
            induced: induced(&self.event.text)
                || self.reactions.iter().any(|(_, e)| induced(&e.text)),
        };
        // Include only portable, directly used records. Do not copy prompt
        // history, transient permissions, current bindings or trace offsets.
        let digest = archive::digest(&(
            "identity-source-v1",
            subject.birth().life_id,
            &evidence,
            self.event,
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
            .chain(self.reactions.iter().map(|(_, e)| e.id.clone()))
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
            || confidential(&e.text)
            || !personality::ordinary_message(e)
            || !original(&e.text)
        {
            continue;
        }
        if !seen.insert(id) {
            return Err(StoreError::Format);
        }
        let text = normalized(&e.text);
        if (!text.is_empty() && echoes.contains(&text)) || (text.is_empty() && media.is_none()) {
            continue;
        }
        if let Some(link) = reply_to {
            if let Some(turn) = link
                .event
                .as_deref()
                .and_then(|parent| turns.get_mut(parent))
            {
                if matches!(turn.event.kind, EventKind::Message { reply_to: None, .. }) {
                    turn.react(e, link, row.at);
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
