use super::*;

pub(super) fn ratio(n: usize, total: usize) -> Value {
    if total == 0 {
        return json!({"count":n,"total":0,"rate":null,"wilson95":null});
    }
    let t = total as f64;
    let p = n as f64 / t;
    let factor = 1. + 3.8416 / t;
    let center = (p + 1.9208 / t) / factor;
    let width = 1.96 * ((p * (1. - p) + 0.9604 / t) / t).sqrt() / factor;
    json!({"count":n,"total":total,"rate":p,"wilson95":[(center-width).max(0.),(center+width).min(1.)]})
}

pub(super) fn bucket(count: usize) -> &'static str {
    match count {
        0 => "0",
        1 => "1",
        2..=8 => "2-8",
        9..=16 => "9-16",
        17..=32 => "17-32",
        33..=64 => "33-64",
        _ => "65+",
    }
}

pub(super) fn report(groups: &[Group]) -> Value {
    let mut families = BTreeSet::new();
    let mut queries = BTreeSet::new();
    let mut templates = BTreeSet::new();
    let mut distinct_questions = BTreeSet::new();
    let mut pools = BTreeSet::new();
    let mut counts = BTreeMap::new();
    let mut train = 0;
    let mut candidates = 0;
    let mut known = [0usize; 4];
    let mut coverage = [0usize; 6];
    for g in groups {
        families.insert(&g.family_id);
        queries.insert(&g.query_ref);
        pools.insert(&g.scope);
        distinct_questions.insert(&g.query);
        if let Some(template) = timeline::template(g) {
            templates.insert(template);
        }
        let count = g.events.iter().filter(|e| e.candidate).count();
        let s = &g.supervision;
        candidates += count;
        for (attr, value) in [
            ("source", g.source_id.as_str()),
            ("language", &g.language),
            ("split", &g.split),
            ("pool", bucket(count)),
            ("outcome", &s.outcome),
            ("origin", &s.origin),
        ] {
            *counts.entry(format!("{attr}/{value}")).or_insert(0usize) += 1;
        }
        let mut p = BTreeSet::new();
        for label in s.labels.values() {
            for (i, value) in label.values().iter().enumerate() {
                known[i] += usize::from(value.is_some());
            }
            if let Some(v) = label.p {
                p.insert(v.to_bits());
            }
        }
        if g.split != "train" {
            continue;
        }
        train += 1;
        let support: BTreeSet<_> = s.slots.iter().flatten().collect();
        let speakers: BTreeSet<_> = g
            .events
            .iter()
            .filter(|e| support.contains(&e.id))
            .map(|e| &e.speaker)
            .collect();
        for (i, yes) in [
            p.len() >= 2,
            g.pair_id.is_some(),
            g.relations
                .iter()
                .any(|e| matches!(e.kind.as_str(), "revises" | "refutes")),
            speakers.len() > 1,
            s.slots.len() > 1,
            s.outcome == "no_recall",
        ]
        .into_iter()
        .enumerate()
        {
            coverage[i] += usize::from(yes);
        }
    }
    let mut checks = BTreeMap::new();
    for (i, (field, minimum)) in [
        ("distinct_p", 20),
        ("paired", 10),
        ("change_or_dispute", 15),
        ("multiple_speakers", 15),
        ("complementary", 20),
        ("no_recall", 15),
    ]
    .into_iter()
    .enumerate()
    {
        let mut value = ratio(coverage[i], train);
        value["suggested_min_percent"] = minimum.into();
        value["met"] = Value::Bool(train > 0 && coverage[i] * 100 >= train * minimum);
        checks.insert(field, value);
    }
    json!({"groups":groups.len(),"families":families.len(),"query_refs":queries.len(),
        "candidate_pairs":candidates,"known_r_u_m_p":known,"original_project_templates":templates.len(),
        "distinct_questions":distinct_questions.len(),"source_conversations":pools.len(),"counts":counts,"training_coverage":checks,
        "split_method":"family, template, scope, query, event, pair and normalized 5-gram bottom-2048 Jaccard >= 0.88",
        "review":null,"stage":"source_pool_before_retrieval"})
}
