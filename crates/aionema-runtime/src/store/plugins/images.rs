//! Plugin output is a reply attachment. It is never ingested as an incoming
//! picture, used as vision input, or added to the learned sticker catalog.
use super::*;
use crate::{MediaRef, Receipt};
use std::collections::{BTreeMap, BTreeSet};

/// Decoded with the same format, size, allocation and dimension checks as chat.
pub struct Image {
    media: MediaRef,
    data: Vec<u8>,
}

impl Image {
    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        Ok(Self {
            media: chat::inspect(&data)?,
            data,
        })
    }
    pub fn media(&self) -> &MediaRef {
        &self.media
    }
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub(super) fn attach(
        self,
        tx: &Transaction<'_>,
        state: &mut Snapshot,
        scope: &Scope,
        id: &str,
    ) -> Result<()> {
        chat::store_media(tx, state, scope, &self.media, &self.data)?;
        let queued = state.subject.outbox.get_mut(id).ok_or(StoreError::Stale)?;
        let row = state
            .subject
            .trace
            .last_mut()
            .filter(|r| {
                r.event == id
                    && matches!(
                        r.stage,
                        Stage::Decision {
                            choice: Choice::Reply(_),
                            ..
                        }
                    )
            })
            .ok_or(StoreError::Stale)?;
        queued.action.media = Some(self.media.clone());
        row.plugin_image = Some(self.media);
        Ok(())
    }
}

impl Subject {
    pub(in crate::store) fn output_images(&self) -> impl Iterator<Item = (&Scope, &MediaRef)> {
        self.trace
            .iter()
            .filter_map(|row| Some((&self.event(&row.event)?.scope, row.plugin_image.as_ref()?)))
    }
}

/// Keep pending or handed-off bytes for a receipt, including reconciliation.
/// Cancellation and recall remove the attachment without dropping a separate
/// inbound copy or an identical result belonging to another command.
pub(super) fn retire(tx: &Transaction<'_>, state: &mut Snapshot) -> Result<()> {
    let s = &state.subject;
    if !s.trace.iter().any(|r| r.plugin_image.is_some()) {
        return Ok(());
    }
    let mut attempted = BTreeSet::new();
    for row in &s.trace {
        match row.stage {
            Stage::Dispatching | Stage::Receipt(Receipt::Unknown | Receipt::Delivered(_)) => {
                attempted.insert(row.event.as_str());
            }
            Stage::SendDenied
            | Stage::EvidenceChanged
            | Stage::Cancelled
            | Stage::Receipt(Receipt::Rejected(_)) => {
                attempted.remove(row.event.as_str());
            }
            _ => {}
        }
    }
    let revoked: BTreeSet<_> = s
        .events
        .values()
        .filter_map(|e| match &e.kind {
            EventKind::Withdraw { question } => Some(question.as_str()),
            _ => None,
        })
        .chain(
            s.social
                .holds
                .keys()
                .chain(s.social.superseded.keys())
                .map(String::as_str),
        )
        .collect();
    let mut retired = Vec::new();
    let mut scopes = BTreeMap::new();
    for (i, row) in s
        .trace
        .iter()
        .enumerate()
        .filter(|(_, r)| r.plugin_image.is_some())
    {
        if s.outbox.contains_key(&row.event) {
            continue;
        }
        if attempted.contains(row.event.as_str())
            && !row.outdated_picture
            && !row.evidence.iter().any(|id| revoked.contains(id.as_str()))
        {
            continue;
        }
        let scope = &s.event(&row.event).ok_or(StoreError::Stale)?.scope;
        scopes.insert(serde_json::to_string(scope)?, scope.clone());
        retired.push(i);
    }
    if retired.is_empty() {
        return Ok(());
    }
    for index in retired {
        state.subject.trace[index].plugin_image = None;
    }
    for (encoded, scope) in scopes {
        governance::purge_unreferenced_media(tx, state, &scope, &encoded)?;
    }
    if let Some(budget) = &mut state.attention {
        budget.remeasure(&state.subject, tx)?;
    }
    Ok(())
}
