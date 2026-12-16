//! Purpose-bound, life-wide identity history. Only the maintenance worker
//! can submit a candidate. The owner can change future consent or revoke
//! prior use, but cannot supply a judgment, text, amount or neural state.
use super::*;
use aionema_life::Scope;
use aionema_memory::identity::{self as policy, Assessment, Charge, Choice, Reason};
use std::collections::BTreeSet;

mod control;
mod history;
mod sources;
#[cfg(feature = "ethos5m")]
mod worker;

pub use control::{Action, IdentityView};
#[cfg(feature = "ethos5m")]
pub use worker::{Maintenance, SignalInfo};

const COMMIT: &str = "identity_commit";
const PREPARE: &str = "identity_prepare";
const SETTINGS: &str = "identity_settings";
const FEATURE: &str = "aionema-daily-self-reflection-v1";
const DAY: i64 = 86_400_000;
const LIMIT: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    version: i64,
    // Changes to the effective trajectory also fence already claimed replies.
    epoch: i64,
    controlled: bool,
    sources: Vec<Permit>,
    pending: Option<Proposal>,
    decisions: Vec<Attempt>,
    history: Vec<Entry>,
}

/// Authorizes two uses together: independent self-reflection and persistent
/// personality. The room's ordinary chat grant alone confers neither.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Permit {
    scope: Scope,
    revision: i64,
    source_version: i64,
    after_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    scope: Scope,
    at: i64,
    key: String,
    reason: Reason,
    support: usize,
    counter: usize,
    novel: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    life: LifeId,
    id: String,
    anchor: String,
    at: i64,
    watermark: i64,
    permit: Permit,
    policy: String,
    feature: String,
    binding: String,
    assessment: Assessment,
    roots: Vec<sources::Root>,
}

/// Withdrawal removes all pointers, digests and readouts of the invalid
/// transition. An anonymous debit and one-way deduplication keys survive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    revision: i64,
    charge: Charge,
    spent: BTreeSet<String>,
    applied: Option<Applied>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Applied {
    proposal: Proposal,
    before: String,
    after: String,
    caps_bits: [u32; 3],
    dt_bits: u32,
    delta_bits: u64,
}

impl Journal {
    pub(super) fn empty(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn serial(&self) -> i64 {
        self.epoch
    }

    pub(super) fn isolate(&mut self) {
        self.pending = None;
        self.sources.clear();
        self.controlled = false;
        self.decisions.clear();
    }

    pub(super) fn replace_personality(&mut self, revision: i64, resume: bool) {
        if self.empty() {
            return;
        }
        self.version = revision;
        self.sources.clear();
        self.controlled = false;
        self.pending = None;
        self.decisions.clear();
        if !resume {
            self.invalidate(|_| true)
        }
    }

    pub(super) fn active(&self) -> usize {
        self.history.iter().filter(|e| e.applied.is_some()).count()
    }

    fn charges(&self) -> impl Iterator<Item = Charge> + '_ {
        self.history.iter().map(|e| e.charge)
    }

    fn invalidate(&mut self, matches: impl Fn(&Proposal) -> bool) {
        for entry in &mut self.history {
            if entry.applied.as_ref().is_some_and(|a| matches(&a.proposal)) {
                entry.applied = None;
            }
        }
        self.pending = None;
        self.decisions.clear();
    }
}

fn assess(life: LifeId, roots: &[sources::Root], now: i64, past: &[Entry]) -> Result<Assessment> {
    let used = past.iter().flat_map(|e| e.spent.iter().cloned()).collect();
    let charges: Vec<_> = past.iter().map(|e| e.charge).collect();
    let mut evidence = Vec::with_capacity(roots.len());
    for r in roots {
        let mut vote = r.evidence.clone();
        vote.origin = origin_key(life, &vote.origin)?;
        evidence.push(vote);
    }
    Ok(policy::evaluate(now, &evidence, &used, &charges))
}

fn origin_key(life: LifeId, origin: &str) -> Result<String> {
    archive::digest(&("identity-origin-v1", life, origin))
}

impl Proposal {
    fn key(&self) -> Result<String> {
        // A rephrased proposal, model swap or retry cannot mint more credit.
        let origins: BTreeSet<_> = self.roots.iter().map(|r| &r.evidence.origin).collect();
        archive::digest(&(
            "self-tick",
            self.life,
            "native",
            self.assessment.proposition,
            origins,
        ))
    }
    fn spent(&self) -> Result<BTreeSet<String>> {
        let fresh: BTreeSet<_> = self.assessment.novel.iter().collect();
        self.roots
            .iter()
            .filter(|r| fresh.contains(&r.evidence.root))
            .map(|r| origin_key(self.life, &r.evidence.origin))
            .collect()
    }
    fn cap(&self) -> f32 {
        self.assessment.cap_ppm as f32 / 1_000_000.0
    }
}

/// Resolve a complete bounded time window in one approved context. An
/// oversized cohort abstains instead of silently dropping counterexamples.
fn cohort<'a>(
    rows: impl Iterator<Item = (&'a Event, i64)>,
    permit: &Permit,
    at: i64,
) -> BTreeSet<String> {
    rows.filter(|(e, t)| {
        e.scope == permit.scope
            && *t > permit.after_ms
            && *t <= at
            && *t >= at.saturating_sub(30 * DAY)
    })
    .take(LIMIT + 1)
    .map(|(e, _)| e.id.clone())
    .collect()
}

#[cfg(test)]
mod tests;
