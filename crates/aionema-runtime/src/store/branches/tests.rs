//! Synthetic local observations, deterministic model choices and simulated receipts.
use super::*;
use crate::{Choice, Context, DecisionPlan, Hint, ModelCall, Receipt, ReplyRef, TokenUsage};
use aionema_life::Audience;
use chat::ChatInput;
use life_archive::RestoreStatus;

const AT: Timestamp = Timestamp(100);
const DEFINITION: &str = "Moonbell means invented-cobalt-tide.";
const PRIVATE: &str = "invented-cobalt-tide";
const PROMISE: &str = "I promised to bring a hand-painted compass.";
fn room() -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        audience: Audience::Group,
        conversation: "42".into(),
        topic: None,
    }
}
fn direct() -> Scope {
    Scope {
        audience: Audience::Direct,
        ..room()
    }
}
fn external() -> Scope {
    Scope {
        platform: "telegram".into(),
        ..room()
    }
}
fn operator() -> BranchIdentity {
    BranchIdentity {
        editor: editor::EditorIdentity {
            operator: "admin".into(),
            login: "synthetic-login-one".into(),
            expected_branch: None,
        },
        principal: "a".repeat(64),
    }
}
fn alternate() -> BranchIdentity {
    let mut other = operator();
    other.editor.operator = "other".into();
    other.editor.login = "synthetic-login-two".into();
    other.principal = "b".repeat(64);
    other
}
fn start(path: &Path) -> Ledger {
    let profile = BirthProfile {
        name: "Parent".into(),
        source: "synthetic-native-branch-v1".into(),
        grants: [room(), direct(), external()]
            .map(|scope| Grant {
                scope,
                can_send: true,
            })
            .to_vec(),
    };
    let mut db = Ledger::create(path, profile, &Timestamp(1), Gate::Relevant).unwrap();
    db.transition(Lifecycle::Active, &Timestamp(2)).unwrap();
    db.select_room_model(
        &room(),
        0,
        Some(binding::ModelRef {
            name: "fixture".into(),
            generation: "one".into(),
            provider: "openai_compatible".into(),
            model: "test".into(),
        }),
        "admin",
        &AT,
    )
    .unwrap();
    db
}
fn input(id: &str, text: &str) -> ChatInput {
    ChatInput {
        interaction: None,
        platform_fingerprint: None,
        platform_media: None,
        reply_to: None,
        scope: room(),
        id: id.into(),
        speaker: "operator/admin".into(),
        display: "admin".into(),
        text: text.into(),
        addressed: true,
        platform_time: None,
        attachment: None,
    }
}
fn observe(db: &mut Ledger, id: &str, text: &str) {
    assert!(
        db.receive_owned_chat(&operator(), input(id, text), &AT)
            .unwrap()
    );
}
struct Approved {
    basis: Option<crate::store::personality::PersonalityBasis>,
    hints: Vec<Hint>,
    meaning: Option<crate::meaning::Meaning>,
}
impl Model for Approved {
    fn personality_basis(&self) -> Option<&crate::store::personality::PersonalityBasis> {
        self.basis.as_ref()
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(Choice::Silence)
    }
    fn plan(&mut self, _: &Context) -> std::result::Result<DecisionPlan, String> {
        Ok(DecisionPlan {
            reply_to: Default::default(),
            tool: None,
            commitments: vec![],
            topic: None,
            meaning: self.meaning.clone(),
            choice: Choice::Silence,
            knowledge: None,
            learning: self.hints.clone(),
            model: Some(ModelCall {
                profile: "fixture".into(),
                provider: "openai_compatible".into(),
                requested_model: "test".into(),
                returned_model: None,
                template: "synthetic-v1".into(),
                max_output_tokens: 64,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage::default(),
            }),
        })
    }
}
fn reviewed(db: &mut Ledger, id: &str, hints: Vec<Hint>, meaning: Option<crate::meaning::Meaning>) {
    let state = db.snapshot().unwrap();
    let scope = state.event(id).unwrap().scope.clone();
    let settings = state.personality(&scope).unwrap();
    let basis =
        settings.binding_sha256.map(
            |binding_sha256| crate::store::personality::PersonalityBasis {
                life: settings.life,
                scope,
                event: id.into(),
                revision: state.revision(),
                version: settings.version,
                binding_sha256,
            },
        );
    let mut model = Approved {
        basis,
        hints,
        meaning,
    };
    db.decide_with_binding(id, Some(1), &AT, &mut model)
        .unwrap();
    assert!(
        db.snapshot()
            .unwrap()
            .trace()
            .iter()
            .any(|r| r.event == id && r.reviewed && r.stage == Stage::Observed)
    );
}
fn hint(kind: LearnedKind, label: &str, quote: &str) -> Hint {
    Hint {
        kind,
        label: label.into(),
        detail: quote.into(),
        quote: quote.into(),
        claim: None,
    }
}
fn record(db: &mut Ledger, id: &str, text: &str, kind: LearnedKind, label: &str) {
    observe(db, id, text);
    reviewed(db, id, vec![hint(kind, label, text)], None);
}
fn spec(db: &Ledger, name: &str) -> BranchSpec {
    let items = db
        .branch_candidates(&operator(), &room(), &AT)
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect();
    BranchSpec {
        personality: None,
        name: name.into(),
        items,
    }
}
fn fork(db: &mut Ledger, name: &str) -> BranchView {
    let spec = spec(db, name);
    let preview = db.preview_branch(&operator(), &room(), &spec, &AT).unwrap();
    db.create_branch(&operator(), &room(), &spec, &preview.receipt, &AT)
        .unwrap()
}
fn query(id: &str, text: &str) -> BranchTurn {
    BranchTurn {
        id: id.into(),
        text: text.into(),
    }
}

#[cfg(feature = "ethos5m")]
#[test]
fn neural_fork_requires_full_coverage_and_never_follows_new_parent_turns() {
    use crate::store::personality::PersonalityConsent;
    use personality::{Mode, Selection};
    let temp = tempfile::tempdir().unwrap();
    let mut db = start(&temp.path().join("life"));
    let parent = db.snapshot().unwrap().birth().life_id;
    let hash = "c".repeat(64);
    let consent = PersonalityConsent {
        life: parent,
        version: 0,
        model_version: 1,
        login_expires_at: 500,
        continuation: None,
    };
    db.set_personality(&operator().editor, &room(), consent, Some(&hash), &AT)
        .unwrap();
    record(
        &mut db,
        "source",
        DEFINITION,
        LearnedKind::Jargon,
        "Moonbell",
    );
    record(&mut db, "promise", PROMISE, LearnedKind::Memory, "compass");
    let mut plan = spec(&db, "Cedar");
    plan.personality = Some(Selection {
        mode: Mode::Branch,
        binding_sha256: hash.clone(),
    });
    let preview = db.preview_branch(&operator(), &room(), &plan, &AT).unwrap();
    assert_eq!(preview.personality.as_ref().unwrap().inherited, 2);
    let mut partial = plan.clone();
    partial.items.clear();
    assert!(
        db.preview_branch(&operator(), &room(), &partial, &AT)
            .is_err()
    );
    let mut fresh = plan.clone();
    fresh.personality.as_mut().unwrap().mode = Mode::Birth;
    assert!(
        db.create_branch(&operator(), &room(), &fresh, &preview.receipt, &AT)
            .is_err()
    );
    let child = db
        .create_branch(&operator(), &room(), &plan, &preview.receipt, &AT)
        .unwrap()
        .branch
        .life;
    turn(&mut db, child, "child", "Hello from a new life.");
    record(
        &mut db,
        "other",
        "Separate means new-only.",
        LearnedKind::Jargon,
        "Separate",
    );
    let summary = |db: &Ledger| {
        db.branch(&operator(), &room(), child, &AT)
            .unwrap()
            .branch
            .personality
            .unwrap()
    };
    assert_eq!(summary(&db).inherited, 2);
    assert!(
        db.branch_personality_input(&alternate(), &room(), child, &AT)
            .is_err()
    );
    observe(&mut db, "hold", "/knowledge hold source");
    assert_eq!((summary(&db).inherited, summary(&db).removed), (1, 1));
    db.set_personality(
        &operator().editor,
        &room(),
        PersonalityConsent {
            version: 1,
            ..consent
        },
        None,
        &AT,
    )
    .unwrap();
    assert_eq!((summary(&db).inherited, summary(&db).removed), (0, 2));
    assert_eq!(state(&db, child).info.turns, 1);
}
struct OfflineObserver;
impl Model for OfflineObserver {
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(Choice::Silence)
    }
}
fn turn(db: &mut Ledger, life: LifeId, id: &str, text: &str) -> BranchView {
    db.branch_turn(
        &operator(),
        &room(),
        life,
        &query(id, text),
        &AT,
        &mut OfflineObserver,
    )
    .unwrap()
}
fn state(db: &Ledger, life: LifeId) -> Record {
    let json: String = db
        .connection
        .query_row(
            "SELECT state FROM independent_lives WHERE life=?1",
            [life.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&json).unwrap()
}
fn last(view: &BranchView) -> &str {
    &view.messages.last().unwrap().text
}

#[test]
fn separate_identity_checkpoint_provenance_and_unplanned_messages_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    record(
        &mut db,
        "source",
        DEFINITION,
        LearnedKind::Jargon,
        "Moonbell",
    );
    record(&mut db, "promise", PROMISE, LearnedKind::Memory, "compass");
    record(
        &mut db,
        "expression",
        "My catchphrase is silver compass.",
        LearnedKind::Expression,
        "silver compass",
    );
    let parent = db.snapshot().unwrap();
    let journal = db.journal().unwrap();
    let spec = spec(&db, "Cedar");
    assert_eq!(spec.items.len(), 3);
    let preview = db.preview_branch(&operator(), &room(), &spec, &AT).unwrap();
    assert_eq!(preview.checkpoint, parent.revision());
    assert_eq!(preview.checkpoint_hash, archive::digest(&parent).unwrap());
    assert!(db.load_checkpoint(parent.revision()).unwrap().is_none());
    let child = db
        .create_branch(&operator(), &room(), &spec, &preview.receipt, &AT)
        .unwrap();
    let life = child.branch.life;
    assert_ne!(life, parent.birth().life_id);
    assert_eq!(child.branch.parent, parent.birth().life_id);
    assert_eq!(child.inherited, preview.items);
    assert_eq!(child.branch.sources_hash, preview.sources_hash);
    assert!(child.catalog.is_empty() && child.messages.is_empty());
    assert_eq!(
        db.load_checkpoint(parent.revision()).unwrap().unwrap(),
        parent
    );
    assert_eq!(
        db.create_branch(&operator(), &room(), &spec, &preview.receipt, &AT)
            .unwrap(),
        child
    );
    let sibling = fork(&mut db, "Willow");
    assert_ne!(life, sibling.branch.life);
    let named = turn(&mut db, life, "name", "name?");
    assert_eq!(named.branch.name, "Cedar");
    assert_eq!(last(&named), "name?");
    assert!(!named.messages[0].from_subject);
    let recall = turn(&mut db, life, "source", "What does Moonbell mean?");
    assert_eq!(last(&recall), "What does Moonbell mean?");
    assert!(recall.inherited.iter().any(|v| v.detail.contains(PRIVATE)));
    assert!(recall.messages.iter().all(|v| !v.text.contains(PRIVATE)));
    assert_eq!(
        turn(&mut db, life, "source", "What does Moonbell mean?"),
        recall
    );
    assert!(matches!(
        db.branch_turn(
            &operator(),
            &room(),
            life,
            &query("source", "different"),
            &AT,
            &mut OfflineObserver
        ),
        Err(StoreError::Core(Error::Conflict))
    ));
    let remembered = turn(&mut db, life, "remember", "What did I promise?");
    assert!(remembered.inherited.iter().any(|v| v.detail == PROMISE));
    assert!(remembered.messages.iter().all(|m| !m.from_subject));
    let view = turn(&mut db, life, "own", "Twinstar means child-only-umber.");
    assert_eq!(view.branch.turns, 4);
    assert_eq!(view.branch.revision, 5);
    assert!(view.catalog.is_empty());
    assert!(last(&view).contains("child-only-umber"));
    assert_eq!(
        db.branch(&operator(), &room(), sibling.branch.life, &AT)
            .unwrap(),
        sibling
    );
    assert_eq!(db.journal().unwrap(), journal);
    assert_eq!(db.snapshot().unwrap(), parent);
    assert!(db.uncertain_deliveries().unwrap().is_empty());
    let record = state(&db, life);
    assert_eq!(
        record
            .subject
            .trace()
            .iter()
            .filter(|row| row.stage == Stage::DecisionUnavailable)
            .count(),
        4
    );
    assert!(
        !record
            .subject
            .trace()
            .iter()
            .any(|r| matches!(&r.stage, Stage::Receipt(_) | Stage::Decision { .. }) || r.reviewed)
    );
    assert!(record.subject.pending.is_empty() && record.subject.outbox.is_empty());
    drop(db);
    let mut reopened = Ledger::open(&path).unwrap();
    assert_eq!(
        reopened.branch(&operator(), &room(), life, &AT).unwrap(),
        view
    );
    let saved = turn(&mut reopened, life, "ask-child", "What does Twinstar mean?");
    assert!(
        saved
            .messages
            .iter()
            .any(|v| v.text.contains("child-only-umber"))
    );
    assert!(saved.messages.iter().all(|v| !v.from_subject));
    let separate = turn(
        &mut reopened,
        sibling.branch.life,
        "ask-child",
        "What does Twinstar mean?",
    );
    assert!(
        separate
            .messages
            .iter()
            .all(|v| !v.text.contains("child-only-umber"))
    );
    assert!(separate.catalog.is_empty());
    assert!(
        !serde_json::to_string(&reopened.export_life_archive().unwrap())
            .unwrap()
            .contains("child-only-umber")
    );
}

#[test]
fn only_attested_first_hand_sources_from_this_exact_room_and_account_generation_can_be_copied() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    db.receive_chat(input("legacy", "Mint means inherited-old-account."), &AT)
        .unwrap();
    assert!(
        !db.receive_owned_chat(
            &operator(),
            input("legacy", "Mint means inherited-old-account."),
            &AT
        )
        .unwrap()
    );
    reviewed(
        &mut db,
        "legacy",
        vec![hint(
            LearnedKind::Jargon,
            "Mint",
            "Mint means inherited-old-account.",
        )],
        None,
    );
    record(
        &mut db,
        "profile",
        "I like violet lanterns.",
        LearnedKind::Person,
        "violet lanterns",
    );
    observe(
        &mut db,
        "sensitive",
        "Hearth means secret. Keep this private.",
    );
    reviewed(
        &mut db,
        "sensitive",
        vec![],
        Some(crate::meaning::Meaning {
            privacy: crate::meaning::Privacy::Hold,
            ..Default::default()
        }),
    );
    record(
        &mut db,
        "speaker",
        "Foam means silver froth.",
        LearnedKind::Jargon,
        "Foam",
    );
    db.receive_owned_chat(
        &operator(),
        ChatInput {
            reply_to: Some(ReplyRef {
                event: Some("speaker".into()),
                platform_message: "speaker".into(),
                to_subject: true,
            }),
            ..input("quote", "Moonlake means quoted-data.")
        },
        &AT,
    )
    .unwrap();
    reviewed(
        &mut db,
        "quote",
        vec![hint(
            LearnedKind::Jargon,
            "Moonlake",
            "Moonlake means quoted-data.",
        )],
        None,
    );
    let other = alternate();
    db.receive_owned_chat(
        &other,
        ChatInput {
            interaction: None,
            speaker: "operator/other".into(),
            display: "other".into(),
            ..input("other", "Berry means other-only.")
        },
        &AT,
    )
    .unwrap();
    db.receive_owned_chat(
        &operator(),
        ChatInput {
            scope: direct(),
            ..input("dm", PROMISE)
        },
        &AT,
    )
    .unwrap();
    assert!(
        db.receive_owned_chat(
            &operator(),
            ChatInput {
                scope: external(),
                ..input("remote", PROMISE)
            },
            &AT
        )
        .is_err()
    );
    assert!(
        db.receive_owned_chat(
            &operator(),
            ChatInput {
                interaction: None,
                speaker: "operator/other".into(),
                ..input("forged", PROMISE)
            },
            &AT
        )
        .is_err()
    );
    reviewed(
        &mut db,
        "other",
        vec![hint(
            LearnedKind::Jargon,
            "Berry",
            "Berry means other-only.",
        )],
        None,
    );
    reviewed(
        &mut db,
        "dm",
        vec![hint(LearnedKind::Memory, "compass", PROMISE)],
        None,
    );
    assert!(db.branch_candidates(&operator(), &external(), &AT).is_err());
    let options = db.branch_candidates(&operator(), &room(), &AT).unwrap();
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].label, "Foam");
    assert_eq!(
        db.branch_candidates(&operator(), &direct(), &AT).unwrap()[0].detail,
        PROMISE
    );
    assert_eq!(
        db.branch_candidates(&other, &room(), &AT).unwrap()[0].label,
        "Berry"
    );
    let forbidden = BranchSpec {
        personality: None,
        name: "Forbidden".into(),
        items: vec![options[0].id.clone()],
    };
    assert!(db.preview_branch(&other, &room(), &forbidden, &AT).is_err());
    assert!(
        db.preview_branch(&operator(), &direct(), &forbidden, &AT)
            .is_err()
    );
    let child = fork(&mut db, "Cedar").branch.life;
    assert!(db.branch(&other, &room(), child, &AT).is_err());
    assert!(db.branch(&operator(), &direct(), child, &AT).is_err());
    let mut same_name = operator();
    same_name.principal = "f".repeat(64);
    assert!(db.branches(&same_name, &room(), &AT).unwrap().is_empty());
    assert!(db.branch(&same_name, &room(), child, &AT).is_err());
    assert!(
        db.branch_candidates(&same_name, &room(), &AT)
            .unwrap()
            .is_empty()
    );
    let blank = BranchSpec {
        personality: None,
        name: "Cedar".into(),
        items: vec![],
    };
    assert!(db.preview_branch(&same_name, &room(), &blank, &AT).is_ok());
    assert!(
        db.preview_branch(&operator(), &room(), &blank, &AT)
            .is_err()
    );
    assert!(
        db.preview_branch(
            &operator(),
            &room(),
            &BranchSpec {
                personality: None,
                name: "parent".into(),
                items: vec![]
            },
            &AT
        )
        .is_err()
    );
}

#[test]
fn confirmation_is_bound_to_login_revision_and_selection_while_an_empty_child_is_valid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let mut db = start(&path);
    record(&mut db, "seed", DEFINITION, LearnedKind::Jargon, "Moonbell");
    let full = spec(&db, "Seedling");
    let blank = BranchSpec {
        personality: None,
        name: full.name.clone(),
        items: vec![],
    };
    let plan = db.preview_branch(&operator(), &room(), &full, &AT).unwrap();
    let mut other_login = operator();
    other_login.editor.login = "new-login".into();
    assert!(
        db.create_branch(&other_login, &room(), &full, &plan.receipt, &AT)
            .is_err()
    );
    assert!(
        db.create_branch(&operator(), &room(), &blank, &plan.receipt, &AT)
            .is_err()
    );
    let mut concurrent = Ledger::open(&path).unwrap();
    record(
        &mut concurrent,
        "later",
        PROMISE,
        LearnedKind::Memory,
        "compass",
    );
    assert!(matches!(
        db.create_branch(&operator(), &room(), &full, &plan.receipt, &AT),
        Err(StoreError::Stale)
    ));
    assert!(db.branches(&operator(), &room(), &AT).unwrap().is_empty());
    let empty = db
        .preview_branch(&operator(), &room(), &blank, &AT)
        .unwrap();
    let child = db
        .create_branch(&operator(), &room(), &blank, &empty.receipt, &AT)
        .unwrap();
    assert_eq!(
        concurrent
            .create_branch(&operator(), &room(), &blank, &empty.receipt, &AT)
            .unwrap(),
        child
    );
    assert_eq!(
        last(&turn(
            &mut db,
            child.branch.life,
            "q",
            "What does Moonbell mean?"
        )),
        "What does Moonbell mean?"
    );
    assert!(
        db.branch(&operator(), &room(), child.branch.life, &AT)
            .unwrap()
            .inherited
            .is_empty()
    );
    db.enable_editor(&operator().editor, &room(), "synthetic study", 200, &AT)
        .unwrap();
    assert!(
        db.branch(&operator(), &room(), child.branch.life, &AT)
            .is_err()
    );
    assert!(db.branch_candidates(&operator(), &room(), &AT).is_err());
    db.disable_editor(&operator().editor, None).unwrap();
    assert!(
        db.branch(&operator(), &room(), child.branch.life, &AT)
            .is_err()
    );
    assert!(
        db.branch(&other_login, &room(), child.branch.life, &AT)
            .is_ok()
    );
    db.transition(Lifecycle::Suspended, &AT).unwrap();
    assert!(matches!(
        db.branch(&other_login, &room(), child.branch.life, &AT),
        Err(StoreError::Inactive)
    ));
}

#[test]
fn recommendation_switches_hold_back_new_inheritance_and_temporarily_hide_existing_hints() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    record(&mut db, "seed", DEFINITION, LearnedKind::Jargon, "Moonbell");
    let full = spec(&db, "Other");
    let life = fork(&mut db, "Seedling").branch.life;
    let mut settings = learning::LearningSettings::default();
    settings.jargon.use_catalog = false;
    db.set_learning_settings(&operator().editor, &room(), 0, settings, &AT)
        .unwrap();
    assert!(
        db.branch_candidates(&operator(), &room(), &AT)
            .unwrap()
            .is_empty()
    );
    assert!(db.preview_branch(&operator(), &room(), &full, &AT).is_err());
    let hidden = turn(&mut db, life, "hidden", "What does Moonbell mean?");
    assert_eq!(last(&hidden), "What does Moonbell mean?");
    assert!(hidden.messages.iter().all(|v| !v.from_subject));
    assert_eq!(hidden.inherited.len(), 1);
    assert_eq!(hidden.branch.removed, 0);
    db.set_learning_settings(
        &operator().editor,
        &room(),
        1,
        learning::LearningSettings::default(),
        &AT,
    )
    .unwrap();
    assert_eq!(
        last(&turn(&mut db, life, "enabled", "What does Moonbell mean?")),
        "What does Moonbell mean?"
    );
    assert_eq!(
        db.branch_candidates(&operator(), &room(), &AT)
            .unwrap()
            .len(),
        1
    );
}

fn recall(db: &mut Ledger, id: &str) {
    db.recall_chat(
        Event {
            version: 1,
            id: format!("recall-{id}"),
            scope: room(),
            speaker: "operator/admin".into(),
            platform_time: None,
            text: "withdraw".into(),
            kind: EventKind::Withdraw {
                question: id.into(),
            },
        },
        &AT,
    )
    .unwrap();
}

#[test]
fn parent_hold_recall_correction_and_erasure_remove_derived_replies_while_retaining_independent_events()
 {
    for operation in ["hold", "recall", "correction", "erase"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life.db");
        let mut db = start(&path);
        record(
            &mut db,
            "unrelated",
            PROMISE,
            LearnedKind::Memory,
            "compass",
        );
        let unrelated = db.checkpoint().unwrap();
        record(
            &mut db,
            "source",
            DEFINITION,
            LearnedKind::Jargon,
            "Moonbell",
        );
        let plan = spec(&db, "Cedar");
        let created = fork(&mut db, "Cedar");
        let life = created.branch.life;
        let sibling = fork(&mut db, "Willow").branch.life;
        turn(&mut db, life, "child", "Duskbay means independent-blue.");
        let answered = turn(&mut db, life, "q", "What does Moonbell mean?");
        assert!(
            answered
                .inherited
                .iter()
                .any(|v| v.detail.contains(PRIVATE))
        );
        assert!(answered.messages.iter().all(|m| !m.from_subject));
        // A delivered answer in a retained older snapshot must still be
        // invalidated by its original dependencies. No current model writes it.
        let mut history = state(&db, life);
        let source = history
            .inherited
            .iter()
            .find(|v| v.evidence == ["source"])
            .unwrap();
        let inherited = super::state::projection_id(source).unwrap();
        let q = format!("branch/{life}/q");
        history.subject.log(
            AT.0,
            &q,
            Stage::Decision {
                choice: Choice::Reply(PRIVATE.into()),
                input_bytes: 0,
                model_call: None,
            },
            vec![q.clone(), inherited],
        );
        history.subject.log(
            AT.0,
            &q,
            Stage::Receipt(Receipt::Delivered("simulation/legacy".into())),
            vec![q.clone()],
        );
        let tx = db.connection.transaction().unwrap();
        history.save(&tx, "turn", AT.0).unwrap();
        tx.commit().unwrap();
        assert!(
            db.branch(&operator(), &room(), life, &AT)
                .unwrap()
                .messages
                .iter()
                .any(|m| m.from_subject && m.text == PRIVATE)
        );
        turn(&mut db, life, "later", "Meadow means independent-green.");
        match operation {
            "hold" => observe(&mut db, "private", "/knowledge hold source"),
            "recall" => recall(&mut db, "source"),
            "correction" => {
                db.receive_owned_chat(
                    &operator(),
                    ChatInput {
                        reply_to: Some(ReplyRef {
                            event: Some("source".into()),
                            platform_message: "source".into(),
                            to_subject: false,
                        }),
                        ..input("update", "new-violet")
                    },
                    &AT,
                )
                .unwrap();
                reviewed(
                    &mut db,
                    "update",
                    vec![],
                    Some(crate::meaning::Meaning {
                        link: crate::meaning::Link::Correction,
                        ..Default::default()
                    }),
                );
            }
            _ => {
                db.erase_evidence(created.branch.parent, &room(), "source", &AT)
                    .unwrap();
            }
        }
        drop(db);
        let mut db = Ledger::open(&path).unwrap();
        assert!(
            db.load_checkpoint(created.branch.checkpoint)
                .unwrap()
                .is_none()
        );
        assert!(db.load_checkpoint(unrelated.revision()).unwrap().is_some());
        assert!(
            db.preview_branch(
                &operator(),
                &room(),
                &BranchSpec {
                    personality: None,
                    name: "Retry".into(),
                    items: plan.items
                },
                &AT
            )
            .is_err()
        );
        for id in [life, sibling] {
            let record = state(&db, id);
            let restored = db.branch(&operator(), &room(), id, &AT).unwrap();
            assert_eq!(restored.branch.removed, 1);
            assert_eq!(restored.inherited.len(), 1);
            assert_eq!(restored.inherited[0].detail, PROMISE);
            assert!(!serde_json::to_string(&record).unwrap().contains(PRIVATE));
            assert!(record.subject.pending.is_empty() && record.subject.outbox.is_empty());
            let audits:i64=db.connection.query_row("SELECT count(*) FROM independent_history WHERE life=?1 AND operation='withdraw_inheritance'",[id.to_string()],|r|r.get(0)).unwrap();
            assert_eq!(audits, 1);
        }
        let current = db.branch(&operator(), &room(), life, &AT).unwrap();
        assert!(current.catalog.is_empty());
        assert_eq!(
            current
                .messages
                .iter()
                .filter(|v| v.text.contains("independent-"))
                .count(),
            2
        );
        assert_eq!(
            current.messages.iter().filter(|v| !v.from_subject).count(),
            3
        );
        assert!(
            current
                .messages
                .iter()
                .any(|v| !v.from_subject && v.text.contains("independent-blue"))
        );
        assert_eq!(
            last(&turn(&mut db, life, "after", "What does Moonbell mean?")),
            "What does Moonbell mean?"
        );
        assert_eq!(
            last(&turn(
                &mut db,
                life,
                "independent",
                "What does Meadow mean?"
            )),
            "What does Meadow mean?"
        );
        assert!(
            current
                .messages
                .iter()
                .any(|m| m.text.contains("independent-green"))
        );
        assert!(current.messages.iter().all(|m| !m.from_subject));
    }
}

#[test]
fn media_uses_the_parent_scope_and_disappears_on_governance_without_copying_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    let empty = fork(&mut db, "Blank").branch.life;
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    let bytes = cursor.into_inner();
    db.receive_owned_chat(
        &operator(),
        ChatInput {
            attachment: Some(bytes.clone()),
            ..input("picture", "Bright")
        },
        &AT,
    )
    .unwrap();
    let media = chat::inspect(&bytes).unwrap();
    reviewed(
        &mut db,
        "picture",
        vec![Hint {
            quote: media.digest,
            ..hint(LearnedKind::Sticker, "Bright", "Bright")
        }],
        None,
    );
    let branch = fork(&mut db, "Pictures");
    let digest = &branch.inherited[0].media.as_ref().unwrap().digest;
    let life = branch.branch.life;
    let media =
        |db: &Ledger, scope: &Scope, id| db.branch_media(&operator(), scope, id, digest, &AT);
    assert_eq!(media(&db, &room(), life).unwrap().unwrap().1, bytes);
    assert!(media(&db, &direct(), life).is_err());
    assert!(media(&db, &room(), empty).unwrap().is_none());
    let reply = turn(&mut db, life, "sticker", "Please send a sticker.");
    assert_eq!(&reply.inherited[0].media.as_ref().unwrap().digest, digest);
    assert!(
        reply
            .messages
            .iter()
            .all(|m| m.media.is_none() && !m.from_subject)
    );
    let links: i64 = db
        .connection
        .query_row("SELECT count(*) FROM chat_media", [], |r| r.get(0))
        .unwrap();
    assert_eq!(links, 1);
    observe(&mut db, "hold", "/knowledge hold picture");
    assert!(media(&db, &room(), life).unwrap().is_none());
    assert!(db.chat_media(&room(), digest).unwrap().is_some());
    assert!(
        !serde_json::to_string(&state(&db, life))
            .unwrap()
            .contains(digest)
    );
    db.erase_evidence(branch.branch.parent, &room(), "picture", &AT)
        .unwrap();
    assert!(db.chat_media(&room(), digest).unwrap().is_none());
}

#[test]
fn owner_ledger_and_child_state_do_not_travel_in_a_native_archive_or_allow_parent_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let mut original = start(&dir.path().join("source"));
    record(
        &mut original,
        "parent",
        DEFINITION,
        LearnedKind::Jargon,
        "Moonbell",
    );
    let local = fork(&mut original, "Synthetic first child");
    let parent = local.branch.parent;
    turn(
        &mut original,
        local.branch.life,
        "local",
        "Duskbay means isolated-amber.",
    );
    let archive = original.export_life_archive().unwrap();
    let encoded = serde_json::to_string(&archive).unwrap();
    for hidden in [
        "Synthetic first child",
        "isolated-amber",
        &operator().principal,
        &operator().owner().unwrap(),
        &operator().editor.login,
        &local.branch.life.to_string(),
    ] {
        assert!(!encoded.contains(hidden));
    }
    let path = dir.path().join("restored");
    assert_eq!(
        Ledger::restore_life_archive(&path, &archive).unwrap(),
        RestoreStatus::Restored
    );
    let mut restored = Ledger::open(&path).unwrap();
    assert_eq!(restored.snapshot().unwrap().birth().life_id, parent);
    assert_eq!(restored.snapshot().unwrap().catalog(&room()).len(), 1);
    assert!(
        restored
            .branches(&operator(), &room(), &AT)
            .unwrap()
            .is_empty()
    );
    assert!(
        restored
            .branch_candidates(&operator(), &room(), &AT)
            .unwrap()
            .is_empty()
    );
    let child = fork(&mut restored, "Fresh");
    let reexport = restored.export_life_archive().unwrap();
    assert_eq!(
        reexport.info().unwrap().revision,
        archive.info().unwrap().revision
    );
    record(
        &mut original,
        "later",
        PROMISE,
        LearnedKind::Memory,
        "compass",
    );
    let newer = original.export_life_archive().unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&path, &newer).unwrap(),
        RestoreStatus::KeptLocal
    );
    assert_eq!(
        restored
            .branch(&operator(), &room(), child.branch.life, &AT)
            .unwrap(),
        child
    );
    assert!(restored.snapshot().unwrap().event("later").is_none());
}

#[test]
fn advancing_a_pristine_copy_preserves_history_without_transferring_authorship() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source");
    let mut source = start(&path);
    source
        .receive_chat(input("unattributed", DEFINITION), &AT)
        .unwrap();
    let checkpoint = source.checkpoint().unwrap();
    drop(source);
    let readonly = Ledger::open_read_only(&path).unwrap();
    let archive = readonly.export_life_archive().unwrap();
    assert_eq!(archive.info().unwrap().life, checkpoint.birth().life_id);
    drop(readonly);
    let copy = dir.path().join("copy");
    assert_eq!(
        Ledger::restore_life_archive(&copy, &archive).unwrap(),
        RestoreStatus::Restored
    );
    let mut reopened = Ledger::open(&path).unwrap();
    assert_eq!(reopened.snapshot().unwrap(), checkpoint);
    assert_eq!(
        reopened
            .load_checkpoint(checkpoint.revision())
            .unwrap()
            .unwrap(),
        checkpoint
    );
    assert!(
        reopened
            .branch_candidates(&operator(), &room(), &AT)
            .unwrap()
            .is_empty()
    );
    record(
        &mut reopened,
        "attested",
        PROMISE,
        LearnedKind::Memory,
        "compass",
    );
    let sources = reopened
        .branch_candidates(&operator(), &room(), &AT)
        .unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].evidence, ["attested"]);
    let new = reopened.export_life_archive().unwrap();
    assert_eq!(
        Ledger::restore_life_archive(&copy, &new).unwrap(),
        RestoreStatus::Advanced
    );
    let restored = Ledger::open_read_only(&copy).unwrap();
    let state = restored.snapshot().unwrap();
    assert_eq!(state.birth().life_id, checkpoint.birth().life_id);
    assert!(state.event("unattributed").is_some() && state.event("attested").is_some());
    assert!(
        restored
            .branch_candidates(&operator(), &room(), &AT)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_failed_branch_write_rolls_back_both_the_parent_governance_and_child_redaction() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    record(
        &mut db,
        "source",
        DEFINITION,
        LearnedKind::Jargon,
        "Moonbell",
    );
    let created = fork(&mut db, "Cedar");
    let child = created.branch.life;
    let parent = db.snapshot().unwrap();
    db.connection.execute_batch("CREATE TRIGGER stop_branch BEFORE UPDATE ON independent_lives BEGIN SELECT RAISE(ABORT,'synthetic storage failure'); END;").unwrap();
    assert!(
        db.erase_evidence(created.branch.parent, &room(), "source", &AT)
            .is_err()
    );
    assert_eq!(db.snapshot().unwrap(), parent);
    assert_eq!(
        db.branch(&operator(), &room(), child, &AT).unwrap(),
        created
    );
    assert!(
        db.load_checkpoint(created.branch.checkpoint)
            .unwrap()
            .is_some()
    );
    db.connection
        .execute_batch("DROP TRIGGER stop_branch")
        .unwrap();
    db.erase_evidence(created.branch.parent, &room(), "source", &AT)
        .unwrap();
    assert_eq!(
        db.branch(&operator(), &room(), child, &AT)
            .unwrap()
            .branch
            .removed,
        1
    );
}

#[test]
fn damaged_child_state_or_audit_blocks_reads_retries_writes_and_retirement_in_the_exact_room() {
    for damage in [
        "UPDATE independent_lives SET source_count=0",
        "UPDATE independent_lives SET state=json_set(state,'$.info.turns',37)",
        "UPDATE independent_history SET revision=revision+8",
        "UPDATE independent_history SET state_hash='damaged'",
        "DELETE FROM independent_history",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = start(&dir.path().join("life.db"));
        record(
            &mut db,
            "source",
            DEFINITION,
            LearnedKind::Jargon,
            "Moonbell",
        );
        let spec = spec(&db, "Cedar");
        let preview = db.preview_branch(&operator(), &room(), &spec, &AT).unwrap();
        let life = db
            .create_branch(&operator(), &room(), &spec, &preview.receipt, &AT)
            .unwrap()
            .branch
            .life;
        db.connection.execute_batch(damage).unwrap();
        assert!(matches!(
            db.branch(&operator(), &room(), life, &AT),
            Err(StoreError::Format)
        ));
        assert!(matches!(
            db.branches(&operator(), &room(), &AT),
            Err(StoreError::Format)
        ));
        assert!(matches!(
            db.create_branch(&operator(), &room(), &spec, &preview.receipt, &AT),
            Err(StoreError::Format)
        ));
        assert!(matches!(
            db.branch_turn(
                &operator(),
                &room(),
                life,
                &query("q", "hello"),
                &AT,
                &mut OfflineObserver
            ),
            Err(StoreError::Format)
        ));
        let before = db.snapshot().unwrap();
        assert!(matches!(
            db.erase_evidence(preview.parent, &room(), "source", &AT),
            Err(StoreError::Format)
        ));
        assert_eq!(db.snapshot().unwrap(), before);
        // An unrelated platform or private room never visits the damaged group.
        db.receive_chat(
            ChatInput {
                scope: external(),
                ..input("remote", "hello")
            },
            &AT,
        )
        .unwrap();
        db.receive_owned_chat(
            &operator(),
            ChatInput {
                scope: direct(),
                ..input("private", "hello")
            },
            &AT,
        )
        .unwrap();
    }
}

#[test]
fn an_unreviewed_or_unbound_event_cannot_supply_a_branch_projection() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir.path().join("life.db"));
    record(&mut db, "planned", PROMISE, LearnedKind::Memory, "compass");
    let mut parent = db.snapshot().unwrap();
    let candidate = db
        .branch_candidates(&operator(), &room(), &AT)
        .unwrap()
        .remove(0);
    let account = operator().owner().unwrap();
    assert!(sources::allowed(&db.connection, &parent, &room(), &account, &candidate).unwrap());
    let observed = parent
        .subject
        .trace
        .iter_mut()
        .find(|row| row.event == "planned" && row.stage == Stage::Observed)
        .unwrap();
    observed.reviewed = false;
    assert!(!sources::allowed(&db.connection, &parent, &room(), &account, &candidate).unwrap());
    db.select_room_model(&room(), 1, None, "admin", &AT)
        .unwrap();
    observe(&mut db, "later", PROMISE);
    let s = db.snapshot().unwrap();
    assert!(!s.needs_plan("later"));
    assert!(
        s.trace()
            .iter()
            .all(|row| row.event != "later" || !row.reviewed)
    );
    assert_eq!(
        db.branch_candidates(&operator(), &room(), &AT).unwrap(),
        [candidate]
    );
}
