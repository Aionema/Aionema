use super::*;
use aionema_life::{Audience, Scope};
use aionema_memory::long_term::{
    Authority, Budget, CONTRACT, Channel, Direction, EvidenceRef, MemoryKind, Operation, Partition,
    Period, Provenance, Purpose, Status, Trigger,
    policy::{Hit, Signal},
};
use serde_json::json;

fn request() -> RecallRequest {
    let scope = Scope {
        platform: "console".into(),
        account: "lab".into(),
        audience: Audience::Group,
        conversation: "synthetic".into(),
        topic: None,
    };
    RecallRequest {
        authority: Authority {
            partition: Partition {
                life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap(),
                branch: "native".into(),
                scope,
            },
            purpose: Purpose::Planning,
            authorization: 1,
            recipient: "planner".into(),
            index_generation: 3,
            watermark: 7,
        },
        operation: Operation::Search,
        trigger: Trigger::Explicit,
        query: "silver arch".into(),
        requester: "alice".into(),
        target: None,
        current_event: Some("question".into()),
        known_at: 1000,
        valid: None,
        historical: false,
        allow_media: false,
        budget: Budget::deep(2000),
    }
}

fn key(id: &str) -> RecordRef {
    RecordRef {
        id: id.into(),
        version: 1,
    }
}

fn fixture(q: &RecallRequest) -> (Vec<MemoryRecord>, Channels, Policy) {
    let mut records = Vec::new();
    let mut channels = Channels::default();
    let mut policy = Policy::default();
    for (id, summary) in [
        ("a", "silver arch"),
        ("b", "silver path"),
        ("c", "amber gate"),
    ] {
        records.push(MemoryRecord {
            schema: CONTRACT,
            partition: q.authority.partition.clone(),
            key: key(id),
            kind: MemoryKind::Semantic,
            title: "internal".into(),
            body: format!("private source {id}"),
            participants: vec![],
            claimant: None,
            subject: None,
            evidence: vec![EvidenceRef::new(id, Direction::Incoming, 1)],
            parents: vec![],
            provenance: Provenance::SelfReport,
            confidence: 9000,
            importance: 5000,
            valid: None,
            known: Period {
                from: 0,
                until: None,
            },
            sequence: 1,
            status: Status::Current,
        });
        channels[Channel::Sparse as usize]
            .get_or_insert_with(Vec::new)
            .push(Hit {
                key: key(id),
                strength: Some(9000),
            });
        policy.signals.insert(key(id), Signal::approved(summary));
    }
    channels[Channel::Dense as usize] = Some(vec![
        Hit {
            key: key("a"),
            strength: Some(7500),
        },
        Hit {
            key: key("b"),
            strength: Some(0),
        },
    ]);
    (records, channels, policy)
}

fn config(weights: [u16; 5]) -> String {
    let [bm25, semantic, coverage, neighbors, channels] = weights;
    json!({"schema":SCHEMA,"name":"Synthetic","version":1,"weights":{
        "bm25":bm25,"semantic":semantic,"coverage":coverage,"neighbors":neighbors,"channels":channels
    }}).to_string()
}

fn installed(q: &RecallRequest, weights: [u16; 5]) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    prepare(&db).unwrap();
    let life = q.authority.partition.life_id;
    let config = config(weights);
    let change = Change::Apply {
        sha256: digest(&config),
        config,
    };
    Stored::read(&db, life)
        .unwrap()
        .change(&db, life, "initial", change)
        .unwrap();
    db
}

#[test]
fn basis_points_distinguish_missing_signals_from_zero() {
    let q = request();
    let (records, channels, p) = fixture(&q);
    let score = |w| scores(&installed(&q, w), &q, &records, &channels, &p);
    assert_eq!(
        score([0, 100, 0, 0, 0]),
        BTreeMap::from([(key("a"), 7500), (key("b"), 0)])
    );
    let coverage = score([0, 0, 1, 0, 0]);
    assert_eq!(
        (
            coverage[&key("a")],
            coverage[&key("b")],
            coverage[&key("c")]
        ),
        (10000, 5000, 0)
    );
    let corroboration = score([0, 0, 0, 1, 0]);
    assert_eq!(corroboration[&key("a")], 5000);
    assert_eq!(corroboration[&key("c")], 0);
    let support = score([0, 0, 0, 0, 1]);
    assert_eq!((support[&key("a")], support[&key("c")]), (10000, 5000));
    let bm25 = score([1, 0, 0, 0, 0]);
    assert!(bm25[&key("a")] > bm25[&key("b")]);
}

#[test]
fn hidden_versions_and_private_source_text_cannot_affect_candidate_statistics() {
    let q = request();
    let db = installed(&q, [30, 30, 20, 10, 10]);
    let (mut docs, mut channels, mut policy) = fixture(&q);
    policy.signals.insert(key("b"), Signal::hint("silver path"));
    let expected = scores(&db, &q, &docs, &channels, &policy);
    assert_eq!(expected.len(), 3);
    docs[1].body = "arch arch arch".into();
    for id in [
        "private",
        "revoked",
        "foreign",
        "missing-parent",
        "late",
        "protected",
    ] {
        let mut other = docs[0].clone();
        other.key = key(id);
        let mut signal = Signal::approved("silver arch silver arch silver arch");
        match id {
            "private" => signal = Signal::default(),
            "revoked" => other.status = Status::Revoked,
            "foreign" => other.partition.scope.audience = Audience::Direct,
            "missing-parent" => other.parents.push(key("missing")),
            "late" => other.sequence = 8,
            _ => signal.protected = true,
        }
        channels[Channel::Dense as usize].as_mut().unwrap().insert(
            0,
            Hit {
                key: key(id),
                strength: Some(10000),
            },
        );
        policy.signals.insert(key(id), signal);
        docs.push(other);
    }
    assert_eq!(scores(&db, &q, &docs, &channels, &policy), expected);
}

#[test]
fn disabling_replacing_and_corruption_retire_results() {
    let q = request();
    let life = q.authority.partition.life_id;
    let db = installed(&q, [1; 5]);
    let first = fingerprint(&db, life).unwrap();
    let (records, channels, policy) = fixture(&q);
    let model = Stored::read(&db, life).unwrap();
    let id = model.revision.clone();
    let sha256 = model.sha256.clone().unwrap();
    let off = model.change(&db, life, &id, Change::Disable).unwrap();
    assert!(scores(&db, &q, &records, &channels, &policy).is_empty());
    assert!(fingerprint(&db, life).is_none());
    Stored::read(&db, life)
        .unwrap()
        .change(&db, life, &off.revision, Change::Enable { sha256 })
        .unwrap();
    assert_ne!(fingerprint(&db, life).unwrap(), first);
    db.execute("UPDATE lm_reranker SET config=config || ' '", [])
        .unwrap();
    assert!(scores(&db, &q, &records, &channels, &policy).is_empty());
    assert!(Stored::read(&db, life).unwrap().view(life).invalid);
    clear(&db).unwrap();
    assert!(fingerprint(&db, life).is_none());
}

#[test]
fn strict_schema_rejects_bad_weights_ambiguous_documents_and_paths() {
    let valid = config([1; 5]);
    for bad in [
        config([0; 5]),
        config([101; 5]),
        valid.replace(SCHEMA, "v2"),
        valid.replace("Synthetic", "../model.pt"),
        valid.replace("\"bm25\":1", "\"bm25\":1,\"bm25\":2"),
        valid.replace("\"bm25\":1", "\"unexpected\":1"),
        valid.replace("\"bm25\":1", "\"bm25\":0.2"),
        valid.replace("Synthetic", "a\",\"path\":\"archive.pt"),
        format!("{}{}", valid, " ".repeat(8192)),
    ] {
        assert!(Model::parse(&bad).is_none());
    }
}
