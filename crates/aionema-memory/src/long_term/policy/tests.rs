//! Small synthetic contract checks. All summaries are approved independently
//! from the stored source and no live state or external providers are involved.
use super::*;
use aionema_life::Audience;

fn part() -> Partition {
    Partition {
        life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap(),
        branch: "main".into(),
        scope: Scope {
            platform: "console".into(),
            account: "lab".into(),
            audience: Audience::Group,
            conversation: "synthetic".into(),
            topic: None,
        },
    }
}

fn request() -> RecallRequest {
    RecallRequest {
        authority: Authority {
            partition: part(),
            purpose: Purpose::Planning,
            authorization: 4,
            recipient: "planner".into(),
            index_generation: 3,
            watermark: 7,
        },
        operation: Operation::Search,
        trigger: Trigger::Explicit,
        query: "Where was the observatory?".into(),
        requester: "alice".into(),
        target: None,
        current_event: Some("question".into()),
        known_at: 1000,
        valid: None,
        historical: false,
        allow_media: false,
        budget: Budget::deep(2000),
    }
}

fn key(id: &str) -> RecordRef {
    RecordRef {
        id: id.into(),
        version: 1,
    }
}

fn record(id: &str) -> MemoryRecord {
    MemoryRecord {
        schema: CONTRACT,
        partition: part(),
        key: key(id),
        kind: MemoryKind::Semantic,
        title: "local title".into(),
        body: format!("private-source-{id}"),
        participants: vec!["alice".into()],
        subject: None,
        claimant: None,
        evidence: vec![EvidenceRef::new(
            format!("event-{id}"),
            Direction::Incoming,
            1,
        )],
        parents: vec![],
        provenance: Provenance::SelfReport,
        confidence: 9000,
        importance: 5000,
        valid: Some(Period {
            from: 0,
            until: None,
        }),
        known: Period {
            from: 0,
            until: None,
        },
        sequence: 1,
        status: Status::Current,
    }
}

fn hit(id: &str) -> Hit {
    Hit {
        key: key(id),
        strength: Some(9000),
    }
}

fn fixture(ids: &[&str]) -> (Vec<MemoryRecord>, Channels, Policy) {
    let rows = ids.iter().map(|id| record(id)).collect();
    let mut channels: Channels = Default::default();
    channels[1] = Some(ids.iter().map(|id| hit(id)).collect());
    let mut policy = Policy::default();
    for id in ids {
        policy
            .signals
            .insert(key(id), Signal::approved(format!("approved {id}")));
    }
    (rows, channels, policy)
}

fn run(q: &RecallRequest, rows: &[MemoryRecord], channels: &Channels, p: &Policy) -> Decision {
    select(q, &q.authority, rows, channels, p, 1000).unwrap()
}

fn keys(d: &Decision) -> Vec<RecordRef> {
    d.results.iter().map(|r| r.key.clone()).collect()
}

#[test]
fn weighted_rrf_uses_visible_one_based_ranks_and_keeps_missing_lanes_distinct() {
    let q = request();
    let (mut rows, mut channels, mut p) = fixture(&["a", "b", "hidden"]);
    rows[2].status = Status::Revoked;
    channels[1] = Some(vec![hit("hidden"), hit("a"), hit("a"), hit("b")]);
    channels[2] = Some(vec![hit("b")]);
    channels[3] = Some(vec![]);
    p.channel_weights = Some([0, 2, 4, 1, 0, 0, 0]);
    let mut d = run(&q, &rows, &channels, &p);
    assert_eq!(keys(&d), [key("b"), key("a")]);
    assert_eq!(
        d.trace.channels,
        [None, Some(2), Some(1), Some(0), None, None, None]
    );
    assert_eq!(
        d.trace.candidates[1].ranks,
        [None, Some(1), Some(0), Some(0), None, None, None]
    );
    let expected = (10_000.0_f64 * (2.0 / 62.0 + 4.0 / 61.0) / (7.0 / 61.0)).round() as u16;
    assert_eq!(d.scores[&key("b")].rrf, expected);
    assert!(!d.scores.contains_key(&key("hidden")));
    assert!(d.trace.candidates.iter().all(|c| !c.injected && !c.cited));
    d.mark_injected(&[key("b")]);
    assert!(d.trace.candidates[0].injected);
    assert!(!d.trace.candidates[1].injected);
    assert_eq!(
        d.trace.tokens as usize,
        serde_json::to_vec(&d.results.iter().map(|r| &r.item).collect::<Vec<_>>())
            .unwrap()
            .len()
    );
}

#[test]
fn a_decline_ambiguity_or_missing_permission_never_discloses_a_source() {
    let mut q = request();
    let (rows, channels, mut p) = fixture(&["a"]);
    p.signals
        .insert(key("a"), Signal::approved(rows[0].body.clone()));
    for text in ["☀", "unclassified input", "请勿推断", "أي نص"] {
        q.query = text.into();
        p.declined = false;
        assert_eq!(run(&q, &rows, &channels, &p).results.len(), 1);
        p.declined = true;
        let d = run(&q, &rows, &channels, &p);
        assert!(d.results.is_empty());
        assert_eq!(d.trace.empty, Some(EmptyReason::Declined));
        assert!(d.trace.candidates.is_empty());
    }
    p.declined = false;
    p.identity_ambiguous = true;
    assert_eq!(
        run(&q, &rows, &channels, &p).trace.empty,
        Some(EmptyReason::UncertainIdentity)
    );
    p.identity_ambiguous = false;
    assert!(
        run(&q, &rows, &channels, &Policy::default())
            .results
            .is_empty()
    );
    p.signals
        .insert(key("a"), Signal::hint(rows[0].body.clone()));
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
    p.signals
        .insert(key("a"), Signal::hint("Consider the general preference."));
    let d = run(&q, &rows, &channels, &p);
    assert!(!d.results[0].item.mention);
    assert_eq!(d.scores[&key("a")].mention, 0);
    assert!(
        !serde_json::to_string(&d.results[0].item)
            .unwrap()
            .contains("private-source")
    );
    let mut changed = q.authority.clone();
    changed.authorization += 1;
    assert_eq!(
        select(&q, &changed, &rows, &channels, &p, 1000).unwrap_err(),
        MemoryError::Stale
    );
}

#[test]
fn explicit_requests_bypass_only_cooldowns_and_spontaneous_search_needs_its_host() {
    let (rows, channels, mut p) = fixture(&["a"]);
    let mut q = request();
    q.trigger = Trigger::Implicit;
    for text in ["OK", "?", "x", "どうぞ", "بداية"] {
        q.query = text.into();
        assert_eq!(trigger(&q, &p, 1000).empty, None);
    }
    p.topics = vec![
        Topic {
            key: "earlier".into(),
            specificity: 9500,
            continuity: 9000,
            salience: 8500,
            ..Default::default()
        },
        Topic {
            key: "latest".into(),
            specificity: 500,
            continuity: 4000,
            salience: 1000,
            ..Default::default()
        },
    ];
    assert_eq!(run(&q, &rows, &channels, &p).topics, ["earlier"]);
    p.topics[0].last_mentioned = Some(900);
    assert_eq!(
        trigger(&q, &p, 1000).empty,
        Some(EmptyReason::AlreadyMentioned)
    );
    p.topics[0].changed = true;
    assert_eq!(run(&q, &rows, &channels, &p).results.len(), 1);
    q.trigger = Trigger::Spontaneous;
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
    p.spontaneous_allowed = true;
    assert_eq!(run(&q, &rows, &channels, &p).results.len(), 1);
    p.signals.get_mut(&key("a")).unwrap().last_mentioned = Some(900);
    assert_eq!(
        run(&q, &rows, &channels, &p).trace.empty,
        Some(EmptyReason::AlreadyMentioned)
    );
    q.trigger = Trigger::Explicit;
    assert_eq!(run(&q, &rows, &channels, &p).results.len(), 1);
    p.declined = true;
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
}

#[test]
fn personality_is_bounded_and_cannot_displace_protected_evidence() {
    let mut q = request();
    q.trigger = Trigger::Implicit;
    let (mut rows, channels, mut p) = fixture(&["irrelevant", "favorite", "corrected", "promise"]);
    rows[2].provenance = Provenance::ResearchEdit;
    rows[3].kind = MemoryKind::Prospective;
    p.personality_enabled = true;
    for s in p.signals.values_mut() {
        s.personality = Some(10000);
    }
    let stale = p.signals.get_mut(&key("irrelevant")).unwrap();
    stale.relevance = Some(1);
    stale.rerank = Some(10000);
    q.budget.limit = 2;
    let d = run(&q, &rows, &channels, &p);
    assert_eq!(keys(&d), [key("corrected"), key("promise")]);
    assert_eq!(
        d.scores[&key("irrelevant")].excluded,
        Some(Exclusion::Unrelated)
    );
    for c in d.trace.candidates {
        assert_eq!(
            c.personality_delta,
            if c.key == key("favorite") { 3000 } else { 0 }
        );
    }
    q.operation = Operation::Timeline;
    assert!(
        run(&q, &rows, &channels, &p)
            .trace
            .candidates
            .iter()
            .all(|c| c.personality_delta == 0)
    );
    q.operation = Operation::Search;
    p.personality_enabled = false;
    assert!(
        run(&q, &rows, &channels, &p)
            .trace
            .candidates
            .iter()
            .all(|c| c.personality_delta == 0)
    );
}

#[test]
fn disputed_records_require_all_counterparts_and_fit_the_budget_as_a_unit() {
    let mut q = request();
    let (mut rows, channels, mut p) = fixture(&["old", "objection"]);
    rows[0].status = Status::Disputed;
    p.signals.get_mut(&key("old")).unwrap().conflicts = vec![key("objection")];
    let both = run(&q, &rows, &channels, &p);
    assert_eq!(both.results.len(), 2);
    assert!(
        both.results
            .iter()
            .all(|r| r.item.disputed && r.item.certainty <= 5000)
    );
    q.budget.tokens = both.trace.tokens - 1;
    let partial = run(&q, &rows, &channels, &p);
    assert_eq!(partial.trace.empty, Some(EmptyReason::Budget));
    assert!(partial.results.is_empty());
    q.budget.tokens = 4096;
    rows[1].status = Status::Revoked;
    let hidden = run(&q, &rows, &channels, &p);
    assert!(hidden.results.is_empty());
    assert_eq!(
        hidden.scores[&key("old")].excluded,
        Some(Exclusion::Conflict)
    );
    assert!(!hidden.scores.contains_key(&key("objection")));
}

#[test]
fn deduplicate_aliases_diversify_events_and_never_split_an_item() {
    let mut q = request();
    let (mut rows, channels, mut p) = fixture(&["one", "alias", "other-span", "independent"]);
    for id in ["one", "alias"] {
        p.signals.get_mut(&key(id)).unwrap().equivalent = Some("same".into());
    }
    rows[2].evidence = rows[0].evidence.clone();
    q.budget.limit = 2;
    let d = run(&q, &rows, &channels, &p);
    assert_eq!(keys(&d), [key("one"), key("independent")]);
    assert_eq!(d.scores[&key("alias")].excluded, Some(Exclusion::Duplicate));
    p.signals
        .insert(key("one"), Signal::approved("超".repeat(1500)));
    let d = run(&q, &rows, &channels, &p);
    assert_eq!(d.scores[&key("one")].excluded, Some(Exclusion::Budget));
    assert_eq!(d.results[0].item.ticket, 1);
}

#[test]
fn only_independent_observations_can_slow_decay_and_credit_is_reversible() {
    let a = record("a");
    let mut b = record("b");
    b.sequence = 2;
    b.known.from = 50;
    let mut life = Lifecycle::new(&a);
    life.half_life_ms = 100;
    let baseline = life.at(&a, 100, |_| None).unwrap();
    assert_eq!(baseline.accessibility, 5150);
    assert_eq!(baseline.stage, Stage::Stable);
    assert_eq!(life.at(&a, 200, |_| None).unwrap().stage, Stage::Dormant);
    assert_eq!(life.at(&a, 1000, |_| None).unwrap().stage, Stage::Archived);
    for reason in [Reason::Retrieved, Reason::Injected, Reason::RepeatedByModel] {
        assert!(!life.reinforce(&a, &b, reason, 60).unwrap());
    }
    let mut derivative = b.clone();
    derivative.parents.push(a.key.clone());
    assert!(
        !life
            .reinforce(&a, &derivative, Reason::IndependentConfirmation, 60)
            .unwrap()
    );
    assert!(
        life.reinforce(&a, &b, Reason::ConfirmedBenefit, 75)
            .unwrap()
    );
    assert!(!life.reinforce(&a, &b, Reason::Participation, 80).unwrap());
    assert_eq!(life.at(&a, 74, |_| Some(&b)).unwrap().independent_events, 0);
    let reinforced = life.at(&a, 100, |_| Some(&b)).unwrap();
    assert_eq!(reinforced.independent_events, 1);
    assert!(reinforced.accessibility > baseline.accessibility);
    assert_eq!(life.at(&a, 100, |_| None).unwrap(), baseline);
    let encoded = serde_json::to_string(&life).unwrap();
    assert!(!encoded.contains("private-source"));
    assert_eq!(serde_json::from_str::<Lifecycle>(&encoded).unwrap(), life);
    b.status = Status::Revoked;
    assert_eq!(life.at(&a, 100, |_| Some(&b)).unwrap(), baseline);
    life.retain(|_, _| false);
    assert!(!serde_json::to_string(&life).unwrap().contains("event-b"));
}

#[test]
fn explicit_cold_retrieval_never_revives_erased_or_out_of_scope_memories() {
    let mut q = request();
    let (mut rows, channels, mut p) = fixture(&["a"]);
    let mut life = Lifecycle::new(&rows[0]);
    life.half_life_ms = 100;
    p.signals.get_mut(&key("a")).unwrap().lifecycle = Some(life);
    q.trigger = Trigger::Implicit;
    let cold = run(&q, &rows, &channels, &p);
    assert_eq!(cold.scores[&key("a")].excluded, Some(Exclusion::Archived));
    q.trigger = Trigger::Explicit;
    assert_eq!(run(&q, &rows, &channels, &p).results.len(), 1);
    rows[0].partition.scope.audience = Audience::Direct;
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
    rows[0].partition = part();
    rows[0].status = Status::Erased;
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
}

#[test]
fn graph_paths_require_an_authorized_prefix_and_versions_never_overlap() {
    let q = request();
    let (mut rows, mut channels, mut p) = fixture(&["a", "b"]);
    channels[1] = Some(vec![]);
    channels[4] = Some(vec![hit("b")]);
    p.signals.get_mut(&key("b")).unwrap().paths = vec![vec![key("a"), key("b")]];
    let initial = run(&q, &rows, &channels, &p);
    assert_eq!(keys(&initial), [key("b")]);
    assert_eq!(initial.trace.candidates[0].paths[0], [key("a"), key("b")]);
    rows[0].sequence = 8;
    let stale = run(&q, &rows, &channels, &p);
    assert!(stale.results.is_empty());
    assert!(stale.trace.candidates.is_empty());
    rows[0].sequence = 7;
    let mut new = rows[1].clone();
    new.key.version = 2;
    rows.push(new);
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
    rows[2].known.from = 1001;
    assert_eq!(keys(&run(&q, &rows, &channels, &p)), [key("b")]);
    rows[1].parents.push(key("a"));
    rows[0].parents.push(key("b"));
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
}

#[test]
fn reranking_and_personality_are_separate_and_missing_strength_cannot_be_fabricated() {
    let mut q = request();
    let (rows, mut channels, mut p) = fixture(&["a", "b"]);
    p.signals.get_mut(&key("b")).unwrap().rerank = Some(10000);
    p.signals.get_mut(&key("a")).unwrap().rerank = Some(0);
    assert_eq!(keys(&run(&q, &rows, &channels, &p))[0], key("b"));
    p.personality_enabled = true;
    p.signals.get_mut(&key("b")).unwrap().personality = Some(-10000);
    for (operation, limit) in [
        (Operation::Search, 500),
        (Operation::Episode, 2000),
        (Operation::SelfHistory, 4000),
        (Operation::Commitments, 0),
        (Operation::Person, 0),
    ] {
        q.operation = operation;
        if operation == Operation::Person {
            q.target = Some("alice".into());
        }
        let d = run(&q, &rows, &channels, &p);
        assert_eq!(
            d.trace
                .candidates
                .iter()
                .find(|c| c.key == key("b"))
                .unwrap()
                .personality_delta,
            -limit
        );
    }
    channels[1] = None;
    channels[0] = Some(vec![Hit {
        key: key("b"),
        strength: None,
    }]);
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
    p.signals.get_mut(&key("b")).unwrap().protected = true;
    assert_eq!(keys(&run(&q, &rows, &channels, &p)), [key("b")]);
    p.signals.get_mut(&key("b")).unwrap().mismatch = true;
    assert!(run(&q, &rows, &channels, &p).results.is_empty());
}

#[test]
fn automatic_search_enforces_its_own_cap_despite_a_deep_caller_budget() {
    let mut q = request();
    q.trigger = Trigger::Implicit;
    let (rows, channels, p) = fixture(&["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
    let automatic = run(&q, &rows, &channels, &p);
    assert_eq!(automatic.results.len(), 4);
    assert!(automatic.trace.tokens <= 1200);
    q.trigger = Trigger::Explicit;
    q.budget.hops = 2;
    assert_eq!(run(&q, &rows, &channels, &p).results.len(), 8);
    q.budget.hops = 4;
    assert_eq!(run(&q, &rows, &channels, &p).results.len(), 9);
    q.budget.deadline_ms = 1000;
    assert_eq!(
        select(&q, &q.authority, &rows, &channels, &p, 1000).unwrap_err(),
        MemoryError::Budget
    );
}

#[test]
fn set_selection_reserves_facts_and_does_not_repeat_or_recover_withheld_items() {
    let mut q = request();
    q.budget.limit = 2;
    let (rows, channels, mut p) = fixture(&["fact", "candidate", "other", "hidden"]);
    p.signals.get_mut(&key("fact")).unwrap().protected = true;
    p.signals.get_mut(&key("hidden")).unwrap().disclosure = Disclosure::Withhold;
    let base = run(&q, &rows, &channels, &p);
    let window = || set_window(&q, &rows, &p, &base, 1000).unwrap();
    let w = window();
    assert_eq!(w.remaining()[0], 1);
    assert_eq!(
        w.candidates()
            .iter()
            .map(|r| r.key.clone())
            .collect::<Vec<_>>(),
        [key("candidate"), key("other")]
    );
    let mut decision = base.clone();
    assert!(window().apply(&mut decision, &[0, 0]).is_err());
    assert!(window().apply(&mut decision, &[3]).is_err());
    assert_eq!(keys(&decision), keys(&base));
    w.apply(&mut decision, &[1]).unwrap();
    assert_eq!(keys(&decision), [key("fact"), key("other")]);
    assert_eq!(decision.results[1].item.ticket, 2);
    window().apply(&mut decision, &[]).unwrap();
    assert_eq!(keys(&decision), [key("fact")]);
    assert!(decision.trace.empty.is_none());
}

#[test]
fn stop_is_a_complete_decision_and_contested_groups_remain_intact() {
    let q = request();
    let (rows, channels, mut policy) = fixture(&["a", "b", "c"]);
    let mut decision = run(&q, &rows, &channels, &policy);
    set_window(&q, &rows, &policy, &decision, 1000)
        .unwrap()
        .apply(&mut decision, &[])
        .unwrap();
    assert_eq!(decision.trace.empty, Some(EmptyReason::ModelStop));
    assert_eq!(decision.trace.tokens, 0);
    policy
        .signals
        .get_mut(&key("a"))
        .unwrap()
        .conflicts
        .push(key("b"));
    let mut decision = run(&q, &rows, &channels, &policy);
    let w = set_window(&q, &rows, &policy, &decision, 1000).unwrap();
    assert_eq!(w.candidates().len(), 1);
    w.apply(&mut decision, &[]).unwrap();
    assert_eq!(keys(&decision), [key("a"), key("b")]);
    assert!(decision.results.iter().all(|r| r.item.disputed));
}

#[test]
fn life_ceiling_bounds_the_host_and_neural_window_even_with_a_deep_caller_budget() {
    let (rows, channels, mut policy) = fixture(&["a", "b", "c", "d", "e"]);
    let mut q = request();
    q.trigger = Trigger::Implicit;
    for limit in 0..=4 {
        policy.preferences.recall_limit = limit;
        let mut base = run(&q, &rows, &channels, &policy);
        assert_eq!(base.results.len(), limit as usize);
        if limit == 0 {
            assert_eq!(base.trace.empty, Some(EmptyReason::Budget));
            policy.identity_ambiguous = true;
            assert_eq!(
                trigger(&q, &policy, 1000).empty,
                Some(EmptyReason::UncertainIdentity)
            );
            policy.identity_ambiguous = false;
        }
        let window = set_window(&q, &rows, &policy, &base, 1000).unwrap();
        assert_eq!(window.remaining()[0], limit as usize);
        let oversized = (0..=limit as usize).collect::<Vec<_>>();
        assert!(window.apply(&mut base, &oversized).is_err());
    }
    q.trigger = Trigger::Explicit;
    policy.preferences.recall_limit = 0;
    policy.preferences.learning_threshold = 5;
    assert_eq!(run(&q, &rows, &channels, &policy).results.len(), 5);
    q.known_at = 20 * 86_400_000;
    q.budget.deadline_ms = q.known_at + 100;
    let baseline = select(&q, &q.authority, &rows, &channels, &policy, q.known_at).unwrap();
    policy.preferences.half_life_days = 1;
    let fast = select(&q, &q.authority, &rows, &channels, &policy, q.known_at).unwrap();
    assert!(!baseline.scores.is_empty());
    assert_eq!(baseline.scores, fast.scores);
    q.known_at = 1000;
    policy.declined = true;
    assert_eq!(
        run(&q, &rows, &channels, &policy).trace.empty,
        Some(EmptyReason::Declined)
    );
}

#[test]
fn per_kind_half_lives_scale_once_without_changing_original_sources() {
    let mut row = record("episode");
    let mut prefs = crate::learning::MemoryPreferences::default();
    for (kind, days) in [
        (MemoryKind::Episodic, 14),
        (MemoryKind::Semantic, 30),
        (MemoryKind::Social, 45),
        (MemoryKind::Expressive, 7),
        (MemoryKind::Autobiographical, 60),
        (MemoryKind::Prospective, 21),
    ] {
        row.kind = kind;
        let source = row.clone();
        let curve = Lifecycle::new(&row);
        for half in [1u16, 14, 3650, 1] {
            prefs.half_life_days = half;
            let actual = curve.adjusted(prefs).half_life_ms;
            assert_eq!(actual, days * 86_400_000 * i64::from(half) / 14);
            assert_eq!(curve.half_life_ms, days * 86_400_000);
            assert_eq!(row, source);
        }
    }
}
