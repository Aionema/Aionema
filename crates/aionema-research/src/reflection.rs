//! A frozen comparison of a recent-window rule and a source-aware reflection provider.
use super::{ManualClock, star_chart};
use aionema_life::{BirthProfile, Grant, Scope};
use aionema_runtime::store::{
    Ledger, Lifecycle,
    reflection::{Kind, Reflector, Report, Spec},
    reflection_rules::RuleReflector,
};
use aionema_runtime::{Event, EventKind, Gate, SourceKind};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

fn fact(id: &str, key: &str, text: &str, at: i64, scope: Scope, replaces: Option<&str>) -> Event {
    Event {
        version: 1,
        id: id.into(),
        scope,
        speaker: "aster".into(),
        platform_time: Some(at),
        text: text.into(),
        kind: EventKind::Statement {
            key: key.into(),
            replaces: replaces.map(str::to_owned),
            source: SourceKind::SelfReport,
        },
    }
}
pub(super) fn events() -> Vec<Event> {
    let group = star_chart::group();
    vec![
        fact(
            "chart-1",
            "star chart",
            "I will bring the red chart.",
            1,
            group.clone(),
            None,
        ),
        fact(
            "chart-2",
            "star chart",
            "I will bring the blue chart.",
            2,
            group.clone(),
            Some("chart-1"),
        ),
        fact(
            "place-1",
            "meeting place",
            "Meet at the south door.",
            3,
            group.clone(),
            None,
        ),
        fact(
            "place-2",
            "meeting place",
            "Meet at the west gate.",
            4,
            group.clone(),
            Some("place-1"),
        ),
        fact(
            "weather",
            "weather",
            "The cloud was low.",
            5,
            group.clone(),
            None,
        ),
        fact(
            "notebook",
            "notebook",
            "The notebook is green.",
            6,
            group.clone(),
            None,
        ),
        fact("scarf", "scarf", "The scarf is gray.", 7, group, None),
        fact(
            "private",
            "meeting place",
            "The private meeting is in the attic.",
            8,
            star_chart::private(),
            None,
        ),
    ]
}
pub(super) fn fixture(path: &Path) -> Result<Ledger, Box<dyn std::error::Error>> {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Aster".into(),
            source: "synthetic/reflection/v1".into(),
            grants: vec![
                Grant {
                    scope: star_chart::group(),
                    can_send: true,
                },
                Grant {
                    scope: star_chart::private(),
                    can_send: true,
                },
            ],
        },
        &ManualClock::at(0),
        Gate::Relevant,
    )?;
    db.transition(Lifecycle::Active, &ManualClock::at(0))?;
    for e in events() {
        let at = e.platform_time.unwrap();
        db.observe(e, &ManualClock::at(at))?;
    }
    Ok(db)
}
#[derive(Serialize)]
pub struct Score {
    pub supported_correct: usize,
    pub expected_answers: usize,
    pub correct_abstentions: usize,
    pub unsupported: usize,
}
#[derive(Serialize)]
pub struct Arm {
    pub jobs: Vec<Report>,
    pub score: Score,
}
#[derive(Serialize)]
pub struct Comparison {
    pub fixture_sha256: String,
    pub recent: Arm,
    pub evaluated: Arm,
}
// Full-text search returns candidates. A typed probe is answered only
// by its own source key in the selected scope.
fn by_key(
    state: &aionema_runtime::store::Snapshot,
    scope: &Scope,
    key: &str,
) -> Vec<aionema_runtime::Learned> {
    let id = format!("fact:{key}");
    state
        .consolidated(scope, key)
        .into_iter()
        .filter(|item| item.id == id)
        .collect()
}

fn arm(
    path: &Path,
    provider: &mut impl Reflector,
    all: bool,
) -> Result<Arm, Box<dyn std::error::Error>> {
    let mut db = fixture(path)?;
    let scope = star_chart::group();
    let clock = ManualClock::at(20);
    db.transition(Lifecycle::Sleeping, &clock)?;
    let objects: Vec<_> = db
        .snapshot()?
        .catalog(&scope)
        .into_iter()
        .map(|v| v.id)
        .collect();
    let mut jobs = vec![];
    let kinds: &[Kind] = if all {
        &[
            Kind::Consolidation,
            Kind::Counterfactual,
            Kind::Imagination,
            Kind::Autobiography,
        ]
    } else {
        &[Kind::Consolidation]
    };
    for (n, &kind) in kinds.iter().enumerate() {
        db.queue_reflection(
            &scope,
            Spec {
                id: format!("reflection-{n}"),
                kind,
                objects: objects.clone(),
                topic: "The club's observations and commitments".into(),
                max_passages: 2,
                expires_at: 1000,
            },
            &clock,
        )?;
        jobs.push(
            db.reflection_tick(&scope, &clock, provider)?
                .ok_or("missing job")?,
        );
    }
    db.transition(Lifecycle::Active, &clock)?;
    let s = db.snapshot()?;
    let mut score = Score {
        supported_correct: 0,
        expected_answers: 2,
        correct_abstentions: 0,
        unsupported: 0,
    };
    for (query, expected) in [
        (
            "star chart",
            Some(("chart-2", "I will bring the blue chart.")),
        ),
        ("meeting place", Some(("place-2", "Meet at the west gate."))),
        ("telescope", None),
    ] {
        let recalled = by_key(&s, &scope, query);
        match expected {
            Some((id, value))
                if recalled
                    .iter()
                    .any(|v| v.detail == value && v.evidence.iter().any(|e| e == id)) =>
            {
                score.supported_correct += 1
            }
            None if recalled.is_empty() => score.correct_abstentions += 1,
            _ if !recalled.is_empty() => score.unsupported += 1,
            _ => {}
        }
    }
    Ok(Arm { jobs, score })
}
pub fn compare(provider: &mut impl Reflector) -> Result<Comparison, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    Ok(Comparison {
        fixture_sha256: format!("{:x}", Sha256::digest(serde_json::to_vec(&events())?)),
        recent: arm(
            &dir.path().join("recent.db"),
            &mut RuleReflector::Recent,
            false,
        )?,
        evaluated: arm(&dir.path().join("test.db"), provider, true)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aionema_runtime::store::{
        StoreError,
        reflection::{Citation, Input, Layer, Passage},
        study::{Object, ResearchSpec},
    };
    use aionema_runtime::{ModelCall, TokenQuote};

    fn spec(id: &str, kind: Kind) -> Spec {
        Spec {
            id: id.into(),
            kind,
            topic: "the chart".into(),
            objects: vec!["fact:star chart".into()],
            max_passages: 1,
            expires_at: 1000,
        }
    }

    #[test]
    fn maintenance_is_local_idempotent_and_stops_with_the_life() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("idle.db");
        let mut db = fixture(&path).unwrap();
        let scope = star_chart::group();
        let clock = ManualClock::at(20);
        assert!(db.consolidate_if_changed(&scope, &clock).unwrap().is_some());
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        assert!(db.consolidate_if_changed(&scope, &clock).unwrap().is_none());
        db.transition(Lifecycle::Suspended, &clock).unwrap();
        assert!(matches!(
            db.consolidate_if_changed(&scope, &clock),
            Err(StoreError::Inactive)
        ));
        assert_eq!(db.reflections(&scope, &clock).unwrap().len(), 1);
    }
    #[test]
    fn four_layers_remain_distinct_and_extractive_recall_is_measured() {
        let dir = tempfile::tempdir().unwrap();
        let evaluated = arm(
            &dir.path().join("extracts"),
            &mut RuleReflector::Prioritized,
            true,
        )
        .unwrap();
        assert_eq!(
            format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&events()).unwrap())
            ),
            "817c67f21dc88a112b8f09bacd9008b3fdaf83bae6bdc3288c040fb49ecc35aa"
        );
        assert_eq!(evaluated.score.supported_correct, 2);
        assert_eq!(evaluated.score.correct_abstentions, 1);
        assert_eq!(evaluated.score.unsupported, 0);
        for (report, layer) in evaluated.jobs.iter().zip([
            Layer::Extract,
            Layer::Hypothesis,
            Layer::Fiction,
            Layer::SelfNarrative,
        ]) {
            assert!(
                report
                    .passages
                    .iter()
                    .all(|p| p.layer == layer && !p.evidence.iter().any(|e| e == "private"))
            );
            assert!(report.model.as_ref().unwrap().usage.total.unwrap() > 0);
        }
    }

    struct Invalid(bool);
    impl Reflector for Invalid {
        fn name(&self) -> &str {
            "invalid-fixture"
        }
        fn generate(&mut self, i: &Input) -> Result<(Vec<Passage>, Option<ModelCall>), String> {
            let source = &i.materials[0];
            Ok((
                vec![Passage {
                    text: "An invented event.".into(),
                    citations: vec![Citation {
                        item: source.id.clone(),
                        quote: if self.0 {
                            source.text.clone()
                        } else {
                            "invented source words".into()
                        },
                    }],
                }],
                None,
            ))
        }
    }
    #[test]
    fn an_interpretation_cannot_enter_factual_recall_and_made_up_quotes_fail() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = fixture(&dir.path().join("test.db")).unwrap();
        let clock = ManualClock::at(20);
        let scope = star_chart::group();
        db.queue_reflection(&scope, spec("inferred", Kind::Consolidation), &clock)
            .unwrap();
        let report = db
            .run_reflection(&scope, "inferred", &clock, &mut Invalid(true))
            .unwrap();
        assert_eq!(report.passages[0].layer, Layer::Interpretation);
        assert!(
            db.reflection_extracts(&scope, "inferred")
                .unwrap()
                .is_empty()
        );
        assert!(
            db.snapshot()
                .unwrap()
                .consolidated(&scope, "star chart")
                .is_empty()
        );
        db.queue_reflection(&scope, spec("bad", Kind::Consolidation), &clock)
            .unwrap();
        assert!(
            db.run_reflection(&scope, "bad", &clock, &mut Invalid(false))
                .is_err()
        );
        assert_eq!(db.reflection_status(&scope, "bad").unwrap(), "failed");
        assert!(
            db.snapshot()
                .unwrap()
                .memory()
                .current(&scope, "An invented event.")
                .is_none()
        );
    }

    #[test]
    fn cancellation_and_stopping_fence_inflight_and_queued_work() {
        struct Cancel(Ledger);
        impl Reflector for Cancel {
            fn name(&self) -> &str {
                "interleaved-fixture"
            }
            fn generate(&mut self, i: &Input) -> Result<(Vec<Passage>, Option<ModelCall>), String> {
                self.0.cancel_reflection(&i.scope, "running").unwrap();
                RuleReflector::Prioritized.generate(i)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let mut db = fixture(&path).unwrap();
        let clock = ManualClock::at(20);
        let scope = star_chart::group();
        db.queue_reflection(&scope, spec("running", Kind::Imagination), &clock)
            .unwrap();
        assert!(matches!(
            db.run_reflection(
                &scope,
                "running",
                &clock,
                &mut Cancel(Ledger::open(&path).unwrap())
            ),
            Err(StoreError::Stale)
        ));
        assert_eq!(
            db.reflection_status(&scope, "running").unwrap(),
            "cancelled"
        );
        db.queue_reflection(&scope, spec("waiting", Kind::Autobiography), &clock)
            .unwrap();
        db.transition(Lifecycle::Suspended, &clock).unwrap();
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        assert!(matches!(
            db.reflection_tick(&scope, &clock, &mut RuleReflector::Recent),
            Err(StoreError::Inactive)
        ));
        assert_eq!(
            db.reflection_status(&scope, "waiting").unwrap(),
            "cancelled"
        );
        db.transition(Lifecycle::Active, &clock).unwrap();
        assert!(
            db.reflection_tick(&scope, &clock, &mut RuleReflector::Recent)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn corrections_invalidate_and_erasure_covers_indices_snapshots_branches_and_retries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let mut db = fixture(&path).unwrap();
        let scope = star_chart::group();
        let clock = ManualClock::at(20);
        let multi = |id| Spec {
            objects: vec!["fact:star chart".into(), "fact:meeting place".into()],
            max_passages: 2,
            ..spec(id, Kind::Consolidation)
        };
        db.queue_reflection(&scope, multi("first"), &clock).unwrap();
        db.run_reflection(&scope, "first", &clock, &mut RuleReflector::Prioritized)
            .unwrap();
        assert_eq!(
            by_key(&db.snapshot().unwrap(), &scope, "star chart")[0].evidence,
            ["chart-2"]
        );
        assert_eq!(
            by_key(&db.snapshot().unwrap(), &scope, "meeting place").len(),
            1
        );
        let corrected = fact(
            "chart-3",
            "star chart",
            "I will bring the green chart.",
            21,
            scope.clone(),
            Some("chart-2"),
        );
        let clock = ManualClock::at(21);
        db.observe(corrected.clone(), &clock).unwrap();
        assert_eq!(
            db.reflection_status(&scope, "first").unwrap(),
            "invalidated"
        );
        assert!(
            db.snapshot()
                .unwrap()
                .consolidated(&scope, "star chart")
                .is_empty()
        );
        assert!(
            db.snapshot()
                .unwrap()
                .consolidated(&scope, "meeting place")
                .is_empty()
        );
        db.queue_reflection(&scope, multi("updated"), &clock)
            .unwrap();
        db.run_reflection(&scope, "updated", &clock, &mut RuleReflector::Recent)
            .unwrap();
        assert_eq!(
            by_key(&db.snapshot().unwrap(), &scope, "meeting place").len(),
            1
        );
        let cp = db.checkpoint().unwrap();
        let research = db
            .begin_research(
                ResearchSpec {
                    operator: "test".into(),
                    experiment: "erase".into(),
                    checkpoint: cp.revision(),
                    scope: scope.clone(),
                    objects: vec![Object::Memory("star chart".into())],
                    expires_at: 500,
                },
                &clock,
            )
            .unwrap();
        let branch = db.research_branch(&research, vec![], &clock).unwrap();
        let wall_rollback = ManualClock::at(10);
        let erased = db
            .erase_evidence(cp.birth().life_id, &scope, "chart-1", &wall_rollback)
            .unwrap();
        assert_eq!(erased.removed_observations, 3);
        assert_eq!(erased.removed_checkpoints, 1);
        assert_eq!(erased.removed_reflections, 2);
        assert_eq!(erased.removed_research_sessions, 1);
        assert_eq!(erased.external_backups, "unverified");
        assert!(db.preview_trial(&branch, "stale?", &clock).is_err());
        assert!(db.load_checkpoint(cp.revision()).unwrap().is_none());
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        assert!(
            db.snapshot()
                .unwrap()
                .memory()
                .current(&scope, "star chart")
                .is_none()
        );
        assert!(
            db.snapshot()
                .unwrap()
                .consolidated(&scope, "star chart")
                .is_empty()
        );
        assert!(
            db.snapshot()
                .unwrap()
                .memory()
                .current(&star_chart::private(), "meeting place")
                .is_some()
        );
        assert!(
            db.snapshot()
                .unwrap()
                .consolidated(&scope, "meeting place")
                .is_empty()
        );
        assert_eq!(
            db.snapshot()
                .unwrap()
                .memory()
                .current(&scope, "meeting place")
                .unwrap()
                .event,
            "place-2"
        );
        assert!(db.observe(corrected, &clock).is_err());
        assert!(
            db.erase_evidence(cp.birth().life_id, &scope, "chart-2", &wall_rollback)
                .unwrap()
                .already_erased
        );
    }

    #[test]
    fn a_background_quota_is_reserved_once_and_is_independent_of_online_tokens() {
        struct Count(usize);
        impl Reflector for Count {
            fn name(&self) -> &str {
                "count"
            }
            fn quote(&self, i: &Input) -> Result<TokenQuote, String> {
                RuleReflector::Recent.quote(i)
            }
            fn generate(&mut self, i: &Input) -> Result<(Vec<Passage>, Option<ModelCall>), String> {
                self.0 += 1;
                RuleReflector::Recent.generate(i)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut db = fixture(&dir.path().join("test.db")).unwrap();
        let clock = ManualClock::at(20);
        let scope = star_chart::group();
        let mut limits = crate::attention::limits(4000);
        limits.background_jobs_per_day = 1;
        limits.background_tokens_per_day = 1000;
        db.configure_attention(
            aionema_runtime::store::attention::Policy::Relevant,
            limits,
            &clock,
        )
        .unwrap();
        let mut counter = Count(0);
        db.queue_reflection(&scope, spec("one", Kind::Consolidation), &clock)
            .unwrap();
        db.run_reflection(&scope, "one", &clock, &mut counter)
            .unwrap();
        db.run_reflection(&scope, "one", &clock, &mut counter)
            .unwrap();
        db.queue_reflection(&scope, spec("two", Kind::Imagination), &clock)
            .unwrap();
        assert!(matches!(
            db.run_reflection(&scope, "two", &clock, &mut counter),
            Err(StoreError::Budget(_))
        ));
        assert_eq!(counter.0, 1);
        let day = &db.snapshot().unwrap().budget().unwrap().unwrap().days[&0];
        assert_eq!(day.tokens, 0);
        assert!(day.background_tokens > 0);
    }
}
