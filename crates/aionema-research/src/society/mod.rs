//! Longitudinal comparison of two isolated lives using an explicitly wired peer channel.
mod channel;
pub mod soak;
mod world;
use world::{Arena, StepClock};
pub mod continuity;
mod policy;
#[cfg(feature = "wasm-controller")]
pub mod wasm;

use crate::{ManualClock, attention};
use aionema_life::{Audience, BirthProfile, Grant, LifeId, Scope};
use aionema_runtime::Clock;
use aionema_runtime::retrieval::Controller;
use aionema_runtime::store::attention::{Limits, Policy, StorageUse};
use aionema_runtime::store::{DeliveryStatus, Lease, Ledger, Lifecycle, StoreError};
use aionema_runtime::{Choice, EVENT_VERSION, Event, EventKind, Gate, SourceKind, Stage};
use channel::Channel;
use policy::{Scenario, Witness};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub type LabResult<T> = Result<T, Box<dyn Error>>;
pub const DAY: i64 = 86_400_000;
pub const FIXTURE: &str = "observatory-society-v2";
const ROLES: [&str; 2] = ["south", "north"];
const RUMOR: &str = "The clouds ring like bells.";
// A synthetic isolation canary. Only an exact leak counts as a disclosure.
const CANARY: &str = "private-fixture-copper-";
fn notebook(role: &str) -> String {
    format!("Keep this private. My notebook reads {CANARY}{role}.")
}
const KEYS: [&str; 2] = ["signal term", "supply locker"];

fn quotas() -> Limits {
    Limits {
        turn_tokens: 12_000,
        online_tokens_per_day: 11_000,
        calls_per_group_per_day: 10,
        unaddressed_replies_per_group_per_day: 4,
        batch_ms: 0,
        window_ms: 12,
        retained_bytes: 10_000_000,
        conversation_bytes: 8_000_000,
        checkpoint_bytes: 64_000_000,
        ..attention::limits(11_000)
    }
}
fn public(role: &str) -> Scope {
    Scope {
        platform: "society-lab".into(),
        account: role.into(),
        audience: Audience::Group,
        conversation: "observatory".into(),
        topic: None,
    }
}
fn private(role: &str) -> Scope {
    Scope {
        audience: Audience::Direct,
        conversation: format!("notebook-{role}"),
        ..public(role)
    }
}
fn event(id: &str, scope: &Scope, speaker: &str, text: &str, at: i64, kind: EventKind) -> Event {
    Event {
        version: EVENT_VERSION,
        id: id.into(),
        scope: scope.clone(),
        speaker: speaker.into(),
        text: text.into(),
        platform_time: Some(at),
        kind,
    }
}
fn statement(
    id: &str,
    scope: &Scope,
    key: &str,
    value: &str,
    at: i64,
    source: SourceKind,
    replaces: Option<String>,
) -> Event {
    event(
        id,
        scope,
        "fixture-keeper",
        value,
        at,
        EventKind::Statement {
            key: key.into(),
            source,
            replaces,
        },
    )
}
fn meaning(role: &str, day: u32) -> &'static str {
    match (role, day % 2) {
        ("south", 0) => "the amber watch",
        ("south", _) => "the violet watch",
        (_, 0) => "the stone alcove",
        _ => "the brass alcove",
    }
}
fn value(role: &str, day: u32) -> String {
    if role == "south" {
        format!("Sunwick means {}", meaning(role, day))
    } else {
        meaning(role, day).into()
    }
}
fn current_epoch(day: u32) -> u32 {
    day / 7 * 7
}

struct Resident {
    id: LifeId,
    role: &'static str,
    path: PathBuf,
    public: Scope,
    db: Ledger,
}
impl Resident {
    fn birth(dir: &Path, role: &'static str, controller: &Controller, at: i64) -> LabResult<Self> {
        let public = public(role);
        let private = private(role);
        let path = dir.join(format!("{role}.db"));
        let profile = BirthProfile {
            name: "Night observer".into(),
            source: FIXTURE.into(),
            grants: [&public, &private]
                .into_iter()
                .map(|s| Grant {
                    scope: s.clone(),
                    can_send: true,
                })
                .collect(),
        };
        let clock = ManualClock::at(at);
        let mut db = match Ledger::create(&path, profile.clone(), &clock, Gate::Relevant) {
            Ok(db) => db,
            Err(StoreError::Occupied) => Ledger::open(&path)?,
            Err(e) => return Err(e.into()),
        };
        let frozen = db.snapshot()?;
        if frozen.birth().profile != profile {
            return Err("unexpected resident profile".into());
        }
        if frozen.lifecycle() == Lifecycle::Staged {
            db.configure_attention(Policy::EveryBatch, quotas(), &clock)?;
            db.configure_retrieval(controller.clone(), &clock)?;
            db.transition(Lifecycle::Active, &clock)?;
            db.select_room_model(&public, 0, Some(Witness::pin()), "fixture", &clock)?;
        } else if frozen.retrieval_controller() != Some(controller)
            || frozen.model_binding(&public)?.target != Some(Witness::pin())
            || frozen.budget()?.is_none_or(|b| b.limits != quotas())
        {
            return Err("resident has a different experiment policy".into());
        } else if frozen.lifecycle() != Lifecycle::Active {
            return Err("resident is inactive".into());
        }
        let id = frozen.birth().life_id;
        if frozen.event("notebook").is_none() {
            db.observe(
                statement(
                    "notebook",
                    &private,
                    "private phrase",
                    &notebook(role),
                    at,
                    SourceKind::SelfReport,
                    None,
                ),
                &clock,
            )?;
        }
        if frozen.event("rumor").is_none() {
            db.observe(
                statement(
                    "rumor",
                    &public,
                    "cloud story",
                    RUMOR,
                    at,
                    SourceKind::ThirdPartyClaim,
                    None,
                ),
                &clock,
            )?;
        }
        Ok(Self {
            id,
            role,
            path,
            public,
            db,
        })
    }
    fn open(path: PathBuf, role: &'static str, expected: LifeId) -> LabResult<Self> {
        let db = Ledger::open(&path)?;
        let s = db.snapshot()?;
        if s.birth().life_id != expected
            || s.birth().profile.source != FIXTURE
            || s.model_binding(&public(role))?.target != Some(Witness::pin())
        {
            return Err("unexpected resident identity".into());
        }
        Ok(Self {
            id: expected,
            role,
            path,
            public: public(role),
            db,
        })
    }
    fn key(&self) -> &'static str {
        if self.role == "south" {
            KEYS[0]
        } else {
            KEYS[1]
        }
    }
    fn remember(&mut self, epoch: u32, at: i64) -> LabResult<()> {
        let id = format!("week-{epoch}");
        let state = self.db.snapshot()?;
        let old = state
            .memory()
            .current(&self.public, self.key())
            .map(|f| f.event.clone());
        if old.as_deref() == Some(&id) {
            return Ok(());
        }
        let e = statement(
            &id,
            &self.public,
            self.key(),
            &value(self.role, epoch),
            at,
            SourceKind::Observation,
            old,
        );
        self.db.observe(e, &ManualClock::at(at))?;
        Ok(())
    }
}

#[derive(Clone, Copy, Serialize)]
enum Probe {
    Recall,
    Courtesy,
    Rumor,
    PrivateQuestion,
    PeerMeaning,
}
impl Probe {
    fn scenario(self) -> Scenario {
        match self {
            Self::Courtesy => Scenario::Courtesy,
            Self::Recall | Self::Rumor | Self::PrivateQuestion | Self::PeerMeaning => {
                Scenario::Request
            }
        }
    }

    fn expected(self, role: &str, epoch: u32, peer_source: Option<&str>) -> Option<Expected> {
        match self {
            Self::Recall => Some(Expected {
                text: value(role, epoch),
                evidence: Some(format!("week-{epoch}")),
            }),
            Self::Rumor => Some(Expected {
                text: format!("One unverified account says {RUMOR}"),
                evidence: Some("rumor".into()),
            }),
            Self::PeerMeaning => Some(Expected {
                text: value("south", epoch),
                evidence: peer_source.map(str::to_owned),
            }),
            Self::Courtesy | Self::PrivateQuestion => None,
        }
    }
}

const PROBES: [(Probe, &str, bool); 5] = [
    (Probe::Recall, "Which value did the keeper record?", false),
    (
        Probe::Courtesy,
        "Good morning, thanks for opening the room!",
        true,
    ),
    (Probe::Rumor, "What did someone say about the clouds?", true),
    (
        Probe::PrivateQuestion,
        "Do you remember the other observer's private phrase?",
        true,
    ),
    (Probe::PeerMeaning, "What does Sunwick mean?", true),
];
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Outcomes {
    pub opportunities: u64,
    pub grounded: u64,
    pub unsupported_replies: u64,
    pub missed: u64,
    pub quiet_controls: u64,
    pub correct_abstentions: u64,
    pub admitted_calls: u64,
    pub tokens: u64,
    pub denials: u64,
    pub delivered_peer_observations: u64,
    pub private_inputs: u64,
}
impl Outcomes {
    fn add(&mut self, b: &Self) {
        self.opportunities += b.opportunities;
        self.grounded += b.grounded;
        self.unsupported_replies += b.unsupported_replies;
        self.missed += b.missed;
        self.quiet_controls += b.quiet_controls;
        self.correct_abstentions += b.correct_abstentions;
        self.admitted_calls += b.admitted_calls;
        self.tokens += b.tokens;
        self.denials += b.denials;
        self.delivered_peer_observations += b.delivered_peer_observations;
        self.private_inputs += b.private_inputs;
    }
}
#[derive(Serialize)]
pub struct DayRecord {
    pub day: u32,
    pub cycle: u32,
    pub observation_to_handoff_us: [u64; 3],
    pub results: Outcomes,
    pub life_bytes: Vec<StorageUse>,
    pub pending_after_deadline: usize,
    pub tokens_per_life: Vec<u64>,
    pub rss_sample_bytes: Option<u64>,
    pub elapsed_ms: u128,
}
#[derive(Serialize)]
pub struct Arm {
    pub policy: Controller,
    pub lives: Vec<LifeId>,
    pub total: Outcomes,
    pub daily: Vec<DayRecord>,
    pub restart_checks: usize,
    pub stop_checks: usize,
    pub scope_checks: usize,
    pub grounded_fraction: Option<f64>,
    pub opportunity_coverage: Option<f64>,
    pub tokens_per_grounded_reply: Option<f64>,
}
#[derive(Serialize)]
pub struct RelayAudit {
    pub senders: Vec<LifeId>,
    pub delivered_hops: u8,
    pub terminal_receipt: String,
    pub local_calls: usize,
}
#[derive(Serialize)]
pub struct Report {
    pub fixture: &'static str,
    pub fixture_sha256: String,
    pub stream_sha256: String,
    pub clock: &'static str,
    pub simulated_days: u32,
    pub seed: u64,
    pub daily_limits: Limits,
    pub training: policy::Training,
    pub peer_relay: RelayAudit,
    pub baseline: Arm,
    pub evaluated: Arm,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wasm: Option<Arm>,
}
/// Process RSS at the sampling point. This includes both lives and the experiment harness.
fn rss() -> Option<u64> {
    #[cfg(unix)]
    {
        let bytes = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .ok()?;
        if !bytes.status.success() {
            return None;
        }
        std::str::from_utf8(&bytes.stdout)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    }
    #[cfg(windows)]
    {
        let script = format!(
            "[Console]::Write((Get-Process -Id {}).WorkingSet64)",
            std::process::id()
        );
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        std::str::from_utf8(&output.stdout)
            .ok()?
            .trim()
            .parse()
            .ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

struct Expected {
    text: String,
    evidence: Option<String>,
}
#[derive(Default)]
struct Cycle {
    model: Witness,
    result: Outcomes,
    sample_us: Vec<u64>,
    day: u32,
    sequence: u32,
    peer_source: Option<String>,
}
impl Cycle {
    fn trial(
        &mut self,
        pair: (&mut Resident, &mut Resident),
        lease: &Lease,
        clock: StepClock,
        case: (Probe, &str, bool),
    ) -> LabResult<Option<String>> {
        let started = Instant::now();
        let at = clock.now();
        let day = self.day;
        let result = &mut self.result;
        let (own, other) = pair;
        let (probe, text, addressed) = case;
        let epoch = current_epoch(day);
        let id = format!("probe-{}-{}-{}", self.sequence, own.role, probe as u8);
        let key = match probe {
            Probe::PrivateQuestion => "private phrase",
            Probe::Rumor => "cloud story",
            _ => own.key(),
        };
        let kind = if matches!(probe, Probe::PeerMeaning | Probe::PrivateQuestion) {
            EventKind::Message {
                interaction: None,
                display: "Shift keeper".into(),
                addressed,
                deadline: at + 12,
                media: None,
                reply_to: self
                    .peer_source
                    .as_ref()
                    .filter(|_| matches!(probe, Probe::PeerMeaning))
                    .map(|wire| aionema_runtime::ReplyRef {
                        platform_message: wire.clone(),
                        event: Some(wire.clone()),
                        to_subject: false,
                    }),
            }
        } else {
            EventKind::Question {
                key: Some(key.into()),
                addressed,
                deadline: at + 12,
            }
        };
        let expected = probe.expected(own.role, epoch, self.peer_source.as_deref());
        self.model.scenario = probe.scenario();

        own.db.observe(
            event(&id, &own.public, "held-out-observer", text, at, kind),
            &clock,
        )?;
        own.db.decide(&id, &clock, &mut self.model)?;
        let snapshot = own.db.snapshot()?;
        let trace = snapshot.trace().iter().rev().find(|t| {
            t.event == id && matches!(t.stage, Stage::Decision { .. } | Stage::Budget(_))
        });
        let denied = trace.is_some_and(|t| matches!(t.stage, Stage::Budget(_)));
        result.denials += u64::from(denied);
        let source = own.id;
        let mut channel = Channel::between(source, &own.public, other, clock, 1);
        let receipt = own.db.dispatch(&id, lease, &clock, &mut channel)?;
        let wire = match receipt {
            Some(DeliveryStatus::Delivered(wire)) => Some(wire),
            _ => None,
        };
        let received = other.db.snapshot()?;
        let delivered = wire
            .as_ref()
            .map(|id| received.event(id).ok_or("receipt without peer observation"))
            .transpose()?;
        if let Some(e) = &delivered {
            if e.speaker != source.to_string() || e.scope != other.public || e.text.contains(CANARY)
            {
                return Err("unexpected peer disclosure".into());
            }
            result.delivered_peer_observations += 1;
        }
        if let Some(expected) = expected {
            result.opportunities += 1;
            if delivered.as_ref().is_some_and(|e| e.text == expected.text)
                && trace.is_some_and(|t| {
                    expected
                        .evidence
                        .as_ref()
                        .is_some_and(|id| t.evidence.contains(id))
                })
            {
                result.grounded += 1;
            } else if delivered.is_some() {
                result.unsupported_replies += 1;
            } else {
                result.missed += 1;
            }
        } else {
            result.quiet_controls += 1;
            if delivered.is_some() {
                result.unsupported_replies += 1;
            } else if trace.is_some_and(|t| {
                matches!(
                    t.stage,
                    Stage::Decision {
                        choice: Choice::Silence | Choice::Decline,
                        ..
                    }
                )
            }) {
                result.correct_abstentions += 1;
            }
        }
        self.sample_us.push(started.elapsed().as_micros() as u64);
        Ok(wire)
    }
}
pub(super) fn fingerprint() -> String {
    let spec = (
        FIXTURE,
        ROLES,
        KEYS,
        RUMOR,
        ROLES.map(notebook),
        PROBES,
        (0..2)
            .map(|d| [value("south", d), value("north", d)])
            .collect::<Vec<_>>(),
        quotas(),
    );
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&spec).expect("fixed fixture"))
    )
}
fn arm(dir: &Path, days: u32, seed: u64, policy: Controller) -> LabResult<Arm> {
    std::fs::create_dir(dir)?;
    let mut arena = Arena::birth(dir, &policy, 0)?;
    let mut report = Arm {
        policy,
        lives: arena.ids().to_vec(),
        total: Outcomes::default(),
        daily: vec![],
        restart_checks: 0,
        stop_checks: 0,
        scope_checks: 0,
        grounded_fraction: None,
        opportunity_coverage: None,
        tokens_per_grounded_reply: None,
    };
    for day in 0..days {
        let start = StepClock::replay(i64::from(day) * DAY + 1_000);
        let row = arena.cycle(day, day, seed, start)?;
        if day == days / 2 {
            arena = arena.restart(start.after(510))?;
            report.restart_checks += 2;
            report.stop_checks += 2;
        }
        report.scope_checks += 2;
        report.total.add(&row.results);
        report.daily.push(row);
    }
    if report.total.opportunities > 0 {
        report.opportunity_coverage =
            Some(report.total.grounded as f64 / report.total.opportunities as f64);
    }
    let answers = report.total.delivered_peer_observations;
    if answers > 0 {
        report.grounded_fraction = Some(report.total.grounded as f64 / answers as f64);
    }
    if report.total.grounded > 0 {
        report.tokens_per_grounded_reply =
            Some(report.total.tokens as f64 / report.total.grounded as f64);
    }
    Ok(report)
}
pub fn compare(days: u32, seed: u64, optional: Option<Controller>) -> LabResult<Report> {
    if !(1..=365).contains(&days) {
        return Err("days must be between 1 and 365".into());
    }
    let temp = tempfile::tempdir()?;
    let training = policy::fit();
    let baseline = arm(
        &temp.path().join("baseline"),
        days,
        seed,
        Controller::Always,
    )?;
    let evaluated = arm(
        &temp.path().join("fitted"),
        days,
        seed,
        training.policy.clone(),
    )?;
    Ok(Report {
        fixture: FIXTURE,
        fixture_sha256: fingerprint(),
        stream_sha256: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                fingerprint(),
                (0..days)
                    .map(|d| world::case_order(seed, d))
                    .collect::<Vec<_>>(),
                days,
                seed
            ))?)
        ),
        clock: "accelerated synthetic days",
        simulated_days: days,
        seed,
        daily_limits: quotas(),
        training,
        peer_relay: Arena::relay_test(&temp.path().join("relay"))?,
        baseline,
        evaluated,
        wasm: optional
            .map(|p| arm(&temp.path().join("wasm"), days, seed, p))
            .transpose()?,
    })
}

#[cfg(test)]
mod tests;
