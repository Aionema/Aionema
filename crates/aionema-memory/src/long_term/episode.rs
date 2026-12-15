//! Rebuild one authorized view of shared experiences and the subject's own
//! actions. These projections never become independent evidence. A narrower
//! recipient must rebuild from permitted sources, not redact an old summary.
use super::*;
use std::collections::BTreeMap;

mod groups;
mod reviews;
pub use reviews::{Review, ReviewPeriod};

const DAY: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    /// Close an inactive topic after this many milliseconds of host time.
    pub idle_ms: i64,
    /// Host projection version. Advance on changes to sources, cues or authority.
    pub revision: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            idle_ms: DAY,
            revision: 1,
        }
    }
}

/// Supplied by the host after checking the version and audience of every
/// annotation. All references address *source* records, never group ordinals.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cues {
    pub topics: Vec<String>,
    pub reply_to: Option<RecordRef>,
    pub goal: Option<String>,
    pub place: Option<String>,
    pub stage: Option<String>,
    pub outcome: bool,
    pub phase: Option<String>,
    pub action: Option<Action>,
    pub entities: Vec<String>,
    pub affect: Option<i16>,
    /// A separate, authorized reading of this source. Never quoted as an event.
    pub interpretation: Option<String>,
    /// Begin a new episode even if the topic is still active.
    pub split: bool,
    /// Combine the groups of these previously visible sources.
    pub merge: Vec<RecordRef>,
    /// Explicit follow-up to a prior source, even after its episode closed.
    pub continues: Option<RecordRef>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Observed,
    Reported,
    Corrected,
    Decision,
    Declined,
    Silence,
    Rest,
    SendIntent,
    PositionChange,
    DeliveryFailed,
    Delivered,
}

impl Action {
    fn classify(record: &MemoryRecord, cue: Option<Self>) -> Option<Self> {
        use Action::*;
        let has = |direction| record.evidence.iter().any(|e| e.direction == direction);
        let incoming = has(Direction::Incoming);
        match record.provenance {
            Provenance::ConfirmedDelivery if has(Direction::Delivery) => Some(Delivered),
            Provenance::SubjectDecision | Provenance::Observation
                if has(Direction::Delivery) && cue == Some(DeliveryFailed) =>
            {
                Some(DeliveryFailed)
            }
            Provenance::SubjectDecision if has(Direction::Decision) => Some(match cue {
                Some(action @ (Declined | Silence | Rest | SendIntent | PositionChange)) => action,
                _ => Decision,
            }),
            Provenance::Observation if incoming || has(Direction::Media) => Some(Observed),
            Provenance::SelfReport if incoming => Some(Reported),
            Provenance::ResearchEdit if has(Direction::Revision) => Some(Corrected),
            _ => None,
        }
    }

    fn personal(self) -> bool {
        !matches!(self, Self::Observed | Self::Reported | Self::Corrected)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Observed => "Observed",
            Self::Reported => "Self-report",
            Self::Corrected => "Reviewed correction",
            Self::Decision => "Decision recorded",
            Self::Declined => "Chose to decline",
            Self::Silence => "Chose silence",
            Self::Rest => "Chose rest",
            Self::SendIntent => "Chose to send",
            Self::PositionChange => "Changed position",
            Self::DeliveryFailed => "Delivery failed",
            Self::Delivered => "Delivery confirmed",
        }
    }
}

/// A source assertion and its versioned evidence. The quote is an extract
/// from the record, never a generated paraphrase or an unsent draft.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub source: RecordRef,
    pub evidence: Vec<EvidenceRef>,
    pub participants: Vec<String>,
    pub claimant: Option<String>,
    pub subject: Option<String>,
    pub provenance: Provenance,
    pub action: Action,
    pub quote: Option<String>,
    pub interpretation: Option<String>,
    pub sequence: u64,
    pub known: Period,
    pub valid: Option<Period>,
    pub stage: Option<String>,
    pub place: Option<String>,
    pub goal: Option<String>,
    pub entities: Vec<String>,
    pub affect: Option<i16>,
    pub outcome: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Goal,
    Event,
    Stage,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Episode {
    pub record: MemoryRecord,
    pub level: Level,
    pub parent: Option<RecordRef>,
    pub members: Vec<Member>,
    /// One member reference for each line in the projected body.
    pub milestones: Vec<RecordRef>,
    /// First source after each explicit continuation of a closed episode.
    pub resumed: Vec<RecordRef>,
    pub opened_at: i64,
    pub last_at: i64,
    pub closed_at: Option<i64>,
    /// Requires both inbound participation and an actual delivery receipt.
    pub shared: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chronicle {
    pub episodes: Vec<Episode>,
    pub reviews: Vec<Review>,
}

impl Chronicle {
    pub fn records(&self) -> impl Iterator<Item = &MemoryRecord> {
        self.episodes
            .iter()
            .map(|e| &e.record)
            .chain(self.reviews.iter().map(|r| &r.record))
    }

    /// Exact membership links for the host's reverse dependency index.
    pub fn links(&self) -> impl Iterator<Item = (&RecordRef, &RecordRef)> {
        self.records()
            .flat_map(|r| r.parents.iter().map(|source| (&r.key, source)))
    }
}

struct Row<'a> {
    record: &'a MemoryRecord,
    cues: Cues,
    member: Member,
}

impl<'a> Row<'a> {
    fn new(record: &'a MemoryRecord, cues: Cues) -> Option<Self> {
        let action = Action::classify(record, cues.action)?;
        let quote = (!action.personal() || action == Action::Delivered)
            .then(|| record.body.chars().take(240).collect());
        let member = Member {
            source: record.key.clone(),
            evidence: record.evidence.clone(),
            participants: record.participants.clone(),
            claimant: record.claimant.clone(),
            subject: record.subject.clone(),
            provenance: record.provenance,
            action,
            quote,
            interpretation: cues.interpretation.clone(),
            sequence: record.sequence,
            known: record.known,
            valid: record.valid,
            stage: cues.stage.clone(),
            goal: cues.goal.clone(),
            place: cues.place.clone(),
            entities: cues.entities.clone(),
            affect: cues.affect,
            outcome: cues.outcome,
        };
        Some(Self {
            record,
            cues,
            member,
        })
    }
}

/// Rebuild from a host-authorized prefix of a single partition. The default
/// version is for a standalone view. Use `build_with` for persisted snapshots.
pub fn build(
    partition: &Partition,
    visible: &[MemoryRecord],
    now: i64,
    cues: impl FnMut(&MemoryRecord) -> Cues,
) -> Result<Chronicle, MemoryError> {
    build_with(partition, visible, now, Settings::default(), cues)
}

/// Verify the read and filter all source dependencies before asking the
/// host for cues. Hidden records cannot affect a group's shape or title.
pub fn build_for(
    request: &RecallRequest,
    current: &Authority,
    records: &[MemoryRecord],
    now: i64,
    mut permits: impl FnMut(&EvidenceRef) -> bool,
    mut parent: impl FnMut(&RecordRef) -> bool,
    cues: impl FnMut(&MemoryRecord) -> Cues,
) -> Result<Chronicle, MemoryError> {
    request.check(current, now)?;
    compile(
        &current.partition,
        records.iter().filter(|row| {
            row.sequence <= current.watermark
                || matches!(row.status, Status::Erased | Status::Revoked)
        }),
        request.known_at,
        Settings {
            revision: current.index_generation.max(1),
            ..Settings::default()
        },
        |row| {
            request
                .admits(row, current, now, &mut permits, &mut parent)
                .is_ok()
                && row
                    .evidence
                    .iter()
                    .filter_map(|e| e.amendment.as_ref())
                    .all(&mut parent)
        },
        cues,
    )
}

pub fn build_with(
    partition: &Partition,
    visible: &[MemoryRecord],
    now: i64,
    settings: Settings,
    cues: impl FnMut(&MemoryRecord) -> Cues,
) -> Result<Chronicle, MemoryError> {
    compile(partition, visible.iter(), now, settings, |_| true, cues)
}

fn compile<'a>(
    partition: &Partition,
    visible: impl Iterator<Item = &'a MemoryRecord>,
    now: i64,
    settings: Settings,
    mut allowed: impl FnMut(&MemoryRecord) -> bool,
    mut cues: impl FnMut(&MemoryRecord) -> Cues,
) -> Result<Chronicle, MemoryError> {
    if settings.idle_ms <= 0 || settings.revision == 0 {
        return Err(MemoryError::Invalid);
    }
    // Resolve the current version before disclosure. A denied replacement
    // must not make an older assertion available again.
    let mut latest: BTreeMap<&str, (usize, &MemoryRecord)> = BTreeMap::new();
    for (ordinal, row) in visible.enumerate() {
        if row.partition != *partition
            || (row.known.from > now && !matches!(row.status, Status::Erased | Status::Revoked))
        {
            continue;
        }
        let prior = latest.entry(&row.key.id).or_insert((ordinal, row));
        if prior.1.key == row.key && prior.1 != row {
            return Err(MemoryError::Stale);
        }
        if prior.1.key.version < row.key.version {
            *prior = (ordinal, row);
        }
    }
    let mut sources: Vec<_> = latest
        .into_values()
        .filter(|(_, r)| {
            r.status == Status::Current
                && r.known.contains(now)
                && matches!(
                    r.provenance,
                    Provenance::Observation
                        | Provenance::SelfReport
                        | Provenance::ResearchEdit
                        | Provenance::SubjectDecision
                        | Provenance::ConfirmedDelivery
                )
        })
        .collect();
    sources.sort_by_key(|(ordinal, r)| (r.sequence, *ordinal));
    let mut rows = Vec::new();
    for (_, record) in sources {
        if !allowed(record) {
            continue;
        }
        record.validate()?;
        let hints = cues(record);
        if let Some(row) = Row::new(record, hints) {
            rows.push(row);
        }
    }
    let episodes = groups::collect(&rows, settings, now)?;
    let reviews = reviews::collect(&rows, settings.revision)?;
    Ok(Chronicle { episodes, reviews })
}

/// The projection covers all members, even when the compact text only
/// quotes milestones. A view expires with the first source to expire.
fn project(
    rows: &[Row<'_>],
    members: &[usize],
    key: RecordRef,
    kind: MemoryKind,
    title: String,
) -> Result<(MemoryRecord, Vec<RecordRef>), MemoryError> {
    let first = rows[*members.first().ok_or(MemoryError::Invalid)?].record;
    let mut evidence = BTreeSet::new();
    let mut participants = BTreeSet::new();
    let mut parents = Vec::with_capacity(members.len());
    let mut known = first.known;
    let mut valid = None;
    let mut dated = true;
    let mut confidence = first.confidence;
    let mut importance = first.importance;
    let mut sequence = 0;
    for &index in members {
        let r = rows[index].record;
        evidence.extend(r.evidence.iter().cloned());
        participants.extend(r.participants.iter().cloned());
        parents.push(r.key.clone());
        confidence = confidence.min(r.confidence);
        importance = importance.max(r.importance);
        sequence = sequence.max(r.sequence);
        known.from = known.from.max(r.known.from);
        known.until = known.until.into_iter().chain(r.known.until).min();
        if let Some(period) = r.valid {
            // An unbounded assertion gives a start, not a duration of experience.
            let end = period.until.or_else(|| period.from.checked_add(1));
            let bounds = valid.get_or_insert(Period {
                from: period.from,
                until: end,
            });
            bounds.from = bounds.from.min(period.from);
            bounds.until = bounds.until.max(end);
        } else {
            dated = false;
        }
    }
    if evidence.len() > 4096 {
        return Err(MemoryError::Budget);
    }
    let mut milestones = BTreeSet::from([members[0], *members.last().unwrap()]);
    for &index in members.iter().rev() {
        let member = &rows[index].member;
        if member.outcome || member.action.personal() {
            milestones.insert(index);
            if milestones.len() == 8 {
                break;
            }
        }
    }
    for &index in members {
        if milestones.len() >= 8 {
            break;
        }
        milestones.insert(index);
    }
    let mut lines = Vec::new();
    let mut citations = Vec::new();
    for index in milestones {
        let member = &rows[index].member;
        let label = member.action.label();
        let line = match &member.quote {
            Some(text) => format!("{label} {text:?}"),
            None => label.to_owned(),
        };
        citations.push(member.source.clone());
        lines.push(line);
    }
    let record = MemoryRecord {
        schema: CONTRACT,
        key,
        kind,
        title,
        body: lines.join("\n"),
        partition: first.partition.clone(),
        participants: participants.into_iter().collect(),
        claimant: None,
        subject: None,
        evidence: evidence.into_iter().collect(),
        parents,
        provenance: Provenance::Inference,
        confidence,
        importance,
        known,
        valid: if dated { valid } else { None },
        sequence,
        status: Status::Current,
    };
    record.validate()?;
    Ok((record, citations))
}

#[cfg(test)]
mod tests;
