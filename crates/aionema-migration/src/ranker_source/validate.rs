use super::*;

pub(super) fn key(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 256
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:/".contains(&c))
}

fn text(v: &str) -> bool {
    !v.trim().is_empty() && v.len() <= 65536 && !v.contains('\0')
}

/// Check clocks, local scope, evidence, labels and set references independently
/// of a model. Cross-group identities and holdout checks run at package level.
pub fn validate(g: &Group) -> Result<()> {
    if g.schema != 1
        || !matches!(g.split.as_str(), "train" | "dev" | "calibration" | "sealed")
        || !matches!(g.language.as_str(), "en" | "zh" | "mixed")
        || !matches!(g.purpose.as_str(), "explicit" | "implicit" | "spontaneous")
        || !matches!(g.clock.as_str(), "synthetic_ms" | "ordinal")
        || g.permission != "local_training"
        || g.watermark <= 0
        || g.budget > 65536
        || g.max_items > 16
        || ![
            &g.group_id,
            &g.family_id,
            &g.source_id,
            &g.scope,
            &g.query_ref,
        ]
        .iter()
        .all(|v| key(v))
        || g.pair_id.as_deref().is_some_and(|s| !key(s))
        || !g.query_ref.starts_with(&format!("{}/", g.scope))
        || !text(&g.query)
        || g.query_entities.len() > 64
        || g.query_entities.iter().collect::<BTreeSet<_>>().len() != g.query_entities.len()
        || g.query_entities
            .iter()
            .any(|e| !text(e) || !g.query.contains(e))
        || g.events.len() > 16384
        || g.relations.len() > 65536
    {
        return Err(bad("invalid source group or permission"));
    }
    let mut ids = BTreeMap::new();
    let mut refs = BTreeSet::new();
    let mut prev = None;
    let mut candidates = BTreeSet::new();
    for event in &g.events {
        if !key(&event.id)
            || !key(&event.source_ref)
            || !key(&event.speaker)
            || event.source_ref == g.query_ref
            || !event.source_ref.starts_with(&format!("{}/", g.scope))
            || !refs.insert(&event.source_ref)
            || ids.insert(&event.id, event).is_some()
            || !text(&event.text)
            || event.entities.iter().any(|e| !text(e))
            || [&event.fact, &event.goal, &event.episode]
                .into_iter()
                .flatten()
                .any(|v| !text(v))
            || event.revision == 0
            || event.at < 0
            || event.at >= g.watermark
            || prev.is_some_and(|x| x >= event.at)
        {
            return Err(bad("invalid, duplicate or future source event"));
        }
        prev = Some(event.at);
        if event.candidate {
            candidates.insert(&event.id);
        }
    }
    let mut revised = BTreeSet::new();
    for edge in &g.relations {
        if !matches!(
            edge.kind.as_str(),
            "supports" | "refutes" | "revises" | "causes" | "quotes"
        ) || edge.src == edge.dst
            || edge.at >= g.watermark
            || edge.evidence_refs.is_empty()
            || edge
                .evidence_refs
                .iter()
                .chain([&edge.src, &edge.dst])
                .any(|id| ids.get(id).is_none_or(|e| e.at > edge.at))
        {
            return Err(bad("unbound source relation"));
        }
        let src = ids[&edge.src];
        let dst = ids[&edge.dst];
        if edge.kind == "revises"
            && (src.at <= dst.at
                || src.revision.checked_sub(1) != Some(dst.revision)
                || !revised.insert(&src.id)
                || dst.candidate
                || src.fact.is_none()
                || src.fact != dst.fact)
        {
            return Err(bad("invalid revision or selectable stale evidence"));
        }
    }
    if g.events
        .iter()
        .any(|e| e.revision > 1 && !revised.contains(&e.id))
    {
        return Err(bad("missing revision evidence"));
    }
    let s = &g.supervision;
    if !matches!(
        s.outcome.as_str(),
        "answerable" | "no_recall" | "unknown" | "miss"
    ) || !key(&s.origin)
        || (s.outcome == "no_recall"
            && s.labels
                .values()
                .any(|label| label.u.is_some_and(|v| v > 0.)))
        || (s.outcome == "answerable" && s.slots.is_empty() && s.acceptable.is_empty())
        || (s.outcome != "answerable" && (!s.slots.is_empty() || !s.acceptable.is_empty()))
    {
        return Err(bad("inconsistent evidence outcome"));
    }
    for (id, label) in &s.labels {
        if !candidates.contains(id) {
            return Err(bad("label outside candidate pool"));
        }
        for (i, v) in label.values().into_iter().enumerate() {
            let weight = label.weights[i];
            let origin = label.origins[i].as_deref();
            if match v {
                Some(0.0 | 0.5 | 1.0) => !(weight > 0. && weight <= 1. && origin.is_some_and(key)),
                Some(_) => true,
                None => weight != 0. || origin.is_some(),
            } {
                return Err(bad("invalid or imputed label"));
            }
        }
    }
    for set in s
        .slots
        .iter()
        .chain(&s.acceptable)
        .chain(&s.duplicates)
        .chain(&s.counterevidence)
    {
        if set.is_empty()
            || set.iter().any(|v| !candidates.contains(v))
            || set.iter().collect::<BTreeSet<_>>().len() != set.len()
        {
            return Err(bad("invalid evidence set"));
        }
    }
    for [src, dst] in &s.requires {
        if src == dst || !candidates.contains(src) || !candidates.contains(dst) {
            return Err(bad("invalid evidence condition"));
        }
    }
    for set in &s.acceptable {
        if set.len() > g.max_items as usize
            || s.slots
                .iter()
                .any(|slot| !slot.iter().any(|id| set.contains(id)))
            || s.requires
                .iter()
                .any(|[a, b]| set.contains(a) && !set.contains(b))
        {
            return Err(bad("accepted set violates evidence conditions"));
        }
    }
    Ok(())
}
