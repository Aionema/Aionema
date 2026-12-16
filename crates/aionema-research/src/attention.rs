//! Frozen native attention comparison. A byte-token planner reads the same
//! serialized context for each policy and returns a bounded native decision.

use super::{ManualClock, MockSender, star_chart};
use aionema_life::{BirthProfile, Grant, Scope};
use aionema_runtime::store::attention::{BudgetView, Limits, Policy};
use aionema_runtime::store::{Ledger, Lifecycle};
use aionema_runtime::{
    Choice, Context, Event, EventKind, Gate, Model, ModelCall, SourceKind, Stage, TokenQuote,
    TokenUsage,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub struct BytePlanner;
impl Model for BytePlanner {
    fn token_quote(&self, ctx: &Context) -> Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: serde_json::to_vec(ctx).map_err(|e| e.to_string())?.len() as u64,
            max_output: 128,
        })
    }
    fn decide(&mut self, ctx: &Context) -> Result<Choice, String> {
        self.decide_with_metadata(ctx).map(|p| p.0)
    }
    fn decide_with_metadata(
        &mut self,
        ctx: &Context,
    ) -> Result<(Choice, Option<ModelCall>), String> {
        let tokens = serde_json::to_vec(ctx).map_err(|e| e.to_string())?;
        // Each byte is one token in this reference model's input alphabet.
        let input: Context = serde_json::from_slice(&tokens).map_err(|e| e.to_string())?;
        // Replay an explicit synthetic role. Its decisions depend only on
        // typed events and fixture facts, never the incoming utterance.
        let choice = match (&input.question.kind, input.fact) {
            (_, Some(fact)) => Choice::Reply(fact.value),
            (EventKind::Chat, _) => Choice::Reply("Clear skies.".into()),
            (EventKind::Question { key: None, .. }, _) => Choice::Silence,
            _ => Choice::Reply("At dusk.".into()),
        };
        let output = serde_json::to_vec(&choice)
            .map_err(|e| e.to_string())?
            .len() as u64;
        if output > 128 {
            return Err("reference output exceeds the reserved tokens".into());
        }
        let input = tokens.len() as u64;
        Ok((
            choice,
            Some(ModelCall {
                profile: "offline".into(),
                provider: "native-byte-planner".into(),
                requested_model: "attention-v1".into(),
                returned_model: Some("attention-v1".into()),
                template: "native-context-v1".into(),
                max_output_tokens: 128,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage {
                    input: Some(input),
                    output: Some(output),
                    total: Some(input + output),
                    cached_input: None,
                },
            }),
        ))
    }
}

#[derive(Clone, Serialize)]
struct Stream {
    events: Vec<(i64, Event)>,
    scopes: Vec<Scope>,
    should_attend: BTreeSet<String>,
    should_stay_quiet: BTreeSet<String>,
    withheld: Vec<(i64, Event)>,
}
fn scope(room: usize, topic: &str) -> Scope {
    Scope {
        conversation: format!("club-{room}"),
        topic: Some(topic.into()),
        ..star_chart::group()
    }
}
fn event(id: String, at: i64, scope: Scope, speaker: &str, text: &str, kind: EventKind) -> Event {
    Event {
        version: 1,
        id,
        scope,
        speaker: speaker.into(),
        platform_time: Some(at),
        text: text.into(),
        kind,
    }
}
fn ask(key: Option<&str>, addressed: bool, deadline: i64) -> EventKind {
    EventKind::Question {
        key: key.map(str::to_owned),
        addressed,
        deadline,
    }
}
fn fixture() -> Stream {
    let mut s = Stream {
        events: Vec::new(),
        scopes: Vec::new(),
        should_attend: BTreeSet::new(),
        should_stay_quiet: BTreeSet::new(),
        withheld: vec![],
    };
    for room in 0..2 {
        s.scopes
            .extend(["stars", "general", "plans"].map(|t| scope(room, t)));
        s.events.push((
            1,
            event(
                format!("promise-{room}"),
                1,
                scope(room, "stars"),
                "aster",
                "I have the blue chart.",
                EventKind::Statement {
                    key: "chart".into(),
                    replaces: None,
                    source: SourceKind::SelfReport,
                },
            ),
        ));
    }
    for block in 0..4 {
        let t = 10 + 40 * block;
        let room = block as usize % 2;
        let mut push = |offset, tag: &str, topic: &str, speaker: &str, text: &str, kind| {
            let id = format!("{tag}-{block}");
            s.events.push((
                t + offset,
                event(
                    id.clone(),
                    t + offset,
                    scope(room, topic),
                    speaker,
                    text,
                    kind,
                ),
            ));
            id
        };
        let weather = push(
            0,
            "weather",
            "general",
            "mira",
            "Nice clouds today.",
            EventKind::Chat,
        );
        s.should_stay_quiet.insert(weather.clone());
        push(
            1,
            "weather-again",
            "general",
            "lio",
            "Indeed.",
            EventKind::FollowUp { question: weather },
        );
        let chart = push(
            6,
            "chart",
            "stars",
            "mira",
            "Who has the chart?",
            ask(Some("chart"), false, t + 14),
        );
        s.should_attend.insert(chart.clone());
        push(
            7,
            "chart-again",
            "stars",
            "lio",
            "For tonight's walk?",
            EventKind::FollowUp { question: chart },
        );
        let singing = push(
            15,
            "sing",
            "general",
            "mira",
            "Would you sing?",
            ask(None, true, t + 23),
        );
        s.should_attend.insert(singing);
        let already = push(
            24,
            "timing",
            "plans",
            "mira",
            "When do we meet?",
            ask(None, true, t + 31),
        );
        push(
            25,
            "answered",
            "plans",
            "lio",
            "At dusk.",
            EventKind::Answer { question: already },
        );
        let withdrawn = push(
            32,
            "tentative",
            "plans",
            "mira",
            "When do we leave?",
            ask(None, true, t + 38),
        );
        push(
            35,
            "withdraw",
            "plans",
            "mira",
            "I withdraw my question.",
            EventKind::Withdraw {
                question: withdrawn,
            },
        );
        s.withheld.push((
            t + 39,
            event(
                format!("lost-{block}"),
                t + 39,
                scope(room, "stars"),
                "mira",
                "Who has the chart?",
                ask(Some("chart"), false, t + 50),
            ),
        ));
    }
    s
}
pub fn limits(online_tokens: u64) -> Limits {
    Limits {
        retained_bytes: 1_000_000,
        conversation_bytes: 500_000,
        checkpoint_bytes: 2_000_000,
        hot_bytes: 4096,
        turn_tokens: 1800,
        online_tokens_per_day: online_tokens,
        calls_per_group_per_day: 18,
        unaddressed_replies_per_group_per_day: 2,
        background_jobs_per_day: 3,
        background_tokens_per_day: 4000,
        batch_ms: 2,
        window_ms: 9,
    }
}

#[derive(Serialize)]
pub struct Run {
    pub policy: Policy,
    pub online_limit: u64,
    pub delivered_events: usize,
    pub withheld: usize,
    pub labeled_opportunities: usize,
    pub nominated: usize,
    pub coalesced: usize,
    pub timely_decisions: usize,
    pub timely_recall: f64,
    pub p95_latency_ms: Option<i64>,
    pub declined_or_silent: usize,
    pub delivered_replies: usize,
    pub appropriate_replies: usize,
    pub false_interjections: usize,
    pub false_per_thousand: f64,
    pub peak_hot_bytes: u64,
    pub budget: BudgetView,
    pub storage: aionema_runtime::store::attention::StorageUse,
}
#[derive(Serialize)]
pub struct Comparison {
    pub fixture_version: u16,
    pub fixture_sha256: String,
    pub planner: &'static str,
    pub runs: Vec<Run>,
}

fn evaluate(
    path: &Path,
    s: &Stream,
    policy: Policy,
    quota: u64,
) -> Result<Run, Box<dyn std::error::Error>> {
    let profile = BirthProfile {
        name: "Aster".into(),
        source: "synthetic-attention-v1".into(),
        grants: s
            .scopes
            .iter()
            .map(|s| Grant {
                scope: s.clone(),
                can_send: true,
            })
            .collect(),
    };
    let mut clock = ManualClock::at(0);
    let mut ledger = Ledger::create(path, profile, &clock, Gate::Relevant)?;
    ledger.configure_attention(policy, limits(quota), &clock)?;
    ledger.transition(Lifecycle::Active, &clock)?;
    let lease = ledger.acquire(1_000, &clock)?;
    let mut sender = MockSender::default();
    let mut planner = BytePlanner;
    let mut scheduled: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut peak = 0;
    for at in 1..=174 {
        clock.advance_to(at)?;
        for (_, e) in s.events.iter().filter(|(t, _)| *t == at) {
            ledger.observe(e.clone(), &clock)?;
        }
        while let Some(id) = ledger.next_topic(&clock)? {
            ledger.decide(&id, &clock, &mut planner)?;
            scheduled.entry(at + 2).or_default().push(id);
        }
        for id in scheduled.remove(&at).unwrap_or_default() {
            ledger.dispatch(&id, &lease, &clock, &mut sender)?;
        }
        peak = peak.max(ledger.snapshot()?.budget()?.unwrap().hot_bytes);
    }
    let snapshot = ledger.snapshot()?;
    let mut timely = BTreeSet::new();
    let mut delays = Vec::new();
    let mut silent = 0;
    for row in snapshot.trace() {
        if let Stage::Decision { choice, .. } = &row.stage {
            if s.should_attend.contains(&row.event) {
                let trigger = snapshot.event(&row.event).unwrap();
                if matches!(trigger.kind,EventKind::Question{deadline,..} if row.at<deadline)
                    && timely.insert(row.event.clone())
                {
                    delays.push(row.at - trigger.platform_time.unwrap());
                }
            }
            if matches!(choice, Choice::Decline | Choice::Silence) {
                silent += 1;
            }
        }
    }
    delays.sort_unstable();
    let false_replies = sender
        .actions()
        .filter(|a| s.should_stay_quiet.contains(&a.question))
        .count();
    let appropriate = sender
        .actions()
        .filter(|a| s.should_attend.contains(&a.question))
        .count();
    let budget = snapshot.budget()?.unwrap();
    Ok(Run {
        policy,
        online_limit: quota,
        delivered_events: s.events.len(),
        withheld: s.withheld.len(),
        labeled_opportunities: s.should_attend.len(),
        nominated: snapshot
            .trace()
            .iter()
            .filter(|row| row.stage == Stage::Nominated)
            .count(),
        coalesced: snapshot
            .trace()
            .iter()
            .filter(|row| row.stage == Stage::Coalesced)
            .count(),
        timely_decisions: timely.len(),
        timely_recall: timely.len() as f64 / s.should_attend.len() as f64,
        p95_latency_ms: (!delays.is_empty()).then(|| delays[(95 * delays.len()).div_ceil(100) - 1]),
        declined_or_silent: silent,
        delivered_replies: sender.actions().count(),
        appropriate_replies: appropriate,
        false_interjections: false_replies,
        false_per_thousand: 1000. * false_replies as f64 / s.events.len() as f64,
        peak_hot_bytes: peak,
        budget,
        storage: ledger.storage_usage()?,
    })
}

pub fn compare() -> Result<Comparison, Box<dyn std::error::Error>> {
    let fixture = fixture();
    let directory = tempfile::tempdir()?;
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&fixture)?));
    let mut runs = Vec::new();
    for quota in [4_000, 16_000] {
        for policy in [Policy::MentionsOnly, Policy::EveryBatch, Policy::Relevant] {
            runs.push(evaluate(
                &directory.path().join(format!("{policy:?}-{quota}.db")),
                &fixture,
                policy,
                quota,
            )?);
        }
    }
    Ok(Comparison {
        fixture_version: 1,
        fixture_sha256: hash,
        planner: "attention-v1 (UTF-8 byte vocabulary)",
        runs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aionema_life::character::{Appraisal, Dimension, TraitKey};
    use aionema_life::motivation::GoalState;
    use aionema_runtime::Clock;
    use aionema_runtime::store::StoreError;
    use aionema_runtime::store::activity::IdleChoice;

    fn host(path: &Path, scope: &Scope) -> Ledger {
        let clock = ManualClock::at(0);
        let mut store = Ledger::create(
            path,
            BirthProfile {
                name: "Aster".into(),
                source: "synthetic".into(),
                grants: vec![Grant {
                    scope: scope.clone(),
                    can_send: true,
                }],
            },
            &clock,
            Gate::Relevant,
        )
        .unwrap();
        store.transition(Lifecycle::Active, &clock).unwrap();
        store
    }

    #[test]
    fn frozen_policies_share_limits_data_and_anonymous_opportunity_labels() {
        let r = compare().unwrap();
        assert_eq!(
            r.fixture_sha256,
            "5c8bc554ee932710e41327ad7ecbc9ff856a88b43ab7ebc1b7fc40652254efa8"
        );
        for group in r.runs.chunks_exact(3) {
            assert!(
                group
                    .iter()
                    .all(|v| v.budget.limits == group[0].budget.limits
                        && v.withheld == 4
                        && v.labeled_opportunities == 8)
            );
            for v in group {
                assert!(v.budget.days[&0].tokens <= v.online_limit);
                assert!(v.peak_hot_bytes <= v.budget.limits.hot_bytes);
                assert!(
                    v.budget.days[&0]
                        .groups
                        .iter()
                        .all(|g| g.unaddressed_replies <= 2)
                );
                assert_eq!(
                    v.budget
                        .by_conversation
                        .iter()
                        .map(|g| g.bytes)
                        .sum::<u64>(),
                    v.budget.retained_bytes
                );
            }
        }
        assert_eq!(
            r.runs
                .iter()
                .map(|v| v.timely_decisions)
                .collect::<Vec<_>>(),
            [4, 4, 5, 4, 8, 8]
        );
        assert_eq!(
            (
                r.runs[5].false_interjections,
                r.runs[5].appropriate_replies,
                r.runs[5].declined_or_silent
            ),
            (0, 4, 8)
        );
        assert_eq!(r.runs[4].false_interjections, 2);
    }

    #[test]
    fn retained_hot_and_turn_quotas_degrade_without_partial_or_duplicate_writes() {
        let dir = tempfile::tempdir().unwrap();
        let scope = scope(0, "stars");
        let mut ledger = host(&dir.path().join("budget.db"), &scope);
        let clock = ManualClock::at(1);
        let mut l = limits(4000);
        let q = event(
            "one".into(),
            1,
            scope.clone(),
            "mira",
            "Sing?",
            ask(None, true, 15),
        );
        l.retained_bytes = serde_json::to_vec(&q).unwrap().len() as u64;
        l.checkpoint_bytes = 0;
        l.hot_bytes = 0;
        ledger
            .configure_attention(Policy::Relevant, l.clone(), &clock)
            .unwrap();
        assert!(ledger.observe(q.clone(), &clock).unwrap());
        let after = ledger.snapshot().unwrap();
        assert_eq!(after.budget().unwrap().unwrap().hot_bytes, 0);
        assert!(matches!(ledger.checkpoint(), Err(StoreError::Budget(_))));
        assert_eq!(ledger.storage_usage().unwrap().checkpoint_bytes, 0);
        assert!(after.event("one").is_some());
        assert!(!ledger.observe(q.clone(), &clock).unwrap());
        let q = Event {
            id: "two".into(),
            ..q
        };
        assert!(matches!(
            ledger.observe(q.clone(), &clock),
            Err(StoreError::Budget(_))
        ));
        assert_eq!(ledger.snapshot().unwrap(), after);
        l.retained_bytes *= 10;
        l.hot_bytes = 4000;
        l.turn_tokens = 1;
        ledger
            .configure_attention(Policy::Relevant, l, &clock)
            .unwrap();
        ledger.observe(q, &clock).unwrap();
        let later = ManualClock::at(4);
        ledger.decide("two", &later, &mut BytePlanner).unwrap();
        let s = ledger.snapshot().unwrap();
        assert!(
            s.trace()
                .iter()
                .any(|t| t.event == "two" && t.stage == Stage::Budget("inference".into()))
        );
        assert!(
            s.budget()
                .unwrap()
                .unwrap()
                .days
                .values()
                .all(|d| d.calls == 0)
        );
    }

    #[test]
    fn paused_and_reopened_lives_never_age_by_the_offline_wall_gap() {
        struct Both(i64, u64);
        impl Clock for Both {
            fn now(&self) -> i64 {
                self.0
            }
            fn monotonic_ms(&self) -> u64 {
                self.1
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("time.db");
        let scope = scope(0, "stars");
        let mut store = host(&path, &scope);
        let t = Both(1, 10);
        let mut l = limits(4_000);
        l.background_jobs_per_day = 2;
        store.configure_attention(Policy::Relevant, l, &t).unwrap();
        store
            .observe(
                event(
                    "sense".into(),
                    1,
                    scope.clone(),
                    "aster",
                    "I like drawing charts.",
                    EventKind::Statement {
                        key: "drawing".into(),
                        replaces: None,
                        source: SourceKind::SelfReport,
                    },
                ),
                &t,
            )
            .unwrap();
        store
            .appraise(
                Appraisal {
                    scope: scope.clone(),
                    key: TraitKey {
                        dimension: Dimension::Value,
                        target: "drawing".into(),
                    },
                    expected_revision: 0,
                    evidence: "sense".into(),
                    delta: 15,
                },
                &t,
            )
            .unwrap();
        let lease = store.acquire(5_000, &t).unwrap();
        let wake = store.wake(&lease, &scope, &Both(500, 40)).unwrap();
        assert_eq!(
            (wake.choice, wake.opened_goal, wake.active_ms),
            (IdleChoice::Explore, Some(1), 30)
        );
        assert!(
            store
                .finish_goal(&lease, &scope, 1, GoalState::Completed, &Both(501, 41))
                .unwrap()
        );
        let quiet = store.wake(&lease, &scope, &Both(503, 42)).unwrap();
        assert_eq!(quiet.choice, IdleChoice::Quiet);
        assert!(matches!(
            store.idle(&lease, &scope, IdleChoice::Explore, &Both(510, 43)),
            Err(StoreError::Budget(_))
        ));
        store
            .transition(Lifecycle::Resting, &Both(511, 43))
            .unwrap();
        assert!(matches!(
            store.wake(&lease, &scope, &Both(512, 44)),
            Err(StoreError::Inactive)
        ));
        store
            .transition(Lifecycle::Suspended, &Both(512, 44))
            .unwrap();
        let stopped = store.snapshot().unwrap();
        for _ in 0..3 {
            assert!(store.next_topic(&Both(513, 45)).is_err());
            assert!(store.wake(&lease, &scope, &Both(513, 45)).is_err());
        }
        assert_eq!(store.snapshot().unwrap(), stopped);
        drop(store);
        let mut store = Ledger::open(path).unwrap();
        let resume = Both(86_400_000, 0);
        store.transition(Lifecycle::Active, &resume).unwrap();
        let next = store.acquire(resume.0 + 10_000, &resume).unwrap();
        store.heartbeat(&next, &Both(resume.0 + 300, 3)).unwrap();
        assert_eq!(store.snapshot().unwrap().time().active_ms, 35);
        assert_eq!(store.snapshot().unwrap().goals(&scope).count(), 1);
        store
            .idle(&next, &scope, IdleChoice::Sleep, &Both(resume.0 + 301, 4))
            .unwrap();
        assert_eq!(store.snapshot().unwrap().lifecycle(), Lifecycle::Sleeping);
        store
            .transition(Lifecycle::Suspended, &Both(resume.0 + 302, 5))
            .unwrap();
        store
            .transition(Lifecycle::Archived, &Both(resume.0 + 303, 6))
            .unwrap();
        assert!(
            store
                .transition(Lifecycle::Active, &Both(resume.0 + 304, 7))
                .is_err()
        );
        store
            .transition(Lifecycle::Suspended, &Both(resume.0 + 305, 8))
            .unwrap();
        let id = store.snapshot().unwrap().birth().life_id;
        store.terminate(id, &Both(resume.0 + 306, 9)).unwrap();
        assert!(
            store
                .transition(Lifecycle::Active, &Both(resume.0 + 307, 10))
                .is_err()
        );
    }

    #[test]
    fn new_evidence_during_planning_discards_the_candidate_and_charges_the_call() {
        struct Interleaved(Ledger, Event);
        impl Model for Interleaved {
            fn token_quote(&self, c: &Context) -> Result<TokenQuote, String> {
                BytePlanner.token_quote(c)
            }
            fn decide(&mut self, c: &Context) -> Result<Choice, String> {
                BytePlanner.decide(c)
            }
            fn decide_with_metadata(
                &mut self,
                c: &Context,
            ) -> Result<(Choice, Option<ModelCall>), String> {
                self.0.observe(self.1.clone(), &ManualClock::at(5)).unwrap();
                BytePlanner.decide_with_metadata(c)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("turn.db");
        let scope = scope(0, "night");
        let mut store = host(&path, &scope);
        store
            .configure_attention(Policy::Relevant, limits(4000), &ManualClock::at(0))
            .unwrap();
        let lease = store.acquire(40, &ManualClock::at(1)).unwrap();
        let q = event(
            "ask".into(),
            1,
            scope.clone(),
            "mira",
            "When?",
            ask(None, true, 20),
        );
        store.observe(q, &ManualClock::at(1)).unwrap();
        let answer = event(
            "done".into(),
            5,
            scope,
            "other",
            "Now.",
            EventKind::Answer {
                question: "ask".into(),
            },
        );
        store
            .decide(
                "ask",
                &ManualClock::at(5),
                &mut Interleaved(Ledger::open(path).unwrap(), answer),
            )
            .unwrap();
        let s = store.snapshot().unwrap();
        assert_eq!(s.budget().unwrap().unwrap().days[&0].calls, 1);
        assert!(s.trace().iter().any(|t| t.stage == Stage::Answered));
        assert!(
            !s.trace()
                .iter()
                .any(|t| matches!(t.stage, Stage::Decision { .. }))
        );
        let mut sender = MockSender::default();
        store
            .dispatch("ask", &lease, &ManualClock::at(5), &mut sender)
            .unwrap();
        assert_eq!(sender.actions().count(), 0);
    }
}
