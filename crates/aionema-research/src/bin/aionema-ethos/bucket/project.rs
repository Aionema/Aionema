//! Build the feature channels without access to supervision. Labels join by
//! stable ID only after selection and input validation.
use super::*;
use input::{Candidate, Edge, Graph, Pool, Replay};
use ranker_source::{Edge as SourceEdge, Event};

fn graph(events: &[Event], relations: &[SourceEdge]) -> Result<Graph> {
    let mut graph = Graph::default();
    if !relations.is_empty() {
        graph.nodes.extend(events.iter().map(|e| e.id.clone()));
    }
    for e in relations {
        let kind = match e.kind.as_str() {
            "supports" => Edge::Supports,
            "refutes" => Edge::Refutes,
            "revises" => Edge::Revises,
            "causes" => Edge::Causes,
            "quotes" => Edge::Quotes,
            _ => return Err("unknown directed relation".into()),
        };
        graph.edges.push((e.src.clone(), e.dst.clone(), kind));
    }
    Ok(graph)
}

fn project(
    events: &[Event],
    query_entities: &[String],
    relations: &[SourceEdge],
    pool: Pool<'_>,
    replay: Option<&Replay>,
    mut embedding: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<(Vec<Candidate>, Graph)> {
    let mut graph = graph(events, relations)?;
    let names: BTreeMap<_, _> = events
        .iter()
        .map(|e| (e.id.as_str(), e.source_ref.as_str()))
        .collect();
    let mut quoted = BTreeMap::<&str, BTreeSet<String>>::new();
    for edge in relations.iter().filter(|e| e.kind == "quotes") {
        for id in &edge.evidence_refs {
            let original = names.get(id.as_str()).ok_or("missing quote provenance")?;
            quoted
                .entry(&edge.src)
                .or_default()
                .insert(original.to_string());
        }
    }
    let mut rows = Vec::new();
    let mut texts = vec![];
    for e in events.iter().filter(|e| e.candidate) {
        let mut evidence = quoted.remove(e.id.as_str()).unwrap_or_default();
        evidence.insert(e.source_ref.clone());
        // Intersect independently authored annotations. Never infer a
        // query entity by searching for candidate names in the prompt.
        let entities = e
            .entities
            .iter()
            .filter(|v| query_entities.contains(v))
            .cloned()
            .collect();
        rows.push(Candidate {
            id: e.id.clone(),
            revision: e.revision.into(),
            vector: embedding(&e.text)?,
            episode: e.episode.clone(),
            fact: e.fact.clone(),
            goal: e.goal.clone(),
            // The speaker is not automatically the subject of their claim.
            subject: None,
            evidence,
            entities,
            recorded_at: pool.now_ms.map(|_| e.at),
            past: replay.and_then(|r| r.changes.get(&e.source_ref).copied()),
            cap: if e.episode.is_some() { 0.2 } else { 0.05 },
            ..Default::default()
        });
        texts.push(e.text.as_str());
    }
    let selected = input::retrieve(
        Pool {
            texts: texts.clone(),
            ..pool
        },
        &mut rows,
        (!graph.nodes.is_empty()).then_some(&graph),
    )?;
    let mut literal = BTreeMap::<String, Vec<String>>::new();
    let mut out = Vec::new();
    for i in selected {
        let row = std::mem::take(&mut rows[i]);
        let key = texts[i]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let duplicates = literal.entry(key).or_default();
        for other in duplicates.iter() {
            graph.exclusive.insert((row.id.clone(), other.clone()));
        }
        duplicates.push(row.id.clone());
        out.push(row);
    }
    Ok((out, graph))
}

/// Preserve partial, independently grounded labels. A missing required slot
/// or a vanished dependency is never converted into a natural STOP example.
fn project_labels(s: &Supervision, rows: &[Candidate], input: &Input) -> Supervision {
    let ids: BTreeMap<_, _> = rows.iter().enumerate().map(|(i, r)| (&r.id, i)).collect();
    let mut out = s.clone();
    out.labels.retain(|id, _| ids.contains_key(id));
    for set in out
        .slots
        .iter_mut()
        .chain(&mut out.duplicates)
        .chain(&mut out.counterevidence)
    {
        set.retain(|id| ids.contains_key(id));
    }
    out.duplicates.retain(|set| set.len() >= 2);
    out.counterevidence.retain(|set| !set.is_empty());
    out.requires
        .retain(|[a, b]| ids.contains_key(a) && ids.contains_key(b));
    let legal = |set: &Vec<String>| {
        if set.len() > input.budget[0] || !set.iter().all(|id| ids.contains_key(id)) {
            return false;
        }
        let indices: Vec<_> = set.iter().map(|id| ids[id]).collect();
        indices.iter().map(|&i| input.cost[i]).sum::<usize>() <= input.budget[1]
            && !indices
                .iter()
                .any(|&i| indices.iter().any(|&j| input.exclude[i][j]))
    };
    out.acceptable.retain(legal);
    if s.outcome == "answerable"
        && (input.budget.contains(&0)
            || out
                .slots
                .iter()
                .any(|slot| slot.iter().all(|id| input.cost[ids[id]] > input.budget[1]))
            || (!s.acceptable.is_empty() && out.acceptable.is_empty())
            || s.requires
                .iter()
                .any(|[a, b]| ids.contains_key(a) && !ids.contains_key(b)))
    {
        out.outcome = "miss".into();
        out.slots.clear();
        out.acceptable.clear();
    }
    out
}

pub(super) fn group<'a>(
    g: &'a Group,
    replay: Option<&Replay>,
    mut embedding: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<(Example<'a>, Value)> {
    ranker_source::validate(g)?;
    if g.split == "sealed" || (g.clock == "synthetic_ms") != replay.is_some() {
        return Err("unavailable source partition or clock".into());
    }
    let q = embedding(&g.query)?;
    let pool = Pool {
        scope: &g.scope,
        query: &g.query,
        vector: &q,
        now_ms: replay.map(|_| g.watermark),
        explicit: g.purpose == "explicit",
        texts: vec![],
    };
    let (rows, graph) = project(
        &g.events,
        &g.query_entities,
        &g.relations,
        pool,
        replay,
        embedding,
    )?;
    let width = match rows.len() {
        0 => return Err("no eligible evidence".into()),
        1..=8 => 8,
        9..=16 => 16,
        17..=32 => 32,
        _ => 64,
    };
    let budget = [usize::from(g.max_items), g.budget as usize];
    let input = input::build(
        &q,
        &rows,
        Some(&graph),
        replay.map(|r| &r.state),
        budget,
        width,
    )?;
    let supervision = project_labels(&g.supervision, &rows, &input);
    let sources:Vec<_>=rows.iter().map(|c|json!({
        "id":c.id,"revision":c.revision,"evidence_refs":c.evidence,
        "clock_ms":c.recorded_at,"vector_sha256":sha(&serde_json::to_vec(&c.vector).expect("validated vector"))
    })).collect();
    let proof = json!({"group_id":g.group_id,"scope":g.scope,"clock":g.clock,
        "purpose":g.purpose,"watermark":g.watermark,"query_ref":g.query_ref,
        "prefix_sha256":sha(&serde_json::to_vec(&(&g.events,&g.relations,&g.query,&g.query_entities))?),
        "status":if replay.is_some(){"ordinary_synthetic"}else{"unavailable"},
        "state_mask":input.state_mask,"state_sha256":sha(&serde_json::to_vec(&(&input.state_mask,&input.state))?),
        "pool_size":g.events.iter().filter(|e|e.candidate).count(),"candidates":sources,
        "outcome_before_retrieval":g.supervision.outcome,"outcome":supervision.outcome});
    Ok((
        Example {
            group_id: &g.group_id,
            family_id: &g.family_id,
            source_id: &g.source_id,
            split: &g.split,
            language: &g.language,
            purpose: &g.purpose,
            pair_id: g.pair_id.as_deref(),
            candidate_ids: rows.into_iter().map(|c| c.id).collect(),
            input,
            supervision,
        },
        proof,
    ))
}
