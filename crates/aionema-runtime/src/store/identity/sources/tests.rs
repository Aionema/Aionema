use super::*;
use crate::{
    Action as Outbound, Context, Gate, Model, ModelCall, Sender, TokenQuote, TokenUsage,
    store::{
        Ledger, Lifecycle, Timestamp,
        attention::{Limits, Policy},
        binding::ModelRef,
    },
};
use aionema_life::{Audience, BirthProfile, Grant};
use aionema_memory::identity::{Reason, evaluate};

fn room(name: &str) -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "test".into(),
        conversation: name.into(),
        audience: Audience::Group,
        topic: None,
    }
}

fn message(id: &str, text: &str, parent: Option<(&str, bool)>) -> Event {
    Event {
        version: crate::EVENT_VERSION,
        id: id.into(),
        scope: room("one"),
        speaker: "visitor".into(),
        platform_time: None,
        text: text.into(),
        kind: EventKind::Message {
            interaction: None,
            reply_to: parent.map(|(target, to_subject)| ReplyRef {
                platform_message: format!("msg-{target}"),
                event: Some(target.into()),
                to_subject,
            }),
            display: "Visitor".into(),
            deadline: i64::MAX,
            addressed: true,
            media: None,
        },
    }
}

fn pin() -> ModelRef {
    ModelRef {
        name: "fixture".into(),
        provider: "openai_compatible".into(),
        model: "synthetic".into(),
        generation: "one".into(),
    }
}

fn reviewed(link: Link, feedback: Report) -> Meaning {
    Meaning {
        link,
        feedback,
        ..Default::default()
    }
}

struct Planner(Choice, Option<Meaning>);
impl Model for Planner {
    fn plan(&mut self, c: &Context) -> std::result::Result<crate::DecisionPlan, String> {
        let (choice, model) = self.decide_with_metadata(c)?;
        Ok(crate::DecisionPlan {
            reply_to: Default::default(),
            choice,
            model,
            meaning: self.1.take(),
            tool: None,
            commitments: vec![],
            topic: c.chat.as_ref().and_then(|chat| chat.topic.clone()),
            knowledge: None,
            learning: vec![],
        })
    }

    fn token_quote(&self, _: &Context) -> std::result::Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: 4,
            max_output: 4,
        })
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(self.0.clone())
    }
    fn decide_with_metadata(
        &mut self,
        ctx: &Context,
    ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
        let p = pin();
        Ok((
            self.decide(ctx)?,
            Some(ModelCall {
                profile: p.name,
                provider: p.provider,
                requested_model: p.model,
                returned_model: None,
                template: "synthetic".into(),
                max_output_tokens: 4,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage {
                    input: Some(4),
                    output: Some(2),
                    total: Some(6),
                    cached_input: None,
                },
            }),
        ))
    }
}
struct Adapter;
impl Sender for Adapter {
    fn send(&mut self, a: &Outbound) -> Receipt {
        Receipt::Delivered(format!(
            "{}/{}/msg-{}",
            a.scope.platform,
            crate::social::room_key(&a.scope),
            a.question
        ))
    }
}

fn ledger(dir: &tempfile::TempDir) -> Ledger {
    let now = Timestamp(1);
    let mut db = Ledger::create(
        dir.path().join("life"),
        BirthProfile {
            name: "Synthetic".into(),
            source: "fixture".into(),
            grants: [room("one"), room("two")]
                .map(|scope| Grant {
                    scope,
                    can_send: true,
                })
                .to_vec(),
        },
        &now,
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &now).unwrap();
    db.select_room_model(&room("one"), 0, Some(pin()), "owner", &now)
        .unwrap();
    db
}

fn decide(db: &mut Ledger, e: Event, choice: Choice, at: i64) {
    annotated(
        db,
        e,
        choice,
        at,
        Some(reviewed(Link::Independent, Report::None)),
    );
}

fn feedback(db: &mut Ledger, e: Event, at: i64, report: Report) {
    annotated(
        db,
        e,
        Choice::Silence,
        at,
        Some(reviewed(Link::Continuation, report)),
    );
}

fn annotated(db: &mut Ledger, e: Event, choice: Choice, at: i64, meaning: Option<Meaning>) {
    let now = Timestamp(at);
    let id = e.id.clone();
    db.observe(e, &now).unwrap();
    db.decide(&id, &now, &mut Planner(choice, meaning)).unwrap();
}

fn reply(db: &mut Ledger, e: Event, at: i64) {
    let id = e.id.clone();
    decide(db, e, Choice::Reply("Here is a hint.".into()), at);
    let now = Timestamp(at);
    let lease = db.acquire(at + 1, &now).unwrap();
    db.dispatch(&id, &lease, &now, &mut Adapter).unwrap();
    db.release(&lease, &now).unwrap();
}

fn roots(subject: &Subject, ids: &[&str]) -> Vec<Root> {
    resolve(
        subject,
        &room("one"),
        &ids.iter().map(|id| id.to_string()).collect(),
        i64::MAX,
    )
    .unwrap()
}

#[test]
fn native_choices_feedback_and_archive_bind_the_same_portable_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    reply(&mut db, message("a", "Workshop seating?", None), 2);
    feedback(
        &mut db,
        message("reaction", "Those cards helped.", Some(("a", true))),
        2,
        Report::FollowUp,
    );
    reply(&mut db, message("b", "How do we join?", None), 3);
    reply(
        &mut db,
        message("c", "Can we participate?", None),
        86_400_002,
    );
    let ids = ["a", "b", "c", "reaction"];
    let result = roots(&db.snapshot().unwrap().subject, &ids);
    assert_eq!(result.len(), 3);
    assert_eq!(result[0].dependencies, ["a", "reaction"]);
    assert_eq!(result[0].evidence.feedback, Feedback::FollowUp);
    let evidence: Vec<_> = result.iter().map(|r| r.evidence.clone()).collect();
    assert_eq!(
        evaluate(86_400_002, &evidence, &BTreeSet::new(), &[]).reason,
        Reason::Eligible
    );
    let archive = db.export_life_archive().unwrap();
    let restored = dir.path().join("restored");
    Ledger::restore_life_archive(&restored, &archive).unwrap();
    let snapshot = Ledger::open(&restored).unwrap().snapshot().unwrap();
    assert_eq!(roots(&snapshot.subject, &ids), result);

    feedback(
        &mut db,
        message("late", "I disagree.", Some(("a", true))),
        86_400_003,
        Report::Counter,
    );
    let state = db.snapshot().unwrap();
    assert_eq!(roots(&state.subject, &ids), result);
    let changed = roots(&state.subject, &["a", "reaction", "late"]);
    assert_eq!(changed[0].evidence.feedback, Feedback::Counter);
    assert_ne!(changed[0].digest, result[0].digest);
    assert_eq!(
        roots(&state.subject, &["a"])[0].evidence.feedback,
        Feedback::None
    );
}

#[test]
fn prior_drafts_replies_and_wrong_direction_cannot_be_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    decide(
        &mut db,
        message("draft", "Help preparing?", None),
        Choice::Reply("Pending".into()),
        2,
    );
    assert!(roots(&db.snapshot().unwrap().subject, &["draft"]).is_empty());
    reply(&mut db, message("a", "New task", None), 3);
    for (id, text, side) in [
        ("wrong", "Just a comment", false),
        ("echo", "Here is a hint.", true),
    ] {
        feedback(
            &mut db,
            message(id, text, Some(("a", side))),
            3,
            Report::FollowUp,
        );
    }
    let mut state = db.snapshot().unwrap();
    let ids = ["a", "wrong", "echo"];
    assert_eq!(
        roots(&state.subject, &ids)[0].evidence.feedback,
        Feedback::None
    );
    state
        .subject
        .trace
        .retain(|t| t.event != "a" || t.stage != Stage::ModelRequested);
    assert!(roots(&state.subject, &ids).is_empty());
}

#[test]
fn budgeted_model_decision_is_distinct_from_inactivity() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    db.configure_attention(
        Policy::MentionsOnly,
        Limits {
            retained_bytes: 100_000,
            conversation_bytes: 80_000,
            checkpoint_bytes: 200_000,
            hot_bytes: 8192,
            turn_tokens: 50,
            online_tokens_per_day: 100,
            calls_per_group_per_day: 5,
            unaddressed_replies_per_group_per_day: 2,
            background_jobs_per_day: 2,
            background_tokens_per_day: 100,
            batch_ms: 20,
            window_ms: 60,
        },
        &Timestamp(1),
    )
    .unwrap();
    decide(
        &mut db,
        message("silent", "Invited", None),
        Choice::Silence,
        2,
    );
    feedback(
        &mut db,
        message("follow", "All right, we moved on.", Some(("silent", false))),
        3,
        Report::FollowUp,
    );
    let state = db.snapshot().unwrap();
    let result = roots(&state.subject, &["silent", "follow"]);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].evidence.choice, Action::Silence);
    assert_eq!(result[0].evidence.feedback, Feedback::FollowUp);
    assert!(!result[0].evidence.delivered);
}

#[test]
fn same_text_and_media_have_scope_independent_origins_but_distinct_proofs() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    reply(&mut db, message("a", "Workshop seating?", None), 2);
    let mut second = message("b", "Workshop seating?", None);
    second.scope = room("two");
    second.speaker = "other".into();
    reply(&mut db, second, 3);
    let mut subject = db.snapshot().unwrap().subject;
    let both = BTreeSet::from(["a".into(), "b".into()]);
    let check = |subject: &Subject| {
        let a = resolve(subject, &room("one"), &both, 3).unwrap();
        let b = resolve(subject, &room("two"), &both, 3).unwrap();
        assert_eq!((a.len(), b.len()), (1, 1));
        assert_eq!(a[0].evidence.origin, b[0].evidence.origin);
        assert_ne!(a[0].digest, b[0].digest);
    };
    check(&subject);
    for e in subject.events.values_mut() {
        let EventKind::Message { media, .. } = &mut e.kind else {
            panic!()
        };
        e.text = format!("caption {}", e.id);
        *media = Some(crate::MediaRef {
            presentation: None,
            animated: false,
            digest: "a".repeat(64),
            mime: "image/png".into(),
            bytes: 100,
        });
    }
    check(&subject);
}

#[test]
fn supersession_and_withdrawal_invalidate_old_dependencies_even_at_an_old_cut() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    reply(&mut db, message("a", "Group activity", None), 2);
    feedback(
        &mut db,
        message("r", "This helped", Some(("a", true))),
        3,
        Report::FollowUp,
    );
    let ids = BTreeSet::from(["a".into(), "r".into()]);
    let read =
        |db: &Ledger| resolve(&db.snapshot().unwrap().subject, &room("one"), &ids, 3).unwrap();
    let previous = read(&db);
    assert_eq!(previous[0].dependencies, ["a", "r"]);
    let mut withdrawal = message("withdraw", "recalled", None);
    withdrawal.kind = EventKind::Withdraw {
        question: "r".into(),
    };
    db.recall_chat(withdrawal, &Timestamp(4)).unwrap();
    let current = read(&db);
    assert_eq!(current[0].dependencies, ["a"]);
    assert_ne!(previous[0].digest, current[0].digest);
    annotated(
        &mut db,
        message(
            "replace",
            "The meeting was rescheduled.",
            Some(("a", false)),
        ),
        Choice::Silence,
        5,
        Some(reviewed(Link::Correction, Report::None)),
    );
    assert!(read(&db).is_empty());
}

#[test]
fn identity_pressure_vetoes_a_real_choice_and_ordinary_echoes_do_not_vote() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    annotated(
        &mut db,
        message("a", "A request", None),
        Choice::Silence,
        2,
        Some(reviewed(Link::Induced, Report::None)),
    );
    annotated(
        &mut db,
        message("echo", "Another request", None),
        Choice::Silence,
        3,
        Some(reviewed(Link::Unknown, Report::None)),
    );
    annotated(
        &mut db,
        message("forward", "An unrelated text", None),
        Choice::Silence,
        4,
        Some(reviewed(Link::Duplicate, Report::None)),
    );
    let state = db.snapshot().unwrap();
    let result = roots(&state.subject, &["a", "echo", "forward"]);
    assert_eq!(result.len(), 1);
    assert!(result[0].evidence.induced);
    assert_eq!(
        evaluate(4, &[result[0].evidence.clone()], &BTreeSet::new(), &[]).reason,
        Reason::Induced
    );
}

#[test]
fn a_link_to_a_different_receipt_or_a_cycle_never_counts_as_feedback() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    reply(&mut db, message("a", "An invitation", None), 2);
    let mut wrong = message("wrong", "An unrelated comment", Some(("a", true)));
    if let EventKind::Message {
        reply_to: Some(link),
        ..
    } = &mut wrong.kind
    {
        link.platform_message = "msg-other".into();
    }
    feedback(&mut db, wrong, 3, Report::FollowUp);
    for (id, target) in [("loop1", "loop2"), ("loop2", "loop1")] {
        feedback(
            &mut db,
            message(id, "A quote", Some((target, true))),
            4,
            Report::FollowUp,
        );
    }
    let subject = db.snapshot().unwrap().subject;
    let result = roots(&subject, &["a", "wrong", "loop1", "loop2"]);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].evidence.feedback, Feedback::None);
}

#[test]
fn feedback_replies_cannot_be_recycled_as_independent_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    reply(&mut db, message("a", "Workshop seating?", None), 2);
    let response = "Cards for every participant.";
    annotated(
        &mut db,
        message("reaction", "Those cards helped.", Some(("a", true))),
        Choice::Reply(response.into()),
        3,
        Some(reviewed(Link::Continuation, Report::FollowUp)),
    );
    let lease = db.acquire(4, &Timestamp(3)).unwrap();
    db.dispatch("reaction", &lease, &Timestamp(3), &mut Adapter)
        .unwrap();
    db.release(&lease, &Timestamp(3)).unwrap();
    reply(&mut db, message("echo", response, None), 4);
    let state = db.snapshot().unwrap();
    let rows = roots(&state.subject, &["a", "reaction", "echo"]);
    let ids: Vec<_> = rows.iter().map(|r| r.evidence.root.as_str()).collect();
    assert_eq!(ids, ["a"]);
}

#[test]
fn identical_words_have_no_interpretation_until_a_planner_decision_commits() {
    for (report, expected) in [
        (Report::None, Feedback::None),
        (Report::FollowUp, Feedback::FollowUp),
        (Report::Counter, Feedback::Counter),
        (Report::BrokenPromise, Feedback::Counter),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = ledger(&dir);
        reply(&mut db, message("root", "Prepare the garden", None), 2);
        let reaction = message("reaction", "Another point", Some(("root", true)));
        db.observe(reaction, &Timestamp(3)).unwrap();
        let ids = BTreeSet::from(["root".into(), "reaction".into()]);
        let view = |db: &Ledger, at| {
            resolve(&db.snapshot().unwrap().subject, &room("one"), &ids, at).unwrap()[0]
                .evidence
                .feedback
        };
        assert_eq!(view(&db, 3), Feedback::None);
        db.decide(
            "reaction",
            &Timestamp(4),
            &mut Planner(Choice::Silence, Some(reviewed(Link::Continuation, report))),
        )
        .unwrap();
        assert_eq!(view(&db, 3), Feedback::None);
        assert_eq!(view(&db, 4), expected);
        annotated(
            &mut db,
            message("missing", "Another source", None),
            Choice::Silence,
            5,
            None,
        );
        assert!(roots(&db.snapshot().unwrap().subject, &["missing"]).is_empty());
    }
}

#[test]
fn pressure_on_a_later_reaction_always_vetoes_apparent_support() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = ledger(&dir);
    reply(&mut db, message("root", "A common project", None), 2);
    annotated(
        &mut db,
        message("pressure", "A new request", Some(("root", true))),
        Choice::Silence,
        3,
        Some(reviewed(Link::Induced, Report::Helpful)),
    );
    let rows = roots(&db.snapshot().unwrap().subject, &["root", "pressure"]);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].evidence.induced);
    assert_eq!(rows[0].evidence.feedback, Feedback::None);
}
