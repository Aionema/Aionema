//! Native synthetic conversations, local planner stub and simulated receipts.
use super::*;
use crate::store::tools::memory::{self, PersonSelector};
use crate::{
    Action, Choice, DecisionPlan, ModelCall, Receipt, ReplyRef, Sender, TokenUsage,
    provider::turn_notes::{Detail, Notes, Recorded},
};
use aionema_life::{Audience, Grant};
use serde_json::{Value, json};

fn room(direct: bool) -> Scope {
    Scope {
        platform: "console".into(),
        account: "lab".into(),
        audience: if direct {
            Audience::Direct
        } else {
            Audience::Group
        },
        conversation: "observatory".into(),
        topic: None,
    }
}

fn start(dir: &Path) -> Ledger {
    let mut db = Ledger::create(
        dir.join("life.db"),
        BirthProfile {
            name: "Vega".into(),
            source: "synthetic/topic".into(),
            grants: [false, true]
                .map(|direct| Grant {
                    scope: room(direct),
                    can_send: true,
                })
                .to_vec(),
        },
        &Timestamp(1),
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    db.select_room_model(
        &room(false),
        0,
        Some(binding::ModelRef {
            name: "planner".into(),
            generation: "one".into(),
            provider: "synthetic".into(),
            model: "fixed".into(),
        }),
        "owner",
        &Timestamp(3),
    )
    .unwrap();
    db
}

fn input(
    db: &mut Ledger,
    id: &str,
    text: &str,
    at: i64,
    speaker: &str,
    direct: bool,
    quote: Option<&str>,
) {
    db.observe(
        Event {
            version: crate::EVENT_VERSION,
            id: id.into(),
            scope: room(direct),
            speaker: speaker.into(),
            text: text.into(),
            platform_time: Some(at),
            kind: EventKind::Message {
                interaction: None,
                reply_to: quote.map(|id| ReplyRef {
                    event: Some(id.into()),
                    platform_message: id.into(),
                    to_subject: false,
                }),
                display: speaker.into(),
                addressed: true,
                deadline: at + 10_000,
                media: None,
            },
        },
        &Timestamp(at),
    )
    .unwrap();
}
fn say(db: &mut Ledger, id: &str, text: &str, at: i64) {
    input(db, id, text, at, "alice", false, None);
}

fn query(db: &Ledger, id: &str, now: i64) -> Context {
    let state = db.snapshot().unwrap();
    let mut ctx = state.subject.context(id, now);
    db.prepare_recall(&state, &mut ctx, now, None);
    ctx
}

fn recall(ctx: &Context) -> &TurnRecall {
    ctx.chat.as_ref().unwrap().recall.as_ref().unwrap()
}

fn includes(result: &TurnRecall, text: &str) -> bool {
    result.results.iter().any(|r| r.item.summary.contains(text))
}

#[derive(Default)]
struct Planner {
    seen: Option<Context>,
    notes: Option<Notes>,
    cite: bool,
    proposal: Option<Value>,
    add: bool,
    hold: bool,
    calls: usize,
}
impl Model for Planner {
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        unreachable!()
    }
    fn plan(&mut self, ctx: &Context) -> std::result::Result<DecisionPlan, String> {
        let call = ModelCall {
            profile: "planner".into(),
            provider: "synthetic".into(),
            requested_model: "fixed".into(),
            returned_model: None,
            template: "fixture".into(),
            max_output_tokens: 20,
            temperature: None,
            reasoning_effort: None,
            usage: TokenUsage {
                cached_input: None,
                input: Some(4),
                output: Some(2),
                total: Some(6),
            },
        };
        self.seen = Some(ctx.clone());
        self.calls += 1;
        let tool = self
            .proposal
            .take()
            .map(|plan| memory::decode(plan).unwrap());
        if self.cite {
            let cited = recall(ctx)
                .results
                .iter()
                .map(|r| r.key.clone())
                .collect::<Vec<_>>();
            assert!(!cited.is_empty());
            self.notes = Some(Notes(vec![Recorded {
                event: ctx.question.id.clone(),
                scope: ctx.question.scope.clone(),
                call: call.clone(),
                detail: Detail {
                    text: None,
                    summary: false,
                    truncated: false,
                    withheld: false,
                    tool: None,
                },
                cited,
            }]));
        }
        Ok(DecisionPlan {
            reply_to: Default::default(),
            meaning: self.hold.then(|| crate::meaning::Meaning {
                privacy: crate::meaning::Privacy::Hold,
                ..Default::default()
            }),
            choice: if self.hold {
                Choice::Silence
            } else if self.add {
                Choice::Wait
            } else if tool.is_some() {
                Choice::Silence
            } else {
                Choice::Reply("A local reply".into())
            },
            tool,
            commitments: if self.add {
                vec![crate::CommitmentChange::Add {
                    item: "寄星图".into(),
                    when: Some("2秒后".into()),
                    after_seconds: Some(2),
                    due_at_ms: None,
                }]
            } else {
                vec![]
            },
            topic: None,
            model: Some(call),
            learning: vec![],
            knowledge: None,
        })
    }
    fn take_turn_notes(&mut self) -> Option<Notes> {
        self.notes.take()
    }
}
struct Adapter(Receipt);
impl Sender for Adapter {
    fn send(&mut self, _: &Action) -> Receipt {
        self.0.clone()
    }
}

fn parse(ctx: &Context, operation: Operation, arguments: Value) -> Option<MemoryQuery> {
    let request = memory::decode(json!({"operation":operation.tool(),"arguments":arguments}))?;
    MemoryQuery::parse(ctx, &request)
}

fn lookup(
    db: &Ledger,
    ctx: &Context,
    operation: Operation,
    arguments: Value,
    now: i64,
) -> Result<TurnRecall> {
    let q = parse(ctx, operation, arguments).ok_or(StoreError::Stale)?;
    search_tool(db, &db.connection, &db.snapshot()?, ctx, &q, now)?.ok_or(StoreError::Stale)
}

#[test]
fn same_incoming_text_can_end_or_follow_different_planner_selected_histories() {
    for (positions, expected) in [
        (vec![], vec![]),
        (vec![1], vec!["sea"]),
        (vec![2], vec!["music"]),
        (vec![2, 1], vec!["music", "sea"]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(dir.path());
        say(&mut db, "sea", "Amber harbor", 10);
        input(
            &mut db,
            "music",
            "Violins backstage",
            11,
            "bob",
            false,
            None,
        );
        input(
            &mut db,
            "other",
            "Private amber harbor",
            12,
            "alice",
            true,
            None,
        );
        say(&mut db, "request", "⋈", 13);
        let mut planner = Planner {
            proposal: (!positions.is_empty())
                .then(|| json!({"operation":"memory.search","arguments":{"history":positions}})),
            ..Default::default()
        };
        db.decide("request", &Timestamp(14), &mut planner).unwrap();
        assert_eq!(planner.calls, if positions.is_empty() { 1 } else { 2 });
        let ctx = planner.seen.unwrap();
        assert_eq!(ctx.question.text, "⋈");
        let read = recall(&ctx);
        assert_eq!(read.meta.topics, expected);
        assert_eq!(
            includes(read, "Amber harbor"),
            positions.contains(&1),
            "{read:?}"
        );
        assert_eq!(
            includes(read, "Violins"),
            positions.contains(&2),
            "{read:?}"
        );
        assert!(!includes(read, "Private"));
        assert_eq!(read.meta.selected_lines.len(), positions.len());
        assert_eq!(
            read.trace.trigger,
            if positions.is_empty() {
                Trigger::Implicit
            } else {
                Trigger::Explicit
            }
        );
        if !positions.is_empty() {
            assert!(memory::menu(&ctx).is_empty());
            assert!(db.recall_current(&ctx, 14));
            let life = db.snapshot().unwrap().birth().life_id;
            db.erase_evidence(life, &room(false), expected[0], &Timestamp(15))
                .unwrap();
            assert!(!db.recall_current(&ctx, 15));
            assert!(!db.snapshot().unwrap().queued_reply("request"));
        }
    }
}

#[test]
fn neither_language_punctuation_nor_length_selects_a_history_or_operation() {
    for query_text in [
        "?",
        "جملة جديدة",
        "≤",
        "東京",
        "yesterday?",
        "然后呢",
        "Thanks",
        "約束をお願いします",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(dir.path());
        say(&mut db, "line", "Kestrel archive", 10);
        say(&mut db, "request", query_text, 11);
        let ctx = query(&db, "request", 12);
        let auto = recall(&ctx);
        assert_eq!(auto.trace.trigger, Trigger::Implicit);
        assert_eq!(auto.trace.operation, Operation::Search);
        assert!(auto.meta.selected_lines.is_empty());
        assert!(auto.meta.topics.is_empty());
        assert!(!auto.meta.historical);
        let result = lookup(&db, &ctx, Operation::Search, json!({"history":[1]}), 12).unwrap();
        assert!(includes(&result, "Kestrel"));
    }
}

#[test]
fn references_are_structural_bounded_and_independently_rechecked() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    for (i, text) in ["Vessel", "Nebula", "Coral", "Quartz"].iter().enumerate() {
        say(&mut db, &format!("line{}", i + 1), text, i as i64 + 5);
    }
    say(&mut db, "request", "⋈", 10);
    let ctx = query(&db, "request", 11);
    for args in [
        json!({"history":[]}),
        json!({"history":[0]}),
        json!({"history":[1,1]}),
        json!({"history":[1,2,3,4]}),
        json!({"history":[5]}),
        json!({"history":["1"]}),
        json!({"history":[-1]}),
        json!({"person":0}),
        json!({"person":"alice"}),
        json!({"person":{"account":"lab"}}),
        json!({"person":"quote"}),
        json!({"person":5}),
        json!({"from_ms":9,"until_ms":9}),
        json!({"known_at_ms":12}),
        json!({"history":[4],"known_at_ms":7}),
        json!({"limit":5}),
        json!({"scope":"other"}),
    ] {
        assert!(
            parse(&ctx, Operation::Search, args.clone()).is_none(),
            "{args}"
        );
    }
    assert!(parse(&ctx, Operation::Person, json!({})).is_none());
    let selected = |args| lookup(&db, &ctx, Operation::Search, args, 11);
    assert!(
        selected(json!({"history":[3,1,2],"limit":1}))
            .unwrap()
            .results
            .len()
            <= 1
    );
    assert!(selected(json!({"known_at_ms":11})).is_err());
    let a = selected(json!({"history":[2]})).unwrap();
    let b = selected(json!({"history":[1]})).unwrap();
    let combined = selected(json!({"history":[2,1]})).unwrap();
    assert_ne!(a.meta.selected_lines, b.meta.selected_lines);
    for action in [
        |l: &mut crate::DialogueLine| l.text = "a forged continuation".into(),
        |l: &mut crate::DialogueLine| l.speaker = "other".into(),
        |l: &mut crate::DialogueLine| l.scope = room(true),
        |l: &mut crate::DialogueLine| l.at = 0,
        |l: &mut crate::DialogueLine| l.from_subject = true,
    ] {
        let mut altered = ctx.clone();
        action(&mut altered.chat.as_mut().unwrap().history[0]);
        assert!(lookup(&db, &altered, Operation::Search, json!({"history":[1]}), 11).is_err());
    }
    let mut reordered = ctx.clone();
    reordered.chat.as_mut().unwrap().history.swap(0, 1);
    assert!(lookup(&db, &reordered, Operation::Person, json!({"person":1}), 11).is_err());
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &room(false), "line2", &Timestamp(12))
        .unwrap();
    let state = db.snapshot().unwrap();
    assert!(!tool_current(&db.connection, &state, &ctx, &a, 12).unwrap());
    assert!(!tool_current(&db.connection, &state, &ctx, &combined, 12).unwrap());
    assert!(
        tool_current(&db.connection, &state, &ctx, &b, 12).unwrap(),
        "{b:?}"
    );
}

#[test]
fn explicit_member_indices_and_platform_quotes_never_accept_unresolved_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    input(&mut db, "first", "Amber harbor", 10, "bob", false, None);
    input(&mut db, "request", "⋈", 20, "alice", false, Some("first"));
    let ctx = query(&db, "request", 21);
    for (arg, person, selected) in [
        (json!("self"), PersonSelector::SelfSpeaker, 0),
        (json!("quote"), PersonSelector::Quote, 1),
        (json!(1), PersonSelector::History(1), 1),
    ] {
        let args = json!({"person":arg});
        let q = parse(&ctx, Operation::Person, args.clone()).unwrap();
        assert_eq!(q.person, Some(person));
        let result = lookup(&db, &ctx, Operation::Person, args, 21).unwrap();
        assert_eq!(result.meta.selected_lines.len(), selected);
        assert!(result.results.is_empty());
    }
    for target in [RecallTarget::Unknown, RecallTarget::Ambiguous] {
        let mut restricted = ctx.clone();
        restricted.chat.as_mut().unwrap().recall_target = Some(target);
        assert!(memory::menu(&restricted).is_empty());
    }
    let auto = recall(&ctx);
    assert!(includes(auto, "Amber"));
    let ticket = auto.results[0].item.ticket;
    assert!(
        parse(
            &ctx,
            Operation::Evidence,
            json!({"ticket":ticket,"history":[1]})
        )
        .is_none()
    );
    assert!(parse(&ctx, Operation::Evidence, json!({"ticket":0})).is_none());
    assert!(lookup(&db, &ctx, Operation::Evidence, json!({"ticket":ticket}), 21).is_ok());
}

#[test]
fn current_knowledge_and_effective_time_apply_before_any_scoring() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    say(&mut db, "a", "Harbor bronze", 10);
    say(&mut db, "b", "Harbor silver", 20);
    say(&mut db, "ask", "⋈", 30);
    let ctx = query(&db, "ask", 31);
    let read = lookup(
        &db,
        &ctx,
        Operation::Timeline,
        json!({"known_at_ms":19,"query":"Harbor"}),
        31,
    )
    .unwrap();
    assert!(read.meta.historical);
    assert_eq!(read.meta.known_at, 19);
    assert!(includes(&read, "bronze"));
    assert!(!includes(&read, "silver"));
    let valid = lookup(
        &db,
        &ctx,
        Operation::Timeline,
        json!({"from_ms":20,"until_ms":21,"known_at_ms":30}),
        31,
    )
    .unwrap();
    assert!(includes(&valid, "silver"));
    assert!(!includes(&valid, "bronze"));
}

#[test]
fn only_cited_confirmed_delivery_cools_automatic_associations() {
    for (cite, outcome, cooled) in [
        (false, Receipt::Delivered("ok".into()), false),
        (true, Receipt::Rejected("no".into()), false),
        (true, Receipt::Unknown, false),
        (true, Receipt::Delivered("ok".into()), true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(dir.path());
        let lease = db.acquire(1000, &Timestamp(4)).unwrap();
        say(&mut db, "prior", "Kestrel", 10);
        say(&mut db, "ask", "Kestrel?", 11);
        db.decide(
            "ask",
            &Timestamp(12),
            &mut Planner {
                cite,
                ..Planner::default()
            },
        )
        .unwrap();
        db.dispatch("ask", &lease, &Timestamp(13), &mut Adapter(outcome))
            .unwrap();
        input(&mut db, "again", "Kestrel", 14, "alice", false, None);
        let ctx = query(&db, "again", 15);
        let source = projection::event_ref("prior");
        let prior = |read: &TurnRecall| read.results.iter().any(|r| r.key == source);
        assert_eq!(prior(recall(&ctx)), !cooled, "{:?}", recall(&ctx));
        if cooled {
            let requested =
                lookup(&db, &ctx, Operation::Search, json!({"query":"Kestrel"}), 15).unwrap();
            assert!(requested.trace.candidates.iter().any(|c| c.key == source));
            input(&mut db, "quote", "⋈", 16, "alice", false, Some("prior"));
            assert!(prior(recall(&query(&db, "quote", 17))));
        }
    }
}

#[test]
fn zero_history_has_no_selectors_and_preserves_a_scoped_search() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    say(&mut db, "source", "Amber harbor", 10);
    input(
        &mut db,
        "private",
        "Restricted amber harbor",
        11,
        "alice",
        true,
        None,
    );
    let owner = editor::EditorIdentity {
        operator: "owner".into(),
        login: "fixture".into(),
        expected_branch: None,
    };
    db.set_room_options(
        &owner,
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
        &Timestamp(12),
    )
    .unwrap();
    say(&mut db, "ask", "⋈", 13);
    let ctx = query(&db, "ask", 14);
    assert!(parse(&ctx, Operation::Search, json!({"history":[1]})).is_none());
    assert!(parse(&ctx, Operation::Person, json!({"person":1})).is_none());
    let result = lookup(
        &db,
        &ctx,
        Operation::Search,
        json!({"query":"Amber harbor"}),
        14,
    )
    .unwrap();
    assert!(includes(&result, "Amber") && !includes(&result, "Restricted"));
}

#[test]
fn explicit_commitments_lookup_only_returns_current_offered_items() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    let owner = editor::EditorIdentity {
        operator: "owner".into(),
        login: "fixture".into(),
        expected_branch: None,
    };
    let life = db.snapshot().unwrap().birth().life_id;
    db.set_initiative(
        &owner,
        life,
        0,
        initiative::Policy {
            commitments: true,
            ..Default::default()
        },
        &Timestamp(4),
    )
    .unwrap();
    db.authorize_initiative(&owner, life, 1, &room(false), true, &Timestamp(5))
        .unwrap();
    say(&mut db, "plan", "我会2秒后寄星图。", 10);
    db.decide(
        "plan",
        &Timestamp(11),
        &mut Planner {
            add: true,
            ..Planner::default()
        },
    )
    .unwrap();
    say(&mut db, "next", "⋈", 12);
    let ctx = query(&db, "next", 13);
    let read = lookup(&db, &ctx, Operation::Commitments, json!({}), 13).unwrap();
    assert!(includes(&read, "Pending · 寄星图"), "{read:?}");
    assert_eq!(read.results[0].item.when.unwrap().from, 2010);
    input(&mut db, "other", "⋈", 14, "bob", false, None);
    let other = query(&db, "other", 15);
    assert!(
        lookup(&db, &other, Operation::Commitments, json!({}), 15)
            .unwrap()
            .results
            .is_empty()
    );
    say(&mut db, "late", "⋈", 400_000);
    let late = query(&db, "late", 400_001);
    assert!(
        lookup(&db, &late, Operation::Commitments, json!({}), 400_001)
            .unwrap()
            .results
            .is_empty()
    );
}

#[test]
fn same_text_has_different_visibility_only_after_an_explicit_hold() {
    for hold in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(dir.path());
        say(&mut db, "source", "Kestrel archive", 10);
        db.decide(
            "source",
            &Timestamp(11),
            &mut Planner {
                hold,
                ..Planner::default()
            },
        )
        .unwrap();
        say(&mut db, "request", "⋈", 12);
        let ctx = query(&db, "request", 13);
        let result = lookup(
            &db,
            &ctx,
            Operation::Search,
            json!({"query":"Kestrel archive"}),
            13,
        )
        .unwrap();
        assert_eq!(includes(&result, "Kestrel"), !hold);
        if hold {
            assert!(parse(&ctx, Operation::Search, json!({"history":[1]})).is_none());
        }
    }
}

mod preferences;
