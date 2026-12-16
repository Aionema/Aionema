use super::*;
use crate::{EVENT_VERSION, EventKind};
use aionema_life::{Audience, Grant};
use editor::{Edit, EditorIdentity};

fn room(direct: bool) -> Scope {
    Scope {
        platform: "console".into(),
        account: "lab".into(),
        audience: if direct {
            Audience::Direct
        } else {
            Audience::Group
        },
        conversation: "same".into(),
        topic: None,
    }
}
fn start(path: &Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Vega".into(),
            source: "synthetic memory contract".into(),
            grants: [true, false]
                .into_iter()
                .map(|direct| Grant {
                    scope: room(direct),
                    can_send: true,
                })
                .collect(),
        },
        &Timestamp(1),
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    db
}
fn say(db: &mut Ledger, id: &str, text: &str, direct: bool, at: i64) {
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: id.into(),
            scope: room(direct),
            speaker: "alice".into(),
            platform_time: Some(at - 1),
            text: text.into(),
            kind: EventKind::Message {
                interaction: None,
                reply_to: None,
                display: "Alice".into(),
                addressed: true,
                deadline: 9999,
                media: None,
            },
        },
        &Timestamp(at),
    )
    .unwrap();
}

fn submit(db: &mut Ledger, id: &str, at: i64, hints: Vec<crate::Hint>) {
    assess(db, id, at, hints, None);
}

pub(super) fn assess(
    db: &mut Ledger,
    id: &str,
    at: i64,
    hints: Vec<crate::Hint>,
    meaning: Option<crate::meaning::Meaning>,
) {
    struct Propose(Vec<crate::Hint>, Option<crate::meaning::Meaning>);
    impl Model for Propose {
        fn decide(&mut self, _: &crate::Context) -> std::result::Result<crate::Choice, String> {
            unreachable!()
        }
        fn plan(&mut self, c: &crate::Context) -> std::result::Result<crate::DecisionPlan, String> {
            Ok(crate::DecisionPlan {
                reply_to: Default::default(),
                model: Some(crate::ModelCall {
                    profile: "planner".into(),
                    provider: "synthetic".into(),
                    requested_model: "fixed".into(),
                    returned_model: None,
                    template: "fixture".into(),
                    max_output_tokens: 20,
                    temperature: None,
                    reasoning_effort: None,
                    usage: Default::default(),
                }),
                choice: crate::Choice::Silence,
                meaning: self.1.take(),
                topic: c.chat.as_ref().and_then(|chat| chat.topic.clone()),
                tool: None,
                commitments: vec![],
                knowledge: None,
                learning: std::mem::take(&mut self.0),
            })
        }
    }
    db.decide(id, &Timestamp(at), &mut Propose(hints, meaning))
        .unwrap();
}

pub(super) fn personal(
    predicate: aionema_memory::learning::claims::Predicate,
    value: &str,
) -> crate::Hint {
    crate::Hint {
        kind: LearnedKind::Person,
        label: value.into(),
        detail: value.into(),
        quote: value.into(),
        claim: Some(aionema_memory::learning::claims::PersonFact {
            predicate,
            value: value.into(),
            positive: true,
            third_party: false,
            correction: false,
        }),
    }
}

#[test]
fn live_versions_survive_reopen_and_derived_data_can_be_rebuilt_or_erased() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    use aionema_memory::learning::claims::Predicate;
    scoped_model(&mut db);
    for (id, text, value, predicate, direct, at) in [
        (
            "tea",
            "我喜欢桂花乌龙",
            "桂花乌龙",
            Predicate::Preference,
            false,
            10,
        ),
        (
            "home",
            "我住在乌得勒支",
            "乌得勒支",
            Predicate::Residence,
            false,
            11,
        ),
        (
            "skill",
            "我擅长修相机",
            "修相机",
            Predicate::Skill,
            false,
            12,
        ),
        (
            "private",
            "我喜欢红茶",
            "红茶",
            Predicate::Preference,
            true,
            13,
        ),
    ] {
        say(&mut db, id, text, direct, at);
        if id == "tea" {
            let raw = db.memory_catalog(&room(false), value, false, 64).unwrap();
            assert_eq!(raw.len(), 1);
            assert_eq!(raw[0].origin, Origin::Message);
            assert!(raw[0].claim.is_none());
        }
        submit(&mut db, id, at, vec![personal(predicate, value)]);
    }
    let list = |db: &Ledger, q: &str| db.memory_catalog(&room(false), q, false, 64).unwrap();
    let rows = list(&db, "桂花乌龙");
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!(r.record.kind, MemoryKind::Social);
    assert_eq!(r.claim.as_ref().unwrap().subject.as_deref(), Some("alice"));
    assert_eq!(r.record.valid.unwrap().from, 9);
    assert_eq!(r.record.known.from, 10);
    assert!(list(&db, "红茶").is_empty());
    assert_eq!(
        list(&db, "").iter().filter(|d| d.claim.is_some()).count(),
        3
    );
    let key = db.snapshot().unwrap().birth().life_id;
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    db.rebuild_memory_index(key).unwrap();
    assert_eq!(list(&db, "桂花乌龙"), rows);
    db.erase_evidence(key, &room(false), "tea", &Timestamp(20))
        .unwrap();
    assert!(list(&db, "桂花乌龙").is_empty());
    let edges: i64 = db
        .connection
        .query_row(
            "SELECT COUNT(*) FROM lm_evidence WHERE event='tea'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(edges, 0);
    assert_eq!(
        db.memory_catalog(&room(true), "红茶", false, 64)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(list(&db, "相机").len(), 1);
}

#[test]
fn maintenance_replaces_the_default_search_view_and_keeps_history_separate() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let scope = room(false);
    scoped_model(&mut db);
    say(
        &mut db,
        "dictionary",
        "Skyglass means violet tide.",
        false,
        10,
    );
    submit(
        &mut db,
        "dictionary",
        11,
        vec![crate::Hint {
            kind: LearnedKind::Jargon,
            label: "Skyglass".into(),
            detail: "Skyglass means violet tide.".into(),
            quote: "Skyglass means violet tide.".into(),
            claim: None,
        }],
    );
    let list = |db: &Ledger, word: &str, old| db.memory_catalog(&scope, word, old, 32).unwrap();
    let original = list(&db, "violet", false);
    assert_eq!(original.len(), 1);
    let mut who = EditorIdentity {
        operator: "owner".into(),
        login: "operator-session".into(),
        expected_branch: None,
    };
    who.expected_branch = Some(
        db.enable_maintenance(&who, &scope, 150, &Timestamp(20))
            .unwrap()
            .branch,
    );
    db.edit_catalog(
        &who,
        &scope,
        original[0].catalog.as_ref().unwrap(),
        Edit {
            expected_version: 1,
            label: "Skyglass".into(),
            detail: "silver lake".into(),
            image: None,
            reason: "verified correction".into(),
        },
        &Timestamp(21),
    )
    .unwrap();
    assert!(list(&db, "violet", false).is_empty());
    assert_eq!(list(&db, "silver", false).len(), 1);
    assert_eq!(
        list(&db, "violet", true)[0].record.status,
        Status::Superseded
    );
    assert!(
        db.memory_records(&scope)
            .unwrap()
            .iter()
            .all(|r| !r.body.contains("violet"))
    );
}

#[test]
fn the_ledger_links_shared_episodes_to_receipts_not_drafts() {
    use crate::{Action, Choice, Context, Receipt, Sender};
    use crate::{
        DecisionPlan, ModelCall,
        meaning::{Link, Meaning},
    };
    struct Reply(Choice);
    impl Model for Reply {
        fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
            Ok(self.0.clone())
        }
        fn plan(&mut self, c: &Context) -> std::result::Result<DecisionPlan, String> {
            let model = ModelCall {
                profile: "planner".into(),
                provider: "synthetic".into(),
                requested_model: "fixed".into(),
                returned_model: None,
                template: "synthetic".into(),
                max_output_tokens: 32,
                temperature: None,
                reasoning_effort: None,
                usage: Default::default(),
            };
            Ok(DecisionPlan {
                reply_to: Default::default(),
                model: Some(model),
                choice: self.decide(c)?,
                meaning: Some(Meaning {
                    link: Link::Independent,
                    tags: vec!["starwalk".into()],
                    ..Default::default()
                }),
                topic: c.chat.as_ref().and_then(|chat| chat.topic.clone()),
                tool: None,
                knowledge: None,
                learning: vec![],
                commitments: vec![],
            })
        }
    }
    struct Sink(Receipt);
    impl Sender for Sink {
        fn send(&mut self, _: &Action) -> Receipt {
            self.0.clone()
        }
    }
    for outcome in [
        Receipt::Delivered("ok".into()),
        Receipt::Rejected("no".into()),
        Receipt::Unknown,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life.db"));
        scoped_model(&mut db);
        let lease = db.acquire(500, &Timestamp(3)).unwrap();
        say(
            &mut db,
            "invite",
            "A starwalk invitation for Friday",
            false,
            10,
        );
        say(&mut db, "follow", "The starwalk map", false, 20);
        let scope = room(false);
        assert!(
            db.memory_catalog(&scope, "", false, 128)
                .unwrap()
                .iter()
                .all(|d| !matches!(d.origin, Origin::Episode | Origin::Review))
        );
        db.decide("invite", &Timestamp(20), &mut Reply(Choice::Silence))
            .unwrap();
        db.decide(
            "follow",
            &Timestamp(21),
            &mut Reply(Choice::Reply("I brought the violet chart".into())),
        )
        .unwrap();
        let list = |db: &Ledger| db.memory_catalog(&scope, "", false, 128).unwrap();
        let first = list(&db);
        assert!(
            first
                .iter()
                .any(|d| d.origin == Origin::Episode && d.record.title == "starwalk")
        );
        assert!(
            !first
                .iter()
                .any(|d| d.shared || d.record.body.contains("violet chart"))
        );
        db.dispatch("follow", &lease, &Timestamp(22), &mut Sink(outcome.clone()))
            .unwrap();
        let after = list(&db);
        let delivered = matches!(outcome, Receipt::Delivered(_));
        assert_eq!(after.iter().any(|d| d.shared), delivered);
        assert_eq!(
            after.iter().any(|d| d.record.body.contains("violet chart")),
            delivered
        );
        assert!(after.iter().any(|d| d.origin == Origin::Review));
        let versions: Vec<_> = after
            .iter()
            .filter(|d| d.group.is_some())
            .map(|d| d.record.key.clone())
            .collect();
        say(
            &mut db,
            "separate",
            "I have a different conversation",
            true,
            23,
        );
        assert_eq!(
            list(&db)
                .iter()
                .filter(|d| d.group.is_some())
                .map(|d| d.record.key.clone())
                .collect::<Vec<_>>(),
            versions
        );
        let life = db.snapshot().unwrap().birth().life_id;
        db.erase_evidence(life, &scope, "follow", &Timestamp(25))
            .unwrap();
        assert!(list(&db).iter().all(|d| !d.shared
            && !d.record.body.contains("violet chart")
            && d.record.evidence.iter().all(|e| e.event != "follow")));
    }
}

fn scoped_model(db: &mut Ledger) {
    bind_planner(db, &room(false), 3);
}

pub(super) fn bind_planner(db: &mut Ledger, scope: &Scope, at: i64) {
    db.select_room_model(
        scope,
        0,
        Some(binding::ModelRef {
            name: "planner".into(),
            generation: "one".into(),
            provider: "synthetic".into(),
            model: "fixed".into(),
        }),
        "owner",
        &Timestamp(at),
    )
    .unwrap();
}

#[test]
fn matching_a_mixed_profile_does_not_authorize_an_unrelated_clause() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    scoped_model(&mut db);
    let scope = room(false);
    use aionema_memory::learning::claims::Predicate;
    say(&mut db, "source", "我住在乌得勒支，也擅长修相机", false, 10);
    submit(
        &mut db,
        "source",
        11,
        vec![
            personal(Predicate::Residence, "乌得勒支"),
            personal(Predicate::Skill, "修相机"),
        ],
    );
    say(&mut db, "ask", "⋈", false, 30);
    let state = db.snapshot().unwrap();
    let mut ctx = state.subject.context("ask", 31);
    db.prepare_recall(&state, &mut ctx, 31, None);
    let request = crate::store::tools::memory::decode(serde_json::json!({
        "operation":"memory.person","arguments":{"person":"self","query":"相机"}
    }))
    .unwrap();
    let op = MemoryQuery::parse(&ctx, &request).unwrap();
    let read = search_tool(&db, &db.connection, &state, &ctx, &op, 31)
        .unwrap()
        .unwrap();
    let answer = &read.results;
    assert_eq!(
        answer.len(),
        1,
        "{:?} {:?}",
        ctx.chat,
        state.catalog(&scope)
    );
    assert!(answer[0].item.summary.contains("相机"));
    assert!(!answer[0].item.summary.contains("乌得勒支"));
}

#[test]
fn tool_time_filter_applies_to_every_channel_even_without_date_words() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    scoped_model(&mut db);
    say(
        &mut db,
        "first",
        "Amber lantern near the old west pier",
        false,
        10,
    );
    say(
        &mut db,
        "second",
        "Amber lantern by the bell tower",
        false,
        20,
    );
    say(&mut db, "ask", "Where did the lantern go?", false, 30);
    let state = db.snapshot().unwrap();
    let mut ctx = state.subject.context("ask", 31);
    db.prepare_recall(&state, &mut ctx, 31, None);
    for text in [None, Some("Amber lantern".to_owned())] {
        let op = MemoryQuery {
            operation: Operation::Timeline,
            across_chats: false,
            predicate: None,
            origin: None,
            history: vec![],
            person: None,
            known_at_ms: None,
            query: text,
            from_ms: Some(18),
            until_ms: Some(20),
            kind: None,
            limit: 4,
            ticket: None,
        };
        let read = search_tool(&db, &db.connection, &state, &ctx, &op, 31)
            .unwrap()
            .unwrap();
        assert_eq!(read.results.len(), 1, "{read:?}");
        assert!(read.results[0].item.summary.contains("bell tower"));
        assert!(read.trace.channels[Channel::Time as usize].is_some_and(|n| n > 0));
    }
}

#[test]
fn a_recall_during_token_counting_prevents_the_provider_call() {
    use crate::{Choice, Context, TokenQuote};
    use std::cell::Cell;
    struct Counter {
        path: std::path::PathBuf,
        counted: Cell<bool>,
    }
    impl Model for Counter {
        fn token_quote(&self, ctx: &Context) -> std::result::Result<TokenQuote, String> {
            let c = ctx.chat.as_ref().unwrap();
            assert!(c.history.is_empty());
            assert!(
                c.recall
                    .as_ref()
                    .unwrap()
                    .results
                    .iter()
                    .any(|r| r.item.summary.contains("east cabinet"))
            );
            self.counted.set(true);
            let mut other = Ledger::open(&self.path).unwrap();
            other
                .recall_chat(
                    Event {
                        version: 1,
                        id: "withdraw".into(),
                        speaker: "alice".into(),
                        scope: room(false),
                        platform_time: None,
                        text: "withdraw".into(),
                        kind: EventKind::Withdraw {
                            question: "stored".into(),
                        },
                    },
                    &Timestamp(31),
                )
                .unwrap();
            Ok(TokenQuote {
                input: 100,
                max_output: 30,
            })
        }
        fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
            panic!("a withdrawn recollection reached generation")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    let at = Timestamp(3);
    db.configure_attention(
        attention::Policy::MentionsOnly,
        attention::Limits {
            retained_bytes: 100000,
            conversation_bytes: 80000,
            checkpoint_bytes: 200000,
            hot_bytes: 8192,
            turn_tokens: 1000,
            online_tokens_per_day: 1000,
            calls_per_group_per_day: 4,
            unaddressed_replies_per_group_per_day: 1,
            background_jobs_per_day: 0,
            background_tokens_per_day: 0,
            batch_ms: 0,
            window_ms: 1000,
        },
        &at,
    )
    .unwrap();
    scoped_model(&mut db);
    let who = EditorIdentity {
        operator: "owner".into(),
        login: "personal".into(),
        expected_branch: None,
    };
    db.set_room_options(
        &who,
        &room(false),
        options::Update {
            life: db.snapshot().unwrap().birth().life_id,
            version: 0,
            source_version: 0,
            options: options::Options {
                history_limit: Some(0),
                ..Default::default()
            },
        },
        &at,
    )
    .unwrap();
    say(
        &mut db,
        "stored",
        "The amber notebook is in the east cabinet.",
        false,
        10,
    );
    say(
        &mut db,
        "query",
        "Do you remember the amber notebook?",
        false,
        30,
    );
    let mut counter = Counter {
        path,
        counted: Cell::new(false),
    };
    let result = db.decide("query", &Timestamp(31), &mut counter);
    assert!(counter.counted.get(), "{result:?}");
    assert!(matches!(result, Err(StoreError::Stale)), "{result:?}");
    assert!(!db.snapshot().unwrap().queued_reply("query"));
}
