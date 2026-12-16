//! Group original sources and confirmed decisions. An episode can support
//! navigation and recall but cannot independently corroborate its sources.
use super::*;
use aionema_memory::long_term::episode::{self, Action, Cues, Level, ReviewPeriod};
use std::collections::HashMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub level: Option<Level>,
    pub parent_id: Option<String>,
    pub period: Option<ReviewPeriod>,
    pub milestones: Vec<RecordRef>,
    pub resumed: Vec<RecordRef>,
    pub opened_at: i64,
    pub last_at: i64,
    pub closed_at: Option<i64>,
}

use crate::{
    Choice, Receipt, Stage,
    meaning::{Feedback, Link, Meaning},
};

fn source_stage<'a>(state: &'a Snapshot, d: &Document) -> Option<&'a Stage> {
    let row = state
        .trace()
        .get(usize::try_from(d.record.sequence).ok()?.checked_sub(1)?)?;
    (row.event == d.record.evidence.first()?.event).then_some(&row.stage)
}

fn cues(
    d: &Document,
    state: &Snapshot,
    meaning: &Meaning,
    keys: &HashMap<(&str, bool), RecordRef>,
    topic: &HashMap<&str, &crate::LineRef>,
) -> Cues {
    let r = &d.record;
    let mut c = Cues::default();
    if d.origin == Origin::Decision {
        c.action = Some(match source_stage(state, d) {
            Some(Stage::Decision {
                choice: Choice::Silence,
                ..
            }) => Action::Silence,
            Some(Stage::Decision {
                choice: Choice::Decline,
                ..
            }) => Action::Declined,
            Some(Stage::Decision {
                choice: Choice::Rest,
                ..
            }) => Action::Rest,
            Some(Stage::Decision {
                choice: Choice::Reply(_) | Choice::Sticker { .. },
                ..
            }) => Action::SendIntent,
            _ => Action::Decision,
        });
        return c;
    }
    if d.origin == Origin::Unconfirmed {
        c.action = Some(Action::DeliveryFailed);
        return c;
    }
    if d.origin == Origin::Delivered {
        return c;
    }
    let Some(event) = r.evidence.first().and_then(|e| state.event(&e.event)) else {
        return c;
    };
    if let crate::EventKind::Message {
        reply_to: Some(link),
        ..
    } = &event.kind
    {
        c.reply_to = link
            .event
            .as_deref()
            .and_then(|id| keys.get(&(id, link.to_subject)))
            .cloned();
    }
    if c.reply_to.is_none() {
        c.reply_to = topic
            .get(event.id.as_str())
            .and_then(|a| keys.get(&(a.event.as_str(), a.from_subject)))
            .cloned();
    }
    c.topics = meaning.tags.clone();
    c.goal = meaning.goal.clone();
    c.place = meaning.place.clone();
    c.stage = meaning.stage.clone();
    c.phase = meaning.phase.clone();
    if let Some(key) = &r.partition.scope.topic {
        if !c.topics.contains(key) {
            c.topics.push(key.clone());
        }
    }
    c.outcome = matches!(
        meaning.feedback,
        Feedback::Helpful | Feedback::KeptPromise | Feedback::BrokenPromise
    ) || meaning
        .progress
        .is_some_and(|p| p.total > 0 && p.step == p.total);
    if meaning.link == Link::Continuation {
        c.continues = c.reply_to.clone();
    }
    c
}

pub(super) fn extend(
    state: &Snapshot,
    partition: &Partition,
    docs: &mut BTreeMap<RecordRef, Document>,
    stored: &BTreeMap<RecordRef, String>,
) -> Result<()> {
    let settings = state
        .subject
        .library
        .settings()
        .category(LearnedKind::Memory);
    if !settings.use_catalog {
        return Ok(());
    }
    // Unassessed raw observations never become episode or review material.
    let meanings = state.subject.meanings();
    let mut keys = HashMap::new();
    let mut topic = HashMap::new();
    let mut records = vec![];
    for d in docs.values().filter(|d| d.recommendable(state)) {
        if matches!(d.origin,Origin::Catalog(k) if k!=LearnedKind::Memory)
            || d.origin == Origin::Fact
            || (d.origin == Origin::Unconfirmed
                && !matches!(
                    source_stage(state, d),
                    Some(Stage::Receipt(Receipt::Rejected(_)))
                ))
            || !d.record.evidence.iter().all(|e| {
                meanings.get(e.event.as_str()).is_some_and(|m| {
                    matches!(
                        m.link,
                        Link::Independent | Link::Continuation | Link::Correction
                    )
                })
            })
        {
            continue;
        }
        let Some(source) = d.record.evidence.first() else {
            continue;
        };
        if matches!(
            d.origin,
            Origin::Message | Origin::Catalog(_) | Origin::Delivered
        ) {
            keys.insert(
                (source.event.as_str(), d.origin == Origin::Delivered),
                d.record.key.clone(),
            );
        }
        records.push(d.record.clone());
    }
    if records.is_empty() {
        return Ok(());
    }
    for t in state.trace() {
        if let Some(link) = t
            .topic
            .as_ref()
            .filter(|v| v.resolution == crate::TopicResolution::Selected)
            .and_then(|v| v.candidates.first())
        {
            topic.insert(t.event.as_str(), &link.anchor);
        }
    }
    let projected = episode::build_with(
        partition,
        &records,
        state.committed_at,
        episode::Settings {
            revision: state.revision as u64,
            ..Default::default()
        },
        |r| {
            cues(
                &docs[&r.key],
                state,
                meanings[r.evidence[0].event.as_str()],
                &keys,
                &topic,
            )
        },
    );
    let chronicle = match projected {
        Ok(v) => v,
        Err(MemoryError::Budget) => return Ok(()),
        Err(_) => return Err(StoreError::Format),
    };
    let versions: HashMap<_, _> = stored
        .iter()
        .map(|(key, hash)| (key.id.as_str(), (key.version, hash)))
        .collect();
    let mut insert = |mut doc: Document| -> Result<()> {
        // A write elsewhere does not create another version of this episode.
        if let Some((version, digest)) = versions.get(doc.record.key.id.as_str()) {
            doc.record.key.version = *version;
            if &archive::digest(&doc)? != *digest {
                doc.record.key.version = state.revision as u64;
            }
        }
        docs.insert(doc.record.key.clone(), doc);
        Ok(())
    };
    for e in chronicle.episodes {
        if e.members.len() == 1 && e.parent.is_none() && e.level == Level::Event {
            continue;
        }
        let mut d = Document::new(e.record, Origin::Episode);
        d.shared = e.shared;
        d.group = Some(Group {
            level: Some(e.level),
            parent_id: e.parent.map(|k| k.id),
            period: None,
            milestones: e.milestones,
            resumed: e.resumed,
            opened_at: e.opened_at,
            last_at: e.last_at,
            closed_at: e.closed_at,
        });
        insert(d)?;
    }
    for e in chronicle.reviews {
        let mut d = Document::new(e.record, Origin::Review);
        d.group = Some(Group {
            level: None,
            parent_id: None,
            period: Some(e.period),
            milestones: e.milestones,
            resumed: vec![],
            opened_at: e
                .members
                .first()
                .map_or(d.record.known.from, |m| m.known.from),
            last_at: d.record.known.from,
            closed_at: None,
        });
        insert(d)?;
    }
    Ok(())
}
