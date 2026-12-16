//! Content-only catalog projections for explicitly authorized native filters.
//! The caller keeps the real items and evidence. A filter may only omit indices.

use super::*;
use crate::{Hint, Learned, LearnedKind, LearningBasis};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub kind: LearnedKind,
    pub basis: LearningBasis,
    pub label: String,
    pub detail: String,
}

impl From<&Learned> for Candidate {
    fn from(item: &Learned) -> Self {
        Self {
            kind: item.kind,
            basis: item.basis,
            label: item.label.clone(),
            detail: item.detail.clone(),
        }
    }
}

impl Candidate {
    pub fn valid(&self, learning: bool) -> bool {
        (!learning || (self.kind != LearnedKind::Sticker && self.basis == LearningBasis::Inference))
            && !self.label.trim().is_empty()
            && self.label.chars().count() <= 128
            && !self.detail.trim().is_empty()
            && self.detail.chars().count() <= 512
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterCount {
    pub total: u8,
    pub kept: u8,
    pub failed: bool,
}

impl FilterCount {
    fn valid(self, limit: u8) -> bool {
        (1..=limit).contains(&self.total)
            && self.kept <= self.total
            && (!self.failed || self.kept == 0)
    }
}

/// Counts describe the view given to the planner and the proposals left for
/// validation. The latter is not a count of committed catalog writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall: Option<FilterCount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learning: Option<FilterCount>,
}

impl FilterReport {
    pub(in crate::store) fn valid(self) -> bool {
        self != Self::default()
            && self.recall.is_none_or(|x| x.valid(9))
            && self.learning.is_none_or(|x| x.valid(4))
    }
}

impl Snapshot {
    /// Apply both the observation-time and current learning settings before
    /// exposing any model suggestion. Return original indices to the host only.
    pub fn filterable_learning(&self, id: &str, hints: &[Hint]) -> Vec<(usize, Candidate)> {
        let Some(event) = self
            .event(id)
            .filter(|e| self.allows_chat_hooks(id) && self.subject.hint_permitted(e))
        else {
            return vec![];
        };
        let Some(row) = self
            .trace()
            .iter()
            .rev()
            .find(|r| r.event == id && r.stage == Stage::Observed)
        else {
            return vec![];
        };
        let Some(obs) = Subject::hint_observation(event, row.at) else {
            return vec![];
        };
        let reference = self.subject.hint_reference(event);
        hints
            .iter()
            .take(4)
            .enumerate()
            .filter_map(|(i, h)| {
                if row.disabled_learning.contains(&h.kind) {
                    return None;
                }
                let (label, detail) = self
                    .subject
                    .library
                    .proposal_fields_with_reference(&obs, h, reference)?;
                Some((
                    i,
                    Candidate {
                        kind: h.kind,
                        basis: LearningBasis::Inference,
                        label: label.to_owned(),
                        detail: detail.to_owned(),
                    },
                ))
            })
            .collect()
    }

    pub(in crate::store) fn attach_filters(&mut self, id: &str, model: &impl Model) {
        self.pin_learning_sources(id, model);
        let report = model.filter_report();
        if model.hook_generation().is_none() || !report.valid() {
            return;
        }
        if let Some(row) = self
            .subject
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.event == id && matches!(r.stage, Stage::Decision { .. }))
        {
            row.filters = Some(report);
        }
    }
}
