//! Direct host queries require no installed plugin or plugin capability.
use super::*;
use serde_json::json;

struct Native {
    calls: u64,
    quotes: Cell<u64>,
    writer: Option<chat_roles::Replyer>,
    writing: bool,
    repeat: bool,
}

impl Model for Native {
    fn replyer(&self) -> Option<&chat_roles::Replyer> {
        self.writer.as_ref()
    }

    fn begin_reply(&mut self, draft: Option<&str>) -> ModelResult<(), String> {
        assert!(self.writer.is_some() && draft.is_none() && !self.writing);
        self.writing = true;
        Ok(())
    }

    fn decide(&mut self, _: &Context) -> ModelResult<Choice, String> {
        unreachable!()
    }

    fn token_quote(&self, ctx: &Context) -> ModelResult<TokenQuote, String> {
        let next = ctx.chat.as_ref().unwrap().tool_result.is_some();
        assert_eq!(next, self.calls == 1);
        self.quotes.set(self.quotes.get() + 1);
        Ok(TokenQuote {
            input: if next { 11 } else { 4 },
            max_output: 6,
        })
    }

    fn plan(&mut self, ctx: &Context) -> ModelResult<DecisionPlan, String> {
        self.calls += 1;
        let chat = ctx.chat.as_ref().unwrap();
        let first = self.calls == 1;
        if first {
            assert!(chat.tools.is_empty() && chat.tool_result.is_none());
            assert!(memory::menu(ctx).contains(&"memory.search"));
        } else {
            assert!(
                !self.writing,
                "Only the planner can decide to speak after a memory read"
            );
            let marker = chat.tool_result.as_ref().unwrap();
            assert!(memory::valid_answer(ctx, marker));
            assert!(memory::menu(ctx).is_empty() && chat.tools.is_empty());
            assert_eq!(marker.name, "memory.search");
            assert!(matches!(marker.text.as_str(), "empty" | "unavailable"));
        }
        let tool = (first || self.repeat).then(|| {
            memory::decode(json!({
            "operation":"memory.search","arguments":{"query":"synthetic-query-never-log","limit":1}
        })).unwrap()
        });
        let (input, output) = if first { (4, 2) } else { (11, 3) };
        Ok(DecisionPlan {
            reply_to: Default::default(),
            meaning: None,
            choice: Choice::Silence,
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
                    input: Some(input),
                    output: Some(output),
                    total: Some(input + output),
                    cached_input: None,
                },
            }),
            topic: None,
            commitments: vec![],
            learning: vec![],
            knowledge: None,
        })
    }
}

fn run_native(budget: Option<u64>, writer: bool, repeat: bool) -> Snapshot {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Ledger::create(
        dir.path().join("life"),
        BirthProfile {
            name: "Synthetic".into(),
            source: "synthetic/memory".into(),
            grants: vec![Grant {
                scope: input().scope,
                can_send: true,
            }],
        },
        &NOW,
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &NOW).unwrap();
    if let Some(calls) = budget {
        db.configure_attention(
            attention::Policy::MentionsOnly,
            attention::Limits {
                retained_bytes: 100_000,
                conversation_bytes: 80_000,
                checkpoint_bytes: 200_000,
                hot_bytes: 8192,
                turn_tokens: 23,
                online_tokens_per_day: 23,
                calls_per_group_per_day: calls,
                unaddressed_replies_per_group_per_day: 1,
                background_jobs_per_day: 0,
                background_tokens_per_day: 0,
                batch_ms: 0,
                window_ms: 1000,
            },
            &NOW,
        )
        .unwrap();
    }
    let model = |name: &str| binding::ModelRef {
        name: name.into(),
        generation: "one".into(),
        provider: "synthetic".into(),
        model: "fixed".into(),
    };
    db.select_room_model(&input().scope, 0, Some(model("fixture")), "owner", &NOW)
        .unwrap();
    let writer = writer.then(|| {
        let operator = editor::EditorIdentity {
            operator: "owner".into(),
            login: "session".into(),
            expected_branch: None,
        };
        let life = db.snapshot().unwrap().birth().life_id;
        db.set_replyer(&operator, life, 0, 1, Some(model("writer")), &NOW)
            .unwrap();
        db.snapshot().unwrap().replyer()
    });
    let mut planner = Native {
        calls: 0,
        quotes: Cell::new(0),
        writer,
        writing: false,
        repeat,
    };
    db.receive_chat(input(), &NOW).unwrap();
    db.decide(ID, &NOW, &mut planner).unwrap();
    let state = db.snapshot().unwrap();
    let calls = if budget == Some(1) { 1 } else { 2 };
    assert_eq!(planner.calls, calls);
    assert_eq!(planner.quotes.get(), if budget.is_some() { 2 } else { 0 });
    assert!(!state.queued_reply(ID));
    assert!(state.trace().iter().any(|r| matches!(&r.stage,
        Stage::ToolCall { plugin:None, name:Some(name), status:ToolStatus::Requested, .. }
        if name == "memory.search")));
    assert!(
        !serde_json::to_string(&state)
            .unwrap()
            .contains("synthetic-query-never-log")
    );
    if budget.is_some() {
        check_usage(&state, calls, if calls == 1 { 6 } else { 20 });
    }
    state
}

#[test]
fn an_empty_read_can_end_in_silence_with_or_without_a_pinned_writer() {
    for budget in [None, Some(2)] {
        for split in [false, true] {
            let state = run_native(budget, split, false);
            assert!(state.trace().iter().any(|r| matches!(&r.stage,
                Stage::Decision { choice:Choice::Silence, model_call:Some(call), .. }
                if call.profile == "fixture")));
        }
    }
}

#[test]
fn repeated_reads_and_exhausted_budgets_are_charged_once_per_actual_call() {
    let repeated = run_native(Some(2), false, true);
    assert_eq!(
        repeated.trace().last().unwrap().stage,
        Stage::ToolStopped(ToolStatus::Repeated)
    );
    let limited = run_native(Some(1), false, false);
    assert_eq!(
        limited.trace().last().unwrap().stage,
        Stage::ToolStopped(ToolStatus::Budget)
    );
}
