//! Optional, structured interpretations proposed by the admitted planner.
//! Text equality here verifies provenance. It never predicts what a member
//! means, whether the Life was invited, or what action it should take.
use super::{Event, EventKind, Stage, Subject};
use aionema_memory::knowledge::Kind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    #[default]
    Unknown,
    Independent,
    Continuation,
    Correction,
    Duplicate,
    Induced,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feedback {
    #[default]
    None,
    FollowUp,
    Counter,
    Helpful,
    KeptPromise,
    BrokenPromise,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Privacy {
    #[default]
    Scoped,
    General,
    Hold,
    HoldQuoted,
    HoldPrevious,
}

impl Privacy {
    pub fn private(self) -> bool {
        matches!(self, Self::Hold | Self::HoldQuoted | Self::HoldPrevious)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub step: u32,
    pub total: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Meaning {
    pub link: Link,
    pub feedback: Feedback,
    pub privacy: Privacy,
    pub source: Option<Kind>,
    pub promised_image: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention: Option<String>,
    /// Suggested review probability for the next ordinary same-room batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_attention: Option<u8>,
    pub tags: Vec<String>,
    pub goal: Option<String>,
    pub progress: Option<Progress>,
    pub benefit: Option<String>,
    pub confirmed: Option<String>,
    pub phase: Option<String>,
    pub place: Option<String>,
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preference: Option<crate::store::persona::Proposal>,
}

/// A malformed optional annotation must not erase a valid privacy boundary.
pub(crate) fn decode(value: serde_json::Value) -> Option<Meaning> {
    if let Some(privacy) = value
        .get("privacy")
        .and_then(|v| serde_json::from_value::<Privacy>(v.clone()).ok())
        .filter(|p| p.private())
    {
        return Some(Meaning {
            privacy,
            ..Meaning::default()
        });
    }
    serde_json::from_value(value).ok()
}

impl Meaning {
    /// An assessment can describe only this message. A reference to a prior
    /// turn is resolved from the platform's authenticated reply edge.
    pub(crate) fn checked(mut self, e: &Event) -> Option<Self> {
        let EventKind::Message { reply_to, .. } = &e.kind else {
            return None;
        };
        if self.privacy.private() {
            return Some(Self {
                privacy: self.privacy,
                ..Default::default()
            });
        }
        let excerpt = |text: &str| {
            !text.trim().is_empty()
                && text.trim() == text
                && text.chars().count() <= 96
                && !text.chars().any(char::is_control)
                && e.text.contains(text)
        };
        self.next_attention = self.next_attention.filter(|v| *v <= 100);
        if self.mention.as_ref().is_some_and(|v| !excerpt(v)) {
            self.mention = None;
        }
        if self.tags.len() > 8
            || !self.tags.iter().all(|v| excerpt(v))
            || self.tags.iter().collect::<BTreeSet<_>>().len() != self.tags.len()
            || [
                &self.goal,
                &self.benefit,
                &self.confirmed,
                &self.stage,
                &self.place,
                &self.phase,
            ]
            .into_iter()
            .flatten()
            .any(|v| !excerpt(v))
            || self
                .progress
                .is_some_and(|p| self.goal.is_none() || p.total == 0 || p.step > p.total)
        {
            return None;
        }
        if self.link == Link::Correction
            && !reply_to
                .as_ref()
                .is_some_and(|r| !r.to_subject && r.event.is_some())
        {
            self.link = Link::Unknown
        }
        if self.privacy == Privacy::General
            && (self.source.is_none()
                || !matches!(
                    (self.link, reply_to),
                    (Link::Independent, None) | (Link::Correction, Some(_))
                ))
        {
            self.privacy = Privacy::Scoped;
        }
        Some(self)
    }
}

impl Subject {
    /// Build a projection once per replay. Withdrawal and scope changes are
    /// resolved against the current ledger, never against a cached annotation.
    pub(crate) fn meanings(&self) -> std::collections::BTreeMap<&str, &Meaning> {
        let withdrawn: BTreeSet<_> = self
            .events
            .values()
            .filter_map(|e| match &e.kind {
                EventKind::Withdraw { question } => Some(question.as_str()),
                _ => None,
            })
            .collect();
        self.trace
            .iter()
            .filter(|row| row.stage == Stage::Observed)
            .filter(|row| {
                !withdrawn.contains(row.event.as_str())
                    && !self.social.holds.contains_key(&row.event)
                    && !self.social.superseded.contains_key(&row.event)
            })
            .filter_map(|row| {
                Some((
                    row.event.as_str(),
                    row.meaning.as_ref().filter(|v| !v.privacy.private())?,
                ))
            })
            .collect()
    }

    /// Missing, private or retired interpretations cannot be inferred again
    /// from retained text. The original observation has its own read policy.
    pub(crate) fn meaning(&self, id: &str) -> Option<&Meaning> {
        if self.social.holds.contains_key(id)
            || self.social.superseded.contains_key(id)
            || self.withdrawn(id)
        {
            return None;
        }
        self.trace
            .iter()
            .rev()
            .find(|r| r.stage == Stage::Observed && r.event == id)?
            .meaning
            .as_ref()
            .filter(|v| !v.privacy.private())
    }
}
