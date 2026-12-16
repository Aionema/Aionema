//! Transient, authorized conversation cues. An antecedent can contribute
//! terms and graph seeds, never change the request or identify a person.
use super::*;

pub(super) struct Cue {
    source: RecordRef,
    terms: Vec<String>,
    speaker: String,
    goals: BTreeSet<RecordRef>,
    after: u64,
}

#[derive(Default)]
pub(super) struct Contextual {
    pub follow: bool,
    anchors: BTreeMap<String, Cue>,
    pub topics: Vec<policy::Topic>,
}

fn terms(body: &str) -> Vec<String> {
    let tags = chronicle::tags(body);
    if tags.is_empty() {
        temporal::topic_terms(body)
    } else {
        tags.into_iter().map(|t| t.to_lowercase()).collect()
    }
}

fn shares(a: &[String], b: &[String]) -> bool {
    let overlap = a.iter().filter(|term| b.contains(term)).count();
    (overlap == 1 && a.len() == 1 && b.len() == 1)
        || overlap >= 2 && (overlap == a.len().min(b.len()) || 2 * overlap >= a.len().max(b.len()))
}

impl Contextual {
    pub fn build(
        state: &Snapshot,
        ctx: &Context,
        r: &RecallRequest,
        docs: &network::Records,
        view: &Transcript<'_>,
        recent: &BTreeMap<RecordRef, i64>,
        now: i64,
    ) -> Self {
        let mut out = Self::default();
        let Some(chat) = ctx.chat.as_ref() else {
            return out;
        };
        if chat.recall_target.is_some()
            || r.trigger == Trigger::Spontaneous
            || r.operation != Operation::Search
            || r.historical
            || r.target.is_some()
            || temporal::skip_recommendations(&r.query)
        {
            return out;
        }
        out.follow = temporal::follow_up(&r.query);
        let scope = &ctx.question.scope;
        let quote = chat.referenced.as_ref();
        if chat
            .thread
            .as_ref()
            .is_some_and(|thread| thread.resolution != "linked")
            || quote.is_some_and(|q| q.from_subject || q.quote_unavailable || q.scope != *scope)
        {
            return out;
        }
        // The planner's inferred thread can be narrower than the authorized
        // history window. Recover other live roots without crossing its limit.
        let limit = state.subject.history_limit(scope).min(32);
        let mut lines = vec![];
        let offered = chat.commitments.as_deref().unwrap_or_default();
        let goals = if out.follow && !offered.is_empty() {
            state
                .scheduled_items(scope, now)
                .into_iter()
                .filter(|item| {
                    matches!(
                        item.status,
                        initiative::CommitmentStatus::Pending
                            | initiative::CommitmentStatus::Unscheduled
                    ) && item.commitment.speaker == r.requester
                        && offered.contains(&item.commitment)
                })
                .map(|item| item.commitment)
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        // An explicitly resolved quote can be older than the rolling window.
        // Never reconstruct missing, partial or suppressed quote text.
        let linked = quote.filter(|_| limit > 0).and_then(|line| {
            let key = crate::LineRef {
                event: line.event.clone(),
                from_subject: false,
            };
            view.contains(&key)
                .then_some((key, line.at, line.text.as_str()))
        });
        let mut boundary = 0;
        for (source, at, text) in view.recent_text().take(limit).chain(linked) {
            if source.from_subject {
                continue;
            }
            if temporal::topic_boundary(text) {
                boundary = state
                    .trace()
                    .iter()
                    .position(|t| t.event == source.event && t.stage == crate::Stage::Observed)
                    .map_or(u64::MAX, |i| i as u64 + 1);
                break;
            }
            if quote.is_some_and(|q| q.event != source.event) {
                continue;
            }
            let Some(event) = state.event(&source.event) else {
                continue;
            };
            if event.scope != *scope
                || (quote.is_none() && event.speaker != r.requester)
                || event.speaker.is_empty()
                || event.text != text
                || temporal::follow_up(text)
                || aionema_memory::learning::PersonalQuery::parse(text).is_some()
            {
                continue;
            }
            // Only a primary, unmodified and currently admitted observation
            // may supply terms. A generated answer or a profile is not one.
            let Some(doc) = docs.get(&projection::event_ref(&event.id)).or_else(|| {
                // Memory learning can fold an observation into a catalog
                // entry. Only use the exact, single-source visible text.
                docs.values().find(|doc| {
                    doc.origin == Origin::Catalog(LearnedKind::Memory)
                        && doc.record.provenance != Provenance::ResearchEdit
                        && doc.record.evidence.len() == 1
                        && doc.record.evidence[0].event == event.id
                })
            }) else {
                continue;
            };
            let row = &doc.record;
            if row.body != text
                || row.sequence == 0
                || state
                    .trace()
                    .get((row.sequence - 1) as usize)
                    .is_none_or(|t| {
                        t.event != event.id
                            || t.receive_only
                            || t.stage != crate::Stage::Observed
                            || t.disabled_learning.contains(&LearnedKind::Memory)
                    })
                || row.evidence.first().is_none_or(|e| {
                    e.direction != Direction::Incoming
                        || e.event != event.id
                        || e.revision != u64::from(event.version)
                })
                || row.claimant.as_deref() != Some(event.speaker.as_str())
            {
                continue;
            }
            let terms = terms(text);
            if terms.is_empty() || out.anchors.values().any(|a| shares(&a.terms, &terms)) {
                continue;
            }
            let mut active = BTreeSet::new();
            for goal in goals
                .iter()
                .filter(|v| v.anchor == event.id || v.origin == event.id)
            {
                for (id, doc) in docs.iter().filter(|(_, d)| d.origin == Origin::Commitment) {
                    let row = &doc.record;
                    if row.body == goal.item
                        && row.claimant.as_ref() == Some(&goal.speaker)
                        && [&goal.origin, &goal.anchor]
                            .iter()
                            .all(|id| row.evidence.iter().any(|e| &e.event == *id))
                    {
                        active.insert(id.clone());
                    }
                }
            }
            out.anchors.insert(
                event.id.clone(),
                Cue {
                    source: row.key.clone(),
                    terms,
                    speaker: event.speaker.clone(),
                    goals: active,
                    after: 0,
                },
            );
            lines.push(Turn {
                key: &event.id,
                speaker: &event.speaker,
                text,
                at,
                quoted: quote.is_some(),
            });
        }
        for cue in out.anchors.values_mut() {
            cue.after = boundary;
        }
        lines.reverse();
        out.topics = temporal::topics(
            Turn {
                key: &ctx.question.id,
                speaker: &r.requester,
                text: &r.query,
                at: now,
                quoted: false,
            },
            &lines,
        );
        let focus = terms(&r.query);
        for topic in &mut out.topics {
            if let Some(anchor) = out.anchors.get(&topic.key) {
                if !out.follow && !shares(&anchor.terms, &focus) {
                    continue;
                }
                topic.last_mentioned = recent
                    .iter()
                    .filter_map(|(key, &at)| {
                        let cited = &docs[key].record;
                        (key == &anchor.source
                            || cited.evidence.iter().any(|e| e.event == topic.key)
                            || (cited.claimant.as_ref() == Some(&anchor.speaker)
                                && shares(&anchor.terms, &terms(&cited.body))))
                        .then_some(at)
                    })
                    .max();
            }
        }
        out
    }

    pub fn active(&self, gate: &policy::Gate) -> Vec<&Cue> {
        if !self.follow {
            return vec![];
        }
        gate.topics
            .iter()
            .filter_map(|id| self.anchors.get(id))
            .collect()
    }
}

impl Cue {
    pub fn source(&self) -> &RecordRef {
        &self.source
    }
    pub fn query(&self) -> String {
        self.terms.join(" ")
    }
    pub fn goal(&self, key: &RecordRef) -> bool {
        self.goals.contains(key)
    }
    pub fn candidate(&self, doc: &Document) -> bool {
        let row = &doc.record;
        row.sequence > self.after
            && row.claimant.as_ref() == Some(&self.speaker)
            && (doc.origin != Origin::Commitment || self.goal(&row.key))
            && matches!(
                doc.origin,
                Origin::Message | Origin::Catalog(LearnedKind::Memory) | Origin::Commitment
            )
            && !temporal::topic_boundary(&row.body)
            && !temporal::follow_up(&row.body)
    }
}
