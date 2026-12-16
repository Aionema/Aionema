//! Shortlist visible exchanges for the ordinary planner. A suggestion never
//! changes the quote graph or supplies an implicit reply address.
use super::*;

const MAX_CANDIDATES: usize = 3;

impl Transcript<'_> {
    /// Offer recent visible threads in ledger order without changing the
    /// history window. Only the planner can link a new message to a thread.
    pub(crate) fn topic_choices(&self) -> Option<(Vec<DialogueLine>, TopicView)> {
        let history = self.window(None, self.history_limit).0;
        let mut roots = BTreeSet::new();
        let candidates: Vec<_> = history
            .iter()
            .rev()
            .filter(|line| !line.quote_unavailable && line.initiative.is_none())
            .filter_map(|line| {
                let index = self.find(&line.event, line.from_subject)?;
                let mut root = self.lines[index].root;
                while let Some(parent) = self.lines[root].inferred_parent {
                    if parent >= root || !self.lines[parent].usable {
                        return None;
                    }
                    root = self.lines[parent].root;
                }
                roots.insert(root).then(|| TopicCandidate {
                    anchor: LineRef {
                        event: line.event.clone(),
                        from_subject: line.from_subject,
                    },
                    basis: TopicBasis::Recent,
                })
            })
            .take(MAX_CANDIDATES)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        Some((
            history,
            TopicView {
                resolution: TopicResolution::Ambiguous,
                candidates,
            },
        ))
    }

    pub(crate) fn has_topic(&self, id: &str) -> bool {
        self.find(id, false)
            .is_some_and(|i| self.lines[i].topic.is_some())
    }

    /// A deferred turn may use the exchange the planner actually picked.
    /// It must not choose again from an unresolved set on a timer.
    pub(crate) fn selected_follow_up(&self, id: &str) -> Option<(Vec<DialogueLine>, bool)> {
        let index = self.find(id, false)?;
        self.lines[index].inferred_parent?;
        Some(self.topic_window(&[index]))
    }

    fn topic_window(&self, indices: &[usize]) -> (Vec<DialogueLine>, bool) {
        // Split the budget before following ancestry. Side branches of a
        // shared quote are not evidence that the author meant that branch.
        let mut selected = BTreeSet::new();
        let mut truncated = false;
        let budget = self.history_limit / indices.len();
        for &anchor in indices {
            let limit = selected.len() + budget;
            let mut cursor = Some(anchor);
            while let Some(i) = cursor {
                let row = &self.lines[i];
                if selected.len() == limit {
                    truncated = true;
                    break;
                }
                if !row.usable || !selected.insert(i) {
                    break;
                }
                if row.answer.is_none() && selected.len() < limit {
                    if let Some(reply) = self.find(&row.event.id, true) {
                        selected.insert(reply);
                    }
                }
                cursor = row.parent.or(row.inferred_parent);
            }
        }
        let history = selected
            .iter()
            .map(|&i| self.line(i, Some(&selected)))
            .collect();
        (history, truncated)
    }
}
