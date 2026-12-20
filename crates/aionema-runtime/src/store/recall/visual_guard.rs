//! Direction-sensitive guard for the generic text pipeline. A model response
//! can quote a visual observation even if no attachment arrived on that turn.
//! Sharing an event ID does not turn the sender's question into that reply.
use super::*;
use crate::{Choice, EventKind, Stage};
use std::collections::{HashSet, VecDeque};

pub struct VisualDependencies<'a> {
    state: &'a Snapshot,
    incoming: HashSet<&'a str>,
    replies: HashSet<&'a str>,
}

impl<'a> VisualDependencies<'a> {
    /// Walk committed observations in receipt order. Reply dependencies are
    /// authoritative even when they came from a recall tool outside the chat
    /// window. No inference is made from a display name or textual similarity.
    pub fn new(state: &'a Snapshot) -> Self {
        let mut guard = Self {
            state,
            incoming: HashSet::new(),
            replies: HashSet::new(),
        };
        for row in state.trace() {
            let id = row.event.as_str();
            match &row.stage {
                Stage::Observed | Stage::Imported => {
                    let Some(event) = state.event(id) else {
                        continue;
                    };
                    let sensitive = match &event.kind {
                        EventKind::Message {
                            media, reply_to, ..
                        } => {
                            media.is_some()
                                || reply_to.as_ref().is_some_and(|link| {
                                    link.event.as_deref().is_some_and(|target| {
                                        if link.to_subject {
                                            guard.visual_reply(target)
                                        } else {
                                            guard.visual_input(target)
                                        }
                                    })
                                })
                        }
                        EventKind::Inherited { category, parents }
                        | EventKind::Continued { category, parents } => {
                            category.starts_with("image-")
                                || matches!(category.as_str(), "legacy-image" | "legacy-emoji")
                                || parents.iter().any(|parent| guard.visual_input(parent))
                        }
                        EventKind::Initiative { anchor, .. } => {
                            guard.visual_input(anchor) || guard.visual_reply(anchor)
                        }
                        _ => false,
                    };
                    if sensitive {
                        guard.incoming.insert(id);
                    }
                }
                Stage::Decision { choice, .. } => {
                    if guard.visual_input(id)
                        || !row.picture_evidence.is_empty()
                        || row.plugin_image.is_some()
                        || matches!(choice, Choice::Sticker { .. })
                        || row
                            .reply_evidence
                            .iter()
                            .any(|source| guard.visual_reply(source))
                    {
                        guard.replies.insert(id);
                    }
                }
                _ => {}
            }
        }
        guard
    }

    pub fn visual_input(&self, id: &str) -> bool {
        self.incoming.contains(id)
    }

    pub fn visual_reply(&self, id: &str) -> bool {
        self.replies.contains(id)
    }

    /// This is a restriction only. Host grants, review, version and audience
    /// checks are still required for every item and its complete parent set.
    pub fn allows_evidence(&self, source: &EvidenceRef) -> bool {
        source.media_sha256.is_none()
            && self.state.event(&source.event).is_some()
            && match source.direction {
                Direction::Media => false,
                Direction::Delivery | Direction::Decision => !self.visual_reply(&source.event),
                Direction::Reflection => {
                    !self.visual_reply(&source.event) && !self.visual_input(&source.event)
                }
                Direction::Incoming | Direction::Import | Direction::Revision => {
                    !self.visual_input(&source.event)
                }
            }
    }

    pub fn allows(&self, record: &MemoryRecord) -> bool {
        record.partition.life_id == self.state.birth().life_id
            && record.provenance != Provenance::VisualDescription
            && !record.evidence.is_empty()
            && record.evidence.iter().all(|source| {
                self.allows_evidence(source)
                    && self
                        .state
                        .event(&source.event)
                        .is_some_and(|e| e.scope == record.partition.scope)
            })
    }

    /// Also discard old aggregate records whose material was written by a
    /// previous release without the direction check. Parent links are enough
    /// to invalidate dependent records, even with no copied source body.
    pub(super) fn restrict(&self, docs: &mut BTreeMap<RecordRef, Document>) {
        let mut blocked = VecDeque::new();
        let mut children = BTreeMap::<RecordRef, Vec<RecordRef>>::new();
        for (key, doc) in &*docs {
            if !self.allows(&doc.record) {
                blocked.push_back(key.clone());
            }
            for parent in doc
                .record
                .parents
                .iter()
                .chain(
                    doc.record
                        .evidence
                        .iter()
                        .filter_map(|s| s.amendment.as_ref()),
                )
                .filter(|r| *r != key)
            {
                if docs.contains_key(parent) {
                    children
                        .entry(parent.clone())
                        .or_default()
                        .push(key.clone());
                } else {
                    blocked.push_back(key.clone());
                }
            }
        }
        while let Some(key) = blocked.pop_front() {
            if docs.remove(&key).is_some() {
                blocked.extend(children.remove(&key).into_iter().flatten());
            }
        }
    }
}
