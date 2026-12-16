use super::*;
use crate::{
    ReplyTarget,
    store::{DeliveryStatus, Ledger, Lifecycle, fixture},
};
use serde_json::{Value, json};
use std::path::Path;

fn other() -> Scope {
    Scope {
        topic: Some("other".into()),
        ..scope()
    }
}

fn start(path: &Path) -> Ledger {
    let mut db = Ledger::create(
        path,
        BirthProfile {
            name: "Orbit".into(),
            source: "synthetic/reply-target".into(),
            grants: [scope(), other()]
                .map(|scope| Grant {
                    scope,
                    can_send: true,
                })
                .to_vec(),
        },
        &Time(0),
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Time(0)).unwrap();
    fixture::bind(&mut db, &scope(), &Time(0));
    db
}

#[derive(Default)]
struct Capture(Vec<Action>);
impl Sender for Capture {
    fn send(&mut self, action: &Action) -> Receipt {
        self.0.push(action.clone());
        Receipt::Delivered(format!("confirmed/{}", action.question))
    }
}
struct Choose(Option<Value>);
impl Model for Choose {
    fn decide(&mut self, _: &Context) -> Result<Choice, String> {
        unreachable!()
    }
    fn plan(&mut self, ctx: &Context) -> Result<DecisionPlan, String> {
        let mut p = fixture::plan(Choice::Reply("accepted reply".into()));
        p.reply_to = ReplyTarget::resolve(ctx, self.0.take()).ok_or("invalid target")?;
        Ok(p)
    }
}
fn input(db: &mut Ledger, id: &str) {
    db.observe(message(id, id, "Same name", "payload", None), &Time(1))
        .unwrap();
}

fn line(id: &str, from_subject: bool) -> LineRef {
    LineRef {
        event: id.into(),
        from_subject,
    }
}

#[test]
fn explicit_targets_keep_the_exact_side_across_restart_receipts_and_native_archives() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    let mut sent = Capture::default();
    let lease = db.acquire(1000, &Time(1)).unwrap();
    for (id, choice, target) in [
        (
            "one",
            Some(json!("current")),
            ReplyTarget::Line(line("one", false)),
        ),
        ("two", Some(json!(1)), ReplyTarget::Line(line("one", false))),
        (
            "three",
            Some(json!(2)),
            ReplyTarget::Line(line("one", true)),
        ),
        ("four", Some(json!("none")), ReplyTarget::None),
        ("five", None, ReplyTarget::Default),
    ] {
        input(&mut db, id);
        db.decide(id, &Time(1), &mut Choose(choice)).unwrap();
        drop(db);
        db = Ledger::open(&path).unwrap();
        let state = db.snapshot().unwrap();
        let action = state.queued_action(id).unwrap();
        assert_eq!(action.reply_to, target);
        let wire = serde_json::to_value(action).unwrap();
        assert_eq!(wire.get("reply_to").is_none(), target.is_default());
        assert_eq!(serde_json::from_value::<Action>(wire).unwrap(), *action);
        let first = db.dispatch(id, &lease, &Time(1), &mut sent).unwrap();
        assert!(matches!(first, Some(DeliveryStatus::Delivered(_))));
        let count = sent.0.len();
        assert_eq!(db.dispatch(id, &lease, &Time(1), &mut sent).unwrap(), first);
        assert_eq!(sent.0.len(), count);
        let state = db.snapshot().unwrap();
        let shown = state
            .dialogue(&scope())
            .into_iter()
            .find(|r| r.event == id && r.from_subject)
            .unwrap();
        assert_eq!(
            shown.reply_to,
            match target {
                ReplyTarget::Line(anchor) => Some(anchor),
                _ => None,
            }
        );
    }
    let archive = db.export_life_archive().unwrap();
    let restored = dir.path().join("restored.db");
    Ledger::restore_life_archive(&restored, &archive).unwrap();
    let restored = Ledger::open(&restored).unwrap().snapshot().unwrap();
    assert_eq!(
        restored.dialogue(&scope()),
        db.snapshot().unwrap().dialogue(&scope())
    );
}

#[test]
fn unavailable_or_changed_targets_never_fall_back_to_the_current_message() {
    for reason in ["withdraw", "hold", "erase"] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life.db"));
        let lease = db.acquire(1000, &Time(1)).unwrap();
        input(&mut db, "source");
        fixture::decide(&mut db, "source", &Time(1), fixture::plan(Choice::Silence));
        input(&mut db, "question");
        db.decide("question", &Time(1), &mut Choose(Some(json!(1))))
            .unwrap();
        assert!(db.snapshot().unwrap().queued_reply("question"));
        let mut revoke = message(
            "revoke",
            "source",
            "Same name",
            "private",
            Some(("source", false)),
        );
        match reason {
            "withdraw" => {
                revoke.kind = EventKind::Withdraw {
                    question: "source".into(),
                };
                db.recall_chat(revoke, &Time(1)).unwrap();
            }
            "hold" => {
                db.observe(revoke, &Time(1)).unwrap();
                fixture::hold(
                    &mut db,
                    "revoke",
                    &Time(1),
                    crate::meaning::Privacy::HoldQuoted,
                );
            }
            _ => {
                let life = db.snapshot().unwrap().birth().life_id;
                db.erase_evidence(life, &scope(), "source", &Time(1))
                    .unwrap();
            }
        }
        let mut capture = Capture::default();
        let result = db
            .dispatch("question", &lease, &Time(1), &mut capture)
            .unwrap();
        assert!(matches!(result, None | Some(DeliveryStatus::Suppressed)));
        assert!(capture.0.is_empty(), "{reason}");
    }
}

#[test]
fn malformed_selectors_foreign_topics_notices_and_unconfirmed_answers_are_unquotable() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let mut foreign = message("foreign", "other", "Same name", "other topic", None);
    foreign.scope = other();
    db.observe(foreign, &Time(1)).unwrap();
    input(&mut db, "source");
    fixture::decide(
        &mut db,
        "source",
        &Time(1),
        fixture::plan(Choice::Reply("pending".into())),
    );
    for (n, forged) in [
        line("source", true),
        line("foreign", false),
        line("opaque", false),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("forged-{n}");
        input(&mut db, &id);
        let mut p = fixture::plan(Choice::Reply("must not send".into()));
        p.reply_to = ReplyTarget::Line(forged);
        assert!(
            db.decide(&id, &Time(1), &mut fixture::Planner(p, None))
                .is_err()
        );
        assert!(!db.snapshot().unwrap().queued_reply(&id));
    }
    for (n, value) in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!(100),
        json!("source"),
        json!({"event":"source","from_subject":false}),
        Value::Null,
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("bad-{n}");
        input(&mut db, &id);
        assert!(db.decide(&id, &Time(1), &mut Choose(Some(value))).is_err());
    }
    let mut notice = message("notice", "other", "Same name", "", None);
    if let EventKind::Message { interaction, .. } = &mut notice.kind {
        *interaction = Some(Interaction {
            kind: InteractionKind::Poke,
            target: None,
            subject_target: true,
            duration_seconds: None,
            emojis: vec![],
        });
    }
    db.observe(notice, &Time(1)).unwrap();
    assert!(
        db.decide("notice", &Time(1), &mut Choose(Some(json!("current"))))
            .is_err()
    );
}
