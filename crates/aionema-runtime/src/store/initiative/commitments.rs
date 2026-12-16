//! A person can make several commitments in a single turn. Keep a bounded
//! local list of pointers to exact source spans, never a second copy of text.
//! Only the original account may change its own items through conversation.
use super::*;
use crate::{Commitment, CommitmentChange, dialogue::Transcript};
use std::collections::{BTreeMap, BTreeSet};

const CAPACITY: usize = 64;
const PER_SPEAKER: usize = 12;
const MAX_CHANGES: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pointer {
    origin: i64,
    anchor: i64,
    pub(super) slot: u8,
    start: usize,
    end: usize,
    due_at: Option<i64>,
    // A byte range in the message that added or most recently moved this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    when_span: Option<[usize; 2]>,
}

impl Pointer {
    // A reschedule gets a new revision. A stale console click cannot stop it.
    pub(super) fn key(&self) -> String {
        format!("{}-{}", self.anchor, self.slot)
    }

    fn scheduled_time(&self) -> Option<i64> {
        // Legacy numeric times have no planner-verified quote. Keep the task
        // editable, but do not use its former timer.
        self.when_span.and(self.due_at)
    }

    fn expires_at(&self, policy: Policy) -> Option<i64> {
        self.scheduled_time()?
            .checked_add(i64::from(policy.window_seconds) * 1000)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentStatus {
    Pending,
    Unscheduled,
    Claimed,
    Expired,
    Cancelled,
    Completed,
}
use CommitmentStatus::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScheduledItem {
    pub key: String,
    #[serde(flatten)]
    pub commitment: Commitment,
    pub expires_at: Option<i64>,
    pub status: CommitmentStatus,
}

impl ScheduledItem {
    // A later message can cancel or move even a claimed item while its
    // external plan is in flight. Never revive a consumed time slot.
    fn editable(&self, at: i64) -> bool {
        matches!(self.status, Pending | Unscheduled)
            || self.status == Claimed && self.expires_at.is_some_and(|end| at < end)
    }

    pub(super) fn candidate(&self) -> Option<Candidate> {
        if self.status != Pending {
            return None;
        }
        Some(Candidate {
            key: Some(self.key.clone()),
            reason: InitiativeKind::Commitment,
            anchor: self.commitment.anchor.clone(),
            due_at: self.commitment.due_at?,
            expires_at: self.expires_at?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub(super) pointer: Pointer,
    pub(super) input: Input,
    closed: Option<CommitmentStatus>,
}

impl Entry {
    fn status(&self, policy: Policy, now: i64) -> CommitmentStatus {
        if let Some(closed) = self.closed {
            closed
        } else if self.input.claimed {
            Claimed
        } else {
            match self.pointer.expires_at(policy) {
                Some(end) if now >= end => Expired,
                Some(_) => Pending,
                None => Unscheduled,
            }
        }
    }
}

impl Permission {
    pub(super) fn valid_items(&self, revision: i64, policy: Policy) -> bool {
        let mut keys = BTreeSet::new();
        self.items.len() <= CAPACITY
            && self.items.iter().all(|e| {
                let p = &e.pointer;
                policy.commitments
                    && (2..=revision).contains(&p.anchor)
                    && (2..=p.anchor).contains(&p.origin)
                    && p.anchor == e.input.revision
                    && e.input.model > 0
                    && p.start < p.end
                    && p.end - p.start <= 512
                    && p.due_at.is_none_or(|d| d <= when::MAX_TIMESTAMP)
                    && p.when_span.is_none_or(|[start, end]| {
                        start < end && end - start <= when::MAX_QUOTE && p.due_at.is_some()
                    })
                    && matches!(e.closed, None | Some(Completed | Cancelled))
                    && (p.slot as usize) < MAX_CHANGES
                    && keys.insert((p.anchor, p.slot))
            })
    }
}

// Use the receipt order, not a possibly delayed platform timestamp. A
// withdrawn, corrected or confidential source cannot resolve a pointer.
struct Sources<'a>(BTreeMap<i64, (&'a Event, i64)>);

impl<'a> Sources<'a> {
    fn new(subject: &'a Subject, view: &Transcript<'_>) -> Self {
        Self(
            subject
                .trace
                .iter()
                .filter(|row| {
                    row.stage == Stage::Observed
                        && row.initiative_revision > 0
                        && view.has_source(&row.event)
                })
                .filter_map(|row| {
                    let event = subject.event(&row.event)?;
                    personality::ordinary_message(event)
                        .then_some((row.initiative_revision, (event, row.at)))
                })
                .collect(),
        )
    }

    fn resolve(&self, p: &Pointer) -> Option<Commitment> {
        let &(origin, _) = self.0.get(&p.origin)?;
        let &(anchor, observed) = self.0.get(&p.anchor)?;
        if let Some([start, end]) = p.when_span {
            if !when::valid_quote(anchor.text.get(start..end)?) || p.due_at? <= observed {
                return None;
            }
        }
        if origin.speaker != anchor.speaker || origin.scope != anchor.scope {
            return None;
        }
        Some(Commitment {
            origin: origin.id.clone(),
            anchor: anchor.id.clone(),
            scope: origin.scope.clone(),
            speaker: origin.speaker.clone(),
            item: origin.text.get(p.start..p.end)?.to_owned(),
            due_at: p.scheduled_time(),
        })
    }
}

impl Subject {
    pub(crate) fn commitment_context(
        &self,
        event: &Event,
        transcript: &Transcript<'_>,
    ) -> Option<Vec<Commitment>> {
        let pointers = self
            .trace
            .iter()
            .rev()
            .find(|r| r.stage == Stage::Observed && r.event == event.id)?
            .commitments
            .as_ref()?;
        if pointers.is_empty() {
            return Some(vec![]);
        }
        let sources = Sources::new(self, transcript);
        // Keep numbering stable. Losing a source must never shift an edit
        // onto a different item, even if the labels happen to match.
        pointers
            .iter()
            .map(|p| {
                let item = sources.resolve(p)?;
                let matches = match &event.kind {
                    EventKind::Initiative {
                        reason: InitiativeKind::Commitment,
                        anchor,
                        ..
                    } => *anchor == item.anchor,
                    EventKind::Message { .. } => item.speaker == event.speaker,
                    _ => false,
                };
                (item.scope == event.scope && matches).then_some(item)
            })
            .collect()
    }
}

impl Snapshot {
    fn visible_items(&self, scope: &Scope, at: i64) -> Vec<(&Entry, ScheduledItem)> {
        let Some(p) = self
            .initiative
            .permission(scope)
            .filter(|p| !p.items.is_empty())
        else {
            return vec![];
        };
        let transcript = Transcript::new(&self.subject, scope, None);
        let sources = Sources::new(&self.subject, &transcript);
        let policy = self.initiative.policy;
        let answered: BTreeSet<_> = self
            .subject
            .events
            .values()
            .filter(|message| message.scope == *scope)
            .filter_map(|message| match &message.kind {
                EventKind::Answer { question } => Some(question.as_str()),
                _ => None,
            })
            .collect();
        p.items
            .iter()
            .filter_map(|e| {
                if !self.source_current(scope, e.input) {
                    return None;
                }
                let commitment = sources.resolve(&e.pointer)?;
                if answered.contains(commitment.origin.as_str())
                    || answered.contains(commitment.anchor.as_str())
                {
                    return None;
                }
                Some((
                    e,
                    ScheduledItem {
                        key: e.pointer.key(),
                        commitment,
                        expires_at: e.pointer.expires_at(policy),
                        status: e.status(policy, at),
                    },
                ))
            })
            .collect()
    }

    pub(in crate::store) fn scheduled_items(&self, scope: &Scope, at: i64) -> Vec<ScheduledItem> {
        self.visible_items(scope, at)
            .into_iter()
            .map(|(_, item)| item)
            .collect()
    }

    pub(super) fn offered_commitments(
        &self,
        event: &Event,
        at: i64,
        armed: bool,
    ) -> Option<Vec<Pointer>> {
        if !self.initiative.policy.commitments
            || !personality::ordinary_message(event)
            || self.subject.social.holds.contains_key(&event.id)
            || self.subject.social.superseded.contains_key(&event.id)
            || self.subject.withdrawn(&event.id)
        {
            return None;
        }
        let list: Vec<_> = self
            .visible_items(&event.scope, at)
            .into_iter()
            .filter(|(_, s)| s.commitment.speaker == event.speaker && s.editable(at))
            .map(|(entry, _)| entry.pointer.clone())
            .collect();
        // An existing commitment can still be cancelled during quiet hours.
        (armed || !list.is_empty()).then_some(list)
    }

    pub(super) fn commitment_valid(
        &self,
        event: &Event,
        anchor: &str,
        deadline: i64,
        at: i64,
    ) -> bool {
        let Some(row) = self
            .trace()
            .iter()
            .rev()
            .find(|r| r.event == event.id && r.stage == Stage::Observed)
        else {
            return false;
        };
        self.visible_items(&event.scope, at)
            .into_iter()
            .any(|(entry, s)| {
                s.status == Claimed
                    && s.commitment.anchor == anchor
                    && s.commitment
                        .due_at
                        .is_some_and(|d| d <= row.at && row.at <= at)
                    && s.expires_at == Some(deadline)
                    && row.initiative_revision == entry.input.revision
                    && row.commitment_slot == Some(entry.pointer.slot)
                    && row.commitments.as_deref() == Some(std::slice::from_ref(&entry.pointer))
            })
    }
}

impl Snapshot {
    /// Apply only the changes proposed during this accepted, metered turn.
    /// Use the exact menu as it was observed. Never renumber after an edit.
    pub(in crate::store) fn apply_commitments(
        &mut self,
        id: &str,
        changes: Vec<CommitmentChange>,
        at: i64,
    ) {
        if changes.is_empty() || changes.len() > MAX_CHANGES || !self.initiative.policy.commitments
        {
            return;
        }
        let Some(event) = self.subject.event(id) else {
            return;
        };
        let scope = &event.scope;
        if !personality::ordinary_message(event)
            || self.subject.social.holds.contains_key(id)
            || self.subject.social.superseded.contains_key(id)
            || self.subject.withdrawn(id)
            || self.subject.external_profile(scope).is_none()
            || !self.initiative_authorized(scope)
        {
            return;
        }
        let Some(row) = self
            .trace()
            .iter()
            .rev()
            .find(|r| r.event == id && r.stage == Stage::Observed)
        else {
            return;
        };
        let Some(menu) = row.commitments.clone() else {
            return;
        };
        let observed = row.at;
        let revision = row.initiative_revision;
        let live = self.visible_items(scope, at);
        let offered = live
            .iter()
            .filter(|(_, s)| s.commitment.speaker == event.speaker && s.editable(at))
            .map(|(e, _)| e.pointer.clone())
            .collect::<Vec<_>>();
        let mut count = offered.len();
        let retained = live
            .iter()
            .map(|(_, s)| s.key.clone())
            .collect::<BTreeSet<_>>();
        let input = Input {
            revision,
            participation: self.timer_revision(scope),
            model: self.subject.model_version(scope),
            personality: self.subject.personality_version(scope),
            learning: self.subject.learning_version(),
            claimed: false,
        };
        let policy = self.initiative.policy;
        let text = &event.text;
        let Some(p) = self
            .initiative
            .permissions
            .iter_mut()
            .find(|p| p.scope == *scope)
        else {
            return;
        };
        p.items
            .retain(|entry| retained.contains(&entry.pointer.key()));
        let mut changed = false;
        let mut targeted = BTreeSet::new();
        for (slot, change) in changes.into_iter().enumerate() {
            let slot = slot as u8;
            match change {
                CommitmentChange::Add {
                    item,
                    when,
                    after_seconds,
                    due_at_ms,
                } => {
                    let label = item.as_str();
                    if revision == 0
                        || count >= PER_SPEAKER
                        || label.trim().is_empty()
                        || label.len() > 512
                        || label.chars().any(char::is_control)
                    {
                        continue;
                    }
                    let Some(start) = text.find(label) else {
                        continue;
                    };
                    let (when_span, due_at) = when::schedule(
                        text,
                        when.as_deref(),
                        after_seconds,
                        due_at_ms,
                        observed,
                        at,
                    )
                    .unzip();
                    let pointer = Pointer {
                        origin: revision,
                        anchor: revision,
                        start,
                        end: start + label.len(),
                        slot,
                        when_span,
                        due_at,
                    };
                    if p.items.iter().any(|e| {
                        e.pointer.origin == revision
                            && e.pointer.start == start
                            && e.pointer.end == pointer.end
                            && e.pointer.due_at == due_at
                    }) {
                        continue;
                    }
                    if p.items.len() >= CAPACITY {
                        let Some(i) = p.items.iter().position(|e| {
                            matches!(e.status(policy, at), Cancelled | Completed | Expired)
                                || (e.input.claimed
                                    && e.pointer.expires_at(policy).is_some_and(|end| end <= at))
                        }) else {
                            continue;
                        };
                        p.items.remove(i);
                    }
                    p.items.push(Entry {
                        pointer,
                        input,
                        closed: None,
                    });
                    count += 1;
                }
                CommitmentChange::Reschedule { target, .. }
                | CommitmentChange::Complete { target }
                | CommitmentChange::Cancel { target } => {
                    let Some(original) = target.checked_sub(1).and_then(|i| menu.get(i)) else {
                        continue;
                    };
                    if !offered.contains(original) || !targeted.insert(target) {
                        continue;
                    }
                    let Some(e) = p
                        .items
                        .iter_mut()
                        .find(|e| e.pointer == *original && e.closed.is_none())
                    else {
                        continue;
                    };
                    // Preserve the message that changed the item. A withdrawn
                    // update must not revive the time that it superseded.
                    if revision != 0 {
                        e.input = input;
                        e.pointer.anchor = revision;
                        e.pointer.slot = slot;
                    }
                    // Even an imprecise postponement retires the old time.
                    e.pointer.due_at = None;
                    e.pointer.when_span = None;
                    match change {
                        CommitmentChange::Reschedule {
                            when,
                            after_seconds,
                            due_at_ms,
                            ..
                        } => {
                            if revision != 0 {
                                (e.pointer.when_span, e.pointer.due_at) = when::schedule(
                                    text,
                                    when.as_deref(),
                                    after_seconds,
                                    due_at_ms,
                                    observed,
                                    at,
                                )
                                .unzip();
                            }
                        }
                        CommitmentChange::Complete { .. } => e.closed = Some(Completed),
                        _ => e.closed = Some(Cancelled),
                    }
                }
            }
            changed = true;
        }
        // A single plan must not launch both a short wait/idle timer and
        // a follow-up for the same commitment.
        if changed && p.input.is_some_and(|i| i.revision == revision) {
            p.input = None;
        }
    }

    /// Reconfiguration cannot allow an input that was waiting to be
    /// planned to repopulate the list after permission is granted again.
    pub(in crate::store) fn clear_commitment_menus(&mut self, scope: Option<&Scope>) {
        if !self.initiative.policy.commitments {
            return;
        }
        for row in &mut self.subject.trace {
            if row.commitments.is_some()
                && scope.is_none_or(|s| {
                    self.subject
                        .events
                        .get(&row.event)
                        .is_some_and(|e| e.scope == *s)
                })
            {
                row.commitments = None;
            }
        }
    }

    pub(in crate::store) fn forget_commitments(&mut self, ids: &BTreeSet<String>) {
        let lost: BTreeSet<_> = self
            .trace()
            .iter()
            .filter(|row| row.stage == Stage::Observed && ids.contains(&row.event))
            .map(|r| r.initiative_revision)
            .filter(|r| *r > 0)
            .collect();
        if lost.is_empty() {
            return;
        }
        let affected = |p: &Pointer| lost.contains(&p.origin) || lost.contains(&p.anchor);
        for p in &mut self.initiative.permissions {
            p.items.retain(|e| !affected(&e.pointer));
        }
        for r in &mut self.subject.trace {
            if r.commitments
                .as_ref()
                .is_some_and(|menu| menu.iter().any(affected))
            {
                r.commitments = None;
            }
        }
    }
}

impl Ledger {
    pub fn dismiss_commitment(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        version: i64,
        scope: &Scope,
        key: &str,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change_in_room(clock, DISMISS, scope, |tx, state, at| {
            state.check_initiative_edit(life, version)?;
            editor::daily_operator(tx, state, who, scope, at)?;
            if !state.initiative_authorized(scope)
                || !state.visible_items(scope, at).iter().any(|(_, item)| {
                    item.key == key && matches!(item.status, Pending | Unscheduled)
                })
            {
                return Err(StoreError::Stale);
            }
            let item = state
                .initiative
                .permissions
                .iter_mut()
                .find(|p| p.scope == *scope)
                .and_then(|p| p.items.iter_mut().find(|e| e.pointer.key() == key))
                .ok_or(StoreError::Stale)?;
            item.closed = Some(Cancelled);
            Ok(((), true))
        })
    }
}
