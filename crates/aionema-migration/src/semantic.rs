//! Translate portable semantic records into linked, attributed native materials.
use super::*;
use crate::bundle::{objects, parsed, rows, string};
use crate::exchange::pick;

const TABLES: &[(&str, &str, &[&str])] = &[
    ("paragraphs", "paragraph-state", &["hash"]),
    ("entities", "entity", &["hash"]),
    ("relations", "relation", &["hash"]),
    ("deleted_relations", "relation", &["hash"]),
    (
        "paragraph_entities",
        "paragraph-entity",
        &["paragraph_hash", "entity_hash"],
    ),
    (
        "paragraph_relations",
        "paragraph-relation",
        &["paragraph_hash", "relation_hash"],
    ),
    ("external_memory_refs", "external", &["external_id"]),
    ("episodes", "episode", &["episode_id"]),
    (
        "episode_paragraphs",
        "episode-paragraph",
        &["episode_id", "paragraph_hash"],
    ),
    ("fact_claims", "claim", &["claim_id"]),
    (
        "fact_evidence",
        "claim-evidence",
        &["claim_id", "evidence_type", "evidence_id", "stance"],
    ),
    ("fact_transitions", "claim-transition", &["transition_id"]),
    ("person_profile_snapshots", "profile", &["snapshot_id"]),
    (
        "person_profile_overrides",
        "profile-override",
        &["person_id"],
    ),
    (
        "person_profile_alias_overrides",
        "alias-override",
        &["person_id"],
    ),
];
fn id(v: &Value) -> Result<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Ok(s.clone()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        _ => Err(bad("record has no valid source ID")),
    }
}
fn timestamp(v: &Value) -> Option<i64> {
    v.as_f64()
        .filter(|x| x.is_finite() && x.abs() < 9.22e15)
        .map(|x| (x * 1000.).round() as i64)
}
fn flag(row: &Value, k: &str) -> bool {
    row[k] == true || row[k] == 1
}
fn status(row: &Value) -> Status {
    if flag(row, "is_deleted")
        || !row["deleted_at"].is_null()
        || matches!(string(row, "status"), "deleted" | "erased")
    {
        return Status::Deleted;
    }
    if flag(row, "is_inactive")
        || matches!(
            string(row, "status"),
            "archived"
                | "inactive"
                | "superseded"
                | "rejected"
                | "revoked"
                | "expired"
                | "pending"
                | "unverified"
                | "disputed"
        )
    {
        return Status::Inactive;
    }
    if flag(row, "is_frozen") || matches!(string(row, "status"), "frozen" | "recycled") {
        return Status::Frozen;
    }
    if !row["expires_at"].is_null() || !row["valid_to"].is_null() || !row["valid_from"].is_null() {
        return Status::Frozen;
    }
    if flag(row, "is_pinned") || flag(row, "is_permanent") {
        return Status::Protected;
    }
    Status::Active
}
fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::Array(a) => a.iter().filter_map(|v| id(v).ok()).collect(),
        Value::String(s) if !s.is_empty() => vec![s.clone()],
        _ => vec![],
    }
}
fn source_origins(records: &[&Value]) -> Result<Vec<Origin>> {
    let mut result = BTreeMap::<String, Option<Audience>>::new();
    let mut conflict = false;
    let mut add = |token: &str, a: Option<Audience>| {
        if !token.is_empty() {
            let item = result.entry(key("chat", token)).or_default();
            if item.is_some() && a.is_some() && *item != a {
                conflict = true;
            } else if item.is_none() {
                *item = a;
            }
        }
    };
    for &row in records {
        let metadata = parsed(&row["metadata"]);
        for v in [row, &metadata] {
            let audience = match v
                .get("chat_type")
                .or(v.get("scope_type"))
                .and_then(Value::as_str)
            {
                Some("group") => Some(Audience::Group),
                Some("private" | "direct") => Some(Audience::Direct),
                _ => None,
            };
            for field in [
                "chat_id",
                "chat_ids",
                "session_id",
                "session_ids",
                "stream_id",
                "stream_ids",
            ] {
                for token in strings(&v[field]) {
                    add(&token, audience.clone());
                }
            }
            if matches!(
                string(v, "scope_type"),
                "group" | "private" | "direct" | "chat"
            ) {
                add(string(v, "scope_id"), audience.clone());
            }
            if let Some(stream) = string(v, "source").strip_prefix("chat_summary:") {
                add(stream, audience);
            }
        }
    }
    if conflict {
        return Err(bad(
            "conflicting source audiences for the same conversation",
        ));
    }
    Ok(result
        .into_iter()
        .map(|(key, audience)| Origin { key, audience })
        .collect())
}
fn evidence_kind(s: &str) -> Option<&'static str> {
    match s {
        "paragraph" => Some("paragraph"),
        "episode" => Some("episode"),
        "entity" => Some("entity"),
        "relation" => Some("relation"),
        "claim" | "fact" | "fact_claim" => Some("claim"),
        "image_occurrence" => Some("image-occurrence"),
        "external" | "external_memory_ref" => Some("external"),
        _ => None,
    }
}
fn reference(row: &Value, k: &str, kind: &str) -> Option<String> {
    id(&row[k]).ok().map(|v| key(kind, &v))
}
fn evidence(row: &Value) -> Result<String> {
    Ok(key(
        evidence_kind(string(row, "evidence_type")).unwrap_or("unresolved-evidence"),
        &id(&row["evidence_id"])?,
    ))
}

#[derive(Default)]
struct Links {
    paragraphs: BTreeMap<String, Vec<String>>,
    evidence: BTreeMap<String, Vec<String>>,
    people: BTreeMap<String, Vec<String>>,
    disputed: BTreeSet<String>,
}
impl Links {
    fn gather(t: &Value) -> Result<Self> {
        let mut v = Self::default();
        for (table, field, kind) in [
            ("paragraph_entities", "entity_hash", "entity"),
            ("paragraph_relations", "relation_hash", "relation"),
            ("episode_paragraphs", "episode_id", "episode"),
        ] {
            for r in rows(t, table) {
                v.paragraphs
                    .entry(key(kind, &id(&r[field])?))
                    .or_default()
                    .push(key("paragraph", &id(&r["paragraph_hash"])?));
            }
        }
        for r in rows(t, "fact_evidence") {
            if string(r, "stance") != "support" {
                v.disputed.insert(id(&r["claim_id"])?);
            }
            v.evidence
                .entry(id(&r["claim_id"])?)
                .or_default()
                .push(evidence(r)?);
        }
        for r in rows(t, "person_profile_snapshots") {
            v.people
                .entry(id(&r["person_id"])?)
                .or_default()
                .push(key("profile", &id(&r["snapshot_id"])?));
        }
        Ok(v)
    }
}
fn keep_metadata(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| {
                    let k = k.to_ascii_lowercase();
                    !matches!(
                        k.as_str(),
                        "vector"
                            | "vectors"
                            | "embedding"
                            | "embeddings"
                            | "embedding_json"
                            | "vector_json"
                    ) && ![
                        "password",
                        "secret",
                        "api_key",
                        "access_token",
                        "auth_token",
                        "authorization",
                        "credential",
                        "private_key",
                    ]
                    .iter()
                    .any(|needle| k.contains(needle))
                })
                .map(|(k, v)| {
                    (
                        k.clone(),
                        if (k.ends_with("_json") || matches!(k.as_str(), "metadata" | "time_meta"))
                            && v.is_string()
                        {
                            keep_metadata(&parsed(v))
                        } else {
                            keep_metadata(v)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(keep_metadata).collect()),
        _ => v.clone(),
    }
}
fn gather_docs(out: &mut Intake, k: &Value, t: &Value) -> Result<()> {
    let mut states = BTreeMap::new();
    for row in rows(t, "paragraphs") {
        if states.insert(id(&row["hash"])?, row).is_some() {
            return Err(bad("duplicate paragraph state"));
        }
    }
    let mut ids = BTreeSet::new();
    for d in objects(k, "docs")? {
        let name = id(&d["id"])?;
        let text = d["passage"]
            .as_str()
            .ok_or_else(|| bad("paragraph lacks passage"))?;
        if !ids.insert(name.clone()) {
            return Err(bad("duplicate paragraph in knowledge bundle"));
        }
        let info = &d["a_memorix"];
        let state = states.get(&name).copied().unwrap_or(&Value::Null);
        if !state.is_null() && state["content"].as_str() != Some(text) {
            return Err(bad("paragraph state disagrees with knowledge text"));
        }
        let origins = source_origins(&[info, d, state])?;
        let metadata = parsed(&info["metadata"]);
        let state_metadata = parsed(&state["metadata"]);
        let title = [d, info, &metadata, state, &state_metadata]
            .into_iter()
            .map(|v| string(v, "title").trim())
            .find(|v| !v.is_empty())
            .unwrap_or_else(|| {
                if [info, state]
                    .iter()
                    .any(|v| string(v, "source").starts_with("chat_summary:"))
                {
                    "Imported chat summary"
                } else {
                    "Imported passage"
                }
            });
        let mut m = material(
            key("paragraph", &name),
            "paragraph",
            title,
            text,
            Some(Kind::Memory),
        );
        // A more permissive knowledge row cannot revive a frozen state row.
        for value in [state, d, info] {
            let restriction = status(value);
            if restriction == Status::Deleted
                || (!restriction.available() && m.status.available())
                || (restriction == Status::Protected && m.status == Status::Active)
            {
                m.status = restriction;
            }
        }
        m.metadata = keep_metadata(&pick(
            info,
            &[
                "source",
                "knowledge_type",
                "metadata",
                "time_meta",
                "person_ids",
                "participants",
                "participants_json",
            ],
        ));
        for field in ["event_time", "event_time_start", "event_time_end"] {
            for value in [info, d, state]
                .into_iter()
                .filter_map(|r| r.get(field).filter(|v| !v.is_null()))
            {
                if m.metadata["time_meta"].is_null() {
                    m.metadata["time_meta"] = json!({});
                }
                let time = m.metadata["time_meta"]
                    .as_object_mut()
                    .ok_or_else(|| bad("invalid paragraph time metadata"))?;
                if let Some(prior) = time.get(field).filter(|v| !v.is_null()) {
                    if timestamp(prior) != timestamp(value) {
                        return Err(bad("conflicting paragraph event times"));
                    }
                } else {
                    time.insert(field.into(), value.clone());
                }
            }
        }
        for field in ["person_ids", "participants", "participants_json"] {
            if m.metadata[field].is_null() && m.metadata["metadata"][field].is_null() {
                if let Some(value) = [d, state, &state_metadata]
                    .into_iter()
                    .find_map(|r| r.get(field).filter(|v| !v.is_null()))
                {
                    m.metadata[field] = keep_metadata(&parsed(value));
                }
            }
        }
        m.source_time_ms = timestamp(&m.metadata["time_meta"]["event_time_start"])
            .or_else(|| timestamp(&m.metadata["time_meta"]["event_time"]));
        if text.trim().is_empty() {
            m.projection = None;
            out.note("missing_paragraph_text", &m.key);
        }
        let parent = m.key.clone();
        out.entries.push(entry(m, origins));
        for (field, category) in [
            ("extracted_entities", "extracted-entity"),
            ("extracted_triples", "extracted-triple"),
        ] {
            let mut keys = BTreeSet::new();
            for v in d[field]
                .as_array()
                .ok_or_else(|| bad("invalid knowledge extraction list"))?
            {
                let valid = if field == "extracted_entities" {
                    v.is_string()
                } else {
                    v.as_array()
                        .is_some_and(|a| a.len() == 3 && a.iter().all(Value::is_string))
                };
                if !valid {
                    return Err(bad("invalid entity or triple"));
                }
                let k = composite(category, &[&name, &sha(&serde_json::to_vec(v)?)]);
                if !keys.insert(k.clone()) {
                    continue;
                }
                let mut m = material(k, category, category, "", None);
                m.metadata = json!({"value":v});
                m.parents.push(parent.clone());
                out.entries.push(entry(m, vec![]));
            }
        }
    }
    if !t.is_null() && states.keys().ne(ids.iter()) {
        return Err(bad("full bundle has inconsistent paragraph membership"));
    }
    Ok(())
}
fn table_entry(
    table: &str,
    category: &str,
    fields: &[&str],
    r: &Value,
    links: &Links,
) -> Result<Entry> {
    let parts = fields
        .iter()
        .map(|f| id(&r[f]))
        .collect::<Result<Vec<_>>>()?;
    let key_id = if parts.len() == 1 {
        key(category, &parts[0])
    } else {
        composite(
            category,
            &parts.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    };
    let mut m = material(key_id, category, category, "", None);
    m.status = status(r);
    m.metadata = keep_metadata(r);
    m.source_time_ms = timestamp(&r["event_time_start"])
        .or_else(|| timestamp(&r["event_time"]))
        .or_else(|| timestamp(&r["observed_at"]))
        .or_else(|| timestamp(&r["first_observed_at"]))
        .or_else(|| timestamp(&r["updated_at"]))
        .or_else(|| timestamp(&r["created_at"]));
    let mut origins = source_origins(&[r])?;
    let mut parents = links.paragraphs.get(&m.key).cloned().unwrap_or_default();
    match table {
        "paragraphs" => {
            parents.push(key("paragraph", &parts[0]));
        }
        "entities" => {
            m.title = string(r, "name").to_owned();
        }
        "relations" | "deleted_relations" => {
            m.title = string(r, "predicate").to_owned();
            parents.extend(reference(r, "source_paragraph", "paragraph"));
            if table == "deleted_relations" {
                m.status = Status::Deleted;
            }
        }
        "paragraph_entities" | "paragraph_relations" | "episode_paragraphs" => {
            parents.extend(reference(r, "paragraph_hash", "paragraph"));
            for (f, k) in [
                ("entity_hash", "entity"),
                ("relation_hash", "relation"),
                ("episode_id", "episode"),
            ] {
                parents.extend(reference(r, f, k));
            }
        }
        "external_memory_refs" => {
            parents.extend(reference(r, "paragraph_hash", "paragraph"));
        }
        "episodes" => {
            m.title = string(r, "title").to_owned();
            m.text = string(r, "summary").to_owned();
            m.projection = Some(Kind::Memory);
            for field in ["parent_episode_id", "parent_id"] {
                if !r[field].is_null() {
                    parents.push(key("episode", &id(&r[field])?));
                }
            }
            if !r["parent_episode_ids_json"].is_null() {
                let ids = parsed(&r["parent_episode_ids_json"]);
                for value in ids
                    .as_array()
                    .ok_or_else(|| bad("invalid episode parent list"))?
                {
                    parents.push(key("episode", &id(value)?));
                }
            }
            for p in strings(&parsed(&r["evidence_ids_json"])) {
                parents.push(key("paragraph", &p));
            }
        }
        "fact_claims" => {
            m.title = string(r, "fact_key").to_owned();
            m.text = string(r, "value_text").to_owned();
            m.projection = Some(Kind::Memory);
            parents.extend(links.evidence.get(&parts[0]).into_iter().flatten().cloned());
            if m.status.available()
                && (string(r, "status") != "active"
                    || string(r, "polarity") != "positive"
                    || links.disputed.contains(&parts[0]))
            {
                m.status = Status::Frozen;
            }
        }
        "fact_evidence" => {
            parents.push(key("claim", &parts[0]));
            parents.push(evidence(r)?);
        }
        "fact_transitions" => {
            parents.extend(reference(r, "old_claim_id", "claim"));
            parents.extend(reference(r, "new_claim_id", "claim"));
            if !r["evidence_id"].is_null() && r["evidence_id"] != "" {
                parents.push(evidence(r)?);
            }
        }
        "person_profile_snapshots" => {
            m.actor = Some(id(&r["person_id"])?);
            m.title = "Imported profile claim".into();
            m.text = string(r, "profile_text").to_owned();
            m.projection = Some(Kind::Person);
            for (f, k) in [
                ("evidence_ids_json", "paragraph"),
                ("fact_claim_ids_json", "claim"),
            ] {
                for p in strings(&parsed(&r[f])) {
                    parents.push(key(k, &p));
                }
            }
        }
        "person_profile_overrides" | "person_profile_alias_overrides" => {
            m.actor = Some(parts[0].clone());
            parents.extend(links.people.get(&parts[0]).into_iter().flatten().cloned());
        }
        _ => return Err(bad("unsupported semantic table")),
    }
    if m.projection.is_some() && m.text.trim().is_empty() {
        m.projection = None;
    }
    parents.sort();
    parents.dedup();
    m.parents = parents;
    if origins.is_empty()
        && m.parents.is_empty()
        && table == "fact_claims"
        && string(r, "scope_type") == "person"
    {
        origins.push(Origin {
            key: key("person-scope", string(r, "scope_id")),
            audience: None,
        });
    }
    Ok(entry(m, origins))
}
fn image_entries(out: &mut Intake, v: &Value) -> Result<()> {
    let assets = objects(v, "assets")?
        .iter()
        .map(|x| (string(x, "asset_id"), x))
        .collect::<BTreeMap<_, _>>();
    let mut used = BTreeSet::new();
    for r in objects(v, "occurrences")? {
        let a = assets
            .get(string(r, "asset_id"))
            .ok_or_else(|| bad("image occurrence has no asset"))?;
        let hash = string(a, "content_hash");
        used.insert(hash);
        let mut m = material(
            key("image-occurrence", &id(&r["occurrence_id"])?),
            "image-occurrence",
            "Imported image",
            "Historical image occurrence",
            Some(Kind::Memory),
        );
        m.status = status(r);
        if !status(a).available() {
            m.status = status(a);
        }
        m.metadata = json!({"occurrence":keep_metadata(r),"asset":pick(a,&["asset_id","content_hash","mime_type","byte_size","width","height","status"])});
        m.image = Some(hash.into());
        m.source_time_ms = timestamp(&r["occurred_at"]);
        let mut e = entry(m, source_origins(&[r])?);
        if !out.images.contains_key(hash) {
            e.unresolved.push(key("image-bytes", hash));
        }
        out.entries.push(e);
    }
    for a in assets.values() {
        let h = string(a, "content_hash");
        if !used.contains(h) {
            out.note("orphan_image_asset", h);
        }
    }
    for (field, id_field, category) in [
        ("observations", "observation_id", "image-observation"),
        ("links", "link_id", "image-link"),
    ] {
        for r in objects(v, field)? {
            let observation = field == "observations";
            let description = string(r, "text");
            let mut m = material(
                key(category, &id(&r[id_field])?),
                category,
                if observation {
                    "Imported image description"
                } else {
                    "Image reference"
                },
                description,
                observation.then_some(Kind::Memory),
            );
            m.parents
                .push(key("image-occurrence", &id(&r["occurrence_id"])?));
            m.status = status(r);
            m.metadata = keep_metadata(r);
            m.source_time_ms = timestamp(&r["created_at"]);
            if observation {
                if !string(r, "superseded_by").is_empty()
                    || !matches!(string(r, "confirm_status"), "stated" | "confirmed")
                {
                    m.status = Status::Inactive;
                }
            } else {
                m.parents.push(key(
                    evidence_kind(string(r, "target_type")).unwrap_or("unresolved-target"),
                    &id(&r["target_id"])?,
                ));
            }
            out.entries
                .push(entry(m, source_origins(&[&parsed(&r["evidence_json"])])?));
        }
    }
    Ok(())
}
pub(super) fn collect(
    out: &mut Intake,
    knowledge: &Value,
    state: &Value,
    images: Option<&Value>,
) -> Result<()> {
    let tables = &state["tables"];
    gather_docs(out, knowledge, tables)?;
    if let Some(map) = tables.as_object() {
        let links = Links::gather(tables)?;
        let deleted = rows(tables, "deleted_relations")
            .iter()
            .map(|r| id(&r["hash"]))
            .collect::<Result<BTreeSet<_>>>()?;
        for &(name, cat, pk) in TABLES {
            for row in objects(tables, name)? {
                if name == "relations" && deleted.contains(&id(&row["hash"])?) {
                    continue;
                }
                out.entries.push(table_entry(name, cat, pk, row, &links)?);
            }
        }
        for name in map.keys() {
            if !TABLES.iter().any(|t| t.0 == name) {
                out.note("unknown_semantic_table", name);
            }
        }
    }
    if let Some(images) = images {
        image_entries(out, images)?;
    }
    let mut keys = BTreeSet::new();
    let unknown = unspecified(&out.source.sha256);
    for e in &mut out.entries {
        if !keys.insert(e.item.key.clone()) {
            return Err(bad("duplicate source object key"));
        }
        if e.origins.is_empty() && e.item.parents.is_empty() {
            e.origins.push(unknown.clone());
        }
    }
    for row in &mut out.entries {
        for parent in &row.item.parents {
            if !keys.contains(parent) {
                row.unresolved.push(parent.clone());
                out.source.notes.push(Note {
                    code: "missing_parent".into(),
                    subject: row.item.key.clone(),
                });
            }
        }
        if matches!(row.item.category.as_str(), "claim" | "profile" | "episode")
            && row.item.text.trim().is_empty()
        {
            out.source.notes.push(Note {
                code: "missing_semantic_text".into(),
                subject: row.item.key.clone(),
            });
        }
    }
    Ok(())
}
