//! Portable references to eligible observations. These descriptors convey no
//! provider access, active consent, runnable work, embeddings or model state.
use super::{Event, EventKind, Result, Stage, StoreError, Subject, ordinary_message};
use aionema_life::Grant;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pending {
    binding_sha256: String,
    events: Vec<String>,
    checksum: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Preview {
    pub observations: usize,
    pub binding_sha256: String,
    pub checksum: String,
}

// Position in the authoritative trace resolves ties between millisecond stamps.
pub(in crate::store) type Index<'a> = BTreeMap<&'a str, (usize, i64, &'a Event)>;

pub(in crate::store) fn eligible(subject: &Subject) -> Index<'_> {
    let withdrawn: BTreeSet<_> = subject
        .events
        .values()
        .filter_map(|event| match &event.kind {
            EventKind::Withdraw { question } => Some(question.as_str()),
            _ => None,
        })
        .collect();
    let mut index = Index::new();
    for (position, row) in subject.trace.iter().enumerate() {
        if row.stage != Stage::Observed || row.evidence.first() != Some(&row.event) {
            continue;
        }
        let Some(event) = subject.event(&row.event) else {
            continue;
        };
        // A refusal immediately after observation means no authority at
        // admission. A later model or delivery failure does not erase consent.
        let refused = subject.trace.get(position + 1).is_some_and(|next| {
            next.event == row.event
                && matches!(next.stage, Stage::SendDenied | Stage::DecisionUnavailable)
        });
        if !refused
            && event.id == row.event
            && !event.id.trim().is_empty()
            && !event.speaker.trim().is_empty()
            && row.at >= subject.birth().at
            && event.version == crate::EVENT_VERSION
            && row.reviewed
            && ordinary_message(event)
            && matches!(&event.kind, EventKind::Message {deadline, display, media, ..}
                if row.at < *deadline && !display.trim().is_empty()
                    && (!event.text.trim().is_empty() || media.is_some() || matches!(event.kind, EventKind::Message{interaction:Some(_),..})))
            && !withdrawn.contains(row.event.as_str())
            && !subject.social.holds.contains_key(&row.event)
            && !subject.social.superseded.contains_key(&row.event)
        {
            index.insert(row.event.as_str(), (position, row.at, event));
        }
    }
    index
}

impl Pending {
    pub(in crate::store) fn inputs<'a>(
        &'a self,
        subject: &'a Subject,
    ) -> (Vec<(&'a Event, i64)>, Option<&'a str>) {
        let index = eligible(subject);
        if !self.valid(subject, &index) {
            return (Vec::new(), None);
        }
        let rows = self
            .events
            .iter()
            .map(|id| {
                let (_, at, e) = index[id.as_str()];
                (e, at)
            })
            .collect();
        (rows, Some(&self.binding_sha256))
    }

    // The digest binds the reviewed inputs, not merely their count or event IDs.
    // The archive checksum is an integrity check, never proof of live permission.
    fn digest(&self, subject: &Subject, index: &Index<'_>) -> Option<String> {
        if self.events.is_empty()
            || self.events.len() > index.len()
            || self.binding_sha256.len() != 64
            || !self
                .binding_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let mut sha = Sha256::new();
        sha.update(b"aionema-personality-continuation-v2\0");
        serde_json::to_writer(&mut sha, &(subject.birth().life_id, &self.binding_sha256)).ok()?;
        let mut previous = None;
        for id in &self.events {
            let &(position, at, event) = index.get(id.as_str())?;
            if !event.scope.is_complete()
                || subject.grant(&event.scope).is_none()
                || previous.is_some_and(|(p, t)| p >= position || t > at)
            {
                return None;
            }
            previous = Some((position, at));
            let reply_to_self = matches!(&event.kind, EventKind::Message {reply_to:Some(link),..} if link.to_subject);
            serde_json::to_writer(
                &mut sha,
                &(&event.scope, id, at, &event.text, reply_to_self),
            )
            .ok()?;
        }
        Some(format!("{:x}", sha.finalize()))
    }

    fn valid(&self, subject: &Subject, index: &Index<'_>) -> bool {
        self.digest(subject, index).as_ref() == Some(&self.checksum)
    }
}

/// Preserve one ordered, inert replay selection across all authorized rooms.
pub(crate) fn capture(subject: &mut Subject, allowed: &[Grant]) {
    prune(subject);
    let Some(control) = subject.personality.as_ref() else {
        return;
    };
    let Some(binding) = control.binding_sha256.as_ref() else {
        subject.continuation = None;
        return;
    };
    let index = eligible(subject);
    let events = subject
        .life_rows(None)
        .into_iter()
        .filter(|(event, _)| {
            allowed.iter().any(|g| g.scope == event.scope) && index.contains_key(event.id.as_str())
        })
        .map(|(event, _)| event.id.clone())
        .collect();
    let mut pending = Pending {
        binding_sha256: binding.clone(),
        events,
        checksum: String::new(),
    };
    subject.continuation = pending.digest(subject, &index).map(|checksum| {
        pending.checksum = checksum;
        pending
    });
}

pub(crate) fn rooms(subject: &Subject) -> usize {
    let Some(item) = &subject.continuation else {
        return 0;
    };
    item.events
        .iter()
        .filter_map(|id| subject.event(id))
        .map(|event| &event.scope)
        .collect::<std::collections::HashSet<_>>()
        .len()
}

pub(crate) fn validate(subject: &Subject) -> Result<()> {
    if subject
        .continuation
        .as_ref()
        .is_some_and(|p| !p.valid(subject, &eligible(subject)))
    {
        return Err(StoreError::Format);
    }
    Ok(())
}

/// Governance may shrink this prefix and can never include later observations.
pub(crate) fn prune(subject: &mut Subject) {
    let Some(mut pending) = subject.continuation.take() else {
        return;
    };
    let index = eligible(subject);
    let old_len = pending.events.len();
    pending.events.retain(|id| index.contains_key(id.as_str()));
    if let Some(checksum) = pending.digest(subject, &index) {
        if old_len != pending.events.len() || checksum == pending.checksum {
            pending.checksum = checksum;
            subject.continuation = Some(pending);
        }
    }
}

pub(crate) fn preview(subject: &Subject) -> Option<Preview> {
    let item = subject.continuation.as_ref()?;
    item.valid(subject, &eligible(subject)).then(|| Preview {
        observations: item.events.len(),
        binding_sha256: item.binding_sha256.clone(),
        checksum: item.checksum.clone(),
    })
}

pub(crate) fn consume(subject: &mut Subject, resume: bool, new_version: i64) -> Result<()> {
    if resume {
        let item = subject.continuation.as_ref().ok_or(StoreError::Stale)?;
        let index = eligible(subject);
        if new_version <= 0 || !item.valid(subject, &index) {
            return Err(StoreError::Stale);
        }
        let positions: Vec<_> = item.events.iter().map(|id| index[id.as_str()].0).collect();
        for position in positions {
            subject.trace[position].personality_version = Some(new_version);
        }
    }
    subject.continuation = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EVENT_VERSION, Gate, store::Timestamp};
    use aionema_life::Scope;
    use aionema_life::{Audience, BirthProfile};

    #[test]
    fn a_dormant_selection_binds_content_and_order_and_can_only_shrink() {
        let scope = Scope {
            platform: "bridge".into(),
            account: "fixture".into(),
            conversation: "one".into(),
            audience: Audience::Group,
            topic: None,
        };
        let grant = Grant {
            scope: scope.clone(),
            can_send: false,
        };
        let mut subject = Subject::born(
            BirthProfile {
                name: "Synthetic".into(),
                source: "test".into(),
                grants: vec![Grant {
                    can_send: true,
                    ..grant.clone()
                }],
            },
            &Timestamp(0),
            Gate::Relevant,
        )
        .unwrap();
        subject.model_binding = Some(crate::store::binding::ModelBinding {
            version: 1,
            target: Some(crate::store::fixture::pin()),
        });
        for (id, text) in [
            ("early", "Moonrise"),
            ("late", "Sunrise"),
            ("extra", "Another note"),
        ] {
            subject
                .observe(
                    Event {
                        id: id.into(),
                        version: EVENT_VERSION,
                        scope: scope.clone(),
                        speaker: "author".into(),
                        platform_time: None,
                        text: text.into(),
                        kind: EventKind::Message {
                            interaction: None,
                            reply_to: None,
                            display: "Mira".into(),
                            addressed: false,
                            deadline: 50,
                            media: None,
                        },
                    },
                    &Timestamp(1),
                )
                .unwrap();
            let plan = crate::store::fixture::plan(crate::Choice::Silence);
            subject
                .decide(
                    id,
                    &Timestamp(1),
                    &mut crate::store::fixture::Planner(plan, None),
                )
                .unwrap();
        }
        subject.grants = Some(vec![grant.clone()]);
        let mut pending = Pending {
            binding_sha256: "b".repeat(64),
            events: vec!["early".into(), "late".into()],
            checksum: String::new(),
        };
        pending.checksum = pending.digest(&subject, &eligible(&subject)).unwrap();
        subject.continuation = Some(pending.clone());
        capture(&mut subject, &[grant]);
        validate(&subject).unwrap();
        let mut invalid = subject.clone();
        invalid.events.get_mut("early").unwrap().text = "different".into();
        assert!(validate(&invalid).is_err());
        let mut invalid = subject.clone();
        invalid.continuation.as_mut().unwrap().events.reverse();
        assert!(
            invalid
                .continuation
                .as_ref()
                .unwrap()
                .digest(&invalid, &eligible(&invalid))
                .is_none()
        );
        subject.social.holds.insert("early".into(), "extra".into());
        prune(&mut subject);
        let reduced = preview(&subject).unwrap();
        assert_eq!(reduced.observations, 1);
        assert_ne!(reduced.checksum, pending.checksum);
        consume(&mut subject, true, 3).unwrap();
        assert!(subject.continuation.is_none());
        assert_eq!(
            subject
                .trace
                .iter()
                .filter(|row| row.personality_version == Some(3))
                .map(|row| row.event.as_str())
                .collect::<Vec<_>>(),
            ["late"]
        );
        assert!(!subject.grant(&scope).unwrap().can_send);
    }
}
