//! Attributed knowledge separates an observed utterance from the claim it contains.
use crate::SourceKind;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Observation,
    SelfReport,
    Claim,
    Inference,
    Hypothesis,
    Fiction,
}

impl From<SourceKind> for Kind {
    fn from(source: SourceKind) -> Self {
        match source {
            SourceKind::Observation => Self::Observation,
            SourceKind::SelfReport => Self::SelfReport,
            SourceKind::ThirdPartyClaim => Self::Claim,
            SourceKind::ResearchEdit => Self::Inference,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Answer,
    Explain,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Proposition {
    pub topic: String,
    pub content: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub topic: String,
    pub content: String,
    pub quote: String,
}

impl Proposition {
    /// Native statements have an authenticated field boundary. No field is
    /// ever extracted from a natural-language message without a proposal.
    pub fn from_parts(topic: &str, content: &str) -> Option<Self> {
        let valid = |v: &str, n| {
            !v.is_empty()
                && v.trim() == v
                && v.chars().count() <= n
                && !v.chars().any(char::is_control)
        };
        (valid(topic, 64) && valid(content, 192)).then(|| Self {
            topic: topic.to_owned(),
            content: content.to_owned(),
        })
    }

    pub fn grounded_in(&self, text: &str) -> bool {
        Self::from_parts(&self.topic, &self.content).is_some()
            && text.contains(&self.topic)
            && text.contains(&self.content)
            && self.content != text.trim()
            && self.topic != text.trim()
            && self.content != self.topic
    }

    pub fn from_candidate(c: Candidate, text: &str) -> Option<Self> {
        let p = Self::from_parts(&c.topic, &c.content)?;
        (p.grounded_in(text)
            && c.quote.chars().count() <= 512
            && text.contains(&c.quote)
            && c.quote.contains(&p.topic)
            && c.quote.contains(&p.content))
        .then_some(p)
    }

    /// Score already eligible candidates for a planner-requested read only.
    pub fn affinity(&self, query: &str) -> usize {
        fn grams(text: &str) -> std::collections::BTreeSet<(char, char)> {
            let text = text.to_lowercase();
            text.chars().zip(text.chars().skip(1)).collect()
        }
        let query = grams(query);
        2 * grams(&self.topic).intersection(&query).count()
            + grams(&self.content).intersection(&query).count()
    }
}
