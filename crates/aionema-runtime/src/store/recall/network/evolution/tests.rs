//! Native synthetic choices, receipts and direct reactions. No platform or
//! provider calls and no changes to the underlying fact or confidence.
use super::*;
use crate::EVENT_VERSION;
use crate::store::binding::ModelRef;
use crate::{
    Choice, Context, EventKind, ModelCall, Receipt, ReplyRef, Sender,
    provider::turn_notes::{Detail, Notes, Recorded},
};
use aionema_life::{Audience, Grant};

fn room() -> Scope {
    Scope {
        platform: "bridge".into(),
        account: "local".into(),
        audience: Audience::Group,
        conversation: "plants".into(),
        topic: None,
    }
}
fn other() -> Scope {
    Scope {
        audience: Audience::Direct,
        ..room()
    }
}
fn open(dir: &tempfile::TempDir) -> Ledger {
    let t = Timestamp(1);
    let mut db = Ledger::create(
        dir.path().join("life"),
        BirthProfile {
            name: "Synthetic".into(),
            source: "synthetic/lifecycle".into(),
            grants: [room(), other()]
                .map(|scope| Grant {
                    scope,
                    can_send: true,
                })
                .to_vec(),
        },
        &t,
        Gate::Relevant,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &t).unwrap();
    db.select_room_model(
        &room(),
        0,
        Some(ModelRef {
            name: "planner".into(),
            generation: "one".into(),
            provider: "synthetic".into(),
            model: "fixed".into(),
        }),
        "owner",
        &t,
    )
    .unwrap();
    db
}

fn msg(id: &str, text: &str, link: Option<(&str, bool)>) -> Event {
    Event {
        id: id.into(),
        text: text.into(),
        speaker: "visitor".into(),
        version: EVENT_VERSION,
        scope: room(),
        platform_time: None,
        kind: EventKind::Message {
            interaction: None,
            reply_to: link.map(|(parent, own)| ReplyRef {
                event: Some(parent.into()),
                to_subject: own,
                platform_message: format!("msg-{parent}"),
            }),
            addressed: true,
            display: "Speaker".into(),
            media: None,
            deadline: i64::MAX,
        },
    }
}

fn assessed(link: RelationToPrior, feedback: Feedback) -> Meaning {
    Meaning {
        link,
        feedback,
        ..Default::default()
    }
}

fn follow(feedback: Feedback) -> Meaning {
    assessed(RelationToPrior::Continuation, feedback)
}

fn independent_claim() -> Meaning {
    assessed(RelationToPrior::Independent, Feedback::None)
}

fn progress(link: RelationToPrior, goal: &str, step: u32, total: u32) -> Meaning {
    Meaning {
        goal: Some(goal.into()),
        progress: Some(crate::meaning::Progress { step, total }),
        ..assessed(link, Feedback::None)
    }
}

fn benefit(method: &str) -> Meaning {
    Meaning {
        benefit: Some(method.into()),
        ..follow(Feedback::Helpful)
    }
}

struct Planner {
    lookup: Option<String>,
    meaning: Meaning,
    choice: Choice,
    citation: Option<RecordRef>,
    notes: Option<Notes>,
    basis: Option<personality::PersonalityBasis>,
}
impl Model for Planner {
    fn plan(&mut self, c: &Context) -> std::result::Result<crate::DecisionPlan, String> {
        if let Some(query) = self.lookup.take() {
            let citation = self.citation.take().unwrap();
            let automatic = c.chat.as_ref().unwrap().recall.as_ref().unwrap();
            assert!(automatic.results.iter().all(|r| r.key != citation));
            let (_, model) = self.decide_with_metadata(c)?;
            self.citation = Some(citation);
            return Ok(crate::DecisionPlan {
                reply_to: Default::default(),
                choice: Choice::Silence,
                model,
                meaning: Some(self.meaning.clone()),
                tool: crate::store::tools::memory::decode(serde_json::json!({
                    "operation":"memory.search","arguments":{"query":query}
                })),
                commitments: vec![],
                topic: None,
                knowledge: None,
                learning: vec![],
            });
        }
        let (choice, model) = self.decide_with_metadata(c)?;
        Ok(crate::DecisionPlan {
            reply_to: Default::default(),
            choice,
            model,
            meaning: Some(self.meaning.clone()),
            tool: None,
            commitments: vec![],
            topic: c.chat.as_ref().and_then(|chat| chat.topic.clone()),
            knowledge: None,
            learning: vec![],
        })
    }
    fn personality_basis(&self) -> Option<&personality::PersonalityBasis> {
        self.basis.as_ref()
    }
    fn take_turn_notes(&mut self) -> Option<Notes> {
        self.notes.take()
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(self.choice.clone())
    }
    fn decide_with_metadata(
        &mut self,
        c: &Context,
    ) -> std::result::Result<(Choice, Option<ModelCall>), String> {
        let call = ModelCall {
            profile: "planner".into(),
            provider: "synthetic".into(),
            requested_model: "fixed".into(),
            returned_model: None,
            template: "synthetic".into(),
            max_output_tokens: 42,
            temperature: None,
            reasoning_effort: None,
            usage: Default::default(),
        };
        if let Some(key) = self.citation.take() {
            assert!(
                c.chat
                    .as_ref()
                    .and_then(|chat| chat.recall.as_ref())
                    .is_some_and(|read| read.results.iter().any(|r| r.key == key))
            );
            self.notes = Some(Notes(vec![Recorded {
                event: c.question.id.clone(),
                scope: c.question.scope.clone(),
                call: call.clone(),
                detail: Detail {
                    text: None,
                    summary: false,
                    withheld: false,
                    truncated: false,
                    tool: None,
                },
                cited: vec![key],
            }]));
        }
        Ok((self.choice.clone(), Some(call)))
    }
}
struct Adapter(bool);
impl Sender for Adapter {
    fn send(&mut self, action: &crate::Action) -> Receipt {
        if self.0 {
            Receipt::Delivered(format!(
                "{}/{}/msg-{}",
                action.scope.platform,
                crate::social::room_key(&action.scope),
                action.question
            ))
        } else {
            Receipt::Unknown
        }
    }
}
fn turn(db: &mut Ledger, event: Event, at: i64, choice: Choice, send: bool, cite: Option<&str>) {
    plan(db, event, at, choice, send, cite, independent_claim())
}
fn reaction(db: &mut Ledger, event: Event, at: i64, meaning: Meaning) {
    plan(db, event, at, Choice::Silence, false, None, meaning)
}
fn plan(
    db: &mut Ledger,
    event: Event,
    at: i64,
    choice: Choice,
    send: bool,
    cite: Option<&str>,
    meaning: Meaning,
) {
    let id = event.id.clone();
    let t = Timestamp(at);
    db.observe(event, &t).unwrap();
    let state = db.snapshot().unwrap();
    let settings = state.personality(&room()).unwrap();
    let basis = settings
        .binding_sha256
        .map(|binding_sha256| personality::PersonalityBasis {
            life: settings.life,
            scope: room(),
            event: id.clone(),
            revision: state.revision(),
            version: settings.version,
            binding_sha256,
        });
    let mut planner = Planner {
        lookup: None,
        meaning,
        choice,
        citation: cite.map(projection::event_ref),
        notes: None,
        basis,
    };
    db.decide_with_binding(
        &id,
        Some(state.subject.model_version(&room())),
        &t,
        &mut planner,
    )
    .unwrap();
    if planner.choice.message().is_some() {
        let lease = db.acquire(at + 1, &t).unwrap();
        db.dispatch(&id, &lease, &t, &mut Adapter(send)).unwrap();
        db.release(&lease, &t).unwrap();
    }
}

fn inspect(db: &Ledger, id: &str) -> Vec<String> {
    let s = db.snapshot().unwrap();
    let p = partition(&s, &room());
    let docs = storage::read(&db.connection, &s, &room()).unwrap();
    let curves = active_lifecycles(&db.connection, &p, &s, &docs).unwrap();
    let key = projection::event_ref(id);
    let Some(c) = curves.get(&key) else {
        return vec![];
    };
    let owner = &docs[&key].record;
    let now = s.committed_at() + 86_400_000;
    let check = c
        .at(owner, now, |k| docs.get(k).map(|d| &d.record))
        .unwrap();
    let base = Curve::new(owner).at(owner, now, |_| None).unwrap();
    assert!(check.half_life_ms > base.half_life_ms && check.half_life_ms <= 2 * base.half_life_ms);
    let serialized = serde_json::to_value(c).unwrap();
    assert_eq!(
        check.independent_events,
        serialized["receipts"].as_array().unwrap().len()
    );
    assert_eq!(c.at(owner, now, |_| None).unwrap(), base);
    serialized["receipts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["reason"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn participation_requires_an_independent_follow_up_and_preserves_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    turn(
        &mut db,
        msg("a", "New spring seedlings", None),
        2,
        Choice::Reply("Prepare planting trays".into()),
        true,
        None,
    );
    assert!(inspect(&db, "a").is_empty());
    let before = storage::read(&db.connection, &db.snapshot().unwrap(), &room()).unwrap()
        [&projection::event_ref("a")]
        .record
        .clone();
    db.observe(
        msg("raw", "Which trays should we use?", Some(("a", true))),
        &Timestamp(3),
    )
    .unwrap();
    assert!(inspect(&db, "a").is_empty());
    for (id, text, meaning) in [
        ("f1", "Tray options", follow(Feedback::FollowUp)),
        ("copy", "Tray options", follow(Feedback::FollowUp)),
        (
            "cheer",
            "Which trays should we use?",
            follow(Feedback::None),
        ),
    ] {
        reaction(&mut db, msg(id, text, Some(("a", true))), 3, meaning);
    }
    assert_eq!(inspect(&db, "a"), ["participation"]);
    assert_eq!(
        storage::read(&db.connection, &db.snapshot().unwrap(), &room()).unwrap()[&before.key]
            .record,
        before
    );
    let life = db.snapshot().unwrap().birth().life_id;
    db.rebuild_memory_index(life).unwrap();
    drop(db);
    let mut db = Ledger::open(dir.path().join("life")).unwrap();
    assert_eq!(inspect(&db, "a"), ["participation"]);
    for id in ["copy", "f1"] {
        db.erase_evidence(life, &room(), id, &Timestamp(4)).unwrap();
    }
    assert!(inspect(&db, "a").is_empty());
}

#[test]
fn explicit_silence_is_a_choice_but_drafts_and_foreign_rooms_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    turn(
        &mut db,
        msg("silent", "Start planting", None),
        2,
        Choice::Silence,
        false,
        None,
    );
    reaction(
        &mut db,
        msg("again", "Next month", Some(("silent", false))),
        3,
        follow(Feedback::FollowUp),
    );
    assert_eq!(inspect(&db, "silent"), ["participation"]);
    turn(
        &mut db,
        msg("draft", "Another request", None),
        4,
        Choice::Reply("Use trays".into()),
        false,
        None,
    );
    reaction(
        &mut db,
        msg("try", "A reply", Some(("draft", true))),
        5,
        follow(Feedback::FollowUp),
    );
    assert!(inspect(&db, "draft").is_empty());
    let mut separate = msg("foreign", "What time?", Some(("silent", false)));
    separate.scope = other();
    db.observe(separate, &Timestamp(6)).unwrap();
    assert_eq!(inspect(&db, "silent"), ["participation"]);
    db.grant_chat_scope(
        Grant {
            scope: room(),
            can_send: false,
        },
        &Timestamp(7),
    )
    .unwrap();
    assert!(inspect(&db, "silent").is_empty());
}

#[test]
fn progress_requires_the_same_authenticated_project_and_an_increasing_stage() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    plan(
        &mut db,
        msg("a", "One quarter of seed garden is ready.", None),
        2,
        Choice::Reply("Next phase".into()),
        true,
        None,
        progress(RelationToPrior::Independent, "seed garden", 1, 4),
    );
    for (id, text, goal, step, total) in [
        ("wrong", "Another project", "project", 2, 4),
        ("back", "seed garden is restarting", "seed garden", 0, 4),
        ("scale", "new schedule for seed garden", "seed garden", 2, 9),
    ] {
        reaction(
            &mut db,
            msg(id, text, Some(("a", true))),
            3,
            progress(RelationToPrior::Continuation, goal, step, total),
        );
    }
    assert!(inspect(&db, "a").is_empty());
    for (id, text) in [
        ("stage", "Half the seed garden is ready."),
        ("stage-copy", "The seed garden is half done."),
    ] {
        reaction(
            &mut db,
            msg(id, text, Some(("a", true))),
            4,
            progress(RelationToPrior::Continuation, "seed garden", 2, 4),
        );
        assert_eq!(inspect(&db, "a"), ["goal_progress"]);
    }
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &room(), "stage-copy", &Timestamp(4))
        .unwrap();
    let mut withdrawn = msg("undo", "recalled", None);
    withdrawn.kind = EventKind::Withdraw {
        question: "stage".into(),
    };
    db.recall_chat(withdrawn, &Timestamp(5)).unwrap();
    assert!(inspect(&db, "a").is_empty());
}

#[test]
fn confirmed_use_needs_a_real_citation_grounded_delivery_and_explicit_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    let method = "switch on the reading lamp";
    turn(
        &mut db,
        msg("prior", method, None),
        2,
        Choice::Silence,
        false,
        None,
    );
    turn(
        &mut db,
        msg(
            "q",
            "Do you remember how to switch on the reading lamp?",
            None,
        ),
        3,
        Choice::Reply(format!("Please {method}.")),
        true,
        Some("prior"),
    );
    assert!(inspect(&db, "prior").is_empty());
    for (id, text, meaning) in [
        ("thanks", "Thanks, that was helpful", follow(Feedback::None)),
        (
            "wrong",
            "I applied the different setting",
            benefit("different setting"),
        ),
        (
            "uncertain",
            "I might switch on the reading lamp",
            follow(Feedback::None),
        ),
        (
            "ambiguous",
            "I did switch on the reading lamp",
            Meaning {
                benefit: Some(method.into()),
                ..assessed(RelationToPrior::Induced, Feedback::Helpful)
            },
        ),
    ] {
        reaction(&mut db, msg(id, text, Some(("q", true))), 4, meaning);
    }
    assert!(inspect(&db, "prior").is_empty());
    let life = db.snapshot().unwrap().birth().life_id;
    for (id, text) in [
        (
            "used",
            "I did switch on the reading lamp and I can see now.",
        ),
        (
            "reported-again",
            "I could read after I did switch on the reading lamp.",
        ),
    ] {
        reaction(
            &mut db,
            msg(id, text, Some(("q", true))),
            5,
            benefit(method),
        );
        assert_eq!(inspect(&db, "prior"), ["confirmed_benefit"]);
    }
    db.erase_evidence(life, &room(), "reported-again", &Timestamp(6))
        .unwrap();
    db.erase_evidence(life, &room(), "used", &Timestamp(6))
        .unwrap();
    assert!(inspect(&db, "prior").is_empty());
}

#[test]
fn no_citation_or_wrong_receipt_cannot_support_a_use_report() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    let method = "switch on the reading lamp";
    turn(
        &mut db,
        msg("prior", method, None),
        2,
        Choice::Silence,
        false,
        None,
    );
    turn(
        &mut db,
        msg(
            "q",
            "Do you remember how to switch on the reading lamp?",
            None,
        ),
        3,
        Choice::Reply(format!("Please {method}.")),
        true,
        None,
    );
    reaction(
        &mut db,
        msg(
            "used",
            "I could read after I did switch on the reading lamp.",
            Some(("q", true)),
        ),
        4,
        benefit(method),
    );
    assert!(inspect(&db, "prior").is_empty());
    let mut wrong = msg("unrelated", "What comes next?", Some(("q", true)));
    if let EventKind::Message {
        reply_to: Some(link),
        ..
    } = &mut wrong.kind
    {
        link.platform_message = "other-receipt".into();
    }
    reaction(&mut db, wrong, 5, follow(Feedback::FollowUp));
    assert!(inspect(&db, "q").is_empty());
}

#[test]
fn repeated_follow_ups_remain_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    turn(
        &mut db,
        msg("a", "New spring seedlings", None),
        2,
        Choice::Reply("Prepare planting trays".into()),
        true,
        None,
    );
    for i in 0..10 {
        reaction(
            &mut db,
            msg(
                &format!("next-{i}"),
                &format!("Regarding variety {i}"),
                Some(("a", true)),
            ),
            3 + i,
            follow(Feedback::FollowUp),
        );
    }
    assert_eq!(inspect(&db, "a").len(), 8);
}

#[cfg(feature = "ethos5m")]
#[test]
fn past_change_requires_the_matching_opt_in_and_disappears_on_rotation() {
    use rank_policy::{Saved, Setting};
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    let life = db.snapshot().unwrap().birth().life_id;
    let binding = "a".repeat(64);
    let who = editor::EditorIdentity {
        operator: "owner".into(),
        login: "fixture".into(),
        expected_branch: None,
    };
    db.set_personality(
        &who,
        &room(),
        personality::PersonalityConsent {
            life,
            version: 0,
            model_version: 1,
            login_expires_at: 500,
            continuation: None,
        },
        Some(&binding),
        &Timestamp(2),
    )
    .unwrap();
    let mut policy = Saved {
        version: 1,
        mode: Setting::Apply,
        personality_version: 1,
        model_version: 1,
        binding: Some(binding.clone()),
        package: Some("b".repeat(64)),
    };
    db.write_rank_policy(life, 0, &policy).unwrap();
    turn(
        &mut db,
        msg("a", "A request for the garden", None),
        3,
        Choice::Reply("First step".into()),
        true,
        None,
    );
    reaction(
        &mut db,
        msg("reaction", "We found the seeds", Some(("a", true))),
        4,
        follow(Feedback::None),
    );
    let state = db.snapshot().unwrap();
    let event = state
        .subject
        .life_rows(None)
        .into_iter()
        .map(personality::PersonalityEvent::from_observation)
        .last()
        .unwrap();
    assert_eq!(event.id, "reaction");
    // Opaque FK owner only. Use the same change writer as the daily
    // path without loading real assets or injecting a personality tensor.
    db.connection
        .execute(
            "INSERT INTO personality_cache VALUES(?1,1,?2,'reaction',2,X'00')",
            params![life.to_string(), binding],
        )
        .unwrap();
    for change in [[0.; 8], [0.25; 8]] {
        rank_policy::remember(&db.connection, &state, &event, change).unwrap();
        if change[0] == 0.0 {
            assert!(inspect(&db, "a").is_empty());
        } else {
            assert_eq!(inspect(&db, "a"), ["affect_change"]);
        }
    }
    policy.version = 2;
    policy.mode = Setting::Observe;
    db.write_rank_policy(life, 1, &policy).unwrap();
    rank_policy::remember(&db.connection, &state, &event, [0.25; 8]).unwrap();
    assert!(inspect(&db, "a").is_empty());
    policy.version = 3;
    policy.mode = Setting::Apply;
    db.write_rank_policy(life, 2, &policy).unwrap();
    assert!(inspect(&db, "a").is_empty());
}

#[test]
fn explicit_search_can_recover_cold_records_without_refreshing_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    turn(
        &mut db,
        msg("old", "switch on the reading lamp", None),
        2,
        Choice::Silence,
        false,
        None,
    );
    let at = Timestamp(300 * 86_400_000);
    db.observe(msg("later", "⋈", None), &at).unwrap();
    let mut planner = Planner {
        lookup: Some("switch on the reading lamp".into()),
        meaning: Default::default(),
        choice: Choice::Reply("Please switch on the reading lamp.".into()),
        citation: Some(projection::event_ref("old")),
        notes: None,
        basis: None,
    };
    db.decide("later", &at, &mut planner).unwrap();
    assert!(planner.lookup.is_none() && planner.citation.is_none());
    let lease = db.acquire(300 * 86_400_000 + 1, &at).unwrap();
    db.dispatch("later", &lease, &at, &mut Adapter(true))
        .unwrap();
    db.release(&lease, &at).unwrap();
    let state = db.snapshot().unwrap();
    let docs = storage::read(&db.connection, &state, &room()).unwrap();
    assert_eq!(
        docs[&projection::event_ref("old")].lifecycle,
        Some(policy::Stage::Archived)
    );
    assert!(inspect(&db, "old").is_empty());
}

#[test]
fn matching_text_alone_is_never_an_independent_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir);
    let claim = Meaning {
        confirmed: Some("green trays".into()),
        ..independent_claim()
    };
    reaction(
        &mut db,
        msg("a", "We have green trays", None),
        2,
        claim.clone(),
    );
    let mut same = msg("b", "We have green trays", None);
    same.speaker = "second".into();
    reaction(&mut db, same, 3, independent_claim());
    assert!(inspect(&db, "a").is_empty());
    let mut supported = msg("c", "I can verify the green trays", None);
    supported.speaker = "third".into();
    reaction(&mut db, supported, 4, claim);
    assert_eq!(inspect(&db, "a"), ["independent_confirmation"]);
}
