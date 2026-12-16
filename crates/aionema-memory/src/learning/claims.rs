//! Rebuild personal assertions from authorized catalog versions in receipt order.
//! A display name is never an identity. The host supplies one life and branch
//! and checks every contributing source before projecting or resolving accounts.
use super::{Basis, Kind, Learned};
use aionema_life::Scope;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// One proposed fact about the authenticated author. Third-party reports
/// retain that author as claimant and never choose a target account here.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonFact {
    pub predicate: Predicate,
    pub value: String,
    pub positive: bool,
    #[serde(default)]
    pub third_party: bool,
    #[serde(default)]
    pub correction: bool,
}

impl PersonFact {
    pub(super) fn valid_for(&self, quote: &str) -> bool {
        !self.value.trim().is_empty()
            && self.value.chars().count() <= 512
            && quote.contains(&self.value)
            && !(self.third_party && self.correction)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Predicate {
    Name,
    Residence,
    Preference,
    Skill,
    Occupation,
    Opinion,
    Statement,
}

impl Predicate {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Residence => "residence",
            Self::Preference => "preference",
            Self::Skill => "skill",
            Self::Occupation => "occupation",
            Self::Opinion => "opinion",
            Self::Statement => "statement",
        }
    }

    fn single(self) -> bool {
        matches!(self, Self::Name | Self::Residence | Self::Occupation)
    }
}

/// A version can contain multiple clauses in an older catalog. Part is zero-based.
#[derive(Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ClaimRef {
    pub id: String,
    pub version: u64,
    pub part: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub source: ClaimRef,
    pub scope: Scope,
    pub subject: Option<String>,
    pub claimant: Option<String>,
    pub observer: Option<String>,
    pub predicate: Predicate,
    pub value: String,
    pub positive: bool,
    pub basis: Basis,
    pub evidence: Vec<String>,
    pub valid_from: Option<i64>,
    pub valid_until: Option<i64>,
    pub recorded_at: i64,
    pub retired_at: Option<i64>,
    pub conflicts: Vec<ClaimRef>,
}

impl Claim {
    pub fn is_current(&self) -> bool {
        self.valid_until.is_none() && self.retired_at.is_none()
    }

    /// Missing attribution is unresolved, even with no visible opposing source.
    pub fn disputed(&self) -> bool {
        self.subject.is_none() || !self.conflicts.is_empty()
    }

    pub(super) fn quotation(&self, item: &Learned) -> Option<Learned> {
        let mut row = item.clone();
        if item.claims.len() > 1 {
            let fact = item.claims.get(self.source.part as usize)?;
            row.detail = fact.value.clone();
            row.claims = vec![fact.clone()];
        }
        Some(row)
    }

    fn applicable(&self, valid: i64, known: i64) -> bool {
        self.recorded_at <= known
            && self.retired_at.is_none_or(|t| known < t)
            && self.valid_from.is_some_and(|t| t <= valid)
            && self.valid_until.is_none_or(|t| valid < t)
    }
}

/// Optional event metadata held by the host. A historical archive can have
/// a source clock distinct from the host's receipt and an unknown speaker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimContext {
    pub recorded_at: i64,
    pub valid_from: Option<i64>,
    pub subject: Option<String>,
    pub claimant: Option<String>,
    pub observer: Option<String>,
}

impl From<&Learned> for ClaimContext {
    fn from(item: &Learned) -> Self {
        let speaker = (!item.speaker.trim().is_empty()).then(|| item.speaker.clone());
        let direct = matches!(
            item.basis,
            Basis::SelfReport | Basis::Observation | Basis::Continued
        );
        Self {
            recorded_at: item.at,
            valid_from: matches!(item.basis, Basis::SelfReport | Basis::Observation)
                .then_some(item.at),
            subject: if direct { speaker.clone() } else { None },
            claimant: (direct || item.basis == Basis::ThirdPartyClaim)
                .then_some(speaker)
                .flatten(),
            observer: None,
        }
    }
}

/// Use the catalog clock for native, present-tense reports. For imports, use
/// `claims_with` and supply the actual host receipt and verified source time.
pub fn claims<'a>(visible: impl IntoIterator<Item = &'a Learned>) -> Vec<Claim> {
    claims_with(visible, |item| ClaimContext::from(item))
}

pub fn claims_with<'a>(
    visible: impl IntoIterator<Item = &'a Learned>,
    metadata: impl FnMut(&Learned) -> ClaimContext,
) -> Vec<Claim> {
    compile(visible, metadata, None)
}

/// Rebuild the knowledge prefix before calculating effective intervals and
/// disputes. A future revision must not disclose even its timestamp here.
pub fn claims_as_of<'a>(
    visible: impl IntoIterator<Item = &'a Learned>,
    valid_at: i64,
    known_at: i64,
) -> Vec<Claim> {
    claims_as_of_with(visible, valid_at, known_at, |item| ClaimContext::from(item))
}

pub fn claims_as_of_with<'a>(
    visible: impl IntoIterator<Item = &'a Learned>,
    valid_at: i64,
    known_at: i64,
    metadata: impl FnMut(&Learned) -> ClaimContext,
) -> Vec<Claim> {
    compile(visible, metadata, Some((valid_at, known_at)))
}

#[derive(Eq, PartialEq, Hash)]
struct Slot {
    scope: Scope,
    subject: String,
    predicate: Predicate,
    value: Option<String>,
}

impl Slot {
    fn of(claim: &Claim) -> Option<Self> {
        Some(Self {
            scope: claim.scope.clone(),
            subject: claim.subject.clone()?,
            predicate: claim.predicate,
            value: (!claim.predicate.single()).then(|| claim.value.to_lowercase()),
        })
    }
}

fn compile<'a>(
    visible: impl IntoIterator<Item = &'a Learned>,
    mut metadata: impl FnMut(&Learned) -> ClaimContext,
    cutoff: Option<(i64, i64)>,
) -> Vec<Claim> {
    let mut out: Vec<Claim> = Vec::new();
    let mut seen = HashSet::new();
    let mut last: HashMap<_, std::ops::Range<usize>> = HashMap::new();
    let mut active: HashMap<Slot, Vec<usize>> = HashMap::new();
    for item in visible {
        if item.kind != Kind::Person
            || !item.valid_claims()
            || item.evidence.is_empty()
            || item.detail.trim().is_empty()
        {
            continue;
        }
        let mut context = metadata(item);
        if cutoff.is_some_and(|(_, known)| context.recorded_at > known)
            || !seen.insert((&item.scope, &item.id, item.version))
        {
            continue;
        }
        let key = (&item.scope, &item.id);
        // A legacy profile is a statement of record. Never infer additional
        // predicates by rereading its free text during projection or import.
        let mut spans = item.claims.clone();
        if spans.is_empty() {
            spans.push(PersonFact {
                predicate: Predicate::Statement,
                value: item.detail.clone(),
                positive: true,
                third_party: item.basis == Basis::ThirdPartyClaim,
                correction: false,
            });
        }
        let edit = item.basis == Basis::ResearchEdit;
        let mut effective = context.valid_from;
        if let Some(previous) = last
            .get(&key)
            .filter(|r| edit && out[r.start].source.version.checked_add(1) == Some(item.version))
        {
            // A maintenance action corrects the addressed version in place.
            // Other clauses in an old, mixed profile's earlier versions survive.
            for index in previous.clone() {
                let prior = &mut out[index];
                prior.retired_at = Some(context.recorded_at);
                context.subject = prior.subject.clone();
                if spans.len() == 1 && previous.len() == 1 {
                    effective = effective.or(prior.valid_from);
                    if item.claims.is_empty() {
                        spans[0].predicate = prior.predicate;
                    }
                }
            }
        }
        let start = out.len();
        for (part, span) in spans.into_iter().enumerate() {
            let claim = Claim {
                source: ClaimRef {
                    id: item.id.clone(),
                    version: item.version,
                    part: part as u32,
                },
                scope: item.scope.clone(),
                subject: if span.third_party && item.basis != Basis::ThirdPartyClaim {
                    None
                } else {
                    context.subject.clone()
                },
                claimant: context.claimant.clone(),
                observer: context.observer.clone(),
                predicate: span.predicate,
                value: span.value.to_owned(),
                positive: span.positive,
                basis: item.basis,
                evidence: item.evidence.clone(),
                valid_from: effective,
                valid_until: None,
                recorded_at: context.recorded_at,
                retired_at: None,
                conflicts: vec![],
            };
            // Only a quoted correction can replace a different preference.
            if span.correction && !claim.predicate.single() && claim.basis == Basis::SelfReport {
                if let Some(prior) = last.get(&key) {
                    for index in prior.clone() {
                        let old = &mut out[index];
                        if old.is_current()
                            && old.basis == Basis::SelfReport
                            && old.predicate == claim.predicate
                            && old.claimant == claim.claimant
                        {
                            if effective
                                .zip(old.valid_from)
                                .is_some_and(|(to, from)| to >= from)
                            {
                                old.valid_until = effective;
                            } else {
                                old.retired_at = Some(context.recorded_at);
                            }
                        }
                    }
                }
            }
            if let Some(slot) = Slot::of(&claim) {
                let candidates = active.entry(slot).or_default();
                candidates.retain(|&index| {
                    let old = &mut out[index];
                    if !old.is_current() {
                        return false;
                    }
                    // Only a new statement by the original claimant can
                    // change that person's account. A guess cannot do so.
                    let direct = matches!(claim.basis, Basis::SelfReport | Basis::Observation)
                        && matches!(old.basis, Basis::SelfReport | Basis::Observation)
                        && claim.claimant.is_some()
                        && claim.claimant == old.claimant;
                    if direct && old.evidence == claim.evidence {
                        // Two incompatible clauses of the same utterance have
                        // equal standing. Keep both as opposing evidence.
                        return true;
                    }
                    if direct {
                        if let Some(since) = effective {
                            if old.valid_from.is_some_and(|from| from <= since) {
                                old.valid_until = Some(since);
                            } else if span.correction {
                                old.retired_at = Some(context.recorded_at);
                            }
                        } else if span.correction {
                            old.retired_at = Some(context.recorded_at);
                        }
                    }
                    old.is_current()
                });
                candidates.push(out.len());
            }
            out.push(claim);
        }
        last.insert(key, start..out.len());
    }
    if let Some((valid, known)) = cutoff {
        out.retain(|claim| claim.applicable(valid, known));
    }
    active.clear();
    for index in 0..out.len() {
        let (previous, next) = out.split_at_mut(index);
        let claim = &mut next[0];
        if cutoff.is_none() && !claim.is_current() {
            continue;
        }
        if let Some(slot) = Slot::of(claim) {
            let peers = active.entry(slot).or_default();
            for &other in peers.iter() {
                let old = &mut previous[other];
                let same = claim.value.to_lowercase() == old.value.to_lowercase();
                if (same && claim.positive != old.positive)
                    || (!same && claim.predicate.single() && claim.positive && old.positive)
                {
                    old.conflicts.push(claim.source.clone());
                    claim.conflicts.push(old.source.clone());
                }
            }
            peers.push(index);
        }
    }
    out
}

/// A distinct preference is a new fact unless the planner explicitly
/// corrects the author's own referenced source and the host resolves it.
pub(super) fn same_slot(
    previous: &Learned,
    next: Option<&PersonFact>,
    detail: &str,
    corrected: Option<&str>,
) -> bool {
    let Some(next) = next else {
        return previous.basis == Basis::Inference && previous.detail == detail;
    };
    let [old] = previous.claims.as_slice() else {
        return false;
    };
    if previous.basis != Basis::SelfReport || next.third_party || old.predicate != next.predicate {
        return false;
    }
    if next.correction {
        return corrected.is_some_and(|id| previous.evidence.iter().any(|e| e == id));
    }
    old.predicate.single() || old.value.eq_ignore_ascii_case(&next.value)
}

#[cfg(test)]
mod tests;
