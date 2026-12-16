//! A simulated point-to-point channel. Delivery means the other ledger committed an observation.
use super::{Resident, StepClock};

use aionema_life::{LifeId, Scope};
use aionema_runtime::store::{Ledger, ReceiptLookup, StoreError};
use aionema_runtime::{Action, Clock, EVENT_VERSION, Event, EventKind, Receipt, Sender};
use sha2::{Digest, Sha256};

pub(super) fn wire_id(key: &str) -> String {
    format!("channel/{:x}", Sha256::digest(key.as_bytes()))
}

pub(super) struct Channel<'a> {
    sender: LifeId,
    from: &'a Scope,
    peer: LifeId,
    to: &'a Scope,
    receiver: &'a mut Ledger,
    clock: StepClock,
    remaining_hops: u8,
}
impl<'a> Channel<'a> {
    pub fn between(
        source: LifeId,
        from: &'a Scope,
        peer: &'a mut Resident,
        clock: StepClock,
        remaining_hops: u8,
    ) -> Self {
        Self {
            sender: source,
            from,
            peer: peer.id,
            to: &peer.public,
            receiver: &mut peer.db,
            clock,
            remaining_hops,
        }
    }
}
impl Sender for Channel<'_> {
    fn send(&mut self, action: &Action) -> Receipt {
        if action.life_id != self.sender || action.scope != *self.from || action.media.is_some() {
            return Receipt::Rejected("channel does not cover this action".into());
        }
        let id = wire_id(&action.idempotency_key());
        let Ok(s) = self.receiver.snapshot() else {
            return Receipt::Unknown;
        };
        if s.birth().life_id != self.peer {
            return Receipt::Rejected("recipient changed".into());
        }
        let speaker = self.sender.to_string();
        if let Some(old) = s.event(&id) {
            return if old.scope == *self.to && old.speaker == speaker && old.text == action.text {
                Receipt::Delivered(id)
            } else {
                Receipt::Rejected("conflicting wire identity".into())
            };
        }
        if self.remaining_hops == 0 {
            return Receipt::Rejected("relay hop limit".into());
        }
        let event = Event {
            version: EVENT_VERSION,
            id: id.clone(),
            speaker,
            scope: self.to.clone(),
            platform_time: Some(self.clock.now()),
            text: action.text.clone(),
            kind: EventKind::Message {
                interaction: None,
                reply_to: None,
                display: "Night observer".into(),
                addressed: false,
                deadline: self.clock.now().saturating_add(12),
                media: None,
            },
        };
        match self.receiver.observe(event, &self.clock) {
            Ok(_) => Receipt::Delivered(id),
            Err(
                StoreError::Inactive
                | StoreError::Budget(_)
                | StoreError::Research(_)
                | StoreError::Core(_),
            ) => Receipt::Rejected("recipient declined observation".into()),
            Err(_) => Receipt::Unknown,
        }
    }
}
impl ReceiptLookup for Channel<'_> {
    fn lookup(&mut self, key: &str) -> Receipt {
        let id = wire_id(key);
        if self.receiver.snapshot().is_ok_and(|s| {
            s.birth().life_id == self.peer
                && s.event(&id)
                    .is_some_and(|e| e.scope == *self.to && e.speaker == self.sender.to_string())
        }) {
            Receipt::Delivered(id)
        } else {
            Receipt::Unknown
        }
    }
}
