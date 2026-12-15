//! Small synthetic graphs with hand-checkable paths and transition probabilities.
use super::*;
use aionema_life::Audience;

fn part() -> Partition {
    Partition {
        life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap(),
        branch: "main".into(),
        scope: Scope {
            platform: "console".into(),
            account: "local".into(),
            audience: Audience::Group,
            conversation: "public".into(),
            topic: None,
        },
    }
}

fn request() -> RecallRequest {
    RecallRequest {
        authority: Authority {
            partition: part(),
            purpose: Purpose::Planning,
            authorization: 1,
            recipient: "planner".into(),
            index_generation: 1,
            watermark: 8,
        },
        operation: Operation::Relations,
        trigger: Trigger::Explicit,
        query: "where".into(),
        requester: "observer".into(),
        target: None,
        current_event: Some("current".into()),
        known_at: 50,
        valid: None,
        historical: false,
        allow_media: false,
        budget: Budget::deep(100),
    }
}

fn key(id: &str) -> RecordRef {
    RecordRef {
        id: id.into(),
        version: 1,
    }
}
fn node(id: &str) -> Node {
    Node::Record(key(id))
}
fn seed(node: Node) -> Seed {
    Seed { node, weight: 1 }
}

fn item(id: &str) -> MemoryRecord {
    MemoryRecord {
        schema: CONTRACT,
        partition: part(),
        key: key(id),
        kind: MemoryKind::Semantic,
        title: "Shared label".into(),
        body: "A memory.".into(),
        participants: vec![format!("person-{id}")],
        subject: None,
        claimant: None,
        evidence: vec![EvidenceRef::new(
            format!("source-{id}"),
            Direction::Incoming,
            2,
        )],
        parents: vec![],
        provenance: Provenance::SelfReport,
        confidence: 9000,
        importance: 5000,
        valid: Some(Period {
            from: 5,
            until: None,
        }),
        known: Period {
            from: 10,
            until: None,
        },
        sequence: 1,
        status: Status::Current,
    }
}

fn link(a: &str, relation: Relation, b: &str) -> Edge {
    Edge::new(&item(a), node(a), relation, node(b)).unwrap()
}

fn visible(rows: &[MemoryRecord]) -> BTreeSet<RecordRef> {
    rows.iter().map(|r| r.key.clone()).collect()
}

fn run(rows: &[MemoryRecord], edges: &[Edge], seeds: &[Seed], mode: Mode) -> Vec<Hit> {
    let q = request();
    Graph {
        records: rows,
        visible: &visible(rows),
        edges,
    }
    .search(&q, &q.authority, seeds, mode, || 60)
    .unwrap()
}

#[test]
fn projection_preserves_evidence_and_never_joins_identical_labels() {
    let mut a = item("a");
    a.evidence[0].span = Some([0, 2]);
    a.evidence
        .push(EvidenceRef::new("other", Direction::Delivery, 3));
    let b = item("b");
    let mut edges = project(&a).unwrap();
    edges.extend(project(&b).unwrap());
    assert_eq!(
        serde_json::from_slice::<Vec<Edge>>(&serde_json::to_vec(&edges).unwrap()).unwrap(),
        edges
    );
    assert!(
        edges
            .iter()
            .all(|e| !matches!(e.relation, Relation::Causes | Relation::Supports))
    );
    let rows = [a.clone(), b];
    let account = seed(Node::Person("person-a".into()));
    let hits = run(&rows, &edges, &[account], Mode::Deep);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].key, a.key);
    assert_eq!(hits[0].path[0].edge.evidence, a.evidence[0]);
    assert!(
        run(
            &rows,
            &edges,
            &[seed(Node::Person(a.title.clone()))],
            Mode::Deep
        )
        .is_empty()
    );
    let by_receipt = run(
        &rows,
        &edges,
        &[seed(Node::Message(a.evidence[1].clone()))],
        Mode::Local,
    );
    assert_eq!(by_receipt[0].path[0].edge.evidence, a.evidence[1]);
    let mut stale = edges[0].clone();
    stale.evidence.revision += 1;
    assert!(
        run(
            &rows,
            &[stale],
            &[seed(Node::Person("person-a".into()))],
            Mode::Local
        )
        .is_empty()
    );
}

#[test]
fn only_approved_edges_affect_paths_degrees_and_joint_seed_mass() {
    let rows = [item("a"), item("b"), item("c"), item("private")];
    let base = [
        link("a", Relation::Supports, "b"),
        link("a", Relation::Supports, "c"),
    ];
    let allowed = visible(&rows[..3]);
    let seeds = [seed(node("a")), seed(node("b"))];
    let q = request();
    let mut extra = vec![
        link("private", Relation::Associated, "b"),
        link("a", Relation::Causes, "private"),
        link("private", Relation::Supports, "c"),
        link("private", Relation::Refutes, "b"),
    ];
    let mut indirect = link("b", Relation::Causes, "c");
    indirect.supports.push(key("private"));
    extra.push(indirect);
    let mut foreign = link("b", Relation::Causes, "c");
    foreign.partition.scope.audience = Audience::Direct;
    extra.push(foreign);
    extra.extend(base.clone());
    let mut attempted = seeds.to_vec();
    attempted.push(Seed {
        node: node("private"),
        weight: u16::MAX,
    });
    for mode in [Mode::Local, Mode::Deep] {
        let expected = run(&rows[..3], &base, &seeds, mode);
        let got = Graph {
            records: &rows,
            visible: &allowed,
            edges: &extra,
        }
        .search(&q, &q.authority, &attempted, mode, || 60)
        .unwrap();
        assert_eq!(got, expected);
        assert!(got.iter().all(|h| !h.disputed));
    }
}

#[test]
fn forward_walk_returns_an_exact_bounded_witness_and_rechecks_each_hop() {
    let rows = ["a", "b", "c", "d", "e", "f"].map(item);
    let edges: Vec<_> = rows
        .windows(2)
        .map(|p| link(&p[0].key.id, Relation::Causes, &p[1].key.id))
        .collect();
    let seeds = [seed(node("a"))];
    let short = run(&rows, &edges, &seeds, Mode::Local);
    assert_eq!(short.len(), 3);
    assert_eq!(short.iter().map(|h| h.path.len()).max(), Some(2));
    let deep = run(&rows, &edges, &seeds, Mode::Deep);
    assert_eq!(deep.len(), 5);
    let end = deep.iter().find(|h| h.key == key("e")).unwrap();
    assert_eq!(end.record_path(), ["a", "b", "c", "d", "e"].map(key));
    assert!(end.path.iter().all(|step| !step.reversed));
    assert!(run(&rows, &edges, &[seed(node("f"))], Mode::Deep).is_empty());
    let q = request();
    let mut allowed = visible(&rows);
    let verify = |allowed: &BTreeSet<_>, hit: &Hit| {
        Graph {
            records: &rows,
            visible: allowed,
            edges: &edges,
        }
        .verify_path(&q, &q.authority, &seeds, Mode::Deep, hit, || 60)
    };
    assert_eq!(verify(&allowed, end), Ok(()));
    let mut corrupted = end.clone();
    corrupted.path[1].reversed = true;
    assert_eq!(verify(&allowed, &corrupted), Err(MemoryError::Unavailable));
    allowed.remove(&key("c"));
    assert_eq!(verify(&allowed, end), Err(MemoryError::Unavailable));
    let shortened = Graph {
        records: &rows,
        visible: &allowed,
        edges: &edges,
    }
    .search(&q, &q.authority, &seeds, Mode::Deep, || 60)
    .unwrap();
    assert_eq!(shortened.len(), 2);
}

#[test]
fn personalized_pagerank_returns_dangling_mass_to_the_seed() {
    let rows = [item("a"), item("b")];
    let edge = link("a", Relation::Precedes, "b");
    let result = run(&rows, &[edge], &[seed(node("a"))], Mode::Deep);
    // p_b(t+1) = .85 (1 - p_b(t)), p_b(0) = 0. No convergence before 20 rounds.
    let expected = 0.85 / 1.85 * (1.0 - (-0.85_f64).powi(20));
    assert!((result.iter().find(|h| h.key == key("b")).unwrap().score - expected).abs() < 1e-12);
    assert!((result.iter().map(|h| h.score).sum::<f64>() - 1.0).abs() < 1e-12);
}

#[test]
fn refutations_and_corrections_are_counterevidence_not_positive_links() {
    let rows = [item("a"), item("b"), item("c")];
    let mut edges = project(&rows[0]).unwrap();
    let seeds = [seed(node("a"))];
    let original = run(&rows, &edges, &seeds, Mode::Deep);
    edges.push(link("b", Relation::Refutes, "a"));
    edges.push(link("c", Relation::Corrects, "a"));
    let got = run(&rows, &edges, &seeds, Mode::Deep);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].score, original[0].score);
    assert!(got[0].disputed);
    assert_eq!(got[0].conflicts, [key("b"), key("c")]);
    let q = request();
    let allowed = visible(&rows);
    let graph = Graph {
        records: &rows,
        visible: &allowed,
        edges: &edges,
    };
    assert_eq!(
        graph.verify_path(&q, &q.authority, &seeds, Mode::Deep, &original[0], || 60),
        Err(MemoryError::Stale)
    );
}

#[test]
fn time_watermark_media_and_dependency_closure_filter_before_traversal() {
    let mut rows = [item("a"), item("b"), item("c")];
    rows[1].parents.push(key("a"));
    rows[2].evidence[0].amendment = Some(key("b"));
    let edges = project(&rows[2]).unwrap();
    let seeds = [seed(Node::Person("person-c".into()))];
    let mut q = request();
    let run = |rows: &[MemoryRecord], q: &RecallRequest| {
        Graph {
            records: rows,
            visible: &visible(rows),
            edges: &edges,
        }
        .search(q, &q.authority, &seeds, Mode::Local, || 60)
        .unwrap()
    };
    assert_eq!(run(&rows, &q).len(), 1);
    let mut cycle = rows.clone();
    cycle[0].parents.push(key("c"));
    assert!(run(&cycle, &q).is_empty());
    rows[0].sequence = 9;
    assert!(run(&rows, &q).is_empty());
    rows[0].sequence = 8;
    rows[0].evidence[0].media_sha256 = Some("a".repeat(64));
    assert!(run(&rows, &q).is_empty());
    q.allow_media = true;
    rows[0].status = Status::Superseded;
    rows[0].known.until = Some(50);
    q.historical = true;
    assert!(run(&rows, &q).is_empty());
    q.known_at = 49;
    assert_eq!(run(&rows, &q).len(), 1);
    rows[0].valid.as_mut().unwrap().until = Some(12);
    q.valid = Some(Period {
        from: 12,
        until: Some(14),
    });
    assert!(run(&rows, &q).is_empty());
    q.valid = None;
    rows[0].status = Status::Revoked;
    assert!(run(&rows, &q).is_empty());
    assert!(project(&rows[0]).unwrap().is_empty());
}

#[test]
fn joint_seeds_and_explicit_concepts_obey_direction_and_budgets() {
    let rows = [item("a"), item("b"), item("c")];
    let topic = Node::Concept("topic/01".into());
    let edges: Vec<_> = rows
        .iter()
        .map(|row| {
            Edge::new(
                row,
                topic.clone(),
                Relation::About,
                Node::Record(row.key.clone()),
            )
            .unwrap()
        })
        .collect();
    let seeds = [
        seed(topic),
        Seed {
            node: node("c"),
            weight: 3,
        },
    ];
    let mut q = request();
    let allowed = visible(&rows);
    let graph = Graph {
        records: &rows,
        visible: &allowed,
        edges: &edges,
    };
    let full = graph
        .search(&q, &q.authority, &seeds, Mode::Deep, || 60)
        .unwrap();
    assert_eq!(full[0].key, key("c"));
    q.budget.nodes = 2;
    q.budget.edges = 1;
    assert_eq!(
        graph
            .search(&q, &q.authority, &seeds, Mode::Local, || 60)
            .unwrap()
            .len(),
        1
    );
    q.budget.hops = 0;
    assert!(
        graph
            .search(&q, &q.authority, &seeds, Mode::Deep, || 60)
            .unwrap()
            .is_empty()
    );
    q.budget = Budget::deep(100);
    let mut tick = 55;
    assert_eq!(
        graph.search(&q, &q.authority, &seeds, Mode::Deep, || {
            tick += 4;
            tick
        }),
        Err(MemoryError::Budget)
    );
    let mut writer = q.authority.clone();
    writer.recipient = "replyer".into();
    assert_eq!(
        graph.search(&q, &writer, &seeds, Mode::Local, || 60),
        Err(MemoryError::Stale)
    );
}

#[test]
fn terminal_seeds_retain_their_share_and_bounded_links_ignore_input_order() {
    let rows = [item("a"), item("b"), item("c")];
    let one = [link("a", Relation::Causes, "b")];
    let seeds = [
        seed(node("a")),
        Seed {
            node: node("b"),
            weight: 3,
        },
    ];
    let result = run(&rows, &one, &seeds, Mode::Deep);
    // p_a(t+1) = .25 (1 - .85 p_a(t)). The terminal node is also a seed.
    let expected = 0.25 / (1.0 + 0.25 * 0.85);
    assert!((result.iter().find(|h| h.key == key("a")).unwrap().score - expected).abs() < 1e-5);
    let mut edges = [
        link("a", Relation::Associated, "b"),
        link("b", Relation::Associated, "c"),
        link("a", Relation::Associated, "c"),
    ];
    let mut q = request();
    q.budget.edges = 3;
    let lookup = |edges: &[Edge]| {
        Graph {
            records: &rows,
            visible: &visible(&rows),
            edges,
        }
        .search(&q, &q.authority, &seeds, Mode::Deep, || 60)
        .unwrap()
    };
    let first = lookup(&edges);
    edges.reverse();
    assert_eq!(lookup(&edges), first);
}

#[test]
fn ambiguous_subjects_and_stale_edge_periods_are_not_entity_bridges() {
    let mut rows = [item("a"), item("b")];
    for r in &mut rows {
        r.subject = Some("shared-name".into());
        r.claimant = r.subject.clone();
    }
    let edges: Vec<_> = rows.iter().flat_map(|r| project(r).unwrap()).collect();
    let seeds = [seed(Node::Person("shared-name".into()))];
    assert!(run(&rows, &edges, &seeds, Mode::Deep).is_empty());
    let mut edge = link("a", Relation::Supports, "b");
    let from = [seed(node("a"))];
    edge.known.until = Some(request().known_at);
    assert!(run(&rows, &[edge.clone()], &from, Mode::Local).is_empty());
    edge.known.until = None;
    edge.sequence = request().authority.watermark + 1;
    assert!(run(&rows, &[edge], &from, Mode::Local).is_empty());
}
