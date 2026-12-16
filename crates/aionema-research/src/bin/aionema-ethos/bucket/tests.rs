use super::*;
use ranker_source::{Event, Label};

fn source() -> Group {
    let events = [
        "green seats in the hall",
        "water the garden plants",
        "private context",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, text)| Event {
        id: format!("e{i}"),
        revision: 1,
        at: i as i64 + 1,
        speaker: "guest".into(),
        text: text.into(),
        source_ref: format!("room/e{i}"),
        entities: vec![],
        episode: None,
        fact: None,
        goal: None,
        candidate: i != 2,
    })
    .collect();
    Group {
        schema: 1,
        group_id: "g".into(),
        family_id: "family".into(),
        source_id: "fixture".into(),
        split: "train".into(),
        language: "en".into(),
        purpose: "explicit".into(),
        scope: "room".into(),
        permission: "local_training".into(),
        pair_id: None,
        watermark: 4,
        clock: "ordinal".into(),
        budget: 768,
        max_items: 4,
        query: "What about the garden plants?".into(),
        query_ref: "room/query".into(),
        query_entities: vec![],
        events,
        relations: vec![],
        supervision: Supervision::default(),
    }
}

fn vectors() -> impl FnMut(&str) -> Result<Vec<f32>> {
    // One query, then two candidate rows. The context-only row has no vector.
    let mut indices = [1, 0, 1].into_iter();
    move |text| {
        assert_ne!(text, "private context");
        let mut v = vec![0.; 384];
        v[indices.next().expect("unexpected embedding request")] = 1.;
        Ok(v)
    }
}

#[test]
fn labels_and_answer_keys_never_enter_retrieval_or_features() {
    let mut g = source();
    let (a, audit) = project::group(&g, None, vectors()).unwrap();
    assert_eq!(a.candidate_ids, ["e1", "e0"]);
    assert_eq!(a.input.valid.len(), 8);
    assert_eq!(a.input.f[0][1], 1.);
    assert_eq!(a.input.f[0][2], 1.);
    assert!(!a.input.known[0][5]);
    assert!(!a.input.known[0][19]);
    assert_eq!(a.input.pattern, 0);
    assert_eq!(a.input.rel[0][1][28], 0.);
    assert_eq!(a.input.past[0][8], 0.);
    assert!(a.supervision.labels.is_empty());
    assert_eq!(audit["candidates"][0]["revision"], 1);
    let original = serde_json::to_value(&a.input).unwrap();
    g.supervision.outcome = "answerable".into();
    g.supervision.slots = vec![vec!["e0".into()]];
    g.supervision.acceptable = g.supervision.slots.clone();
    g.supervision.labels.insert(
        "e0".into(),
        Label {
            r: Some(1.),
            weights: [1., 0., 0., 0.],
            origins: [Some("synthetic".into()), None, None, None],
            ..Default::default()
        },
    );
    let (b, _) = project::group(&g, None, vectors()).unwrap();
    assert_eq!(original, serde_json::to_value(&b.input).unwrap());
    assert_eq!(b.supervision.labels["e0"].p, None);
    assert_eq!(b.supervision.outcome, "answerable");
    g.budget = 1;
    let (c, _) = project::group(&g, None, vectors()).unwrap();
    assert_eq!(c.supervision.outcome, "miss");
    assert!(c.supervision.slots.is_empty() && c.supervision.acceptable.is_empty());
}

#[test]
fn sealed_future_and_stale_sources_are_rejected_before_encoding() {
    for change in 0..3 {
        let mut g = source();
        match change {
            0 => g.split = "sealed".into(),
            1 => g.watermark = 2,
            _ => g.events[0].revision = 0,
        }
        assert!(
            project::group(&g, None, |_| panic!("rejected source entered the encoder")).is_err()
        );
    }
}

#[test]
fn shard_counts_and_hashes_cover_the_exact_bytes_including_line_endings() {
    let dir = tempfile::tempdir().unwrap();
    let name = "bucket-8-train.jsonl";
    let mut file = Sink::new(dir.path(), name.into()).unwrap();
    let g = source();
    let (a, _) = project::group(&g, None, vectors()).unwrap();
    file.append(&a).unwrap();
    let saved = file.finish().unwrap();
    let bytes = fs::read(dir.path().join(name)).unwrap();
    assert_eq!(saved["sha256"], sha(&bytes));
    assert_eq!(saved["bytes"], bytes.len());
    assert_eq!(saved["rows"], 1);
    assert_eq!(bytes.last(), Some(&b'\n'));
    let data: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data["candidate_ids"].as_array().unwrap().len(), 2);
    assert_eq!(data["input"]["valid"].as_array().unwrap().len(), 8);
    assert!(data.get("query").is_none());
}

#[test]
fn shared_words_alone_never_set_query_entity_bits() {
    let mut g = source();
    g.events[1].entities = vec!["plants".into()];
    let (a, pa) = project::group(&g, None, vectors()).unwrap();
    assert!(a.input.entities.iter().flatten().all(|bit| !bit));
    g.query_entities = vec!["plants".into()];
    let (b, pb) = project::group(&g, None, vectors()).unwrap();
    assert_ne!(pa["prefix_sha256"], pb["prefix_sha256"]);
    let selected = b.candidate_ids.iter().position(|v| v == "e1").unwrap();
    assert!(b.input.entities[selected][0]);
    assert_eq!(b.input.entities.iter().flatten().filter(|v| **v).count(), 1);
    g.query_entities.push("absent".into());
    assert!(project::group(&g, None, vectors()).is_err());
}
