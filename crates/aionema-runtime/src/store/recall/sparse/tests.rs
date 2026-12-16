use super::*;
use aionema_life::{Audience, Scope};
use aionema_memory::long_term::{CONTRACT, Direction, EvidenceRef, MemoryKind, Period, Provenance};

fn partition() -> Partition {
    Partition {
        life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap(),
        branch: "main".into(),
        scope: Scope {
            platform: "console".into(),
            account: "lab".into(),
            audience: Audience::Group,
            conversation: "observatory".into(),
            topic: None,
        },
    }
}

fn record(id: &str, body: &str) -> MemoryRecord {
    MemoryRecord {
        schema: CONTRACT,
        partition: partition(),
        key: RecordRef {
            id: id.into(),
            version: 1,
        },
        kind: MemoryKind::Semantic,
        title: String::new(),
        body: body.into(),
        participants: Vec::new(),
        claimant: None,
        subject: None,
        evidence: vec![EvidenceRef::new("hiddenmetadata", Direction::Incoming, 1)],
        parents: Vec::new(),
        provenance: Provenance::SelfReport,
        confidence: 7500,
        importance: 5000,
        valid: None,
        known: Period {
            from: 1,
            until: None,
        },
        sequence: 1,
        status: Status::Current,
    }
}

fn indexed(records: &[MemoryRecord]) -> Result<(Connection, BTreeSet<RecordRef>)> {
    let db = Connection::open_in_memory()?;
    prepare(&db)?;
    let mut keys = BTreeSet::new();
    for doc in records {
        upsert(&db, doc)?;
        keys.insert(doc.key.clone());
    }
    Ok((db, keys))
}

#[test]
fn only_approved_versions_influence_document_frequency_length_or_top_k() -> Result<()> {
    let (db, visible) = indexed(&[
        record("a", "tea tea"),
        record("b", "tea"),
        record("c", "milk"),
    ])?;
    let query = || search(&db, &partition(), "tea", &visible, 2);
    let initial = query()?;
    assert_eq!(initial.len(), 2);
    assert_eq!(initial[0].key.id, "a");
    // N = 3, df = 2, mean length = 4/3. Neither scope nor evidence is a term.
    assert!((initial[0].score - 1.6f64.ln() * 4.4 / 3.65).abs() < 1e-12);
    upsert(&db, &record("private", "tea tea tea tea tea tea"))?;
    let mut newer = record("a", "tea tea tea tea");
    newer.key.version = 2;
    upsert(&db, &newer)?;
    let mut other = record("b", "tea tea tea");
    other.partition.life_id =
        serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9221""#).unwrap();
    upsert(&db, &other)?;
    other.partition = partition();
    other.partition.branch = "fork".into();
    upsert(&db, &other)?;
    other.partition = partition();
    other.partition.scope.audience = Audience::Direct;
    upsert(&db, &other)?;
    assert_eq!(query()?, initial);
    assert_eq!(search(&db, &partition(), "tea", &visible, 1)?, initial[..1]);
    assert!(search(&db, &partition(), "tea", &BTreeSet::new(), 5)?.is_empty());
    assert!(search(&db, &partition(), "hiddenmetadata", &visible, 5)?.is_empty());
    Ok(())
}

#[test]
fn exact_revision_and_scope_survive_restart_and_withdrawal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("synthetic.db");
    let mut first = record("id\"/一", "earlier");
    first.status = Status::Superseded;
    let mut latest = record(&first.key.id, "current");
    latest.key.version = u64::MAX;
    let history = BTreeSet::from([first.key.clone()]);
    let visible = BTreeSet::from([latest.key.clone()]);
    {
        let db = Connection::open(&path)?;
        prepare(&db)?;
        upsert(&db, &first)?;
        upsert(&db, &latest)?;
        let writes = db.total_changes();
        upsert(&db, &latest)?;
        assert_eq!(db.total_changes(), writes);
    }
    let db = Connection::open(&path)?;
    prepare(&db)?;
    assert!(search(&db, &partition(), "earlier", &visible, 2)?.is_empty());
    assert_eq!(
        search(&db, &partition(), "earlier", &history, 2)?[0].key,
        first.key
    );
    remove(&db, &partition(), &first.key)?;
    assert!(search(&db, &partition(), "earlier", &history, 2)?.is_empty());
    assert_eq!(
        search(&db, &partition(), "current", &visible, 2)?[0].key,
        latest.key
    );
    latest.status = Status::Erased;
    latest.body.clear();
    upsert(&db, &latest)?;
    assert!(search(&db, &partition(), "current", &visible, 2)?.is_empty());
    Ok(())
}

#[test]
fn phrases_acronyms_whole_words_and_approved_fields() -> Result<()> {
    let mut notes = record("notes", "The U.S.A. team scanned 桂花乌龙 at gate C18");
    notes.participants.push("alix".into());
    notes.subject = Some("mercury".into());
    notes.claimant = Some("quinn".into());
    notes.title = "Red eye".into();
    let mut split = record("split", "eye catalog 茶乌龙桂花");
    split.title = "red".into();
    let (db, keys) = indexed(&[notes, split])?;
    db.pragma_update(None, "query_only", true)?;
    for query in [
        "USA",
        "U.S.A.",
        "“桂花乌龙”",
        "\"red eye\"",
        "ALIX",
        "mercury",
        "quinn",
        "c18",
        "eye -catalog",
    ] {
        let hits = search(&db, &partition(), query, &keys, 2)?;
        assert_eq!(hits.len(), 1, "{query}");
        assert_eq!(hits[0].key.id, "notes");
    }
    for query in [
        "cat",
        "*",
        "NEAR(zzz, 2)",
        "x:zz OR -*",
        "-catalog",
        "---",
        "\0",
    ] {
        assert!(
            search(&db, &partition(), query, &keys, 2)?.is_empty(),
            "{query}"
        );
    }
    Ok(())
}

#[test]
fn terms_are_lexical_and_cannot_reweight_neighbors_by_polarity() -> Result<()> {
    let (db, keys) = indexed(&[
        record("a", "not like tea"),
        record("b", "now like tea"),
        record("c", "不喜欢咖啡"),
        record("d", "很喜欢咖啡"),
    ])?;
    for text in ["like tea", "喜欢咖啡"] {
        let hits = search_text(&db, &partition(), text, &keys, 4)?;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].score, hits[1].score);
    }
    assert_eq!(
        search_text(&db, &partition(), "not", &keys, 4)?[0].key.id,
        "a"
    );
    assert_eq!(
        search_text(&db, &partition(), "tea -not", &keys, 4)?.len(),
        2
    );
    assert_eq!(search(&db, &partition(), "tea -not", &keys, 4)?.len(), 1);
    Ok(())
}

#[test]
fn corrections_and_recovery_follow_the_callers_transaction() -> Result<()> {
    let mut doc = record("id", "old");
    let (mut db, keys) = indexed(&[doc.clone()])?;
    doc.body = "new".into();
    upsert(&db, &doc)?;
    assert!(search(&db, &partition(), "old", &keys, 1)?.is_empty());
    {
        let tx = db.transaction()?;
        reset(&tx)?;
        assert!(search(&tx, &partition(), "new", &keys, 1)?.is_empty());
        tx.rollback()?;
    }
    assert_eq!(search(&db, &partition(), "new", &keys, 1)?.len(), 1);
    let tx = db.transaction()?;
    reset(&tx)?;
    upsert(&tx, &doc)?;
    tx.commit()?;
    assert_eq!(search(&db, &partition(), "new", &keys, 1)?.len(), 1);
    Ok(())
}

#[test]
fn same_scores_have_stable_keys_and_explicit_exclusions_run_before_truncation() -> Result<()> {
    let (db, keys) = indexed(&[
        record("z", "tea only"),
        record("a", "tea only"),
        record("b", "tea tea tea with milk"),
    ])?;
    let hits = search(&db, &partition(), "tea -\"with milk\"", &keys, 1)?;
    assert_eq!(hits[0].key.id, "a");
    assert_eq!(
        search(&db, &partition(), "tea -\"with milk\"", &keys, 2)?[1]
            .key
            .id,
        "z"
    );
    Ok(())
}

#[test]
fn a_pre_migration_stream_is_never_used_for_scoring() -> Result<()> {
    let source = record("a", "lantern");
    let (db, keys) = indexed(std::slice::from_ref(&source))?;
    db.execute(
        "UPDATE lm_fts_records SET fingerprint=substr(fingerprint,1,32)",
        [],
    )?;
    assert!(matches!(
        search_text(&db, &partition(), "lantern", &keys, 2),
        Err(StoreError::Format)
    ));
    upsert(&db, &source)?;
    assert_eq!(
        search_text(&db, &partition(), "lantern", &keys, 2)?.len(),
        1
    );
    Ok(())
}
