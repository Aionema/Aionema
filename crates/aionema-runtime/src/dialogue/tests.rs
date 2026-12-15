//! Exercise ordinary evidence assembly before any chat model is called.
use super::*;
use aionema_life::{Audience, Grant};
use aionema_memory::reflection::{IndexEntry, SourceVersion};

struct Time(i64);
impl Clock for Time {
    fn now(&self) -> i64 {
        self.0
    }
}
fn scope() -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "test".into(),
        audience: Audience::Group,
        conversation: "observatory".into(),
        topic: None,
    }
}
fn subject() -> Subject {
    Subject::born(
        BirthProfile {
            name: "Aster".into(),
            source: "synthetic".into(),
            grants: vec![Grant {
                scope: scope(),
                can_send: true,
            }],
        },
        &Time(0),
        Gate::Relevant,
    )
    .unwrap()
}
fn message(id: &str, speaker: &str, name: &str, text: &str, reply: Option<(&str, bool)>) -> Event {
    Event {
        version: EVENT_VERSION,
        id: id.into(),
        speaker: speaker.into(),
        scope: scope(),
        platform_time: None,
        text: text.into(),
        kind: EventKind::Message {
            display: name.into(),
            addressed: true,
            media: None,
            deadline: i64::MAX,
            reply_to: reply.map(|(event, to_subject)| ReplyRef {
                event: Some(event.into()),
                to_subject,
                platform_message: event.into(),
            }),
        },
    }
}

fn now(s: &Subject) -> Time {
    Time(s.trace.len() as i64 + 1)
}
fn say(s: &mut Subject, id: &str, speaker: &str, name: &str, text: &str, reply: Option<&str>) {
    s.observe(
        message(id, speaker, name, text, reply.map(|id| (id, false))),
        &now(s),
    )
    .unwrap();
}

#[test]
fn the_speaker_filter_precedes_the_history_and_catalog_budgets() {
    let mut s = subject();
    say(
        &mut s,
        "first",
        "a",
        "Sam",
        "I promised to bring the blue chart",
        None,
    );
    for n in 0..15 {
        say(
            &mut s,
            &format!("new-{n}"),
            "b",
            "Sam",
            &format!("I promised to bring map {n}"),
            None,
        );
    }
    say(
        &mut s,
        "self",
        "a",
        "Sam",
        "What did I promise?",
        Some("new-12"),
    );
    let view = s.context("self", 100).chat.unwrap();
    assert_eq!(view.recall_target, Some(RecallTarget::SelfSpeaker));
    assert_eq!(view.history.len(), 1);
    assert_eq!(view.history[0].event, "new-12");
    assert!(view.history.iter().all(|l| l.speaker == "b"));
    assert_eq!(view.learned.len(), 1);
    assert_eq!(view.learned[0].evidence, ["first"]);
    assert_eq!(view.referenced.unwrap().speaker, "b");

    say(&mut s, "unclear", "c", "Rae", "What did Sam promise?", None);
    let ambiguous = s.context("unclear", 100);
    assert!(ambiguous.knowledge.is_empty() && ambiguous.consolidated.is_empty());
    let chat = ambiguous.chat.unwrap();
    assert_eq!(chat.recall_target, Some(RecallTarget::Ambiguous));
    assert_eq!(chat.history.len(), 12);
    assert!(chat.thread.is_none());
    assert!(chat.learned.is_empty());
    say(
        &mut s,
        "quoted",
        "c",
        "Rae",
        "What did Sam promise?",
        Some("first"),
    );
    let quoted = s.context("quoted", 100).chat.unwrap();
    assert!(matches!(quoted.recall_target,Some(RecallTarget::Named{speaker,..}) if speaker=="a"));
    assert_eq!(quoted.learned[0].evidence, ["first"]);

    say(
        &mut s,
        "invalid-quote",
        "c",
        "Rae",
        "What did Sam promise?",
        Some("missing"),
    );
    let missing = s.context("invalid-quote", 100).chat.unwrap();
    assert_eq!(missing.recall_target, Some(RecallTarget::Ambiguous));
    assert!(missing.learned.is_empty());
}

#[test]
fn reflected_profiles_cannot_override_a_name_collision_or_other_speaker() {
    let mut s = subject();
    for (id, speaker, text) in [
        ("profile-a", "a", "我喜欢读书"),
        ("profile-b", "b", "我喜欢画画"),
    ] {
        say(&mut s, id, speaker, "小星", text, None);
    }
    let people = s.learned(&scope());
    let row = IndexEntry {
        job: "synthetic".into(),
        scope: scope(),
        items: people.iter().map(|p| p.id.clone()).collect(),
        sources: people
            .iter()
            .map(|p| SourceVersion {
                item: p.id.clone(),
                version: p.version,
                evidence: p.evidence.clone(),
            })
            .collect(),
    };
    s.extracts.push(row);
    let q = "小星喜欢什么？";
    assert_eq!(s.recall_extracts(&scope(), q).len(), 2);
    say(&mut s, "vague", "c", "小林", q, None);
    let vague = s.context("vague", 100);
    assert!(vague.consolidated.is_empty());
    assert!(vague.chat.unwrap().learned.is_empty());
    say(&mut s, "reply", "c", "小林", q, Some("profile-b"));
    let reply = s.context("reply", 100);
    assert_eq!(reply.consolidated.len(), 1);
    assert_eq!(reply.consolidated[0].speaker, "b");
    assert_eq!(reply.chat.unwrap().learned, reply.consolidated);

    say(&mut s, "self", "a", "小星", "我喜欢什么", None);
    let own = s.context("self", 100);
    assert_eq!(own.chat.unwrap().learned[0].detail, "我喜欢读书");
    assert_eq!(s.learned(&scope()).len(), 2);
}

struct Fixed;
impl Model for Fixed {
    fn decide(&mut self, _: &Context) -> Result<Choice, String> {
        Ok(Choice::Reply("At dusk.".into()))
    }
}
impl Sender for Fixed {
    fn send(&mut self, action: &Action) -> Receipt {
        Receipt::Delivered(format!("receipt/{}", action.question))
    }
}
impl SimulatedSender for Fixed {}

fn answer(s: &mut Subject, id: &str) {
    s.decide(id, &now(s), &mut Fixed).unwrap();
    s.dispatch(id, &now(s), &mut Fixed).unwrap();
    assert!(matches!(
        s.trace.last().unwrap().stage,
        Stage::Receipt(Receipt::Delivered(_))
    ));
}

fn quote(s: &mut Subject, id: &str, target: &str, answer: bool) {
    s.observe(message(id, "b", "Sam", id, Some((target, answer))), &now(s))
        .unwrap();
}

fn identities(lines: &[DialogueLine]) -> Vec<(&str, bool)> {
    lines
        .iter()
        .map(|line| (line.event.as_str(), line.from_subject))
        .collect()
}

fn anchor(event: &str, from_subject: bool) -> LineRef {
    LineRef {
        event: event.into(),
        from_subject,
    }
}

fn unavailable(s: &Subject, id: &str) {
    let c = s.context(id, now(s).0);
    assert!(matches!(
        c.question.kind,
        EventKind::Message { reply_to: None, .. }
    ));
    let chat = c.chat.unwrap();
    assert!(chat.referenced.is_none() && chat.history.is_empty());
    assert_eq!(chat.thread.unwrap().resolution, "unavailable");
}

#[test]
fn explicit_quotes_follow_deliveries_and_same_root_branches_across_interruptions() {
    let mut s = subject();
    say(&mut s, "root", "a", "Sam", "When shall we meet?", None);
    answer(&mut s, "root");
    say(&mut s, "other", "a", "Sam", "Parallel topic", None);
    quote(&mut s, "branch", "root", false);
    quote(&mut s, "reply", "root", true);
    let chat = s.context("reply", now(&s).0).chat.unwrap();
    assert_eq!(chat.referenced.unwrap().text, "At dusk.");
    assert_eq!(chat.thread.unwrap().resolution, "linked");
    assert_eq!(
        identities(&chat.history),
        [("root", false), ("root", true), ("branch", false)]
    );
    assert_eq!(chat.history[2].reply_to, Some(anchor("root", false)));
    for i in 0..15 {
        quote(&mut s, &format!("other-{i}"), "other", false);
    }
    quote(&mut s, "return", "reply", false);
    let c = s.context("return", now(&s).0);
    assert_eq!(c.evidence(), ["return", "reply", "root", "branch"]);
    let chat = c.chat.unwrap();
    assert_eq!(
        chat.referenced.unwrap().reply_to,
        Some(anchor("root", true))
    );
    assert_eq!(
        identities(&chat.history),
        [
            ("root", false),
            ("root", true),
            ("branch", false),
            ("reply", false)
        ]
    );
    s.decide("return", &now(&s), &mut Fixed).unwrap();
    let row = s.trace.last().unwrap();
    assert_eq!(row.evidence, ["return", "reply", "root", "branch"]);
    assert_eq!(row.reply_evidence, ["root"]);
}

#[test]
fn late_receipts_and_unresolved_references_never_reconnect_older_turns() {
    let mut s = subject();
    say(&mut s, "root", "a", "Sam", "Question", None);
    s.decide("root", &now(&s), &mut Fixed).unwrap();
    quote(&mut s, "early", "root", true);
    unavailable(&s, "early");
    s.dispatch("root", &now(&s), &mut Fixed).unwrap();
    unavailable(&s, "early");
    quote(&mut s, "now", "early", false);
    let v = s.context("now", now(&s).0).chat.unwrap();
    assert_eq!(v.thread.unwrap().resolution, "partial");
    assert_eq!(identities(&v.history), [("early", false)]);
    assert!(v.history[0].reply_to.is_none());
    quote(&mut s, "missing", "unknown-platform-id", false);
    unavailable(&s, "missing");
    assert!(
        !serde_json::to_string(&s.context("missing", now(&s).0))
            .unwrap()
            .contains("unknown-platform-id")
    );
    say(&mut s, "future", "b", "Sam", "I like luna", None);
    assert!(
        s.context("missing", now(&s).0)
            .chat
            .unwrap()
            .learned
            .is_empty()
    );
}

#[test]
fn bounded_windows_prioritize_ancestry_and_keep_the_review_anchor() {
    let mut s = subject();
    say(&mut s, "n0", "a", "Sam", "Root", None);
    for i in 1..16 {
        quote(&mut s, &format!("n{i}"), &format!("n{}", i - 1), false);
    }
    for i in 0..60 {
        quote(&mut s, &format!("side-{i}"), "n0", false);
    }
    quote(&mut s, "latest", "n15", false);
    let chat = s.context("latest", now(&s).0).chat.unwrap();
    assert!(chat.thread.unwrap().truncated);
    assert_eq!(chat.history.len(), 12);
    assert!(chat.history[0].reply_to.is_none());
    for (i, line) in chat.history.iter().enumerate() {
        assert_eq!(line.event, format!("n{}", i + 4));
    }
    let review = Transcript::new(&s, &scope(), None)
        .review(&anchor("n1", false))
        .unwrap();
    assert_eq!(review.lines.len(), 50);
    assert!(review.truncated);
    assert_eq!(review.lines[1].event, "n1");
    assert_eq!(review.lines.last().unwrap().event, "latest");
}

#[test]
fn losing_an_answer_invalidates_a_queued_reply_even_when_the_member_id_survives() {
    let mut s = subject();
    say(&mut s, "question", "a", "Sam", "Where?", None);
    answer(&mut s, "question");
    quote(&mut s, "pending", "question", false);
    s.decide("pending", &now(&s), &mut Fixed).unwrap();
    let original = s.context("pending", now(&s).0).evidence();
    quote(&mut s, "echo", "question", true);
    s.trace
        .iter_mut()
        .find(|row| row.event == "question" && matches!(row.stage, Stage::Decision { .. }))
        .unwrap()
        .outdated_picture = true;
    let operator = s.dialogue_history(&scope(), None);
    assert!(!operator[0].quote_unavailable);
    assert!(operator[1].quote_unavailable);
    unavailable(&s, "echo");
    quote(&mut s, "echo-child", "echo", false);
    unavailable(&s, "echo-child");
    let changed = s.context("pending", now(&s).0);
    assert_eq!(original, changed.evidence());
    assert_eq!(
        identities(&changed.chat.unwrap().history),
        [("question", false)]
    );
    s.dispatch("pending", &now(&s), &mut Fixed).unwrap();
    assert_eq!(s.trace.last().unwrap().stage, Stage::EvidenceChanged);
}

#[test]
fn personality_dependencies_do_not_grant_access_to_a_shared_answer_or_hide_a_local_one() {
    let mut s = subject();
    let mut foreign = message(
        "elsewhere",
        "a",
        "Sam",
        "Moonbell means invented-cobalt-tide.",
        None,
    );
    foreign.scope.audience = Audience::Direct;
    s.grants = Some(vec![
        Grant {
            scope: scope(),
            can_send: true,
        },
        Grant {
            scope: foreign.scope.clone(),
            can_send: true,
        },
    ]);
    s.observe(foreign, &now(&s)).unwrap();
    say(
        &mut s,
        "shared",
        "a",
        "Sam",
        "What does Moonbell mean?",
        None,
    );
    assert_eq!(s.context("shared", now(&s).0).knowledge.len(), 1);
    answer(&mut s, "shared");
    say(&mut s, "local", "a", "Sam", "When shall we meet?", None);
    answer(&mut s, "local");
    // Match record_choice's extra state dependencies without a live encoder.
    for row in &mut s.trace {
        if row.stage == Stage::Observed {
            row.personality_version = Some(7);
        }
        if row.event == "local" && matches!(row.stage, Stage::Decision { .. }) {
            row.context_evidence_count = Some(row.evidence.len());
            row.evidence.push("elsewhere".into());
        }
    }
    quote(&mut s, "private", "elsewhere", false);
    unavailable(&s, "private");
    quote(&mut s, "shared-quote", "shared", true);
    unavailable(&s, "shared-quote");
    quote(&mut s, "ordinary", "local", true);
    let chat = s.context("ordinary", now(&s).0).chat.unwrap();
    assert_eq!(
        identities(&chat.history),
        [("local", false), ("local", true)]
    );
    assert!(!serde_json::to_string(&chat).unwrap().contains("elsewhere"));
}

#[test]
fn local_receipt_checks_reject_stale_targets_but_allow_idempotent_retries() {
    use store::{Ledger, Lifecycle, chat::ChatInput};
    let dir = tempfile::tempdir().unwrap();
    let at = Time(10);
    let mut db = Ledger::create(
        dir.path().join("life.db"),
        subject().birth.profile,
        &at,
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &at).unwrap();
    let chat = |id: &str, text: &str, reply: Option<(&str, bool)>| ChatInput {
        platform_fingerprint: None,
        platform_media: None,
        scope: scope(),
        id: id.into(),
        speaker: "a".into(),
        display: "Sam".into(),
        text: text.into(),
        addressed: true,
        platform_time: None,
        attachment: None,
        reply_to: reply.map(|(event, to_subject)| ReplyRef {
            platform_message: format!("line:{}", "a".repeat(64)),
            event: Some(event.into()),
            to_subject,
        }),
    };
    db.receive_chat(chat("first", "Moon chart", None), &at)
        .unwrap();
    let initial = db.snapshot().unwrap();
    assert!(initial.can_quote(&scope(), &anchor("first", false)));
    assert!(
        db.receive_chat(
            chat("unconfirmed", "Still pending", Some(("first", true))),
            &at
        )
        .is_err()
    );
    let reply = || chat("follow", "Which one?", Some(("first", false)));
    assert!(db.receive_chat(reply(), &at).unwrap());
    db.decide("follow", &at, &mut Fixed).unwrap();
    let lease = db.acquire(1000, &at).unwrap();
    db.dispatch("follow", &lease, &at, &mut Fixed).unwrap();
    let sent = db.snapshot().unwrap();
    let review = sent
        .reply_thread(&scope(), &anchor("follow", true))
        .unwrap();
    assert_eq!(
        identities(&review.lines),
        [("first", false), ("follow", false), ("follow", true)]
    );
    let other = Scope {
        topic: Some("other".into()),
        ..scope()
    };
    db.grant_chat_scope(
        Grant {
            scope: other.clone(),
            can_send: true,
        },
        &at,
    )
    .unwrap();
    assert!(
        db.snapshot()
            .unwrap()
            .reply_thread(&other, &anchor("first", false))
            .is_none()
    );
    db.receive_chat(chat("hold", "/knowledge hold first", None), &at)
        .unwrap();
    let held = db.snapshot().unwrap();
    assert!(!held.can_quote(&scope(), &anchor("first", false)));
    assert!(
        held.reply_thread(&scope(), &anchor("follow", true))
            .is_none()
    );
    assert!(held.reply_sources(&scope(), "follow").is_none());
    assert!(
        db.receive_chat(
            chat("stale", "No longer valid", Some(("first", false))),
            &at
        )
        .is_err()
    );
    assert!(!db.receive_chat(reply(), &at).unwrap());
    db.erase_evidence(held.birth().life_id, &scope(), "first", &at)
        .unwrap();
    let erased = db.snapshot().unwrap();
    assert!(erased.event("follow").is_none());
    assert!(
        erased
            .reply_thread(&scope(), &anchor("first", false))
            .is_none()
    );
}

#[test]
fn corrections_and_retractions_remove_descendants_without_hiding_a_replacement() {
    let mut s = subject();
    say(&mut s, "old", "a", "Sam", "I like red", None);
    quote(&mut s, "old-quote", "old", false);
    say(
        &mut s,
        "fixed",
        "a",
        "Sam",
        "Correction: I like blue",
        Some("old"),
    );
    quote(&mut s, "obsolete", "old-quote", false);
    unavailable(&s, "obsolete");
    quote(&mut s, "current", "fixed", false);
    let chat = s.context("current", now(&s).0).chat.unwrap();
    assert_eq!(identities(&chat.history), [("fixed", false)]);
    assert!(chat.history[0].reply_to.is_none());
    let mut recall = message("withdraw", "a", "Sam", "withdraw", None);
    recall.kind = EventKind::Withdraw {
        question: "fixed".into(),
    };
    s.observe(recall, &now(&s)).unwrap();
    unavailable(&s, "current");
    quote(&mut s, "later", "current", false);
    unavailable(&s, "later");
}

#[test]
fn source_review_keeps_picture_receipts_separate_from_personality_dependencies() {
    let mut s = subject();
    say(&mut s, "state", "a", "Sam", "Earlier conversation", None);
    let mut image = message("picture", "a", "Sam", "Earlier image", None);
    if let EventKind::Message { media, .. } = &mut image.kind {
        *media = Some(MediaRef {
            digest: "a".repeat(64),
            mime: "image/png".into(),
            bytes: 10,
        });
    }
    s.observe(image, &now(&s)).unwrap();
    say(&mut s, "anchor", "a", "Sam", "Other topic", None);
    quote(&mut s, "question", "anchor", false);
    answer(&mut s, "question");
    // Match the native order of a decision, state dependencies and the
    // picture basis attached at settlement without loading a model.
    let mut decision = s
        .trace
        .iter()
        .find(|row| matches!(row.stage, Stage::Decision { .. }))
        .unwrap()
        .clone();
    decision.context_evidence_count = Some(decision.evidence.len());
    decision
        .evidence
        .extend(["state".to_owned(), "picture".to_owned()]);
    decision.picture_evidence.push(PictureEvidence {
        event: "picture".into(),
        source_revision: 2,
        version: 1,
    });
    let displayed = |s: &Subject, row: &Trace| {
        Transcript::new(s, &scope(), None)
            .display_sources(row)
            .iter()
            .map(|e| e.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(displayed(&s, &decision), ["question", "anchor", "picture"]);
    say(&mut s, "hold", "a", "Sam", "/knowledge hold picture", None);
    decision.context_evidence_count = Some(usize::MAX);
    assert!(!displayed(&s, &decision).iter().any(|id| id == "picture"));
}

#[test]
fn withdrawn_quote_descendants_do_not_consume_catalog_or_reflection_slots() {
    let mut s = subject();
    say(
        &mut s,
        "old-promise",
        "a",
        "Sam",
        "I promised to bring the blue chart",
        None,
    );
    say(
        &mut s,
        "old-definition",
        "a",
        "Sam",
        "sundial means the noon meeting",
        None,
    );
    say(&mut s, "root", "a", "Sam", "A separate discussion", None);
    for n in 0..6 {
        say(
            &mut s,
            &format!("promise-{n}"),
            "a",
            "Sam",
            &format!("I promised to bring map {n}"),
            Some("root"),
        );
        say(
            &mut s,
            &format!("definition-{n}"),
            "a",
            "Sam",
            &format!("marker-{n} means a temporary waypoint"),
            Some("root"),
        );
    }
    let mut definitions: Vec<_> = s
        .learned(&scope())
        .into_iter()
        .filter(|item| item.kind == LearnedKind::Jargon)
        .collect();
    definitions.sort_by_key(|item| std::cmp::Reverse(item.at));
    assert_eq!(definitions.len(), 7);
    let reflection = IndexEntry {
        job: "synthetic".into(),
        scope: scope(),
        items: definitions.iter().map(|item| item.id.clone()).collect(),
        sources: definitions
            .iter()
            .map(|item| SourceVersion {
                item: item.id.clone(),
                version: item.version,
                evidence: item.evidence.clone(),
            })
            .collect(),
    };
    s.extracts.push(reflection);

    let mut recall = message("withdraw", "a", "Sam", "Withdraw", None);
    recall.kind = EventKind::Withdraw {
        question: "root".into(),
    };
    s.observe(recall, &now(&s)).unwrap();
    say(
        &mut s,
        "ask-promise",
        "a",
        "Sam",
        "What did I promise?",
        None,
    );
    let personal = s.context("ask-promise", now(&s).0).chat.unwrap();
    assert_eq!(personal.learned.len(), 1);
    assert_eq!(personal.learned[0].evidence, ["old-promise"]);

    let query = "Explain sundial and marker-0, marker-1, marker-2, marker-3, marker-4, marker-5?";
    say(&mut s, "ask-definitions", "a", "Sam", query, None);
    let catalog = s.context("ask-definitions", now(&s).0);
    assert_eq!(catalog.consolidated.len(), 1);
    assert_eq!(catalog.consolidated[0].evidence, ["old-definition"]);
    assert_eq!(catalog.chat.unwrap().learned, catalog.consolidated);
}

#[test]
fn same_display_names_cannot_steer_a_speakers_own_follow_up() {
    let mut s = subject();
    say(
        &mut s,
        "gate",
        "101",
        "Mira",
        "北坡观测站的入口在哪里？",
        None,
    );
    answer(&mut s, "gate");
    say(&mut s, "music", "202", "Mira", "乐队排练改到礼堂。", None);
    answer(&mut s, "music");
    say(
        &mut s,
        "back",
        "101",
        "New name",
        "我刚才说的那个呢？",
        None,
    );
    let chat = s.context("back", now(&s).0).chat.unwrap();
    let topic = chat.topic.unwrap();
    assert_eq!(topic.resolution, TopicResolution::Suggested);
    assert_eq!(
        topic.candidates[0],
        TopicCandidate {
            anchor: anchor("gate", false),
            basis: TopicBasis::Speaker
        }
    );
    assert_eq!(identities(&chat.history), [("gate", false), ("gate", true)]);
    assert!(chat.thread.is_none() && chat.referenced.is_none());
    s.decide("back", &now(&s), &mut Fixed).unwrap();
    let request = s.trace.last().unwrap();
    assert_eq!(request.evidence, ["back", "gate"]);
    assert_eq!(request.reply_evidence, ["gate"]);
    let mut old = message("recall", "101", "Mira", "recalled", None);
    old.kind = EventKind::Withdraw {
        question: "gate".into(),
    };
    s.observe(old, &now(&s)).unwrap();
    s.dispatch("back", &now(&s), &mut Fixed).unwrap();
    assert_eq!(s.trace.last().unwrap().stage, Stage::EvidenceChanged);
    assert!(
        s.dialogue_history(&scope(), None)
            .iter()
            .find(|line| line.event == "back")
            .unwrap()
            .topic
            .is_none()
    );
}

#[test]
fn corrections_commands_and_direct_chats_never_create_inferred_quotes() {
    let mut s = subject();
    say(
        &mut s,
        "old",
        "a",
        "Sam",
        "The northern telescope opens Tuesday.",
        None,
    );
    say(
        &mut s,
        "new",
        "a",
        "Sam",
        "Correction: The northern telescope opens Friday.",
        Some("old"),
    );
    say(
        &mut s,
        "music",
        "b",
        "Sam",
        "Rehearsal moved to the auditorium.",
        None,
    );
    say(
        &mut s,
        "return",
        "a",
        "Sam",
        "Which northern telescope?",
        None,
    );
    let c = s.context("return", now(&s).0);
    let chat = c.chat.as_ref().unwrap();
    assert_eq!(
        chat.topic.as_ref().unwrap().candidates[0].anchor,
        anchor("new", false)
    );
    assert!(!serde_json::to_string(&c).unwrap().contains("Tuesday"));
    say(
        &mut s,
        "command",
        "a",
        "Sam",
        "/test northern telescope",
        None,
    );
    assert!(
        s.context("command", now(&s).0)
            .chat
            .unwrap()
            .topic
            .is_none()
    );
    let mut dm = scope();
    dm.audience = Audience::Direct;
    s.grants = Some(vec![
        Grant {
            scope: scope(),
            can_send: true,
        },
        Grant {
            scope: dm.clone(),
            can_send: true,
        },
    ]);
    for (id, text) in [
        ("d1", "The northern telescope is locked."),
        ("d2", "The tickets are on the table."),
        ("d3", "Which northern telescope?"),
    ] {
        let mut e = message(id, "a", "Sam", text, None);
        e.scope = dm.clone();
        s.observe(e, &now(&s)).unwrap();
    }
    let private = s.context("d3", now(&s).0).chat.unwrap();
    assert!(private.topic.is_none());
    assert_eq!(identities(&private.history), [("d1", false), ("d2", false)]);
    let mut proposed = chat.topic.clone().unwrap();
    proposed.candidates[0].anchor = anchor("d1", false);
    assert!(
        s.validate_plan(
            &DecisionPlan {
                tool: None,
                commitments: vec![],
                choice: Choice::Silence,
                knowledge: None,
                model: None,
                learning: vec![],
                topic: Some(proposed),
            },
            &c
        )
        .is_err()
    );
}

#[test]
fn personal_questions_select_attributes_before_limiting_and_never_join_names() {
    let mut s = subject();
    say(&mut s, "tea", "a", "Sam", "我喜欢桂花乌龙", None);
    say(&mut s, "home", "a", "Sam", "我住在乌得勒支", None);
    say(&mut s, "skill", "a", "Sam", "我擅长修相机", None);
    say(&mut s, "other", "b", "Sam", "我喜欢红茶", None);
    for n in 0..8 {
        say(
            &mut s,
            &format!("hobby-{n}"),
            "a",
            "Sam",
            &format!("I enjoy hobby {n}"),
            None,
        );
    }
    for (id, text, source) in [
        ("where", "我住在哪里？", "home"),
        ("skill-q", "What am I good at?", "skill"),
        ("tea-q", "我喜欢什么茶？", "tea"),
    ] {
        say(&mut s, id, "a", "Sam", text, None);
        let chat = s.context(id, now(&s).0).chat.unwrap();
        assert_eq!(chat.recall_target, Some(RecallTarget::SelfSpeaker));
        assert_eq!(chat.learned.len(), 1);
        assert_eq!(chat.learned[0].evidence, [source]);
    }
    say(&mut s, "named", "c", "Rae", "Sam喜欢什么茶？", None);
    let chat = s.context("named", now(&s).0).chat.unwrap();
    assert_eq!(chat.recall_target, Some(RecallTarget::Ambiguous));
    assert!(chat.learned.is_empty());
    say(
        &mut s,
        "quoted",
        "c",
        "Rae",
        "Sam喜欢什么茶？",
        Some("home"),
    );
    let chat = s.context("quoted", now(&s).0).chat.unwrap();
    assert_eq!(chat.learned.len(), 1);
    assert_eq!(chat.learned[0].evidence, ["tea"]);
    say(
        &mut s,
        "hold",
        "a",
        "Sam",
        "Please keep this private.",
        Some("tea"),
    );
    say(&mut s, "later", "a", "Sam", "我喜欢什么茶？", None);
    let later = s.context("later", now(&s).0);
    assert!(later.chat.unwrap().learned.is_empty());
    assert!(later.consolidated.is_empty());
    assert!(!s.chat_invitation(s.event("later").unwrap(), now(&s).0));
}

#[test]
fn an_authenticated_correction_replaces_only_the_quoted_preference() {
    let mut s = subject();
    say(&mut s, "first", "a", "Sam", "I like red", None);
    say(&mut s, "second", "a", "Sam", "I like green", None);
    say(
        &mut s,
        "fix",
        "a",
        "Sam",
        "Correction: I like blue",
        Some("first"),
    );
    say(&mut s, "which", "a", "Sam", "What do I like?", None);
    let chat = s.context("which", now(&s).0).chat.unwrap();
    assert_eq!(chat.learned.len(), 2);
    assert_eq!(chat.learned[0].evidence, ["fix"]);
    assert_eq!(chat.learned[0].version, 2);
    assert_eq!(chat.learned[1].evidence, ["second"]);
    let mut recall = message("withdraw", "a", "Sam", "withdraw", None);
    recall.kind = EventKind::Withdraw {
        question: "fix".into(),
    };
    s.observe(recall, &now(&s)).unwrap();
    say(&mut s, "again", "a", "Sam", "What do I like?", None);
    let chat = s.context("again", now(&s).0).chat.unwrap();
    assert_eq!(chat.learned.len(), 1);
    assert_eq!(chat.learned[0].evidence, ["second"]);
}
