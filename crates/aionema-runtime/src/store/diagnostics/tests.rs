//! Synthetic, local ledger contracts. Never print diagnostic bodies.
use super::*;
use crate::{
    Choice, EVENT_VERSION, ModelCall, TokenQuote,
    meaning::Privacy,
    provider::group_review::{Input, ReviewModel, Verdict},
    store::fixture,
};
use aionema_life::{Audience, Grant};

fn room() -> Scope {
    Scope {
        platform: "console".into(),
        account: "lab".into(),
        conversation: "one".into(),
        audience: Audience::Group,
        topic: None,
    }
}
fn other() -> Scope {
    Scope {
        conversation: "two".into(),
        ..room()
    }
}
fn who() -> editor::EditorIdentity {
    editor::EditorIdentity {
        operator: "owner".into(),
        login: "synthetic".into(),
        expected_branch: None,
    }
}
fn start(dir: &tempfile::TempDir) -> Ledger {
    let grants = [room(), other()]
        .map(|scope| Grant {
            scope,
            can_send: true,
        })
        .to_vec();
    let mut db = Ledger::create(
        dir.path().join("life"),
        BirthProfile {
            name: "Synthetic".into(),
            source: "diagnostic-review".into(),
            grants,
        },
        &Timestamp(0),
        Gate::MentionsOnly,
    )
    .unwrap();
    db.transition(Lifecycle::Active, &Timestamp(1)).unwrap();
    fixture::bind(&mut db, &room(), &Timestamp(2));
    db
}
fn incoming(db: &mut Ledger, scope: Scope, id: &str, at: i64) {
    db.observe(
        Event {
            version: EVENT_VERSION,
            id: id.into(),
            scope,
            speaker: "guest".into(),
            text: "◆".into(),
            platform_time: None,
            kind: EventKind::Message {
                display: "Synthetic".into(),
                addressed: true,
                deadline: at + 10_000,
                reply_to: None,
                media: None,
                interaction: None,
            },
        },
        &Timestamp(at),
    )
    .unwrap();
}
fn approve(db: &mut Ledger, id: &str, at: i64) {
    incoming(db, room(), id, at);
    fixture::decide(db, id, &Timestamp(at), fixture::plan(Choice::Silence));
}
fn change(policy: &Policy, level: Level) -> Update {
    Update {
        life: policy.life,
        version: policy.version,
        level,
        max_mib: 1,
        days: 1,
    }
}
fn update(db: &mut Ledger, level: Level, at: i64) -> Policy {
    let policy = db.log_settings(&Timestamp(at)).unwrap();
    db.update_log_settings(&who(), change(&policy, level), &Timestamp(at))
        .unwrap()
}
fn call(role: &str, ok: bool) -> Call {
    Call {
        role: role.into(),
        provider: "synthetic".into(),
        model: "test".into(),
        status: Some(if ok { 200 } else { 500 }),
        duration_ms: 3,
        ok,
        reason: (!ok).then(|| "http_error".into()),
        request: Some(r#"{"body":"synthetic-private-diagnostic"}"#.into()),
        response: Some("fixture-response".into()),
    }
}
fn append(db: &mut Ledger, policy: &Policy, ids: &[&str], calls: Vec<Call>, at: i64) -> Result<()> {
    db.append_log(
        policy,
        &room(),
        &ids.iter().map(|id| id.to_string()).collect::<Vec<_>>(),
        calls,
        &Timestamp(at),
    )
}
fn bodies(db: &Ledger) -> i64 {
    db.connection
        .query_row(
            "SELECT count(*) FROM diagnostic_calls WHERE body IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn local_settings_authorization_and_levels_do_not_change_the_life_or_its_archive() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    approve(&mut db, "allowed", 3);
    let at = Timestamp(4);
    let before = db.snapshot().unwrap();
    let journal = db.journal().unwrap();
    let archive = db.export_life_archive().unwrap();
    let first = db.log_settings(&at).unwrap();
    assert_eq!(
        (first.level, first.version, first.max_mib, first.days),
        (Level::Info, 0, 64, 7)
    );
    assert_eq!(
        serde_json::to_value(&first)
            .unwrap()
            .as_object()
            .unwrap()
            .len(),
        5
    );
    for (mib, days) in [(0, 1), (1025, 1), (10, 0), (1, 366)] {
        let mut bad = change(&first, Level::Developer);
        bad.max_mib = mib;
        bad.days = days;
        assert!(db.update_log_settings(&who(), bad, &at).is_err());
    }
    let mut denied = who();
    denied.expected_branch = Some("test".into());
    assert!(
        db.update_log_settings(&denied, change(&first, Level::Developer), &at)
            .is_err()
    );
    append(
        &mut db,
        &first,
        &["allowed"],
        vec![call("planner", true)],
        4,
    )
    .unwrap();
    assert_eq!(bodies(&db), 0);
    let dev = update(&mut db, Level::Developer, 5);
    assert!(
        db.update_log_settings(&who(), change(&first, Level::Off), &Timestamp(5))
            .is_err()
    );
    append(
        &mut db,
        &dev,
        &["allowed"],
        vec![call("planner", true), call("replyer", false)],
        5,
    )
    .unwrap();
    let info = db.log_overview(&Timestamp(5)).unwrap();
    let rows = info["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows[0]["role"] == "planner" && rows[1]["role"] == "replyer");
    assert!(rows[0]["group"] == rows[1]["group"] && rows[2]["group"] != rows[1]["group"]);
    assert!(!info.to_string().contains("synthetic-private-diagnostic"));
    assert_eq!(bodies(&db), 2);
    let id = rows[0]["id"].as_i64().unwrap();
    let detail = db.log_body(dev.life, id, &Timestamp(5)).unwrap();
    assert!(
        detail["request"]
            .as_str()
            .unwrap()
            .contains("synthetic-private-diagnostic")
    );
    assert_eq!(db.snapshot().unwrap(), before);
    assert_eq!(db.journal().unwrap(), journal);
    assert_eq!(db.export_life_archive().unwrap(), archive);
    let copy = dir.path().join("copy");
    Ledger::restore_life_archive(&copy, &archive).unwrap();
    let mut copy = Ledger::open(&copy).unwrap();
    assert_eq!(copy.log_settings(&Timestamp(5)).unwrap().level, Level::Info);
    assert_eq!(used(&copy.connection).unwrap(), 0);
    drop(db);
    let mut db = Ledger::open(dir.path().join("life")).unwrap();
    assert_eq!(db.log_settings(&Timestamp(5)).unwrap(), dev);
    update(&mut db, Level::Error, 6);
    assert_eq!(bodies(&db), 0);
    assert!(db.log_body(dev.life, id, &Timestamp(6)).is_err());
    assert!(matches!(
        append(&mut db, &dev, &["allowed"], vec![call("planner", true)], 6),
        Err(StoreError::Stale)
    ));
    assert_eq!(
        db.log_overview(&Timestamp(6)).unwrap()["entries"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let off = update(&mut db, Level::Off, 7);
    append(&mut db, &off, &["allowed"], vec![call("planner", false)], 7).unwrap();
    assert_eq!(used(&db.connection).unwrap(), 0);
}

#[test]
fn actual_serialized_bytes_age_and_count_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let dev = update(&mut db, Level::Developer, 3);
    approve(&mut db, "current", 4);
    let mut large = call("planner", true);
    large.response = Some("雪".repeat(220_000));
    append(&mut db, &dev, &["current"], vec![large.clone(), large], 4).unwrap();
    let info = db.log_overview(&Timestamp(4)).unwrap();
    let n = info["used_bytes"].as_i64().unwrap();
    assert!(n > 660_000 && n <= MIB);
    let total: i64 = db
        .connection
        .query_row(
            "SELECT SUM(length(CAST(meta||permit||body AS BLOB))) FROM diagnostic_calls",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, total);
    assert_eq!(info["entries"].as_array().unwrap().len(), 1);
    append(
        &mut db,
        &dev,
        &["current"],
        vec![call("planner", true); 125],
        5,
    )
    .unwrap();
    assert_eq!(
        db.log_overview(&Timestamp(5)).unwrap()["entries"]
            .as_array()
            .unwrap()
            .len(),
        100
    );
    assert_eq!(bodies(&db), 126);
    db.log_settings(&Timestamp(4 + DAY)).unwrap();
    assert_eq!(bodies(&db), 125);
    let info = db.log_overview(&Timestamp(5 + DAY)).unwrap();
    assert_eq!(info["used_bytes"], 0);
    assert!(info["entries"].as_array().unwrap().is_empty());
}

#[test]
fn no_raw_unapproved_foreign_held_or_retired_message_can_be_inspected() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let dev = update(&mut db, Level::Developer, 3);
    incoming(&mut db, room(), "raw", 4);
    incoming(&mut db, other(), "elsewhere", 4);
    fixture::decide(
        &mut db,
        "elsewhere",
        &Timestamp(4),
        fixture::plan(Choice::Silence),
    );
    for id in ["raw", "elsewhere", "missing"] {
        append(&mut db, &dev, &[id], vec![call("planner", false)], 4).unwrap();
    }
    assert_eq!(bodies(&db), 0);
    approve(&mut db, "accepted", 5);
    append(&mut db, &dev, &["accepted"], vec![call("planner", true)], 5).unwrap();
    assert_eq!(bodies(&db), 1);
    let who = who();
    db.update_persona(
        &who,
        dev.life,
        0,
        persona::Profile {
            description: "changed".into(),
            ..Default::default()
        },
        &Timestamp(6),
    )
    .unwrap();
    assert_eq!(bodies(&db), 0);
    assert!(append(&mut db, &dev, &["accepted"], vec![call("planner", true)], 6).is_err());
    let dev = db.log_settings(&Timestamp(6)).unwrap();
    incoming(&mut db, room(), "secret", 7);
    fixture::hold(&mut db, "secret", &Timestamp(7), Privacy::Hold);
    assert!(append(&mut db, &dev, &["secret"], vec![call("planner", false)], 7).is_err());
    let dev = db.log_settings(&Timestamp(7)).unwrap();
    append(&mut db, &dev, &["secret"], vec![call("planner", false)], 7).unwrap();
    assert_eq!(bodies(&db), 0);
    approve(&mut db, "erased", 8);
    append(&mut db, &dev, &["erased"], vec![call("planner", true)], 8).unwrap();
    assert_eq!(bodies(&db), 1);
    db.erase_evidence(dev.life, &room(), "erased", &Timestamp(9))
        .unwrap();
    assert_eq!(bodies(&db), 0);
}

struct Review(bool);
impl ReviewModel for Review {
    fn review_quote(&self, _: &Input) -> std::result::Result<TokenQuote, String> {
        unreachable!()
    }
    fn review(&mut self, _: &Input) -> std::result::Result<(Option<Verdict>, ModelCall), String> {
        let mut meter = fixture::call(&fixture::pin());
        meter.template = "conversation-review-v1".into();
        Ok((
            self.0.then(|| Verdict {
                focus: vec![2],
                holds: vec![],
            }),
            meter,
        ))
    }
}
#[test]
fn only_the_complete_accepted_group_batch_can_be_inspected() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let dev = update(&mut db, Level::Developer, 3);
    for (a, b, valid) in [("bad-a", "bad-b", false), ("good-a", "good-b", true)] {
        incoming(&mut db, room(), a, 4);
        incoming(&mut db, room(), b, 4);
        db.review_group(
            &room(),
            &[a.into(), b.into()],
            1,
            false,
            &Timestamp(4),
            &mut Review(valid),
        )
        .unwrap();
        append(&mut db, &dev, &[a, b], vec![call("group_review", true)], 4).unwrap();
        assert_eq!(bodies(&db), i64::from(valid));
    }
    append(
        &mut db,
        &dev,
        &["good-b", "good-a"],
        vec![call("group_review", true)],
        4,
    )
    .unwrap();
    append(
        &mut db,
        &dev,
        &["good-a"],
        vec![call("group_review", true)],
        4,
    )
    .unwrap();
    assert_eq!(bodies(&db), 1);
    let info = db.log_overview(&Timestamp(4)).unwrap();
    assert_eq!(
        info["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["has_bodies"] == true)
            .count(),
        1
    );
}

struct Search;
impl Model for Search {
    fn decide(&mut self, _: &crate::Context) -> std::result::Result<Choice, String> {
        unreachable!()
    }
    fn plan(&mut self, input: &crate::Context) -> std::result::Result<crate::DecisionPlan, String> {
        let mut plan = fixture::plan(Choice::Silence);
        if input.chat.as_ref().unwrap().tool_result.is_none() {
            plan.tool = tools::memory::decode(
                json!({"operation":"memory.search","arguments":{"query":"synthetic-maps","limit":1}}),
            );
        }
        Ok(plan)
    }
}

#[test]
fn losing_a_native_read_or_rotating_a_visual_grant_invalidates_the_whole_chain() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let dev = update(&mut db, Level::Developer, 3);
    incoming(&mut db, room(), "search", 4);
    db.decide_with_binding("search", Some(1), &Timestamp(4), &mut Search)
        .unwrap();
    let count: i64 = db
        .connection
        .query_row(
            "SELECT count(*) FROM lm_reads WHERE event='search' AND mode='tool'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    let chain = || {
        vec![
            call("planner", true),
            call("tool", true),
            call("planner", true),
        ]
    };
    append(&mut db, &dev, &["search"], chain(), 4).unwrap();
    assert_eq!(bodies(&db), 3);
    let overview = db.log_overview(&Timestamp(4)).unwrap();
    let id = overview["entries"][0]["id"].as_i64().unwrap();
    assert!(db.log_body(dev.life, id, &Timestamp(4)).is_ok());
    db.connection
        .execute(
            "DELETE FROM lm_reads WHERE event='search' AND mode='tool'",
            [],
        )
        .unwrap();
    assert_eq!(bodies(&db), 0);
    assert!(db.log_body(dev.life, id, &Timestamp(4)).is_err());
    append(&mut db, &dev, &["search"], chain(), 4).unwrap();
    assert_eq!(bodies(&db), 0);

    db.reset_visual(Some("synthetic"), &Timestamp(5)).unwrap();
    approve(&mut db, "next", 6);
    assert!(matches!(
        append(&mut db, &dev, &["next"], vec![call("planner", true)], 6),
        Err(StoreError::Stale)
    ));
    assert_eq!(bodies(&db), 0);
    // The host opens a new capture for each turn. Rotating visual access
    // invalidated every capture opened before the new grant.
    let dev = db.log_settings(&Timestamp(6)).unwrap();
    let mut wrong = call("planner", true);
    wrong.model = "not-current".into();
    append(&mut db, &dev, &["next"], vec![wrong], 6).unwrap();
    assert_eq!(bodies(&db), 0);
    append(&mut db, &dev, &["next"], vec![call("planner", true)], 6).unwrap();
    assert_eq!(bodies(&db), 1);
    db.reset_visual(None, &Timestamp(7)).unwrap();
    assert_eq!(bodies(&db), 0);
    assert!(append(&mut db, &dev, &["next"], chain(), 7).is_err());
}

#[test]
fn export_filters_the_full_retained_history_or_exact_selection_in_capture_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let policy = update(&mut db, Level::Info, 3);
    append(&mut db, &policy, &[], vec![call("replyer", false)], 4).unwrap();
    append(&mut db, &policy, &[], vec![call("planner", true); 105], 5).unwrap();
    let page = db.log_overview(&Timestamp(5)).unwrap();
    assert_eq!(page["entries"].as_array().unwrap().len(), 100);
    let mut download = |extra: Value, at| {
        let mut query = json!({"life": policy.life, "version":policy.version});
        query
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let query: LogExport = serde_json::from_value(query).unwrap();
        let mut buf = vec![];
        let count = db
            .write_log_export(&query, &who(), &mut buf, &Timestamp(at))
            .unwrap();
        let lines: Vec<Value> = std::str::from_utf8(&buf)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(count as usize, lines.len());
        lines
    };
    let full = download(json!({}), 5);
    assert_eq!(full.len(), 106);
    assert!(
        full.windows(2)
            .all(|pair| pair[0]["id"].as_i64() < pair[1]["id"].as_i64())
    );
    assert!(full.iter().all(|r| r.get("request").is_none()
        && r.get("response").is_none()
        && r.get("permit").is_none()));
    let errors = download(json!({"kind":"error","role":"replyer"}), 5);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["reason"], "http_error");
    assert_eq!(
        download(json!({"kind":"info","role":"planner"}), 5).len(),
        105
    );
    assert_eq!(download(json!({"ids":[106,1,1]}), 5).len(), 2);
    assert!(download(json!({"ids":[]}), 5).is_empty());
    assert!(download(json!({"kind":"developer"}), 5).is_empty());
    assert_eq!(download(json!({}), DAY + 4).len(), 105);
    assert!(download(json!({}), DAY + 5).is_empty());
}

#[test]
fn export_rejects_staged_bodies_when_a_read_expires_before_download() {
    // Drop a native read on a different connection after staging, before publication.
    struct ExpireOnFlush(Connection);
    impl std::io::Write for ExpireOnFlush {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            let removed = self
                .0
                .execute(
                    "DELETE FROM lm_reads WHERE event='search' AND mode='tool'",
                    [],
                )
                .unwrap();
            assert_eq!(removed, 1);
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let mut db = start(&dir);
    let dev = update(&mut db, Level::Developer, 3);
    incoming(&mut db, room(), "search", 4);
    db.decide_with_binding("search", Some(1), &Timestamp(4), &mut Search)
        .unwrap();
    append(
        &mut db,
        &dev,
        &["search"],
        vec![call("planner", true), call("tool", true)],
        4,
    )
    .unwrap();
    assert_eq!(bodies(&db), 2);
    let query: LogExport = serde_json::from_value(json!({
        "life":dev.life, "version":dev.version, "include_bodies":true
    }))
    .unwrap();
    let mut out = ExpireOnFlush(Connection::open(dir.path().join("life")).unwrap());
    assert!(matches!(
        db.write_log_export(&query, &who(), &mut out, &Timestamp(4)),
        Err(StoreError::Stale)
    ));
    assert_eq!(bodies(&db), 0);
}
