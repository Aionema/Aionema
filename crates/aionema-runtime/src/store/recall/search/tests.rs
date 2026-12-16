//! Native synthetic conversations, local planner stub and simulated receipts.
use super::*;
use crate::{
    Action, Choice, DecisionPlan, ModelCall, Receipt, ReplyRef, Sender, TokenUsage,
    provider::turn_notes::{Detail, Notes, Recorded},
};
use aionema_life::{Audience, Grant};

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
    add: bool,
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
        let chat = ctx.chat.as_ref().unwrap();
        self.seen = Some(ctx.clone());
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
        let commitments = if self.add {
            vec![crate::CommitmentChange::Add {
                item: "寄星图".into(),
                when: Some("2秒后".into()),
            }]
        } else {
            vec![]
        };
        Ok(DecisionPlan {
            tool: None,
            commitments,
            topic: chat.topic.clone(),
            choice: if self.add {
                Choice::Wait
            } else {
                Choice::Reply("A local reply".into())
            },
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

#[test]
fn ambiguous_follow_up_reaches_planner_with_multiple_bound_topics() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    say(&mut db, "old", "The #ferry leaves from pier seven.", 10);
    say(&mut db, "music", "Bring the #violin to the recital.", 11);
    say(&mut db, "new", "The #ferry timetable", 12);
    input(
        &mut db,
        "other",
        "The #ferry belongs to Bob.",
        13,
        "bob",
        false,
        None,
    );
    input(
        &mut db,
        "private",
        "My #ferry cabin is private.",
        14,
        "alice",
        true,
        None,
    );
    say(&mut db, "ask", "然后呢？", 15);
    let mut planner = Planner::default();
    db.decide("ask", &Timestamp(16), &mut planner).unwrap();
    let ctx = planner.seen.unwrap();
    let read = recall(&ctx);
    assert_eq!(ctx.question.text, "然后呢？");
    assert!(
        includes(read, "pier seven") && includes(read, "violin"),
        "{read:?}"
    );
    assert!(!includes(read, "Bob") && !includes(read, "cabin"));
    assert_eq!(read.meta.topics.len(), 2);
    for id in ["music", "new"] {
        assert!(
            read.meta
                .proofs
                .iter()
                .any(|(key, _)| key == &projection::event_ref(id))
        );
    }
    assert!(db.recall_current(&ctx, 16));
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &room(false), "new", &Timestamp(17))
        .unwrap();
    assert!(!db.recall_current(&ctx, 17));
    assert!(!db.snapshot().unwrap().queued_reply("ask"));
}

#[test]
fn explicit_quote_wins_and_new_entities_do_not_inherit_vague_context() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    say(&mut db, "sea", "The #ferry timetable", 10);
    say(&mut db, "music", "Remember the #violin recital.", 11);
    input(&mut db, "ask", "and then?", 12, "alice", false, Some("sea"));
    let ctx = query(&db, "ask", 13);
    let read = recall(&ctx);
    assert_eq!(read.meta.topics, ["sea"]);
    assert!(
        includes(read, "ferry") && !includes(read, "violin"),
        "{read:?}"
    );
    assert!(!temporal::follow_up("and then explain the lighthouse"));
    assert!(!temporal::follow_up("然后呢，新的场地在哪里？"));
}

#[test]
fn boundaries_stop_both_current_and_subsequent_carryover() {
    for text in ["换个话题", "别再提渡轮", "thanks", "don't mention that"] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(dir.path());
        say(&mut db, "prior", "The #ferry timetable", 10);
        say(&mut db, "stop", text, 11);
        assert!(recall(&query(&db, "stop", 12)).results.is_empty());
        say(&mut db, "ask", "然后呢？", 13);
        assert!(recall(&query(&db, "ask", 14)).results.is_empty(), "{text}");
    }
}

#[test]
fn only_cited_confirmed_delivery_cools_a_topic_across_rewording() {
    for (cite, outcome, cooled) in [
        (false, Receipt::Delivered("ok".into()), false),
        (true, Receipt::Rejected("no".into()), false),
        (true, Receipt::Unknown, false),
        (true, Receipt::Delivered("ok".into()), true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(dir.path());
        let lease = db.acquire(1000, &Timestamp(4)).unwrap();
        say(&mut db, "prior", "The #ferry timetable", 10);
        say(&mut db, "ask", "然后呢？", 11);
        let mut planner = Planner {
            cite,
            ..Planner::default()
        };
        db.decide("ask", &Timestamp(12), &mut planner).unwrap();
        db.dispatch("ask", &lease, &Timestamp(13), &mut Adapter(outcome))
            .unwrap();
        say(&mut db, "again", "A new #ferry schedule", 14);
        say(&mut db, "more", "还有呢？", 15);
        let next = query(&db, "more", 16);
        let read = recall(&next);
        assert_eq!(read.results.is_empty(), cooled, "{read:?}");
        if cooled {
            assert_eq!(read.trace.empty, Some(EmptyReason::AlreadyMentioned));
            say(
                &mut db,
                "specific",
                "Do you remember the #ferry schedule?",
                17,
            );
            assert!(includes(recall(&query(&db, "specific", 18)), "ferry"));
            // Start the ten-minute cooldown at the actual receipt (13),
            // not the planning decision (12).
            say(&mut db, "cooling", "然后呢？", 600_011);
            assert!(recall(&query(&db, "cooling", 600_012)).results.is_empty());
            say(&mut db, "expired", "然后呢？", 600_013);
            assert!(includes(recall(&query(&db, "expired", 600_014)), "ferry"));
        }
    }
}

#[test]
fn an_open_offered_commitment_can_continue_its_own_topic() {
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
    say(&mut db, "next", "然后呢？", 12);
    let ctx = query(&db, "next", 13);
    assert!(includes(recall(&ctx), "Pending · 寄星图"), "{ctx:?}");
    say(&mut db, "late", "然后呢？", 400_000);
    let late = query(&db, "late", 400_001);
    assert!(
        recall(&late)
            .results
            .iter()
            .all(|v| v.item.kind != MemoryKind::Prospective)
    );
}

#[test]
fn older_resolved_quote_and_zero_history_follow_the_host_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    say(
        &mut db,
        "old",
        "The amber notebook stayed inside the east cabinet.",
        10,
    );
    for i in 0..15 {
        say(
            &mut db,
            &format!("new-{i}"),
            "The violin recital is at noon.",
            11 + i,
        );
    }
    input(
        &mut db,
        "reference",
        "and then?",
        30,
        "alice",
        false,
        Some("old"),
    );
    let ctx = query(&db, "reference", 31);
    assert!(includes(recall(&ctx), "east cabinet"), "{ctx:?}");
    assert!(!includes(recall(&ctx), "recital"));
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
        &Timestamp(32),
    )
    .unwrap();
    say(&mut db, "bare", "tell me more", 33);
    assert!(recall(&query(&db, "bare", 34)).results.is_empty());
    say(&mut db, "direct", "Do you remember the amber notebook?", 35);
    assert!(includes(recall(&query(&db, "direct", 36)), "east cabinet"));
}

#[test]
fn private_chat_and_group_are_separate_and_unknown_people_stay_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    input(
        &mut db,
        "here",
        "琥珀笔记本在东边的柜子里",
        10,
        "alice",
        true,
        None,
    );
    say(&mut db, "there", "琥珀笔记本在西边的柜子里", 11);
    input(&mut db, "request", "后来呢？", 12, "alice", true, None);
    let ctx = query(&db, "request", 13);
    assert!(includes(recall(&ctx), "东边"), "{ctx:?}");
    assert!(!includes(recall(&ctx), "西边"));
    say(&mut db, "unknown", "What did Sam promise?", 14);
    let ctx = query(&db, "unknown", 15);
    assert_eq!(
        ctx.chat.as_ref().unwrap().recall_target,
        Some(RecallTarget::Unknown)
    );
    assert_eq!(
        recall(&ctx).trace.empty,
        Some(EmptyReason::UncertainIdentity)
    );
    assert!(recall(&ctx).results.is_empty());
}

#[test]
fn only_admitted_visible_anchors_can_supply_words() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(dir.path());
    say(&mut db, "hidden", "Keep this private: cabinet ledger.", 10);
    input(
        &mut db,
        "someone",
        "The proposed route is over the bridge.",
        11,
        "bob",
        false,
        None,
    );
    say(&mut db, "ask", "What else?", 12);
    let ctx = query(&db, "ask", 13);
    assert!(recall(&ctx).results.is_empty(), "{ctx:?}");
    assert!(recall(&ctx).meta.proofs.is_empty());
    say(
        &mut db,
        "old",
        "The amber notebook stayed inside the east cabinet.",
        14,
    );
    say(&mut db, "key", "amber notebook", 15);
    say(&mut db, "next", "And then?", 16);
    let ctx = query(&db, "next", 17);
    assert!(includes(recall(&ctx), "east cabinet"), "{ctx:?}");
}
