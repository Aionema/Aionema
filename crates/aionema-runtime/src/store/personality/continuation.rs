//! Portable references to eligible observations. These descriptors convey no
//! provider access, active consent, runnable work, embeddings or model state.
use super::{Event, EventKind, Result, Scope, Stage, StoreError, Subject, ordinary_message};
use aionema_life::Grant;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pending {
    #[serde(deserialize_with = "ExactScope::deserialize")]
    scope: Scope,
    binding_sha256: String,
    events: Vec<String>,
    checksum: String,
}

#[derive(Deserialize)]
#[serde(remote = "Scope", deny_unknown_fields)]
struct ExactScope {
    platform: String,
    account: String,
    audience: aionema_life::Audience,
    conversation: String,
    topic: Option<String>,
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
            && ordinary_message(event)
            && matches!(&event.kind, EventKind::Message {deadline, display, media, ..}
                if row.at < *deadline && !display.trim().is_empty()
                    && (!event.text.trim().is_empty() || media.is_some()))
            && !withdrawn.contains(row.event.as_str())
            && !subject.social.holds.contains_key(&row.event)
            && !subject.social.superseded.contains_key(&row.event)
            && !aionema_memory::knowledge::confidential(&event.text)
        {
            index.insert(row.event.as_str(), (position, row.at, event));
        }
    }
    index
}

impl Pending {
    // The digest binds the reviewed inputs, not merely their count or event IDs.
    // The archive checksum is an integrity check, never proof of live permission.
    fn digest(&self, subject: &Subject, index: &Index<'_>) -> Option<String> {
        if !self.scope.is_complete()
            || subject.grant(&self.scope).is_none()
            || self.events.is_empty()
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
        sha.update(b"aionema-personality-continuation-v1\0");
        serde_json::to_writer(
            &mut sha,
            &(subject.birth().life_id, &self.scope, &self.binding_sha256),
        )
        .ok()?;
        let mut previous = None;
        for id in &self.events {
            let &(position, at, event) = index.get(id.as_str())?;
            if event.scope != self.scope || previous.is_some_and(|(p, t)| p >= position || t > at) {
                return None;
            }
            previous = Some((position, at));
            let reply_to_self = matches!(&event.kind, EventKind::Message {reply_to:Some(link),..} if link.to_subject);
            serde_json::to_writer(&mut sha, &(id, at, &event.text, reply_to_self)).ok()?;
        }
        Some(format!("{:x}", sha.finalize()))
    }

    fn valid(&self, subject: &Subject, index: &Index<'_>) -> bool {
        self.digest(subject, index).as_ref() == Some(&self.checksum)
    }
}

/// Run on the sanitized head before stripping local settings and generation tags.
pub(crate) fn capture(subject: &mut Subject, allowed: &[Grant]) {
    if subject.continuations.is_empty() && subject.personalities.is_empty() {
        return;
    }
    prune(subject);
    let mut pending = std::mem::take(&mut subject.continuations);
    pending.retain(|p| {
        allowed.iter().any(|g| g.scope == p.scope)
            && subject.personality_control(&p.scope).is_none()
    });
    let index = eligible(subject);
    for row in &subject.personalities {
        let Some(binding) = &row.binding_sha256 else {
            continue;
        };
        if row.version <= 0
            || !subject.grant(&row.scope).is_some_and(|g| g.can_send)
            || !allowed.iter().any(|g| g.scope == row.scope && g.can_send)
        {
            continue;
        }
        let events = subject
            .personality_rows(&row.scope, None)
            .into_iter()
            .filter(|(event, _)| index.contains_key(event.id.as_str()))
            .map(|(event, _)| event.id.clone())
            .collect();
        let mut item = Pending {
            scope: row.scope.clone(),
            binding_sha256: binding.clone(),
            events,
            checksum: String::new(),
        };
        if let Some(checksum) = item.digest(subject, &index) {
            item.checksum = checksum;
            pending.push(item);
        }
    }
    subject.continuations = pending;
}

/// Restored rooms retain read scope. Sending grants and generations are deliberately absent.
pub(crate) fn validate(subject: &Subject) -> Result<()> {
    if subject.continuations.is_empty() {
        return Ok(());
    }
    let index = eligible(subject);
    let mut seen = BTreeSet::new();
    for item in &subject.continuations {
        if !seen.insert(crate::social::room_key(&item.scope)) || !item.valid(subject, &index) {
            return Err(StoreError::Format);
        }
    }
    Ok(())
}

/// Governance may reduce a pending selection, but may never add later messages.
pub(crate) fn prune(subject: &mut Subject) {
    if subject.continuations.is_empty() {
        return;
    }
    let mut pending = std::mem::take(&mut subject.continuations);
    let index = eligible(subject);
    pending.retain_mut(|item| {
        let old_len = item.events.len();
        item.events.retain(|id| index.contains_key(id.as_str()));
        let Some(checksum) = item.digest(subject, &index) else {
            return false;
        };
        if item.events.len() == old_len {
            return item.checksum == checksum;
        }
        item.checksum = checksum;
        true
    });
    subject.continuations = pending;
}

pub(crate) fn preview(subject: &Subject, scope: &Scope) -> Option<Preview> {
    let item = subject.continuations.iter().find(|p| p.scope == *scope)?;
    item.valid(subject, &eligible(subject)).then(|| Preview {
        observations: item.events.len(),
        binding_sha256: item.binding_sha256.clone(),
        checksum: item.checksum.clone(),
    })
}

/// The caller checks operator, current grants, binding and the preview digest
/// inside the same transaction. Only the approved observation rows are retagged.
pub(crate) fn consume(
    subject: &mut Subject,
    scope: &Scope,
    resume: bool,
    new_version: i64,
) -> Result<()> {
    if resume {
        let item = subject
            .continuations
            .iter()
            .find(|p| p.scope == *scope)
            .ok_or(StoreError::Stale)?;
        let index = eligible(subject);
        if new_version <= 0 || !item.valid(subject, &index) {
            return Err(StoreError::Stale);
        }
        let positions: Vec<_> = item.events.iter().map(|id| index[id.as_str()].0).collect();
        for position in positions {
            subject.trace[position].personality_version = Some(new_version);
        }
    }
    subject.continuations.retain(|item| item.scope != *scope);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EVENT_VERSION, Gate, store::Timestamp};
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
        }
        subject.grants = Some(vec![grant.clone()]);
        let mut pending = Pending {
            scope: scope.clone(),
            binding_sha256: "b".repeat(64),
            events: vec!["early".into(), "late".into()],
            checksum: String::new(),
        };
        pending.checksum = pending.digest(&subject, &eligible(&subject)).unwrap();
        subject.continuations.push(pending.clone());
        capture(&mut subject, &[grant]);
        validate(&subject).unwrap();
        let mut invalid = subject.clone();
        invalid.events.get_mut("early").unwrap().text = "different".into();
        assert!(validate(&invalid).is_err());
        let mut invalid = subject.clone();
        invalid.continuations[0].events.reverse();
        assert!(
            invalid.continuations[0]
                .digest(&invalid, &eligible(&invalid))
                .is_none()
        );
        subject.social.holds.insert("early".into(), "extra".into());
        prune(&mut subject);
        let reduced = preview(&subject, &scope).unwrap();
        assert_eq!(reduced.observations, 1);
        assert_ne!(reduced.checksum, pending.checksum);
        consume(&mut subject, &scope, true, 3).unwrap();
        assert!(subject.continuations.is_empty());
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
