//! Strict scheduling against a synthetic planner and a second ledger connection.
use super::*;
use crate::{Choice, EventKind, PlannerTool, TokenQuote, TokenUsage, ToolRequest};
use aionema_life::{Audience, Grant, Scope};
use std::cell::Cell;
use std::result::Result as ModelResult;

const NOW: Timestamp = Timestamp(1);
const ID: &str = "question";

fn input() -> chat::ChatInput {
    chat::ChatInput {
        interaction: None,
        scope: Scope {
            platform: "console".into(),
            account: "local".into(),
            audience: Audience::Group,
            conversation: "observatory".into(),
            topic: None,
        },
        id: ID.into(),
        speaker: "visitor".into(),
        display: "Mira".into(),
        text: "How many stars?".into(),
        addressed: true,
        platform_time: None,
        attachment: None,
        reply_to: None,
        platform_fingerprint: None,
        platform_media: None,
    }
}

fn check_usage(state: &Snapshot, calls: u64, tokens: u64) {
    let budget = state.budget().unwrap().unwrap();
    let day = &budget.days[&0];
    assert_eq!((day.calls, day.tokens), (calls, tokens));
    assert_eq!(day.groups[0].scope, input().scope);
    assert_eq!(day.groups[0].calls, calls);
}

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    OneRound,
    Reply,
    Repeat,
    Recall,
}

struct Planner {
    observer: Ledger,
    menu: [PlannerTool; 1],
    answer: Answer,
    quotes: Cell<u64>,
    calls: u64,
    reads: u64,
    writer: Option<chat_roles::Replyer>,
    writing: bool,
}

impl Model for Planner {
    fn replyer(&self) -> Option<&chat_roles::Replyer> {
        self.writer.as_ref()
    }
    fn begin_reply(&mut self, draft: Option<&str>) -> ModelResult<(), String> {
        assert_eq!(draft, Some("Brief outline"));
        assert!(!self.writing);
        self.writing = true;
        Ok(())
    }

    fn hook_generation(&self) -> Option<&str> {
        Some("fixture")
    }

    fn tool_menu(&self) -> &[PlannerTool] {
        &self.menu
    }

    fn tool_current(&self) -> bool {
        self.observer.snapshot().unwrap().allows_chat_hooks(ID)
    }

    fn read_tool(
        &mut self,
        _: &Context,
        request: &ToolRequest,
    ) -> ModelResult<ToolEvidence, ToolStatus> {
        self.reads += 1;
        assert_eq!((self.calls, self.reads), (1, 1));
        let state = self.observer.snapshot().unwrap();
        check_usage(&state, 1, 6);
        assert!(!state.queued_reply(ID));
        let tool = request.resolve(&self.menu).unwrap();
        Ok(ToolEvidence {
            plugin: tool.plugin.clone(),
            name: tool.name.clone(),
            sources: vec![],
            history: vec![],
        })
    }

    fn token_quote(&self, _: &Context) -> ModelResult<TokenQuote, String> {
        self.quotes.set(self.quotes.get() + 1);
        assert_eq!(self.calls, self.reads + u64::from(self.writing));
        Ok(TokenQuote {
            input: if self.calls == 0 { 4 } else { 11 },
            max_output: 6,
        })
    }

    fn decide(&mut self, _: &Context) -> ModelResult<Choice, String> {
        unreachable!()
    }

    fn plan(&mut self, ctx: &Context) -> ModelResult<DecisionPlan, String> {
        self.calls += 1;
        assert_eq!(
            ctx.chat.as_ref().unwrap().room_prompt,
            "Use the observatory convention."
        );
        assert_eq!(self.quotes.get(), self.calls);
        let first = self.calls == 1;
        let (input, output, reserved) = if first { (4, 2, 10) } else { (11, 3, 23) };
        check_usage(&self.observer.snapshot().unwrap(), self.calls, reserved);
        if !first && self.answer == Answer::Recall {
            let mut recall = ctx.question.clone();
            recall.id = "recall".into();
            recall.kind = EventKind::Withdraw {
                question: ID.into(),
            };
            assert!(self.observer.recall_chat(recall, &NOW).unwrap());
        }
        let tool = ((first && self.writer.is_none()) || self.answer == Answer::Repeat).then(|| {
            ToolRequest {
                tool: 1,
                arguments: serde_json::json!({}),
            }
        });
        Ok(DecisionPlan {
            reply_to: Default::default(),
            meaning: None,
            choice: if tool.is_some() {
                Choice::Silence
            } else if first {
                Choice::Reply("Brief outline".into())
            } else {
                Choice::Reply("Seven.".into())
            },
            tool,
            model: Some(ModelCall {
                profile: if self.writing { "writer" } else { "fixture" }.into(),
                provider: "synthetic".into(),
                requested_model: "fixed".into(),
                returned_model: None,
                template: "fixture".into(),
                max_output_tokens: 6,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage {
                    cached_input: None,
                    input: Some(input),
                    output: Some(output),
                    total: Some(input + output),
                },
            }),
            topic: None,
            knowledge: None,
            commitments: vec![],
            learning: vec![],
        })
    }
}

fn run(answer: Answer, calls: u64, daily: u64, turn: u64) -> Snapshot {
    scenario(answer, calls, daily, turn, false)
}
fn scenario(answer: Answer, calls: u64, daily: u64, turn: u64, split: bool) -> Snapshot {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let birth = BirthProfile {
        name: "Synthetic".into(),
        source: "synthetic/tools".into(),
        grants: vec![Grant {
            scope: input().scope,
            can_send: true,
        }],
    };
    let mut db = Ledger::create(&path, birth, &NOW, Gate::MentionsOnly).unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    let limits = attention::Limits {
        retained_bytes: 100_000,
        conversation_bytes: 80_000,
        checkpoint_bytes: 200_000,
        hot_bytes: 8192,
        turn_tokens: turn,
        online_tokens_per_day: daily,
        calls_per_group_per_day: calls,
        unaddressed_replies_per_group_per_day: 1,
        background_jobs_per_day: 0,
        background_tokens_per_day: 0,
        batch_ms: 0,
        window_ms: 1000,
    };
    db.configure_attention(attention::Policy::MentionsOnly, limits, &NOW)
        .unwrap();
    let profile = binding::ModelRef {
        name: "fixture".into(),
        generation: "one".into(),
        provider: "synthetic".into(),
        model: "fixed".into(),
    };
    db.select_room_model(&input().scope, 0, Some(profile), "owner", &NOW)
        .unwrap();
    let writer = if split {
        let operator = editor::EditorIdentity {
            operator: "owner".into(),
            login: "session".into(),
            expected_branch: None,
        };
        let state = db.snapshot().unwrap();
        let target = binding::ModelRef {
            name: "writer".into(),
            generation: "two".into(),
            provider: "synthetic".into(),
            model: "fixed".into(),
        };
        db.set_replyer(&operator, state.birth().life_id, 0, 1, Some(target), &NOW)
            .unwrap();
        Some(db.snapshot().unwrap().replyer())
    } else {
        None
    };
    let mut planner = Planner {
        writer,
        writing: false,
        observer: Ledger::open(&path).unwrap(),
        menu: [PlannerTool {
            plugin: "demo.stars".into(),
            name: "count".into(),
            description: "Count stars.".into(),
            parameters: vec![],
        }],
        answer,
        quotes: Cell::new(0),
        calls: 0,
        reads: 0,
    };
    db.set_room_options(
        &editor::EditorIdentity {
            operator: "owner".into(),
            login: "tools".into(),
            expected_branch: None,
        },
        &input().scope,
        options::Update {
            life: db.snapshot().unwrap().birth().life_id,
            version: 0,
            source_version: 0,
            options: options::Options {
                prompt: "Use the observatory convention.".into(),
                ..Default::default()
            },
        },
        &NOW,
    )
    .unwrap();
    let at_limit = answer == Answer::OneRound && !split;
    if answer == Answer::OneRound {
        let mut row = db
            .snapshot()
            .unwrap()
            .learning_settings(&input().scope)
            .unwrap();
        row.settings.planning_round_limit = 1;
        db.set_learning_settings(
            &editor::EditorIdentity {
                operator: "owner".into(),
                login: "tools".into(),
                expected_branch: None,
            },
            &input().scope,
            row.version,
            row.settings,
            &NOW,
        )
        .unwrap();
    }
    assert!(db.receive_chat(input(), &NOW).unwrap());
    db.decide(ID, &NOW, &mut planner).unwrap();
    let state = db.snapshot().unwrap();
    assert!(!state.needs_plan(ID));
    assert_eq!(planner.reads, u64::from(!split && !at_limit));
    assert!(!db.receive_chat(input(), &NOW).unwrap());
    db.decide(ID, &NOW, &mut planner).unwrap();
    assert_eq!(db.snapshot().unwrap().revision(), state.revision());
    assert_eq!(planner.quotes.get(), if at_limit { 1 } else { 2 });
    state
}

#[test]
fn last_planning_round_charges_only_the_planner_unless_it_authorizes_a_writer() {
    let stopped = run(Answer::OneRound, 2, 23, 23);
    check_usage(&stopped, 1, 6);
    assert!(!stopped.queued_reply(ID));
    assert_eq!(
        stopped.trace().last().unwrap().stage,
        Stage::ToolStopped(ToolStatus::PlanningRoundLimit)
    );
    let written = scenario(Answer::OneRound, 2, 23, 23, true);
    check_usage(&written, 2, 20);
    assert_eq!(written.queued_action(ID).unwrap().text, "Seven.");
}

#[test]
fn each_generation_settles_before_reusing_the_turn_budget() {
    // The second reservation fits exactly after releasing four unused tokens.
    let state = run(Answer::Reply, 2, 23, 23);
    check_usage(&state, 2, 20);
    assert_eq!(state.queued_action(ID).unwrap().text, "Seven.");
    assert!(state.trace().iter().any(|r| matches!(&r.stage,
        Stage::ToolCall { status: ToolStatus::Requested, model_call, .. }
            if model_call.usage.total == Some(6))));
    assert!(state.trace().iter().any(|r| matches!(&r.stage,
        Stage::Decision { model_call: Some(call), .. } if call.usage.total == Some(14))));
}

#[test]
fn the_second_quote_must_fit_the_group_day_and_combined_turn_limits() {
    for (calls, day, turn) in [(1, 23, 23), (2, 22, 23), (2, 23, 22)] {
        let state = run(Answer::Reply, calls, day, turn);
        check_usage(&state, 1, 6);
        assert!(!state.queued_reply(ID));
        assert_eq!(
            state.trace().last().unwrap().stage,
            Stage::ToolStopped(ToolStatus::Budget)
        );
    }
}

#[test]
fn repeated_selection_and_inflight_recall_charge_both_calls_without_a_reply() {
    for (answer, status) in [
        (Answer::Repeat, ToolStatus::Repeated),
        (Answer::Recall, ToolStatus::Stale),
    ] {
        let state = run(answer, 2, 23, 23);
        check_usage(&state, 2, 20);
        assert!(!state.queued_reply(ID));
        assert_eq!(
            state.trace().last().unwrap().stage,
            Stage::ToolStopped(status)
        );
    }
}

#[test]
fn separate_writer_uses_the_remaining_turn_budget_and_never_sends_the_outline() {
    let state = scenario(Answer::Reply, 2, 23, 23, true);
    check_usage(&state, 2, 20);
    assert_eq!(state.queued_action(ID).unwrap().text, "Seven.");
    assert!(
        state
            .trace()
            .iter()
            .any(|r| matches!(&r.stage,Stage::PlannerCall(call) if call.profile=="fixture"))
    );
    assert!(state.trace().iter().any(
        |r| matches!(&r.stage,Stage::Decision{model_call:Some(call),..} if call.profile=="writer")
    ));
    assert!(
        !serde_json::to_string(&state)
            .unwrap()
            .contains("Brief outline")
    );
    for (calls, day, turn) in [(1, 23, 23), (2, 22, 23), (2, 23, 22)] {
        let state = scenario(Answer::Reply, calls, day, turn, true);
        check_usage(&state, 1, 6);
        assert!(!state.queued_reply(ID));
        assert_eq!(
            state.trace().last().unwrap().stage,
            Stage::ReplyStopped(ToolStatus::Budget)
        );
    }
    let recalled = scenario(Answer::Recall, 2, 23, 23, true);
    check_usage(&recalled, 2, 20);
    assert!(!recalled.queued_reply(ID));
    assert_eq!(
        recalled.trace().last().unwrap().stage,
        Stage::ReplyStopped(ToolStatus::Stale)
    );
}

mod native;
