//! Resolve only direct local reactions in host trace order. A reference to a
//! draft, a forwarded quote or an inferred thread is not evidence of delivery.
use super::*;
use crate::{Choice, EventKind, Receipt, Stage};

pub(super) struct Link<'a> {
    pub owner: &'a MemoryRecord,
    pub event: &'a MemoryRecord,
    answer: Option<&'a str>,
    original: &'a Meaning,
    response: &'a Meaning,
}

fn original<'a>(state: &'a Snapshot, doc: &Document) -> Option<&'a Event> {
    let r = &doc.record;
    if doc.origin != Origin::Message || !eligible(doc, state) {
        return None;
    }
    let id = &r.evidence[0].event;
    let e = state.event(id)?;
    let row = state
        .trace()
        .get(usize::try_from(r.sequence).ok()?.checked_sub(1)?)?;
    (row.stage == Stage::Observed
        && row.event == *id
        && row.at == r.known.from
        && !row.receive_only
        && !row.disabled_learning.contains(&LearnedKind::Memory)
        && e.scope == r.partition.scope
        && e.text == r.body
        && personality::ordinary_message(e)
        && !e.text.trim_start().starts_with('/')
        && !state.subject.social.holds.contains_key(id)
        && !state.subject.social.superseded.contains_key(id))
    .then_some(e)
}

#[derive(Default)]
struct ChoiceProof<'a> {
    request: bool,
    answer: Option<&'a str>,
    dispatch: bool,
    receipt: Option<&'a str>,
    settled: u64,
}

pub(super) fn verified<'a>(
    state: &'a Snapshot,
    docs: &'a Records,
    meanings: &Reviews<'a>,
) -> Vec<Link<'a>> {
    let mut sources = HashMap::new();
    let mut reactions = Vec::new();
    for doc in docs.values() {
        let Some(e) = original(state, doc) else {
            continue;
        };
        match &doc.record.evidence[..] {
            [_] if matches!(e.kind, EventKind::Message { reply_to: None, .. }) => {
                sources.insert(e.id.as_str(), (e, &doc.record));
            }
            [_, parent] => reactions.push((e, &doc.record, parent)),
            _ => (),
        }
    }
    if reactions.is_empty() {
        return vec![];
    }
    let parents: BTreeSet<_> = reactions.iter().map(|(_, _, e)| e.event.as_str()).collect();
    let shared: BTreeSet<_> = state
        .subject
        .social
        .uses
        .iter()
        .filter(|u| u.decision.permits())
        .map(|u| u.request.as_str())
        .collect();
    let mut choices = HashMap::<&str, ChoiceProof<'_>>::new();
    for (i, t) in state.trace().iter().enumerate() {
        let id = t.event.as_str();
        if !parents.contains(id)
            || !sources.contains_key(id)
            || t.evidence.first() != Some(&t.event)
        {
            continue;
        }
        let proof = choices.entry(id).or_default();
        match &t.stage {
            Stage::ModelRequested => proof.request = true,
            Stage::Topic { reason, .. } if reason == "external_model" => proof.request = true,
            Stage::Decision {
                choice,
                model_call: Some(provider),
                ..
            } if proof.request
                && !t.outdated()
                && !provider.provider.trim().is_empty()
                && !provider.provider.trim().eq_ignore_ascii_case("local")
                && !provider.profile.trim().is_empty()
                && !provider.requested_model.trim().is_empty()
                && !shared.contains(id) =>
            {
                match choice {
                    Choice::Reply(text) if !text.trim().is_empty() => proof.answer = Some(text),
                    Choice::Silence | Choice::Decline | Choice::Rest => {
                        proof.settled = i as u64 + 1
                    }
                    _ => (),
                }
            }
            Stage::Dispatching if proof.answer.is_some() => proof.dispatch = true,
            Stage::Receipt(Receipt::Delivered(reference))
                if proof.dispatch && !reference.trim().is_empty() =>
            {
                proof.receipt = Some(reference);
                proof.settled = i as u64 + 1;
            }
            _ => (),
        }
    }
    reactions.sort_by_key(|(_, record, _)| record.sequence);
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for (e, event, parent) in reactions {
        let EventKind::Message {
            reply_to: Some(link),
            ..
        } = &e.kind
        else {
            continue;
        };
        let Some(id) = link.event.as_deref() else {
            continue;
        };
        let (Some(&(prior, owner)), Some(choice)) = (sources.get(id), choices.get(id)) else {
            continue;
        };
        let Some(&original) = meanings.get(id).filter(|m| independent(m)) else {
            continue;
        };
        let Some(&response) = meanings.get(e.id.as_str()).filter(|m| continuation(m)) else {
            continue;
        };
        if choice.settled == 0
            || choice.settled >= event.sequence
            || e.scope != prior.scope
            || e.speaker != prior.speaker
            || e.speaker == state.birth().life_id.to_string()
            || parent.event != id
            || link.platform_message.trim().is_empty()
            || link.to_subject != choice.receipt.is_some()
            || parent.direction
                != if link.to_subject {
                    Direction::Delivery
                } else {
                    Direction::Incoming
                }
        {
            continue;
        }
        if link.platform_message.starts_with("line:")
            && matches!(e.scope.platform.as_str(), "console" | "bridge")
        {
            let direction = crate::LineRef {
                event: id.into(),
                from_subject: link.to_subject,
            };
            if !archive::digest(&(&e.scope, &direction))
                .is_ok_and(|hash| link.platform_message == format!("line:{hash}"))
            {
                continue;
            }
        } else if let Some(reference) = choice.receipt {
            let prefix = format!(
                "{}/{}/",
                e.scope.platform,
                crate::social::room_key(&e.scope)
            );
            if reference.strip_prefix(&prefix).unwrap_or(reference) != link.platform_message {
                continue;
            }
        }
        let digest = archive::sha(e.text.as_bytes());
        if e.text == prior.text || choice.answer == Some(&e.text) || !seen.insert((id, digest)) {
            continue;
        }
        result.push(Link {
            owner,
            event,
            answer: choice.answer,
            original,
            response,
        });
    }
    result
}

#[derive(Deserialize)]
struct Read {
    trace: RecallTrace,
    meta: search::ReadMeta,
}

impl Link<'_> {
    pub(super) fn follow_up(&self) -> bool {
        self.response.feedback == Feedback::FollowUp
    }

    pub(super) fn progress(&self) -> Option<u32> {
        let (goal, prior) = (self.original.goal.as_ref()?, self.original.progress?);
        let current = self.response.progress?;
        (self.answer.is_some()
            && self.response.goal.as_ref() == Some(goal)
            && prior.total == current.total
            && current.step > prior.step
            && current.step <= current.total)
            .then_some(current.step)
    }

    /// Only the cited source named by the recipient, present in a confirmed
    /// delivery, is credited. A bare endorsement or ambiguous citation abstains.
    pub(super) fn benefit<'a>(
        &self,
        db: &Connection,
        state: &Snapshot,
        docs: &'a Records,
    ) -> Result<Option<&'a MemoryRecord>> {
        let (Some(answer), Some(method)) = (self.answer, self.response.benefit.as_deref()) else {
            return Ok(None);
        };
        if self.response.feedback != Feedback::Helpful
            || method.trim().is_empty()
            || !self.event.body.contains(method)
            || !answer.contains(method)
        {
            return Ok(None);
        }
        let question = &self.owner.evidence[0].event;
        let mut q = db.prepare(
            "SELECT c.id,c.version,r.digest,r.payload FROM lm_citations c
            JOIN lm_reads r USING(event,mode)
            WHERE c.event=?1 AND r.partition=?2",
        )?;
        let mut rows = q.query(params![
            question,
            serde_json::to_string(&self.owner.partition)?
        ])?;
        let mut found: Option<&MemoryRecord> = None;
        while let Some(row) = rows.next()? {
            let key = RecordRef {
                id: row.get(0)?,
                version: row
                    .get::<_, String>(1)?
                    .parse()
                    .map_err(|_| StoreError::Format)?,
            };
            let Some(doc) = docs.get(&key).filter(|d| eligible(d, state)) else {
                continue;
            };
            if doc.record.body != method
                || doc.record.evidence.len() != 1
                || doc.record.sequence >= self.owner.sequence
                || !state
                    .subject
                    .meaning(&doc.record.evidence[0].event)
                    .is_some_and(independent)
            {
                continue;
            }
            let raw: String = row.get(3)?;
            if archive::sha(raw.as_bytes()) != row.get::<_, String>(2)? {
                continue;
            }
            let read: Read = serde_json::from_str(&raw)?;
            if read.meta.event == *question
                && read.trace.authority.partition == self.owner.partition
                && read
                    .trace
                    .candidates
                    .iter()
                    .any(|v| v.key == key && v.injected)
                && read.meta.proofs.iter().any(|(k, _)| k == &key)
                && records::valid(db, state, &read.trace.authority, &read.meta, Some(docs))?
            {
                if found.is_some_and(|r| r.key != key) {
                    return Ok(None);
                }
                found = Some(&doc.record);
            }
        }
        Ok(found)
    }
}
