//! Build the evidence-bearing view of one native conversation. All inputs are
//! borrowed from the same ledger head. The projection never learns from itself.
use super::*;
use crate::{Choice, EventKind, Learned, Receipt, SourceKind, Stage, Trace, dialogue::Transcript};
use aionema_memory::{
    knowledge,
    learning::claims::{self, ClaimContext},
};
use std::collections::{BTreeMap, HashMap, HashSet};

type Input<'a> = (&'a Event, &'a Trace, u64);
pub(super) struct Sources<'a> {
    state: &'a Snapshot,
    partition: Partition,
    rows: HashMap<&'a str, Input<'a>>,
    view: Transcript<'a>,
    visual: VisualDependencies<'a>,
}

fn period(from: i64) -> Period {
    Period { from, until: None }
}
fn tag(s: &str, key: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{s}-{:x}", Sha256::digest(key.as_bytes()))
}

pub(super) fn event_ref(id: &str) -> RecordRef {
    RecordRef {
        id: tag("message", id),
        version: 1,
    }
}

fn kind(k: LearnedKind) -> MemoryKind {
    match k {
        LearnedKind::Person => MemoryKind::Social,
        LearnedKind::Memory => MemoryKind::Semantic,
        LearnedKind::Jargon | LearnedKind::Expression | LearnedKind::Sticker => {
            MemoryKind::Expressive
        }
    }
}

fn origin(e: &Event) -> Direction {
    match e.kind {
        EventKind::ResearchRevision { .. } => Direction::Revision,
        EventKind::Inherited { .. } | EventKind::Continued { .. } => Direction::Import,
        _ => Direction::Incoming,
    }
}

impl<'a> Sources<'a> {
    pub(super) fn new(state: &'a Snapshot, scope: &Scope, before: Option<&str>) -> Self {
        let partition = partition(state, scope);
        let view = Transcript::new(&state.subject, scope, before);
        let visual = VisualDependencies::new(state);
        let mut rows = HashMap::new();
        for (i, t) in state.trace().iter().enumerate() {
            if Some(t.event.as_str()) == before && t.stage == Stage::Observed {
                break;
            }
            if matches!(t.stage, Stage::Observed | Stage::Imported)
                && view.has_source(&t.event)
                && !visual.visual_input(&t.event)
            {
                if let Some(e) = state.event(&t.event).filter(|e| e.scope == *scope) {
                    rows.insert(e.id.as_str(), (e, t, i as u64 + 1));
                }
            }
        }
        Self {
            state,
            partition,
            rows,
            view,
            visual,
        }
    }

    fn item_source(&self, item: &Learned) -> Option<Input<'a>> {
        let mut latest = None;
        for id in &item.evidence {
            let input = *self.rows.get(id.as_str())?;
            if latest.is_none_or(|v: Input<'_>| v.2 < input.2) {
                latest = Some(input);
            }
        }
        latest
    }

    fn witnesses(&self, refs: &[String]) -> Vec<EvidenceRef> {
        let mut seen = HashSet::new();
        refs.iter()
            .filter(|s| seen.insert(*s))
            .filter_map(|s| self.rows.get(s.as_str()))
            .map(|(e, _, _)| EvidenceRef::new(e.id.clone(), origin(e), u64::from(e.version)))
            .collect()
    }

    fn row(
        &self,
        (e, t, n): Input<'_>,
        key: RecordRef,
        kind: MemoryKind,
        title: &str,
        body: &str,
    ) -> MemoryRecord {
        let speaker = (!e.speaker.trim().is_empty()).then(|| e.speaker.clone());
        MemoryRecord {
            schema: CONTRACT,
            partition: self.partition.clone(),
            key,
            kind,
            title: title.into(),
            body: body.into(),
            participants: speaker.iter().cloned().collect(),
            claimant: speaker,
            subject: None,
            evidence: vec![EvidenceRef::new(&e.id, origin(e), u64::from(e.version))],
            parents: vec![],
            provenance: Provenance::Observation,
            confidence: 8500,
            importance: 5000,
            valid: e
                .platform_time
                .or_else(|| (origin(e) == Direction::Incoming).then_some(t.at))
                .map(period),
            known: period(t.at),
            sequence: n,
            status: Status::Current,
        }
    }

    fn claims(&self, items: &[&Learned]) -> Vec<Claim> {
        let life = self.partition.life_id.to_string();
        claims::claims_with(items.iter().copied(), |item| {
            let (e, t, _) = self.item_source(item).expect("pre-filtered evidence");
            let mut context = ClaimContext::from(item);
            context.observer = Some(life.clone());
            context.recorded_at = t.at.max(if matches!(origin(e), Direction::Import) {
                t.at
            } else {
                item.at
            });
            if !matches!(item.basis, crate::LearningBasis::ResearchEdit) {
                context.valid_from = e.platform_time.or(context.valid_from);
            }
            if let EventKind::Message {
                reply_to: Some(link),
                ..
            } = &e.kind
            {
                if item.basis == crate::LearningBasis::ThirdPartyClaim && !link.to_subject {
                    // A mention alone is not proof of identity. Bind only an
                    // explicit, authenticated reply addressed to its author.
                    if e.text.starts_with("你") || e.text.to_ascii_lowercase().starts_with("you ")
                    {
                        context.subject = link
                            .event
                            .as_deref()
                            .and_then(|id| self.rows.get(id))
                            .map(|(p, _, _)| p.speaker.clone());
                    }
                }
            }
            context
        })
    }

    fn catalog(
        &self,
        db: &Connection,
        result: &mut BTreeMap<RecordRef, Document>,
        covered: &mut HashSet<String>,
    ) -> Result<()> {
        let scope = &self.partition.scope;
        let items: Vec<_> = self
            .state
            .subject
            .library
            .versions()
            .filter(|item| item.scope == *scope && self.item_source(item).is_some())
            .collect();
        let mut claims: BTreeMap<(&str, u64), Vec<Claim>> = BTreeMap::new();
        let by_id: HashMap<_, _> = items
            .iter()
            .map(|i| (i.id.as_str(), i.id.as_str()))
            .collect();
        for c in self.claims(&items) {
            if let Some(&id) = by_id.get(c.source.id.as_str()) {
                claims.entry((id, c.source.version)).or_default().push(c);
            }
        }
        let mut next = HashMap::new();
        for item in items.into_iter().rev() {
            let Some(source) = self.item_source(item) else {
                continue;
            };
            let key = RecordRef {
                id: tag("catalog", &item.id),
                version: item.version,
            };
            let mut r = self.row(source, key, kind(item.kind), &item.label, &item.detail);
            r.provenance = item.basis.into();
            r.evidence = self.witnesses(&item.evidence);
            let mut imported = None;
            if item.version == 1
                && matches!(
                    item.basis,
                    crate::LearningBasis::Inherited | crate::LearningBasis::Continued
                )
                && item
                    .evidence
                    .first()
                    .is_some_and(|id| id.starts_with("archive/"))
            {
                let Some(meta) = archive::semantic_projection(db, item)? else {
                    continue;
                };
                if !meta
                    .evidence
                    .iter()
                    .all(|id| self.rows.contains_key(id.as_str()))
                {
                    continue;
                }
                r.evidence = self.witnesses(&meta.evidence);
                if meta.category == "episode" {
                    r.kind = MemoryKind::Episodic;
                }
                r.valid = meta.valid_from_ms.map(|from| Period {
                    from,
                    until: meta.valid_until_ms,
                });
                imported = Some(Imported {
                    category: meta.category,
                    episode_parents: meta.episode_parents,
                    participants: meta.participants,
                    source_time_ms: meta.source_time_ms,
                });
            }
            if let Some(media) = &item.media {
                if let Some(e) = r.evidence.first_mut() {
                    e.media_sha256 = Some(media.digest.clone());
                }
            }
            if !matches!(origin(source.0), Direction::Import) {
                r.known.from = r.known.from.max(item.at);
            }
            if let Some(end) = next.insert(&item.id, r.known.from) {
                r.status = Status::Superseded;
                r.known.until = Some(end.max(r.known.from.saturating_add(1)));
            }
            if !item.speaker.is_empty() {
                r.participants = vec![item.speaker.clone()];
            }
            if r.provenance == Provenance::ResearchEdit {
                if let Some(e) = r
                    .evidence
                    .iter_mut()
                    .find(|r| r.direction == Direction::Revision)
                {
                    e.amendment = Some(r.key.clone());
                }
            }
            // Never route the uncorrected original around a switched-off
            // category, a disputed claim or a subsequent human amendment.
            if !matches!(item.kind, LearnedKind::Expression | LearnedKind::Sticker)
                || r.provenance == Provenance::ResearchEdit
            {
                covered.extend(item.evidence.iter().cloned());
            }
            let source_id = Some(item.id.clone());
            if item.kind == LearnedKind::Person {
                for claim in claims
                    .remove(&(item.id.as_str(), item.version))
                    .unwrap_or_default()
                {
                    let mut record = r.clone();
                    record.key.id = tag("claim", &format!("{}:{}", item.id, claim.source.part));
                    for source in &mut record.evidence {
                        if source.amendment.is_some() {
                            source.amendment = Some(record.key.clone());
                        }
                    }
                    record.known.from = claim.recorded_at;
                    record.known.until = claim
                        .retired_at
                        .map(|t| t.max(claim.recorded_at.saturating_add(1)));
                    record.valid = claim.valid_from.map(|from| Period {
                        from,
                        until: claim.valid_until,
                    });
                    record.subject = claim.subject.clone();
                    record.claimant = claim.claimant.clone();
                    if let Some(id) = &record.subject {
                        if !record.participants.contains(id) {
                            record.participants.push(id.clone());
                        }
                    }
                    record.title = claim.predicate.as_str().into();
                    record.body = if claim.positive {
                        claim.value.clone()
                    } else {
                        format!("¬ {}", claim.value)
                    };
                    record.status = if !claim.is_current() {
                        Status::Superseded
                    } else if claim.disputed() {
                        Status::Disputed
                    } else {
                        Status::Current
                    };
                    let mut doc = Document::new(record, Origin::Catalog(item.kind));
                    doc.catalog = source_id.clone();
                    doc.claim = Some(claim);
                    doc.imported = imported.clone();
                    add(result, doc);
                }
            } else {
                let mut doc = Document::new(r, Origin::Catalog(item.kind));
                doc.catalog = source_id;
                doc.imported = imported;
                add(result, doc);
            }
        }
        Ok(())
    }

    fn observations(&self, result: &mut BTreeMap<RecordRef, Document>, covered: &HashSet<String>) {
        for &(event, row, n) in self.rows.values() {
            if covered.contains(&event.id)
                || row.disabled_learning.contains(&LearnedKind::Memory)
                || event.text.trim().is_empty()
                || event.text.trim_start().starts_with('/')
            {
                continue;
            }
            let EventKind::Message { reply_to, .. } = &event.kind else {
                continue;
            };
            let mut r = self.row(
                (event, row, n),
                event_ref(&event.id),
                MemoryKind::Episodic,
                "",
                &event.text,
            );
            if let Some(parent) = reply_to.as_ref().and_then(|r| r.event.as_ref()) {
                let Some((source, _, _)) = self.rows.get(parent.as_str()) else {
                    continue;
                };
                let mut reference =
                    EvidenceRef::new(&source.id, origin(source), u64::from(source.version));
                if reply_to.as_ref().is_some_and(|r| r.to_subject) {
                    reference.direction = Direction::Delivery;
                }
                r.evidence.push(reference);
            }
            add(result, Document::new(r, Origin::Message));
        }
    }

    fn facts(&self, result: &mut BTreeMap<RecordRef, Document>) {
        let facts: Vec<_> = self
            .state
            .memory()
            .versions()
            .filter(|v| v.scope == self.partition.scope)
            .collect();
        let mut next = HashMap::new();
        for f in facts.into_iter().rev() {
            let end = next.insert(&f.key, (f.recorded_at, f.valid_from));
            let Some(&source) = self.rows.get(f.event.as_str()) else {
                continue;
            };
            let mut r = self.row(
                source,
                RecordRef {
                    id: tag("fact", &f.key),
                    version: f.version,
                },
                MemoryKind::Semantic,
                &f.key,
                &f.value,
            );
            r.provenance = match f.source {
                SourceKind::SelfReport => Provenance::SelfReport,
                SourceKind::ThirdPartyClaim => Provenance::ThirdPartyClaim,
                SourceKind::Observation => Provenance::Observation,
                SourceKind::ResearchEdit => Provenance::ResearchEdit,
            };
            r.valid = f.valid_from.map(period);
            r.known.from = f.recorded_at;
            if let Some((at, when)) = end {
                r.status = Status::Superseded;
                r.known.until = Some(at.max(f.recorded_at.saturating_add(1)));
                if let Some(v) = r.valid.as_mut() {
                    v.until = when.filter(|t| *t > v.from);
                }
            }
            add(result, Document::new(r, Origin::Fact));
        }
    }

    fn intentions(&self, result: &mut BTreeMap<RecordRef, Document>) {
        let scope = &self.partition.scope;
        for scheduled in self.state.scheduled_items(scope, self.state.committed_at) {
            let c = scheduled.commitment;
            let Some(&source) = self.rows.get(c.anchor.as_str()) else {
                continue;
            };
            if !self.rows.contains_key(c.origin.as_str())
                || source.1.disabled_learning.contains(&LearnedKind::Memory)
            {
                continue;
            }
            let key = RecordRef {
                id: tag("commitment", &scheduled.key),
                version: 1,
            };
            let mut r = self.row(source, key, MemoryKind::Prospective, "", &c.item);
            r.known.from = source.1.at;
            r.valid = c.due_at.map(period);
            r.evidence = self.witnesses(&[c.origin, c.anchor]);
            r.importance = 8500;
            r.provenance = Provenance::SelfReport;
            let mut doc = Document::new(r, Origin::Commitment);
            doc.commitment = Some(scheduled.status);
            add(result, doc);
        }
    }

    fn actions(&self, result: &mut BTreeMap<RecordRef, Document>) {
        let mut chosen = HashMap::new();
        for (index, t) in self.state.trace().iter().enumerate() {
            let Some(&source) = self.rows.get(t.event.as_str()) else {
                continue;
            };
            if source.1.disabled_learning.contains(&LearnedKind::Memory) {
                continue;
            }
            let (mut r, origin) = match &t.stage {
                Stage::Decision { choice, .. }
                    if !t.outdated()
                        && !self.visual.visual_reply(&t.event)
                        && !self.state.subject.used_elsewhere(&t.event) =>
                {
                    let label = match choice {
                        Choice::Reply(_) => "reply",
                        Choice::Sticker { .. } => "sticker",
                        Choice::Silence => "silence",
                        Choice::Decline => "decline",
                        Choice::Wait => "wait",
                        Choice::Rest => "rest",
                    };
                    let r = self.row(
                        source,
                        RecordRef {
                            id: tag("decision", &t.event),
                            version: 1,
                        },
                        MemoryKind::Autobiographical,
                        "decision",
                        label,
                    );
                    chosen.insert(&t.event, choice);
                    (r, Origin::Decision)
                }
                Stage::Receipt(receipt) => {
                    let Some(choice) = chosen.get(&t.event) else {
                        continue;
                    };
                    let body = match receipt {
                        Receipt::Delivered(_) => {
                            if !self.view.contains(&crate::LineRef {
                                event: t.event.clone(),
                                from_subject: true,
                            }) {
                                continue;
                            }
                            let Some(text) = choice
                                .message()
                                .filter(|x| !x.is_empty() && !knowledge::confidential(x))
                            else {
                                continue;
                            };
                            text
                        }
                        Receipt::Rejected(_) => "rejected",
                        Receipt::Unknown => "unknown",
                    };
                    let outcome = if matches!(receipt, Receipt::Delivered(_)) {
                        Origin::Delivered
                    } else {
                        Origin::Unconfirmed
                    };
                    let r = self.row(
                        source,
                        RecordRef {
                            id: tag("receipt", &t.event),
                            version: 1,
                        },
                        MemoryKind::Autobiographical,
                        "receipt",
                        body,
                    );
                    (r, outcome)
                }
                _ => continue,
            };
            let delivered = origin == Origin::Delivered;
            r.evidence[0].direction = if delivered || origin == Origin::Unconfirmed {
                Direction::Delivery
            } else {
                Direction::Decision
            };
            r.claimant = Some(self.partition.life_id.to_string());
            r.provenance = if delivered {
                Provenance::ConfirmedDelivery
            } else {
                Provenance::SubjectDecision
            };
            r.known = period(t.at);
            r.valid = Some(period(t.at));
            r.sequence = index as u64 + 1;
            add(result, Document::new(r, origin));
        }
    }

    pub(super) fn project(&self, db: &Connection) -> Result<BTreeMap<RecordRef, Document>> {
        let mut result = BTreeMap::new();
        let mut covered = HashSet::new();
        self.catalog(db, &mut result, &mut covered)?;
        self.observations(&mut result, &covered);
        self.facts(&mut result);
        self.intentions(&mut result);
        self.actions(&mut result);
        self.visual.restrict(&mut result);
        Ok(result)
    }
}

fn add(records: &mut BTreeMap<RecordRef, Document>, doc: Document) {
    if doc.record.validate().is_ok()
        && !knowledge::confidential(&doc.record.body)
        && !knowledge::confidential(&doc.record.title)
    {
        records.insert(doc.record.key.clone(), doc);
    }
}
