//! Translate only host-bound, scoped ledger references at the platform edge.
use super::*;
use aionema_runtime::{LineRef, Stage, store::Snapshot};

pub(super) struct Unavailable;
impl Sender for Unavailable {
    fn send(&mut self, _: &Action) -> Receipt {
        Receipt::Rejected("reply target unavailable".into())
    }
}

pub(super) fn resolve(state: &Snapshot, action: &Action, target: &LineRef) -> Option<String> {
    let scope = &action.scope;
    if state.queued_action(&action.question) != Some(action) || !state.can_quote(scope, target) {
        return None;
    }
    let source = state.event(&target.event).filter(|e| e.scope == *scope)?;
    let value =
        if target.from_subject {
            let prefix = stamp(scope, "");
            let mut receipts = state.trace().iter().filter_map(|row| match &row.stage {
                Stage::Receipt(Receipt::Delivered(receipt)) if row.event == target.event => {
                    Some(receipt)
                }
                _ => None,
            });
            let receipt = receipts.next()?;
            if receipts.next().is_some() || state.trace().iter().any(|row| row.event!=target.event
            && matches!(&row.stage, Stage::Receipt(Receipt::Delivered(other)) if receipt==other)) {
            return None;
        }
            receipt.strip_prefix(&prefix)?
        } else {
            let aionema_runtime::EventKind::Message { interaction, .. } = &source.kind else {
                return None;
            };
            if interaction.as_ref().is_some_and(|a| a.notice()) {
                return None;
            }
            source
                .id
                .strip_prefix(&format!("chat/{}/", room_id(scope)))?
        };
    let id = value.parse::<i64>().ok()?;
    if id == 0 || id.to_string() != value || scope.platform == "telegram" && id < 0 {
        return None;
    }
    Some(value.to_owned())
}
