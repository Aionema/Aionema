//! Deterministic identity reflection policy. The host resolves a complete,
//! authorized set of original decisions in one context at a fixed watermark.
//! It owns the maintenance wake, source versions, permissions and atomic charge.
//! An assessment is a proposal only. It grants no access or write capability.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const POLICY_VERSION: &str = "identity-reflection-v1";
const DAY_MS: i64 = 86_400_000;
const MIN_ROOTS: usize = 3;
const STEP_PPM: u32 = 500;
const DAY_PPM: u32 = 1_000;
const THIRTY_DAYS_PPM: u32 = 5_000;

/// A tendency to make this explicit choice in the supplied context.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Reply,
    Silence,
    Decline,
    Rest,
}

impl Choice {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::Silence => "silence",
            Self::Decline => "decline",
            Self::Rest => "rest",
        }
    }
}

/// The host checks a later, explicitly linked outcome. A follow-up
/// establishes interaction, not approval. An unresolved objection wins.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feedback {
    None,
    FollowUp,
    Counter,
}

/// One original, verified decision by the subject. Only the host may resolve
/// it. Exclude guesses from inactivity, imported claims, summaries and drafts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// Stable decision ID. Keep its references and revisions in the ledger.
    pub root: String,
    /// Stable independence key shared by copies, retellings and retries.
    pub origin: String,
    /// Logical time of the decision in milliseconds, never the forwarding time.
    pub at_ms: i64,
    pub choice: Choice,
    /// Confirmed receipt required for a reply.
    pub delivered: bool,
    pub feedback: Feedback,
    /// External pressure on the choice or the identity judgment.
    pub induced: bool,
}

/// A previously committed host cap in millionths. Charge each commit once
/// across the life, including commits that produced no measurable movement.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Charge {
    pub at_ms: i64,
    pub cap_ppm: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Eligible,
    Abstained,
    InvalidEvidence,
    Undelivered,
    Induced,
    Counterevidence,
    InsufficientRoots,
    InsufficientSpan,
    MissingFeedback,
    NoNewSupport,
    ClockRollback,
    InvalidCharge,
    DailyLimit,
    MonthlyLimit,
}

impl Reason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::Abstained => "abstained",
            Self::InvalidEvidence => "invalid_evidence",
            Self::Undelivered => "undelivered",
            Self::Induced => "induced",
            Self::Counterevidence => "counterevidence",
            Self::InsufficientRoots => "insufficient_roots",
            Self::InsufficientSpan => "insufficient_span",
            Self::MissingFeedback => "missing_feedback",
            Self::NoNewSupport => "no_new_support",
            Self::ClockRollback => "clock_rollback",
            Self::InvalidCharge => "invalid_charge",
            Self::DailyLimit => "daily_limit",
            Self::MonthlyLimit => "monthly_limit",
        }
    }
}

/// Root lists contain decision IDs in deterministic chronological order.
/// The host binds the proposition to its scope and retains all dependencies.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assessment {
    pub proposition: Option<Choice>,
    pub support: Vec<String>,
    pub counter: Vec<String>,
    /// Supporting decision IDs whose origins have never been consumed.
    pub novel: Vec<String>,
    /// Maximum proposed cap in millionths. The host must also enforce the
    /// frozen model's limit, revalidate and charge only the committed cap.
    pub cap_ppm: u32,
    pub reason: Reason,
}

/// Compute remaining allowance in (now - window, now]. Preserve every
/// existing debit at the same tick and fail closed on a reversed clock.
fn allowance(now_ms: i64, charges: &[Charge]) -> Result<u32, Reason> {
    if charges.iter().any(|c| c.at_ms > now_ms) {
        return Err(Reason::ClockRollback);
    }
    let mut day = DAY_PPM;
    let mut month = THIRTY_DAYS_PPM;
    for c in charges {
        if !(1..=STEP_PPM).contains(&c.cap_ppm) {
            return Err(Reason::InvalidCharge);
        }
        let age = now_ms.saturating_sub(c.at_ms);
        if age < DAY_MS {
            day = day.saturating_sub(c.cap_ppm);
        }
        if age < 30 * DAY_MS {
            month = month.saturating_sub(c.cap_ppm);
        }
    }
    match (day, month) {
        (0, _) => Err(Reason::DailyLimit),
        (_, 0) => Err(Reason::MonthlyLimit),
        _ => Ok(STEP_PPM.min(day).min(month)),
    }
}

impl Evidence {
    fn veto(&self) -> bool {
        self.induced
            || self.feedback == Feedback::Counter
            || (self.choice == Choice::Reply && !self.delivered)
    }
}

/// Assess the entire context, including contradictory decisions and feedback.
/// The host supplies consumed *origin* keys across all previous commits for
/// this judgment, independent of policy, wording or model version. Supply
/// life-wide charges across all contexts and the current logical time.
pub fn evaluate(
    now_ms: i64,
    evidence: &[Evidence],
    consumed: &BTreeSet<String>,
    charges: &[Charge],
) -> Assessment {
    let mut result = Assessment {
        proposition: None,
        support: vec![],
        counter: vec![],
        novel: vec![],
        cap_ppm: 0,
        reason: Reason::InvalidEvidence,
    };

    // An ID must have a single meaning at this source watermark.
    let mut roots = BTreeMap::new();
    for row in evidence {
        if row.root.trim().is_empty()
            || row.origin.trim().is_empty()
            || row.at_ms > now_ms
            || roots
                .insert(&row.root, row)
                .is_some_and(|prior| prior != row)
        {
            return result;
        }
    }

    // One vote per origin. Later copies cannot extend the observation span
    // or supply feedback for the earlier representative.
    let mut rows: Vec<_> = roots.into_values().collect();
    rows.sort_unstable_by_key(|row| (row.at_ms, &row.root));
    let mut seen = BTreeSet::new();
    let mut votes = BTreeMap::new();
    let mut representatives = vec![];
    for &row in &rows {
        if seen.insert(&row.origin) && !row.veto() {
            *votes.entry(row.choice).or_insert(0usize) += 1;
            representatives.push(row);
        }
    }
    // Never use enum order to break a tie or a majority to erase dissent.
    let peak = votes.values().max().copied().unwrap_or(0);
    let mut leaders = votes.into_iter().filter(|(_, n)| *n == peak);
    if let (Some((choice, _)), None) = (leaders.next(), leaders.next()) {
        result.proposition = Some(choice);
    }
    let agrees = |row: &Evidence| Some(row.choice) == result.proposition;
    for row in &rows {
        if row.veto() || !agrees(row) {
            result.counter.push(row.root.clone());
        }
    }
    representatives.retain(|row| agrees(row));
    for row in &representatives {
        result.support.push(row.root.clone());
        if !consumed.contains(&row.origin) {
            result.novel.push(row.root.clone());
        }
    }

    let span_ms = match representatives.as_slice() {
        [first, .., last] => last.at_ms.saturating_sub(first.at_ms),
        _ => 0,
    };
    // Check vetoes even on non-representative copies of an origin.
    result.reason = if rows.iter().any(|row| row.induced) {
        Reason::Induced
    } else if rows.iter().any(|row| row.feedback == Feedback::Counter) {
        Reason::Counterevidence
    } else if rows
        .iter()
        .any(|row| row.choice == Choice::Reply && !row.delivered)
    {
        Reason::Undelivered
    } else if result.proposition.is_none() {
        Reason::Abstained
    } else if !result.counter.is_empty() {
        Reason::Counterevidence
    } else if representatives.len() < MIN_ROOTS {
        Reason::InsufficientRoots
    } else if span_ms < DAY_MS {
        Reason::InsufficientSpan
    } else if !representatives
        .iter()
        .any(|row| row.feedback == Feedback::FollowUp)
    {
        Reason::MissingFeedback
    } else if result.novel.is_empty() {
        Reason::NoNewSupport
    } else {
        match allowance(now_ms, charges) {
            Ok(cap) => {
                result.cap_ppm = cap;
                Reason::Eligible
            }
            Err(reason) => reason,
        }
    };
    result
}

#[cfg(test)]
mod tests;
