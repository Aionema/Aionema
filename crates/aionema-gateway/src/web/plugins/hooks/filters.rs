//! An enabled filter can remove original positions only. The worker never
//! receives account IDs, ledger references, media handles or prior omissions.
use super::*;
use commands::{Candidate, FilterCount};
use std::collections::BTreeSet;

impl Chain<'_> {
    /// Each worker sees the remaining items renumbered from zero. Keep the
    /// mapping here so identical text is never used to address an item.
    pub(super) fn keep_positions(
        &self,
        revision: i64,
        kind: &str,
        candidates: &[Candidate],
    ) -> Result<Vec<usize>, HostError> {
        let mut kept: Vec<_> = (0..candidates.len()).collect();
        if candidates.is_empty() {
            return Ok(kept);
        }
        let mut failed = false;
        for (owner, component) in self.stage(kind) {
            if kept.is_empty() {
                break;
            }
            let view: Vec<_> = kept.iter().map(|&i| candidates[i].clone()).collect();
            self.check(revision)?;
            let response = self.run(
                revision,
                owner,
                &runner::Storage::new(),
                runner::Invocation {
                    services: None,
                    kind,
                    name: &component.name,
                    candidates: Some(&view),
                    text: "",
                    arguments: None,
                    roles: &[],
                    group_id: None,
                    event: None,
                },
            );
            self.check(revision)?;
            let Ok(response) = response else {
                // A failed filter never reintroduces candidates. The normal
                // conversation can continue with an empty list.
                failed = true;
                kept.clear();
                break;
            };
            for i in response.omit.into_iter().rev() {
                kept.remove(i);
            }
        }
        let count = FilterCount {
            total: candidates.len() as u8,
            kept: kept.len() as u8,
            failed,
        };
        let mut report = self.filters.get();
        if kind == "filter_recall" {
            report.recall = Some(count);
        } else {
            report.learning = Some(count);
        }
        self.filters.set(report);
        Ok(kept)
    }

    pub(super) fn filter_recall(
        &self,
        revision: i64,
        chat: &mut ChatView,
        consolidated: &mut Vec<Learned>,
    ) -> Result<(), HostError> {
        if self.stage("filter_recall").is_empty() {
            return Ok(());
        }
        let mut seen = BTreeSet::new();
        let mut keys = Vec::new();
        let mut candidates = Vec::new();
        for row in chat.learned.iter().chain(consolidated.iter()) {
            let key = (row.id.clone(), row.version);
            if seen.insert(key.clone()) {
                keys.push(key);
                candidates.push(Candidate::from(row));
            }
        }
        let kept = self.keep_positions(revision, "filter_recall", &candidates)?;
        let visible = |item: &Learned| {
            kept.iter()
                .any(|&i| keys[i].0 == item.id && keys[i].1 == item.version)
        };
        chat.learned.retain(visible);
        consolidated.retain(visible);
        Ok(())
    }

    pub(super) fn filter_learning(
        &self,
        revision: i64,
        input: &Context,
        plan: &mut DecisionPlan,
    ) -> Result<(), HostError> {
        if plan.learning.is_empty() || self.stage("filter_learning").is_empty() {
            return Ok(());
        }
        if !input.knowledge.is_empty()
            || input
                .chat
                .as_ref()
                .is_none_or(|chat| chat.recall_target.is_some())
        {
            plan.learning.clear();
            return Ok(());
        }
        self.check(revision)?;
        let db = Ledger::open_read_only(life_path(&self.app.data))?;
        // The text learning hook has no sticker/media capability. Preserve
        // only independently validated sticker observations, outside its
        // positional namespace. Never send the attachment or digest to it.
        let mut allowed = BTreeSet::new();
        let mut positions = Vec::new();
        let mut candidates = Vec::new();
        for (index, candidate) in db.snapshot()?.filterable_learning(self.id, &plan.learning) {
            if candidate.kind == LearnedKind::Sticker {
                allowed.insert(index);
            } else {
                positions.push(index);
                candidates.push(candidate);
            }
        }
        let kept = self.keep_positions(revision, "filter_learning", &candidates)?;
        allowed.extend(kept.into_iter().map(|j| positions[j]));
        plan.learning = allowed
            .into_iter()
            .map(|i| plan.learning[i].clone())
            .collect();
        Ok(())
    }
}
