//! Exercise publication at the actual planner boundary, using only the
//! synthetic Life and local assets from the parent test.
use super::*;
use crate::{
    Choice, Context, DecisionPlan,
    store::{fixture, personality::PersonalityBasis, tools},
};
use aionema_life::ethos::e5::Bundle;
use recall::rank_policy::{Saved, Setting};

struct Planner<'a> {
    basis: PersonalityBasis,
    calls: usize,
    fail_at: usize,
    path: &'a Path,
    previous: &'a [u8],
}

fn head(db: &Ledger) -> Vec<u8> {
    db.connection
        .query_row("SELECT payload FROM personality_cache", [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn affects(db: &Ledger) -> i64 {
    db.connection
        .query_row("SELECT count(*) FROM lm_rank_affect", [], |row| row.get(0))
        .unwrap()
}

impl Model for Planner<'_> {
    fn personality_basis(&self) -> Option<&PersonalityBasis> {
        Some(&self.basis)
    }
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        unreachable!()
    }
    fn plan(&mut self, c: &Context) -> std::result::Result<DecisionPlan, String> {
        self.calls += 1;
        assert_eq!(
            head(&Ledger::open_read_only(self.path).unwrap()),
            self.previous
        );
        if self.calls == self.fail_at {
            return Err("synthetic failure".into());
        }
        let mut plan = fixture::plan(Choice::Silence);
        if self.calls == 1 {
            plan.tool = tools::shared::decode(serde_json::json!({"purpose":"explain"}));
            assert!(plan.tool.is_some());
        } else {
            assert_eq!(self.calls, 2);
            assert!(c.chat.as_ref().unwrap().tool_result.is_some());
        }
        Ok(plan)
    }
}

pub(super) fn verify(
    mut db: Ledger,
    bundle: &Bundle,
    dir: &tempfile::TempDir,
    settings: PersonalitySettings,
) {
    let path = dir.path().join("life");
    let policy = Saved {
        version: 1,
        mode: Setting::Apply,
        personality_version: settings.version,
        model_version: db.snapshot().unwrap().global_model_binding().version,
        binding: settings.binding_sha256.clone(),
        package: Some("b".repeat(64)),
    };
    db.write_rank_policy(settings.life, 0, &policy).unwrap();
    let at = Timestamp(10);
    let prepare = |db: &mut Ledger, id: &str| {
        let mut event = db.snapshot().unwrap().event("first").unwrap().clone();
        event.id = id.into();
        event.text = format!("synthetic {id}");
        let before = head(db);
        let count = affects(db);
        db.observe(event, &at).unwrap();
        let (basis, _) = db
            .personality_readout(bundle, &room(), id, db.head_revision().unwrap())
            .unwrap();
        assert_eq!(head(db), before);
        assert_eq!(affects(db), count);
        assert!(db.pending_personality.is_some());
        basis
    };
    let original = head(&db);
    prepare(&mut db, "skipped");
    db.skip_chat_decision(&room(), "skipped", &at).unwrap();
    assert!(db.pending_personality.is_none());
    prepare(&mut db, "abandoned");
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(head(&db), original);
    assert_eq!(affects(&db), 0);
    assert!(db.pending_personality.is_none());
    db.skip_chat_decision(&room(), "abandoned", &at).unwrap();

    for (id, fail_at) in [
        ("failed", 1),
        ("stopped", 2),
        ("approved", 0),
        ("approved-again", 0),
    ] {
        let before = head(&db);
        let count = affects(&db);
        let mut planner = Planner {
            basis: prepare(&mut db, id),
            calls: 0,
            fail_at,
            path: &path,
            previous: &before,
        };
        let result = db.decide_with_binding(id, Some(policy.model_version), &at, &mut planner);
        assert_eq!(planner.calls, if fail_at == 1 { 1 } else { 2 });
        assert!(db.pending_personality.is_none());
        if fail_at == 0 {
            result.unwrap();
            assert_ne!(head(&db), before);
            assert_eq!(affects(&db), count + 1);
        } else {
            assert_eq!(head(&db), original);
            assert_eq!(affects(&db), 0);
            assert_eq!(
                db.snapshot()
                    .unwrap()
                    .personality(&room())
                    .unwrap()
                    .observations,
                1
            );
        }
    }
    assert_eq!(page_count(&db), 2);
    let checked = head(&db);
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert_eq!(head(&db), checked);
    assert_eq!(
        db.snapshot()
            .unwrap()
            .personality(&room())
            .unwrap()
            .observations,
        3
    );
    db.connection
        .execute("DELETE FROM personality_cache", [])
        .unwrap();
    assert!(
        db.warm_personality(bundle, &room(), settings.version)
            .unwrap()
    );
    assert_eq!(head(&db), checked);

    // Replacing a claim with a different turn can never publish the old one.
    let old = prepare(&mut db, "superseded");
    let next = prepare(&mut db, "newest");
    let mut stale = fixture::Planner(fixture::plan(Choice::Silence), Some(old));
    assert!(
        db.decide_with_binding("superseded", Some(policy.model_version), &at, &mut stale)
            .is_err()
    );
    assert_eq!(head(&db), checked);
    assert!(db.pending_personality.is_none());
    db.skip_chat_decision(&room(), "superseded", &at).unwrap();
    db.skip_chat_decision(&room(), &next.event, &at).unwrap();
    assert_eq!(head(&db), checked);
    // The metered scheduler has its own reservation and settlement transactions.
    db.configure_attention(
        attention::Policy::MentionsOnly,
        attention::Limits {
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
            batch_ms: 0,
            window_ms: 60,
        },
        &at,
    )
    .unwrap();
    let basis = prepare(&mut db, "scheduled");
    let mut model = fixture::Planner(fixture::plan(Choice::Silence), Some(basis));
    db.decide_with_binding("scheduled", Some(policy.model_version), &at, &mut model)
        .unwrap();
    assert_ne!(head(&db), checked);
    assert_eq!(affects(&db), 1);
    assert_eq!(
        db.snapshot()
            .unwrap()
            .personality(&room())
            .unwrap()
            .observations,
        4
    );

    // Removing consent between readout and planning revokes the one-turn
    // candidate, every vector page and every past-affect row in one transaction.
    let retired = prepare(&mut db, "retired");
    let owner = editor::EditorIdentity {
        operator: "owner".into(),
        login: "synthetic-session".into(),
        expected_branch: None,
    };
    let consent = |version| personality::PersonalityConsent {
        life: settings.life,
        version,
        model_version: policy.model_version,
        login_expires_at: 100,
        continuation: None,
    };
    let stopped = db
        .set_personality(&owner, &room(), consent(settings.version), None, &at)
        .unwrap();
    assert!(!stopped.enabled);
    assert!(db.pending_personality.is_none());
    assert_eq!(page_count(&db), 0);
    assert_eq!(affects(&db), 0);
    assert_eq!(
        db.identity_signals(bundle, &room()).unwrap().mask,
        [false; 6]
    );
    assert!(db.personality_view(&owner, &room(), bundle, &at).is_err());
    let fresh = db
        .set_personality(
            &owner,
            &room(),
            consent(stopped.version),
            Some(&bundle.descriptor.binding_sha256),
            &at,
        )
        .unwrap();
    assert!(db.warm_personality(bundle, &room(), fresh.version).unwrap());
    assert_eq!(
        db.personality_view(&owner, &room(), bundle, &at)
            .unwrap()
            .readout
            .unwrap()
            .observations,
        0
    );
    assert_eq!(page_count(&db), 0);
    assert_eq!(
        db.identity_signals(bundle, &room()).unwrap().mask,
        [true, true, true, false, true, true]
    );
    let clean = head(&db);
    db.decide_with_binding(
        "retired",
        Some(policy.model_version),
        &at,
        &mut fixture::Planner(fixture::plan(Choice::Silence), Some(retired)),
    )
    .unwrap();
    assert_eq!(head(&db), clean);
}
