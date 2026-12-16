use super::*;
use crate::store::attention::{Limits, Policy};
use crate::{
    Choice, Context, DecisionPlan, EventKind, Hint, LearnedKind as Kind, ModelCall, Stage,
    TokenQuote, TokenUsage,
};
use aionema_life::{Audience, Grant};
use editor::EditorIdentity;
use std::io::Cursor;

const NOW: Timestamp = Timestamp(10);

fn room(audience: Audience) -> Scope {
    Scope {
        platform: "synthetic".into(),
        account: "test".into(),
        audience,
        conversation: "same-name".into(),
        topic: None,
    }
}
fn operator() -> EditorIdentity {
    EditorIdentity {
        operator: "owner".into(),
        login: "fixture-session".into(),
        expected_branch: None,
    }
}
fn open(path: &Path) -> Ledger {
    let grants = [Audience::Group, Audience::Direct]
        .map(|a| Grant {
            scope: room(a),
            can_send: true,
        })
        .to_vec();
    let mut ledger = Ledger::create(
        path,
        BirthProfile {
            name: "Subject".into(),
            source: "synthetic/control".into(),
            grants,
        },
        &NOW,
        Gate::Relevant,
    )
    .unwrap();
    ledger.transition(Lifecycle::Active, &NOW).unwrap();
    ledger
        .select_room_model(
            &room(Audience::Group),
            0,
            Some(binding::ModelRef {
                name: "fixture".into(),
                provider: "synthetic".into(),
                model: "test".into(),
                generation: "one".into(),
            }),
            "owner",
            &NOW,
        )
        .unwrap();
    ledger
}
fn chat(ledger: &mut Ledger, scope: &Scope, id: &str, text: &str, attachment: Option<Vec<u8>>) {
    ledger
        .receive_chat(
            chat::ChatInput {
                interaction: None,
                platform_fingerprint: None,
                platform_media: None,
                reply_to: None,
                id: id.into(),
                scope: scope.clone(),
                speaker: "guest".into(),
                display: "Guest".into(),
                text: text.into(),
                addressed: true,
                platform_time: None,
                attachment,
            },
            &NOW,
        )
        .unwrap();
}
fn picture() -> Vec<u8> {
    let mut data = Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(1, 1)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    data.into_inner()
}
fn update(
    db: &mut Ledger,
    scope: &Scope,
    change: impl FnOnce(&mut LearningSettings),
) -> LifeLearningSettings {
    let mut old = db.snapshot().unwrap().learning_settings(scope).unwrap();
    change(&mut old.settings);
    db.set_learning_settings(&operator(), scope, old.version, old.settings, &NOW)
        .unwrap()
}
fn excerpt(kind: Kind, label: &str, quote: &str) -> Hint {
    Hint {
        detail: quote.into(),
        quote: quote.into(),
        ..hint(kind, label)
    }
}
fn hint(kind: Kind, label: &str) -> Hint {
    Hint {
        claim: None,
        kind,
        label: label.into(),
        quote: label.into(),
        detail: format!("model candidate for {label}"),
    }
}
struct Planner<F>(F);
impl<F: FnMut(&Context) -> DecisionPlan> Model for Planner<F> {
    fn token_quote(&self, _: &Context) -> std::result::Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: 6,
            max_output: 4,
        })
    }
    fn decide(&mut self, c: &Context) -> std::result::Result<Choice, String> {
        Ok((self.0)(c).choice)
    }
    fn plan(&mut self, c: &Context) -> std::result::Result<DecisionPlan, String> {
        Ok((self.0)(c))
    }
}
fn decision(choice: Choice, learning: Vec<Hint>) -> DecisionPlan {
    DecisionPlan {
        reply_to: Default::default(),
        meaning: None,
        tool: None,
        commitments: vec![],
        topic: None,
        choice,
        learning,
        knowledge: None,
        model: Some(meter()),
    }
}
fn plan(db: &mut Ledger, id: &str, func: impl FnMut(&Context) -> DecisionPlan) -> Result<()> {
    db.decide(id, &NOW, &mut Planner(func))
}

fn propose(db: &mut Ledger, id: &str, hints: Vec<Hint>) {
    plan(db, id, |_| decision(Choice::Silence, hints.clone())).unwrap();
}

fn sticker(db: &Ledger, id: &str) -> Hint {
    let snap = db.snapshot().unwrap();
    let EventKind::Message {
        media: Some(media), ..
    } = &snap.event(id).unwrap().kind
    else {
        panic!()
    };
    Hint {
        quote: media.digest.clone(),
        ..hint(Kind::Sticker, "badge")
    }
}

fn attribute(value: &str) -> Hint {
    use aionema_memory::learning::claims::{PersonFact, Predicate};
    Hint {
        claim: Some(PersonFact {
            predicate: Predicate::Preference,
            value: value.into(),
            positive: true,
            third_party: false,
            correction: false,
        }),
        ..hint(Kind::Person, value)
    }
}

#[test]
fn hiding_catalogs_preserves_history_and_research_while_fencing_sticker_selection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let sc = room(Audience::Group);
    let private = room(Audience::Direct);
    chat(&mut db, &sc, "j", "Skyglass means violet tide.", None);
    chat(&mut db, &sc, "e", "My catchphrase is moonstep", None);
    chat(&mut db, &sc, "s", "comet", Some(picture()));
    assert!(db.snapshot().unwrap().catalog(&sc).is_empty());
    propose(
        &mut db,
        "j",
        vec![excerpt(
            Kind::Jargon,
            "Skyglass",
            "Skyglass means violet tide.",
        )],
    );
    propose(&mut db, "e", vec![hint(Kind::Expression, "moonstep")]);
    let media = sticker(&db, "s");
    propose(&mut db, "s", vec![media]);
    let initial = db.checkpoint().unwrap();
    let serialized = serde_json::to_string(&initial).unwrap();
    assert!(
        !["life_settings", "learning_version", "disabled_learning"]
            .iter()
            .any(|key| serialized.contains(key))
    );
    let before = initial.catalog(&sc);
    let jargon = before.iter().find(|v| v.kind == Kind::Jargon).unwrap();
    let sticker = before
        .iter()
        .find_map(|v| v.media.as_ref())
        .unwrap()
        .clone();
    assert!(db.chat_media(&sc, &sticker.digest).unwrap().is_some());
    db.queue_reflection(
        &sc,
        reflection::Spec {
            id: "jargon-extract".into(),
            kind: reflection::Kind::Consolidation,
            objects: vec![jargon.id.clone()],
            topic: "Skyglass".into(),
            max_passages: 1,
            expires_at: 100,
        },
        &NOW,
    )
    .unwrap();
    db.run_reflection(
        &sc,
        "jargon-extract",
        &NOW,
        &mut reflection_rules::RuleReflector::Prioritized,
    )
    .unwrap();
    assert!(
        !db.snapshot()
            .unwrap()
            .consolidated(&sc, "Skyglass")
            .is_empty()
    );
    let saved = update(&mut db, &sc, |p| {
        p.jargon.use_catalog = false;
        p.sticker.use_catalog = false
    });
    assert_eq!(saved.version, 1);
    assert_eq!(saved.operator.as_deref(), Some("owner"));
    assert_eq!(saved.updated_at, Some(10));
    assert!(
        db.set_learning_settings(&operator(), &sc, 0, saved.settings, &NOW)
            .is_err()
    );
    assert_eq!(
        db.set_learning_settings(&operator(), &sc, 1, saved.settings, &NOW)
            .unwrap(),
        saved
    );
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    let state = db.snapshot().unwrap();
    assert_eq!(state.birth().life_id, initial.birth().life_id);
    assert_eq!(state.learning_settings(&sc).unwrap(), saved);
    assert_eq!(saved.life, state.birth().life_id);
    assert_eq!(state.learning_settings(&private).unwrap(), saved);
    assert!(state.catalog(&private).is_empty());
    assert!(db.chat_media(&private, &sticker.digest).unwrap().is_none());
    assert_eq!(
        db.load_checkpoint(initial.revision())
            .unwrap()
            .unwrap()
            .learning_settings(&sc)
            .unwrap()
            .version,
        0
    );
    assert_eq!(state.catalog(&sc), before);
    assert!(state.consolidated(&sc, "Skyglass").is_empty());
    assert!(
        !db.reflection_extracts(&sc, "jargon-extract")
            .unwrap()
            .is_empty()
    );
    assert!(
        state
            .binding_evidence(&sc)
            .unwrap()
            .iter()
            .any(|k| k.label == "Skyglass")
    );
    chat(
        &mut db,
        &sc,
        "prompt",
        "What does Skyglass mean? Use moonstep and a comet sticker.",
        None,
    );
    let bad_choice = plan(&mut db, "prompt", |ctx| {
        let chat = ctx.chat.as_ref().unwrap();
        assert!(
            chat.history
                .iter()
                .any(|m| m.text == "Skyglass means violet tide.")
        );
        assert!(
            chat.history
                .iter()
                .any(|m| m.media.as_ref() == Some(&sticker))
        );
        assert!(chat.learned.iter().any(|v| v.kind == Kind::Expression));
        assert!(
            chat.learned
                .iter()
                .all(|v| !matches!(v.kind, Kind::Jargon | Kind::Sticker))
        );
        assert!(ctx.consolidated.is_empty());
        decision(
            Choice::Sticker {
                digest: sticker.digest.clone(),
                text: "try".into(),
            },
            vec![],
        )
    });
    assert!(bad_choice.is_err());
    plan(&mut db, "prompt", |_| decision(Choice::Silence, vec![])).unwrap();
    assert!(db.snapshot().unwrap().queued_action("prompt").is_none());
    db.enable_editor(&operator(), &sc, "research", 600, &NOW)
        .unwrap();
    assert!(
        db.editor_catalog(&operator(), &sc, &NOW)
            .unwrap()
            .iter()
            .any(|v| v.id == jargon.id)
    );
    assert!(
        db.set_learning_settings(&operator(), &private, 1, LearningSettings::default(), &NOW)
            .is_err()
    );
    db.disable_editor(&operator(), Some(&sc)).unwrap();
    update(&mut db, &sc, |p| {
        p.jargon.use_catalog = true;
        p.sticker.use_catalog = true
    });
    assert!(
        !db.snapshot()
            .unwrap()
            .consolidated(&sc, "Skyglass")
            .is_empty()
    );
}

#[test]
fn a_native_archive_preserves_the_life_policy_and_rejects_another_lifes_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("source"));
    let settings = update(&mut db, &room(Audience::Group), |p| p.jargon.learn = false);
    db.checkpoint().unwrap();
    let archive = db.export_life_archive().unwrap();
    let copy = dir.path().join("copy");
    Ledger::restore_life_archive(&copy, &archive).unwrap();
    let restored = Ledger::open_read_only(&copy).unwrap().snapshot().unwrap();
    assert_eq!(
        restored.learning_settings(&room(Audience::Direct)).unwrap(),
        settings
    );
    let mut forged = serde_json::to_value(&archive).unwrap();
    forged["snapshot"]["subject"]["library"]["life_settings"]["life"] =
        serde_json::json!(Uuid::new_v4());
    let altered: life_archive::NativeArchive = serde_json::from_value(forged).unwrap();
    assert!(matches!(altered.info(), Err(StoreError::Format)));
}

#[test]
fn capture_and_model_hints_honor_each_category_at_observation_and_commit() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let sc = room(Audience::Group);
    update(&mut db, &sc, |p| {
        p.expression.learn = false;
        p.sticker.learn = false;
    });
    chat(
        &mut db,
        &sc,
        "j",
        "Northbell means rainy day.",
        Some(picture()),
    );
    chat(&mut db, &sc, "p1", "My catchphrase is previousflare", None);
    chat(&mut db, &sc, "repeat-off", "new repeat", None);
    chat(&mut db, &sc, "late", "LatePhrase and LateJargon?", None);
    let media = sticker(&db, "j");
    propose(&mut db, "j", vec![hint(Kind::Jargon, "Northbell"), media]);
    propose(&mut db, "p1", vec![hint(Kind::Expression, "previousflare")]);
    propose(
        &mut db,
        "repeat-off",
        vec![hint(Kind::Expression, "new repeat")],
    );
    let s = db.snapshot().unwrap();
    assert_eq!(
        s.catalog(&sc).iter().map(|v| v.kind).collect::<Vec<_>>(),
        [Kind::Jargon]
    );
    update(&mut db, &sc, |p| {
        p.jargon.learn = false;
        p.expression.learn = true;
        p.sticker.learn = true;
    });
    plan(&mut db, "late", |_| {
        decision(
            Choice::Silence,
            vec![
                hint(Kind::Expression, "LatePhrase"),
                hint(Kind::Jargon, "LateJargon"),
            ],
        )
    })
    .unwrap();
    chat(&mut db, &sc, "j2", "Oldbell means a new definition.", None);
    chat(&mut db, &sc, "repeat-one", "new repeat", None);
    assert!(
        !db.snapshot()
            .unwrap()
            .catalog(&sc)
            .iter()
            .any(|v| v.kind == Kind::Expression)
    );
    propose(&mut db, "j2", vec![hint(Kind::Jargon, "Oldbell")]);
    propose(
        &mut db,
        "repeat-one",
        vec![hint(Kind::Expression, "new repeat")],
    );
    chat(&mut db, &sc, "repeat-two", "new repeat", None);
    propose(
        &mut db,
        "repeat-two",
        vec![hint(Kind::Expression, "new repeat")],
    );
    chat(&mut db, &sc, "new-sticker", "new badge", Some(picture()));
    let media = sticker(&db, "new-sticker");
    propose(&mut db, "new-sticker", vec![media]);
    chat(
        &mut db,
        &sc,
        "hint",
        "CurrentPhrase and CurrentJargon?",
        None,
    );
    plan(&mut db, "hint", |_| {
        decision(
            Choice::Silence,
            vec![
                hint(Kind::Expression, "CurrentPhrase"),
                hint(Kind::Jargon, "CurrentJargon"),
            ],
        )
    })
    .unwrap();
    let items = db.snapshot().unwrap().catalog(&sc);
    assert!(
        items
            .iter()
            .any(|v| v.kind == Kind::Sticker && v.evidence == ["new-sticker"])
    );
    assert!(items.iter().any(|v| v.label == "CurrentPhrase"));
    assert!(
        items
            .iter()
            .any(|v| v.label == "new repeat" && v.evidence == ["repeat-one", "repeat-two"])
    );
    assert!(items.iter().any(|v| v.label == "Northbell"));
    assert!(items.iter().all(|v| {
        ![
            "Oldbell",
            "LatePhrase",
            "LateJargon",
            "CurrentJargon",
            "previousflare",
        ]
        .contains(&v.label.as_str())
    }));
    // Input captured with one switch disabled can still yield another authorized category.
    chat(&mut db, &sc, "personal", "I like stargazing.", None);
    propose(&mut db, "personal", vec![attribute("stargazing")]);
    assert!(
        db.snapshot()
            .unwrap()
            .catalog(&sc)
            .iter()
            .any(|v| v.kind == Kind::Person)
    );
    let private = room(Audience::Direct);
    chat(&mut db, &private, "private", "Oldbell means morning.", None);
    propose(&mut db, "private", vec![hint(Kind::Jargon, "Oldbell")]);
    assert!(
        !db.snapshot()
            .unwrap()
            .catalog(&private)
            .iter()
            .any(|v| v.label == "Oldbell")
    );
}

fn enable_budget(db: &mut Ledger) {
    db.configure_attention(
        Policy::EveryBatch,
        Limits {
            retained_bytes: 100_000,
            conversation_bytes: 80_000,
            checkpoint_bytes: 250_000,
            hot_bytes: 4096,
            turn_tokens: 50,
            online_tokens_per_day: 100,
            calls_per_group_per_day: 5,
            unaddressed_replies_per_group_per_day: 2,
            background_jobs_per_day: 2,
            background_tokens_per_day: 50,
            batch_ms: 0,
            window_ms: 50,
        },
        &NOW,
    )
    .unwrap();
}
fn meter() -> ModelCall {
    ModelCall {
        profile: "fixture".into(),
        provider: "synthetic".into(),
        requested_model: "test".into(),
        returned_model: None,
        template: "test".into(),
        max_output_tokens: 4,
        temperature: None,
        reasoning_effort: None,
        usage: TokenUsage {
            input: Some(6),
            output: Some(2),
            total: Some(8),
            cached_input: None,
        },
    }
}

#[test]
fn a_life_policy_change_fences_inflight_calls_from_any_room_and_retains_usage() {
    for budgeted in [false, true] {
        for same_room in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("life");
            let mut db = open(&path);
            if budgeted {
                enable_budget(&mut db);
            }
            let mut peer = Ledger::open(&path).unwrap();
            let sc = room(Audience::Group);
            let targeted = if same_room {
                sc.clone()
            } else {
                room(Audience::Direct)
            };
            chat(&mut db, &sc, "race", "CandidateWord?", None);
            let result = plan(&mut db, "race", |_| {
                update(&mut peer, &targeted, |p| p.sticker.learn = false);
                update(&mut peer, &targeted, |p| p.sticker.learn = true);
                let mut out = decision(
                    Choice::Reply("returned output".into()),
                    vec![hint(Kind::Jargon, "CandidateWord")],
                );
                out.model = Some(meter());
                out
            });
            let s = db.snapshot().unwrap();
            assert_eq!(s.learning_settings(&targeted).unwrap().version, 2);
            assert_eq!(s.learning_settings(&sc).unwrap().version, 2);
            assert!(s.queued_action("race").is_none());
            assert!(!s.catalog(&sc).iter().any(|v| v.label == "CandidateWord"));
            if budgeted {
                result.unwrap();
                assert_eq!(s.budget().unwrap().unwrap().days[&0].tokens, 8);
            } else {
                assert!(matches!(result, Err(StoreError::Stale)));
                assert!(s.trace().iter().any(|t| t.event == "race"
                    && matches!(&t.stage,Stage::DiscardedModelCall(m) if m.usage.total==Some(8))));
            }
        }
    }
}

#[test]
fn changes_cancel_pending_sends_and_claimed_copies_across_the_life() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let group = room(Audience::Group);
    let private = room(Audience::Direct);
    for (s, id) in [(&group, "room-action"), (&private, "dm-action")] {
        chat(&mut db, s, id, "hello?", None);
        plan(&mut db, id, |_| {
            decision(Choice::Reply("synthetic".into()), vec![])
        })
        .unwrap();
    }
    let old = db.snapshot().unwrap();
    let claimed = old.subject.outbox["dm-action"].clone();
    let json = serde_json::to_string(&old).unwrap();
    assert!(!json.contains("learning_version"));
    assert_eq!(Ledger::decode(&json).unwrap(), old);
    update(&mut db, &group, |p| p.expression.use_catalog = false);
    update(&mut db, &group, |p| p.expression.use_catalog = true);
    let live = db.snapshot().unwrap();
    assert!(live.queued_action("room-action").is_none());
    assert!(live.queued_action("dm-action").is_none());
    assert!(matches!(
        live.subject.block_delivery(&claimed, 10),
        Some((Stage::EvidenceChanged, _))
    ));
    db.disable_editor(&operator(), None).unwrap();
    assert!(
        db.set_learning_settings(&operator(), &group, 2, LearningSettings::default(), &NOW)
            .is_err()
    );
    let mut foreign = group.clone();
    foreign.topic = Some("unknown".into());
    assert!(live.learning_settings(&foreign).is_err());
}

#[test]
fn filter_projections_follow_the_effective_write_and_include_no_extra_fields() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let scope = room(Audience::Group);
    update(&mut db, &scope, |p| p.jargon.learn = false);
    chat(
        &mut db,
        &scope,
        "seen",
        "I saw Mars with Vega, Orion and Lynx.",
        None,
    );
    update(&mut db, &scope, |p| {
        p.jargon.learn = true;
        p.expression.learn = false;
    });
    let mut proposal = hint(Kind::Person, "Vega");
    proposal.detail = "Unverified extrapolation".into();
    let pending = [
        hint(Kind::Jargon, "Mars"),
        hint(Kind::Expression, "Orion"),
        proposal,
        hint(Kind::Memory, "Lynx"),
    ];
    let entries = db.snapshot().unwrap().filterable_learning("seen", &pending);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].0, 2);
    assert_eq!(
        serde_json::to_value(&entries[0].1).unwrap(),
        serde_json::json!({
            "kind":"person","basis":"inference","label":"Guest","detail":"Vega"
        })
    );
    assert_eq!(entries[1].1.detail, "Lynx");
    chat(
        &mut db,
        &scope,
        "private",
        "Please keep this private, Vega.",
        None,
    );
    // A structural hold fences this event irrespective of its wording.
    let mut held = db.snapshot().unwrap();
    held.subject
        .social
        .holds
        .insert("private".into(), String::new());
    assert!(held.filterable_learning("private", &pending).is_empty());
    chat(&mut db, &scope, "raw", "Mars means a red planet.", None);
    assert_eq!(
        db.snapshot()
            .unwrap()
            .filterable_learning("raw", &[hint(Kind::Jargon, "Mars")])
            .len(),
        1
    );
    propose(&mut db, "raw", vec![hint(Kind::Jargon, "Mars")]);
    assert!(
        db.snapshot()
            .unwrap()
            .filterable_learning("raw", &[hint(Kind::Jargon, "Mars")])
            .is_empty()
    );
}

mod maintenance;
mod preferences;

#[test]
fn personal_and_memory_controls_preserve_old_encodings_and_filter_late_hints() {
    let old = r#"{"expression":{"learn":true,"use":true},"jargon":{"learn":true,"use":true},"sticker":{"learn":true,"use":true}}"#;
    let settings: LearningSettings = serde_json::from_str(old).unwrap();
    assert_eq!(settings, LearningSettings::default());
    assert_eq!(serde_json::to_string(&settings).unwrap(), old);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let sc = room(Audience::Group);
    update(&mut db, &sc, |p| {
        p.person.learn = false;
        p.memory.learn = false;
    });
    chat(&mut db, &sc, "off", "I like spring", None);
    chat(&mut db, &sc, "off-too", "I promised spring flowers", None);
    let policy = update(&mut db, &sc, |p| {
        p.person = CategorySettings {
            learn: true,
            use_catalog: false,
        };
        p.memory = p.person;
    });
    let hints = vec![hint(Kind::Person, "spring"), hint(Kind::Memory, "spring")];
    assert!(
        db.snapshot()
            .unwrap()
            .filterable_learning("off", &hints)
            .is_empty()
    );
    plan(&mut db, "off", |_| decision(Choice::Silence, hints.clone())).unwrap();
    assert!(db.snapshot().unwrap().catalog(&sc).is_empty());
    chat(&mut db, &sc, "person", "I like autumn", None);
    chat(&mut db, &sc, "memory", "I promised autumn flowers", None);
    propose(&mut db, "person", vec![attribute("autumn")]);
    propose(
        &mut db,
        "memory",
        vec![hint(Kind::Memory, "autumn flowers")],
    );
    assert_eq!(db.snapshot().unwrap().catalog(&sc).len(), 2);
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(
        db.snapshot().unwrap().learning_settings(&sc).unwrap(),
        policy
    );
    for (id, question) in [
        ("ask-p", "What do I like?"),
        ("ask-m", "What did I promise?"),
    ] {
        chat(&mut db, &sc, id, question, None);
        plan(&mut db, id, |context| {
            let chat = context.chat.as_ref().unwrap();
            assert!(chat.learned.is_empty() && context.consolidated.is_empty());
            assert!(
                chat.history
                    .iter()
                    .any(|message| message.text.contains("autumn"))
            );
            decision(Choice::Silence, vec![])
        })
        .unwrap();
    }
    update(&mut db, &sc, |p| p.person.use_catalog = true);
    chat(&mut db, &sc, "ask-again", "What do I like?", None);
    let snap = db.snapshot().unwrap();
    let author = snap.event("ask-again").unwrap();
    let view = crate::dialogue::Transcript::new(&snap.subject, &sc, Some("ask-again"));
    let query = aionema_memory::learning::PersonalQuery {
        kind: Kind::Person,
        predicate: None,
        positive: None,
    };
    let allowed =
        snap.subject
            .library
            .personal_recall_where(&sc, &author.speaker, &query, |item| {
                view.permits_item(item, author)
            });
    assert_eq!(allowed[0].evidence, ["person"]);
    plan(&mut db, "ask-again", |_context| {
        decision(Choice::Silence, vec![])
    })
    .unwrap();
}

#[test]
fn only_a_bound_planner_can_promote_a_message_and_its_matching_attachment() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let scope = room(Audience::Group);
    for id in ["raw", "abstain", "invented", "authorized"] {
        chat(&mut db, &scope, id, "Orchid", Some(picture()));
    }
    assert!(db.snapshot().unwrap().catalog(&scope).is_empty());
    propose(&mut db, "abstain", vec![]);
    let mut altered = sticker(&db, "invented");
    altered.quote = "0".repeat(64);
    propose(&mut db, "invented", vec![altered, attribute("absent")]);
    assert!(db.snapshot().unwrap().catalog(&scope).is_empty());
    let media = sticker(&db, "authorized");
    propose(&mut db, "authorized", vec![media, attribute("Orchid")]);
    let state = db.snapshot().unwrap();
    assert_eq!(state.catalog(&scope).len(), 2);
    assert!(
        state
            .catalog(&scope)
            .iter()
            .all(|v| v.evidence == ["authorized"])
    );
    assert!(state.dialogue(&scope).iter().any(|v| v.event == "raw"));
    let binding = state.global_model_binding().version;
    db.select_room_model(&scope, binding, None, "owner", &NOW)
        .unwrap();
    chat(&mut db, &scope, "unbound", "Orchid", None);
    let snap = db.snapshot().unwrap();
    assert!(
        snap.filterable_learning("unbound", &[attribute("Orchid")])
            .is_empty()
    );
    let _ = plan(&mut db, "unbound", |_| {
        decision(Choice::Silence, vec![attribute("Orchid")])
    });
    assert_eq!(
        db.snapshot().unwrap().catalog(&scope),
        state.catalog(&scope)
    );
}

#[test]
fn learner_reservations_charge_the_background_budget_and_cannot_be_replayed() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    enable_budget(&mut db);
    let state = db.snapshot().unwrap();
    let role = state.global_model_binding();
    db.set_learner(
        &operator(),
        state.birth().life_id,
        0,
        role.version,
        role.target,
        &NOW,
    )
    .unwrap();
    let scope = room(Audience::Group);
    let quote = Some(TokenQuote {
        input: 6,
        max_output: 4,
    });
    for id in ["budget-one", "budget-two", "budget-three"] {
        chat(&mut db, &scope, id, "Skyglass", None);
        propose(&mut db, id, vec![hint(Kind::Jargon, "Skyglass")]);
        let input = db.learner_input(id, None, &NOW).unwrap().unwrap();
        if id == "budget-three" {
            assert!(matches!(
                db.reserve_learning(input, quote, &NOW),
                Err(StoreError::Budget(_))
            ));
            break;
        }
        let reservation = db.reserve_learning(input.clone(), quote, &NOW).unwrap();
        assert!(matches!(
            db.reserve_learning(input, quote, &NOW),
            Err(StoreError::Stale)
        ));
        let mut report = learner::Report {
            ticket: reservation.ticket,
            call: meter(),
            proposals: Some(vec![learner::Proposal {
                hint: hint(Kind::Jargon, "Skyglass"),
                anchor: None,
            }]),
        };
        if id == "budget-two" {
            report.call.usage.input = Some(20);
        }
        db.finish_learning(reservation, Some(report), Some(&[0]), &NOW)
            .unwrap();
    }
    let state = db.snapshot().unwrap();
    let day = &state.budget().unwrap().unwrap().days[&0];
    assert_eq!((day.background_jobs, day.background_tokens), (2, 30));
    assert_eq!(state.catalog(&scope).len(), 1);
    assert_eq!(state.catalog(&scope)[0].version, 1);
    let archive = db.export_life_archive().unwrap();
    archive.info().unwrap();
}

#[test]
fn learner_recovery_checks_pending_deadlines_role_versions_and_fresh_grants() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let state = db.snapshot().unwrap();
    let role = state.global_model_binding();
    let life = state.birth().life_id;
    let scope = room(Audience::Group);
    db.set_learner(
        &operator(),
        life,
        0,
        role.version,
        role.target.clone(),
        &NOW,
    )
    .unwrap();
    for id in ["already-started", "skipped", "pending"] {
        chat(&mut db, &scope, id, id, None);
        propose(&mut db, id, vec![]);
    }
    let input = db
        .learner_input("already-started", None, &NOW)
        .unwrap()
        .unwrap();
    db.reserve_learning(input, None, &NOW).unwrap();
    let skipped = db.learner_input("skipped", None, &NOW).unwrap().unwrap();
    db.skip_pending_learning(life, "skipped", skipped.admitted(), &NOW)
        .unwrap();
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    let state = db.snapshot().unwrap();
    let pending = state.pending_learning(&NOW);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, "pending");
    assert!(state.pending_learning(&Timestamp(180_010)).is_empty());
    assert!(
        db.learner_input("pending", None, &Timestamp(180_010))
            .unwrap()
            .is_none()
    );
    let input = db.learner_input("pending", None, &NOW).unwrap().unwrap();
    db.set_learner(&operator(), life, 1, role.version, None, &NOW)
        .unwrap();
    db.set_learner(&operator(), life, 2, role.version, role.target, &NOW)
        .unwrap();
    assert!(db.snapshot().unwrap().pending_learning(&NOW).is_empty());
    assert!(matches!(
        db.reserve_learning(input, None, &NOW),
        Err(StoreError::Stale)
    ));
    chat(&mut db, &scope, "fresh", "fresh", None);
    propose(&mut db, "fresh", vec![]);
    update(&mut db, &scope, |p| p.jargon.learn = false);
    update(&mut db, &scope, |p| p.jargon.learn = true);
    assert!(db.snapshot().unwrap().pending_learning(&NOW).is_empty());
}

#[test]
fn learner_recovers_a_backlog_larger_than_the_former_channel_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let state = db.snapshot().unwrap();
    let role = state.global_model_binding();
    let scope = room(Audience::Group);
    db.set_learner(
        &operator(),
        state.birth().life_id,
        0,
        role.version,
        role.target,
        &NOW,
    )
    .unwrap();
    let ids: Vec<_> = (0..66).map(|n| format!("waiting-{n}")).collect();
    for id in &ids {
        chat(&mut db, &scope, id, id, None);
        propose(&mut db, id, vec![]);
    }
    drop(db);
    let state = Ledger::open_read_only(&path).unwrap().snapshot().unwrap();
    let recovered: Vec<_> = state
        .pending_learning(&NOW)
        .into_iter()
        .map(|(id, _, _)| id)
        .collect();
    assert_eq!(recovered, ids);
}
