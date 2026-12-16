//! A short host-time wait belongs to the queued draft. Observations and
//! decisions keep their own event ids, evidence, and usage records.
use super::*;
use crate::{ReplyRef, dialogue::Transcript};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Burst {
    WaitingUntil(i64),
    // Do not store a second copy of the successor's identity or text. Even
    // deleting the successor cannot revive this superseded draft.
    Continued,
}

fn text_input(event: &Event) -> Option<(Kind, Option<&ReplyRef>)> {
    let EventKind::Message {
        media: None,
        reply_to,
        ..
    } = &event.kind
    else {
        return None;
    };
    Some((Kind::of(event)?, reply_to.as_ref()))
}

impl Snapshot {
    /// Remaining delay for a queued text reply. Zero still requires the
    /// usual delivery claim, permissions, and final handoff checks.
    pub fn reply_wait_ms(&self, id: &str, now: i64) -> u64 {
        let Some(queued) = self.subject.outbox.get(id) else {
            return 0;
        };
        let Some(Burst::WaitingUntil(until)) = queued.burst else {
            return 0;
        };
        let now = now.max(self.committed_at);
        if now >= until
            || self.participation_hold(queued, now).is_some()
            || self.subject.block_delivery(queued, now).is_some()
        {
            return 0;
        }
        until.abs_diff(now)
    }

    pub(in crate::store) fn start_reply_wait(&mut self, id: &str, at: i64) {
        // A new arrival on its own cannot cancel an approved message. Only
        // the planner's explicit continuation may retire an earlier draft.
        if self
            .subject
            .meaning(id)
            .is_some_and(|m| m.link == crate::meaning::Link::Continuation)
        {
            if let Some(cursor) = self
                .subject
                .trace
                .iter()
                .rposition(|r| r.stage == Stage::Observed && r.event == id)
            {
                self.observe_continuation(cursor);
            }
        }
        let Some(queued) = self.subject.outbox.get(id) else {
            return;
        };
        let duration = self.room_policy(&queued.action.scope).burst_wait_ms;
        if duration == 0 {
            return;
        }
        if queued.action.media.is_some() || self.participation_hold(queued, at).is_some() {
            return;
        }
        let Some(event) = self.event(id) else { return };
        let Some((_, link)) = text_input(event) else {
            return;
        };
        if self.subject.social.holds.contains_key(id)
            || self.subject.social.superseded.contains_key(id)
        {
            return;
        }
        if let Some(link) = link {
            let view = Transcript::new(&self.subject, &event.scope, Some(id));
            if view.context(Some(link)).1.is_none() {
                return;
            }
        }
        if let Some(queued) = self.subject.outbox.get_mut(id) {
            queued.burst = Some(Burst::WaitingUntil(at.saturating_add(i64::from(duration))));
        }
    }

    fn observe_continuation(&mut self, cursor: usize) {
        if self.subject.outbox.is_empty() {
            return;
        }
        let observed = &self.subject.trace[cursor];
        let Some(current) = self.event(&observed.event) else {
            return;
        };
        let Some((kind, link)) = text_input(current) else {
            return;
        };
        let waiting = |q: &crate::Queued| {
            q.action.scope == current.scope
                && matches!(q.burst, Some(Burst::WaitingUntil(until)) if observed.at < until)
        };
        if !self.subject.outbox.values().any(waiting) {
            return;
        }
        let previous = if link.is_none() {
            // Control messages, media, other members and delivered answers
            // all interrupt an unquoted run, even if hidden from the planner.
            let prior = self.subject.trace[..cursor].iter().rev().find(|row| {
                matches!(
                    row.stage,
                    Stage::Observed | Stage::Receipt(Receipt::Delivered(_))
                ) && self.event(&row.event).is_some_and(|e| {
                    e.scope == current.scope && matches!(e.kind, EventKind::Message { .. })
                })
            });
            let Some(prior) = prior.filter(|row| row.stage == Stage::Observed) else {
                return;
            };
            Some(prior.event.as_str())
        } else {
            None
        };
        // Apply exactly the planner's window. An unresolved link produces
        // no history, and truncation cannot implicate an unseen message.
        let view = Transcript::new(&self.subject, &current.scope, Some(&current.id));
        let (history, _, _, _) = view.turn_context(current, link);
        let mut continued = Vec::new();
        for line in history {
            if line.from_subject
                || line.speaker != current.speaker
                || previous.is_some_and(|id| id != line.event)
            {
                continue;
            }
            if !self.subject.outbox.get(&line.event).is_some_and(waiting) {
                continue;
            }
            if self
                .event(&line.event)
                .and_then(text_input)
                .is_some_and(|(other, target)| {
                    other == kind
                        && match (link, target) {
                            (None, None) => true,
                            (Some(a), Some(b)) => {
                                a.event == b.event && a.to_subject == b.to_subject
                            }
                            _ => false,
                        }
                })
            {
                continued.push(line.event);
            }
        }
        for id in continued {
            if let Some(queued) = self.subject.outbox.get_mut(&id) {
                queued.burst = Some(Burst::Continued);
            }
        }
    }
}
