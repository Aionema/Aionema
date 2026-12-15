use super::*;

fn space() -> Space {
    Space {
        partition: "synthetic/branch-1/room-1/chat".into(),
        model: "synthetic".into(),
        model_generation: "revision-1".into(),
        dimensions: 2,
        preprocessing: "tokens-v1".into(),
        authorization_generation: 1,
    }
}

fn stamp(watermark: u64) -> Stamp {
    Stamp {
        generation: 1,
        watermark,
        generated_at: 20 + watermark as i64,
    }
}

fn row(id: &str, version: u64, x: f32, y: f32) -> Row {
    Row {
        id: id.into(),
        version,
        values: vec![x, y],
    }
}

fn all(_: &str, _: u64) -> bool {
    true
}

fn segment() -> Vec<Row> {
    let mut rows = vec![row("a", 1, 1.0, 0.003), row("b", 1, 1.0, 0.001)];
    rows.extend((0..EXACT_LIMIT).map(|i| row(&format!("f{i}"), 1, -1.0, i as f32)));
    rows
}

#[test]
fn exact_scores_versions_and_stable_ties() {
    let name = "line\n\0人物/α";
    let rows = vec![
        row("z", 1, 0.0, f32::MAX),
        row("a", 1, 0.0, f32::from_bits(1)),
        row(name, 7, 3.0, 4.0),
    ];
    let index = Index::rebuild(space(), stamp(1), rows, false).unwrap();
    let data = index.encode().unwrap();
    let index = Index::decode(&space(), stamp(1), &data).unwrap();
    assert_eq!(index.encode().unwrap(), data);
    let query = [2.0, 0.0];
    let hits = index.search(&space(), &query, usize::MAX, all).unwrap();
    assert_eq!(
        hits[0],
        Hit {
            id: name.into(),
            version: 7,
            score: 0.6
        }
    );
    assert_eq!((&hits[1].id[..], &hits[2].id[..]), ("a", "z"));
    assert_eq!(
        index.search(&space(), &query, 1, |_, v| v == 1).unwrap(),
        hits[1..2]
    );
    assert!(
        index
            .search(&space(), &query, 1, |_, _| false)
            .unwrap()
            .is_empty()
    );
    assert!(index.search(&space(), &query, 0, all).unwrap().is_empty());
}

#[test]
fn invalid_batches_and_stale_jobs_cannot_publish_partial_updates() {
    let r = row("r", 1, 1.0, 1.0);
    let mut index = Index::new(space(), stamp(1)).unwrap();
    index.upsert(&space(), stamp(2), vec![r.clone()]).unwrap();
    let bytes = index.encode().unwrap();
    index.upsert(&space(), stamp(2), vec![r.clone()]).unwrap();
    for invalid in [
        vec![0.0, 0.0],
        vec![1.0],
        vec![1.0, f32::NAN],
        vec![f32::INFINITY, 0.0],
    ] {
        assert_eq!(
            index.search(&space(), &invalid, 1, all),
            Err(VectorError::Vector)
        );
        let bad = Row {
            id: "s".into(),
            version: 1,
            values: invalid,
        };
        assert_eq!(
            index.upsert(&space(), stamp(3), vec![row("r", 2, 0.0, 1.0), bad]),
            Err(VectorError::Vector)
        );
    }
    assert_eq!(
        index.upsert(&space(), stamp(1), vec![]),
        Err(VectorError::Conflict)
    );
    assert_eq!(
        index.upsert(&space(), stamp(2), vec![row("r", 1, 0.0, 1.0)]),
        Err(VectorError::Conflict)
    );
    assert_eq!(
        index.upsert(&space(), stamp(3), vec![r.clone(), r]),
        Err(VectorError::Conflict)
    );
    assert_eq!(index.encode().unwrap(), bytes);
}

#[test]
fn graph_round_trip_reranks_exactly_and_filtered_queries_skip_all_graphs() {
    let mut index = Index::rebuild(space(), stamp(1), segment(), true).unwrap();
    index
        .upsert(&space(), stamp(2), vec![row("delta", 1, -1.0, 0.0)])
        .unwrap();
    let full = index.encode().unwrap();
    let query = [1.0, 0.0];
    let hits = index.search(&space(), &query, 2, all).unwrap();
    // a and b have identical i8 codes. Only their f32 values distinguish them.
    assert_eq!(hits[0].id, "b");
    assert!(hits[0].score > hits[1].score && hits[0].score < 1.0);
    let originals: HashMap<_, _> = index
        .take_cold_rows()
        .into_iter()
        .map(|r| (r.id, r.values))
        .collect();
    let detached = index.encode().unwrap();
    assert!(detached.len() < full.len());
    let mut index = Index::decode(&space(), stamp(2), &detached).unwrap();
    assert_eq!(index.state.segments.len(), 2);
    assert!(index.state.segments[0].graph.as_ref().unwrap().height() > 1);
    assert_eq!(
        index.search(&space(), &query, 2, all),
        Err(VectorError::MissingOriginal)
    );
    assert_eq!(
        index.search_with(&space(), &query, 2, all, |_, _| Some(vec![1.0, 5.0])),
        Err(VectorError::Corrupt)
    );
    let mut reads = 0;
    let result = index
        .search_with(&space(), &query, 2, all, |id, _| {
            reads += 1;
            originals.get(id).cloned()
        })
        .unwrap();
    assert_eq!(result, hits);
    assert_eq!(reads, EXACT_LIMIT);

    // Denying just the hot delta still forces exact scoring of every cold row.
    reads = 0;
    index
        .search_with(
            &space(),
            &query,
            1,
            |id, _| id != "delta",
            |id, _| {
                reads += 1;
                originals.get(id).cloned()
            },
        )
        .unwrap();
    assert_eq!(reads, originals.len());
    let visible = index
        .search_with(
            &space(),
            &query,
            1,
            |id, _| id == "a",
            |id, _| {
                assert_eq!(id, "a");
                originals.get(id).cloned()
            },
        )
        .unwrap();
    assert_eq!(visible, hits[1..2]);
    assert_eq!(index.merge(false), Err(VectorError::MissingOriginal));
    index.merge(true).unwrap();
    assert_eq!(index.state.segments.len(), 1);
    assert_eq!(
        index
            .search_with(&space(), &query, 2, all, |id, _| originals.get(id).cloned())
            .unwrap(),
        hits
    );
}

#[test]
fn correction_retires_graph_and_revocation_survives_merge_and_restart() {
    let mut index = Index::rebuild(space(), stamp(1), segment(), false).unwrap();
    index
        .upsert(&space(), stamp(2), vec![row("a", 2, -1.0, 0.0)])
        .unwrap();
    assert!(index.state.segments[0].graph.is_none());
    assert_eq!(index.len(), EXACT_LIMIT + 2);
    assert_eq!(
        index.revoke(&space(), stamp(3), "a", 1),
        Err(VectorError::Conflict)
    );
    index.revoke(&space(), stamp(3), "b", 1).unwrap();
    index.revoke(&space(), stamp(3), "b", 1).unwrap();
    index.merge(true).unwrap();
    assert!(index.state.segments[0].graph.is_some());
    let mut index = Index::decode(&space(), stamp(3), &index.encode().unwrap()).unwrap();
    assert!(index.get("b").is_none());
    assert_eq!(index.get("a").unwrap().version, 2);
    for id in ["a", "b"] {
        assert_eq!(
            index.upsert(&space(), stamp(4), vec![row(id, 1, 1.0, 0.0)]),
            Err(VectorError::Conflict)
        );
    }
    index
        .upsert(&space(), stamp(4), vec![row("b", 2, 1.0, 0.0)])
        .unwrap();
    index.merge(false).unwrap();
    let hit = index
        .search(&space(), &[1.0, 0.0], 1, all)
        .unwrap()
        .remove(0);
    assert_eq!((hit.id.as_str(), hit.version), ("b", 2));
}

#[test]
fn space_and_stamp_are_checked_before_serving_a_snapshot() {
    let mut index = Index::new(space(), stamp(1)).unwrap();
    let bytes = index.encode().unwrap();
    for other in [
        Space {
            partition: "other".into(),
            ..space()
        },
        Space {
            model: "other".into(),
            ..space()
        },
        Space {
            model_generation: "new".into(),
            ..space()
        },
        Space {
            dimensions: 3,
            ..space()
        },
        Space {
            preprocessing: "new".into(),
            ..space()
        },
        Space {
            authorization_generation: 2,
            ..space()
        },
    ] {
        assert_eq!(
            index.search(&other, &[1.0, 1.0], 1, all),
            Err(VectorError::Space)
        );
        assert_eq!(
            index.upsert(&other, stamp(1), vec![]),
            Err(VectorError::Space)
        );
        assert!(matches!(
            Index::decode(&other, stamp(1), &bytes),
            Err(VectorError::Space)
        ));
    }
    assert!(matches!(
        Index::decode(&space(), stamp(2), &bytes),
        Err(VectorError::Conflict)
    ));
}

#[test]
fn generation_switch_fences_revocations_and_obsolete_workers() {
    let mut index = Index::new(space(), stamp(1)).unwrap();
    let next = Space {
        model_generation: "v2".into(),
        authorization_generation: 2,
        ..space()
    };
    let generation = Stamp {
        generation: 2,
        ..stamp(2)
    };
    index.revoke(&space(), stamp(2), "gone", 4).unwrap();
    let stale = Index::rebuild(
        next.clone(),
        generation,
        vec![row("gone", 4, 1.0, 0.0)],
        false,
    )
    .unwrap();
    assert_eq!(index.switch(stamp(2), stale), Err(VectorError::Conflict));
    assert_eq!(
        index.switch(stamp(1), Index::new(next.clone(), generation).unwrap()),
        Err(VectorError::Conflict)
    );
    assert_eq!(index.space(), &space());
    index.invalidate();
    assert_eq!(index.encode(), Err(VectorError::Invalidated));
    assert_eq!(
        index.search(&space(), &[1.0, 0.0], 1, all),
        Err(VectorError::Invalidated)
    );
    index
        .switch(stamp(2), Index::new(next.clone(), generation).unwrap())
        .unwrap();
    assert_eq!(
        index.upsert(&space(), generation, vec![]),
        Err(VectorError::Space)
    );
    assert_eq!(
        index.upsert(&next, generation, vec![row("gone", 4, 1.0, 0.0)]),
        Err(VectorError::Conflict)
    );
}

#[test]
fn quarantine_bad_snapshots_and_rebuild_from_authorized_rows_only() {
    let index = Index::rebuild(space(), stamp(1), vec![row("old", 1, 1.0, 0.0)], true).unwrap();
    let mut data = index.encode().unwrap();
    for len in [0, 3, 10, data.len() - 1] {
        assert!(matches!(
            Index::decode(&space(), stamp(1), &data[..len]),
            Err(VectorError::Corrupt)
        ));
    }
    let position = data.len() - 6;
    data[position] ^= 0x80;
    assert!(matches!(
        Index::decode(&space(), stamp(1), &data),
        Err(VectorError::Corrupt)
    ));
    let restored =
        Index::rebuild(space(), stamp(2), vec![row("current", 2, 0.0, 1.0)], false).unwrap();
    assert!(restored.get("old").is_none());
    assert_eq!(
        restored.search(&space(), &[0.0, 1.0], 1, all).unwrap()[0].id,
        "current"
    );
}

#[test]
fn a_valid_frame_checksum_does_not_override_invalid_internal_state() {
    let mut index = Index::rebuild(space(), stamp(1), segment(), false).unwrap();
    let rejected = |index: &Index| {
        let data = index.encode().unwrap();
        assert!(matches!(
            Index::decode(&space(), stamp(1), &data),
            Err(VectorError::Corrupt)
        ));
    };
    index.state.revoked.insert("a".into(), 1);
    rejected(&index);
    index.state.revoked.clear();
    index.state.segments[0].rows[0].raw[0] = 9.0;
    rejected(&index);
    index.state.segments[0].rows.swap_remove(0);
    rejected(&index);
}
