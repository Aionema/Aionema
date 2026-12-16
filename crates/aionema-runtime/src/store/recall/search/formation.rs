//! Admission for planner-grounded catalog quotes. These remain inferences.
//! A confirmation counts only inside the same approved ledger prefix. It
//! never grants access, promotes confidence or creates a lifecycle receipt.
use super::*;
use crate::meaning::{Feedback, Link};

pub(super) fn sources(
    state: &Snapshot,
    docs: &network::Records,
    at: i64,
) -> BTreeMap<RecordRef, Vec<RecordRef>> {
    let settings = state.subject.library.settings();
    let category = settings.category(LearnedKind::Memory);
    if !category.learn || !category.use_catalog {
        return BTreeMap::new();
    }
    let meanings = state.subject.meanings();
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for doc in docs.values() {
        let row = &doc.record;
        let [source] = row.evidence.as_slice() else {
            continue;
        };
        if !matches!(
            doc.origin,
            Origin::Message | Origin::Catalog(LearnedKind::Memory)
        ) || !matches!(
            row.provenance,
            Provenance::Inference | Provenance::Observation
        ) || row.status != Status::Current
            || !row.parents.is_empty()
            || doc.imported.is_some()
            || source.direction != Direction::Incoming
            || source.span.is_some()
            || source.amendment.is_some()
            || source.media_sha256.is_some()
            || !row.known.contains(at)
            || row.valid.is_none_or(|period| !period.contains(at))
        {
            continue;
        }
        let Some(m) = meanings
            .get(source.event.as_str())
            .filter(|m| m.link == Link::Independent && m.feedback == Feedback::None)
        else {
            continue;
        };
        let Some(confirmed) = m.confirmed.as_deref().filter(|v| !v.is_empty()) else {
            continue;
        };
        let Some(event) = state.event(&source.event) else {
            continue;
        };
        // Check the two explicit spans against their source, never classify
        // new input by wording, mentions, similarity or display name.
        if matches!(
            &event.kind,
            EventKind::Message {
                reply_to: None,
                media: None,
                ..
            }
        ) && event.scope == row.partition.scope
            && row.claimant.as_ref() == Some(&event.speaker)
            && source.revision == u64::from(event.version)
            && event.text.contains(&row.body)
            && row.body.contains(confirmed)
        {
            groups.entry(confirmed).or_default().push(row);
        }
    }
    let mut sources = BTreeMap::new();
    for members in groups.values_mut().filter(|v| v.len() > 1) {
        members.sort_by_key(|r| r.sequence);
        for (i, &owner) in members.iter().enumerate() {
            if owner.provenance != Provenance::Inference || owner.kind != MemoryKind::Semantic {
                continue;
            }
            let mut actors = BTreeSet::from([&owner.claimant]);
            // One author can supply at most one independent confirmation.
            let evidence = members
                .iter()
                .skip(i + 1)
                .take(64)
                .filter(|v| v.sequence > owner.sequence && actors.insert(&v.claimant))
                .take(usize::from(
                    settings.preferences.learning_threshold.saturating_sub(1),
                ))
                .map(|v| v.key.clone())
                .collect::<Vec<_>>();
            if !evidence.is_empty() {
                sources.insert(owner.key.clone(), evidence);
            }
        }
    }
    sources
}
