//! Local conversations with a metered provider and a fixed ledger clock.
use super::*;
use crate::{Choice, EVENT_VERSION, TokenQuote, store::fixture};
use aionema_life::Grant;

fn room() -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "fixture".into(),
        conversation: "test".into(),
        audience: Audience::Group,
        topic: None,
    }
}

fn batch(dir: &tempfile::TempDir, tokens: u64) -> (Ledger, [String; 2]) {
    batch_with_rounds(dir, tokens, 8)
}

fn batch_with_rounds(dir: &tempfile::TempDir, tokens: u64, limit: u8) -> (Ledger, [String; 2]) {
    let ids = ["one".to_owned(), "two".to_owned()];
    let mut db = Ledger::create(
        dir.path().join("life"),
        BirthProfile {
            name: "Synthetic".into(),
            source: "native/test".into(),
            grants: vec![Grant {
                scope: room(),
                can_send: true,
            }],
        },
        &Timestamp(0),
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(0)).unwrap();
    db.configure_attention(
        attention::Policy::MentionsOnly,
        attention::Limits {
            retained_bytes: 100_000,
            conversation_bytes: 80_000,
            checkpoint_bytes: 200_000,
            hot_bytes: 8192,
            turn_tokens: tokens,
            online_tokens_per_day: 100,
            calls_per_group_per_day: 5,
            unaddressed_replies_per_group_per_day: 2,
            background_jobs_per_day: 0,
            background_tokens_per_day: 0,
            batch_ms: 0,
            window_ms: 1000,
        },
        &Timestamp(0),
    )
    .unwrap();
    fixture::bind(&mut db, &room(), &Timestamp(0));
    let mut row = db.snapshot().unwrap().learning_settings(&room()).unwrap();
    row.settings.planning_round_limit = limit;
    db.set_learning_settings(
        &editor::EditorIdentity {
            operator: "owner".into(),
            login: "group".into(),
            expected_branch: None,
        },
        &room(),
        row.version,
        row.settings,
        &Timestamp(0),
    )
    .unwrap();
    for id in &ids {
        db.observe(
            Event {
                version: EVENT_VERSION,
                id: id.clone(),
                scope: room(),
                speaker: "guest".into(),
                text: "same".into(),
                platform_time: None,
                kind: EventKind::Message {
                    display: "Guest".into(),
                    addressed: true,
                    deadline: 501,
                    reply_to: None,
                    media: None,
                    interaction: None,
                },
            },
            &Timestamp(1),
        )
        .unwrap();
    }
    assert!(db.sample_group(&room(), &ids, &Timestamp(2)).unwrap());
    (db, ids)
}

#[derive(Default)]
struct Read {
    calls: usize,
    revoke: Option<Ledger>,
}

impl ReviewModel for Read {
    fn review_quote(&self, _: &Input) -> std::result::Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: 6,
            max_output: 4,
        })
    }
    fn review(&mut self, _: &Input) -> std::result::Result<(Option<Verdict>, ModelCall), String> {
        self.calls += 1;
        if let Some(mut other) = self.revoke.take() {
            other
                .grant_chat_scope(
                    Grant {
                        scope: room(),
                        can_send: false,
                    },
                    &Timestamp(3),
                )
                .unwrap();
        }
        let mut call = fixture::call(&fixture::pin());
        call.template = "conversation-review-v1".into();
        Ok((
            Some(Verdict {
                focus: vec![2],
                holds: vec![],
            }),
            call,
        ))
    }
}

#[test]
fn a_batch_budgets_the_short_read_once_and_never_promotes_every_line_at_one_round() {
    for limit in [1u8, 2] {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, ids) = batch_with_rounds(&dir, 60, limit);
        let mut model = Read::default();
        db.review_group(&room(), &ids, 1, true, &Timestamp(3), &mut model)
            .unwrap();
        assert_eq!(model.calls, usize::from(limit - 1));
        let snap = db.snapshot().unwrap();
        assert!(!snap.needs_plan(&ids[0]));
        assert!(snap.needs_plan(&ids[1]));
        let mut plan = fixture::plan(Choice::Silence);
        plan.tool = tools::memory::decode(json!({"operation":"memory.search","arguments":{}}));
        fixture::decide(&mut db, &ids[1], &Timestamp(4), plan);
        let snap = db.snapshot().unwrap();
        assert!(
            ids.iter()
                .all(|id| !snap.needs_plan(id) && !snap.queued_reply(id))
        );
        let budget = snap.budget().unwrap().unwrap();
        let day = &budget.days[&0];
        assert_eq!(
            (day.calls, day.tokens),
            (u64::from(limit), u64::from(limit) * 8)
        );
        assert_eq!(
            snap.trace().last().unwrap().stage,
            Stage::ToolStopped(crate::ToolStatus::PlanningRoundLimit)
        );
    }
}

#[test]
fn one_daily_charge_and_a_shared_turn_ceiling_for_every_focused_message() {
    // The short read reserves 10, settles at 8. The next request reserves
    // another 10 only if the total still fits in the same turn.
    for (tokens, expected) in [(9, 0), (17, 1), (18, 2)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, ids) = batch(&dir, tokens);
        let mut model = Read::default();
        assert!(db.sample_group(&room(), &ids, &Timestamp(2)).is_err());
        assert!(
            db.review_group(
                &room(),
                &[ids[1].clone(), ids[0].clone()],
                1,
                true,
                &Timestamp(3),
                &mut model
            )
            .is_err()
        );
        assert!(
            db.review_group(&room(), &ids, 2, true, &Timestamp(3), &mut model)
                .is_err()
        );
        assert_eq!(model.calls, 0);
        db.review_group(&room(), &ids, 1, true, &Timestamp(3), &mut model)
            .unwrap();
        assert_eq!(model.calls, usize::from(expected > 0));
        let snap = db.snapshot().unwrap();
        assert!(!snap.needs_plan(&ids[0]));
        assert_eq!(snap.needs_plan(&ids[1]), expected > 0);
        if expected > 0 {
            fixture::decide(
                &mut db,
                &ids[1],
                &Timestamp(4),
                fixture::plan(Choice::Silence),
            );
        }
        assert!(
            db.review_group(&room(), &ids, 1, true, &Timestamp(5), &mut model)
                .is_err()
        );
        let final_state = db.snapshot().unwrap();
        assert!(!final_state.needs_plan(&ids[1]));
        let budget = final_state.budget().unwrap().unwrap();
        let day = budget.days.get(&0).cloned().unwrap_or_default();
        assert_eq!((day.calls, day.tokens), (expected, expected * 8));
    }
}

#[test]
fn revoking_the_source_during_review_prevents_full_planning() {
    let dir = tempfile::tempdir().unwrap();
    let (mut db, ids) = batch(&dir, 30);
    let mut model = Read {
        calls: 0,
        revoke: Some(Ledger::open(dir.path().join("life")).unwrap()),
    };
    db.review_group(&room(), &ids, 1, true, &Timestamp(3), &mut model)
        .unwrap();
    let s = db.snapshot().unwrap();
    assert_eq!(model.calls, 1);
    assert!(
        ids.iter()
            .all(|id| !s.needs_plan(id) && !s.queued_reply(id))
    );
    assert_eq!(s.budget().unwrap().unwrap().days[&0].tokens, 8);
    assert_eq!(
        s.trace()
            .iter()
            .filter(
                |r| matches!(&r.stage,Stage::GroupReview(read) if read.result == Outcome::Stale)
            )
            .count(),
        2
    );
}
