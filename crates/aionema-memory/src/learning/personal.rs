//! Explicit requests for a participant's own statements, restricted to one room.
use super::{
    Basis, Kind, Learned,
    claims::{Claim, Predicate, claims},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecallTarget {
    SelfSpeaker,
    Named { speaker: String, display: String },
    Ambiguous,
    Unknown,
}

impl RecallTarget {
    pub fn speaker<'a>(&'a self, author: &'a str) -> Option<&'a str> {
        match self {
            Self::SelfSpeaker => Some(author),
            Self::Named { speaker, .. } => Some(speaker),
            Self::Ambiguous | Self::Unknown => None,
        }
    }
}

/// A selector already resolved by the host. No free-text request is accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalQuery {
    pub kind: Kind,
    pub predicate: Option<Predicate>,
    pub positive: Option<bool>,
}

impl PersonalQuery {
    pub fn matches(&self, item: &Learned, speaker: &str) -> bool {
        item.speaker == speaker
            && item.kind == self.kind
            && (self.kind != Kind::Person
                || claims([item])
                    .iter()
                    .any(|claim| self.accepts(claim, speaker)))
    }

    /// Test a single field of a versioned profile. A matching parent version
    /// does not authorize unrelated clauses that happen to share its ID.
    pub fn accepts(&self, claim: &Claim, speaker: &str) -> bool {
        claim.subject.as_deref() == Some(speaker)
            && matches!(
                claim.basis,
                Basis::SelfReport | Basis::Observation | Basis::ResearchEdit | Basis::Continued
            )
            && claim.is_current()
            && !claim.disputed()
            && self.predicate.is_none_or(|kind| kind == claim.predicate)
            && self.positive.is_none_or(|value| value == claim.positive)
    }

    /// Rebuild older mixed profiles before applying the six-entry prompt budget.
    pub(super) fn people(&self, visible: Vec<&Learned>, speaker: &str) -> Vec<Learned> {
        let sources: HashMap<_, _> = visible
            .iter()
            .map(|&item| ((item.id.as_str(), item.version), item))
            .collect();
        claims(visible)
            .iter()
            .rev()
            .filter(|claim| self.accepts(claim, speaker))
            .filter_map(|claim| {
                let item = sources.get(&(claim.source.id.as_str(), claim.source.version))?;
                claim.quotation(item)
            })
            .take(6)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_and_unknown_targets_cannot_select_an_account() {
        for target in [RecallTarget::Ambiguous, RecallTarget::Unknown] {
            assert_eq!(target.speaker("a"), None);
        }
        let named = RecallTarget::Named {
            speaker: "a".into(),
            display: "Sam".into(),
        };
        let same_name = RecallTarget::Named {
            speaker: "b".into(),
            display: "Sam".into(),
        };
        assert_eq!(named.speaker("b"), Some("a"));
        assert_eq!(same_name.speaker("a"), Some("b"));
        assert_eq!(RecallTarget::SelfSpeaker.speaker("b"), Some("b"));
    }
}
