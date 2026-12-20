//! Narrow read-only views of inherited evidence. An archive event alone
//! proves neither permission to read the underlying text nor participation.
use super::*;
use aionema_memory::learning::Kind;
use serde_json::Value;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArchiveProjection {
    pub event: String,
    pub category: String,
    pub title: String,
    pub body: String,
    /// Full transitive evidence. Recheck every event before using this view.
    pub evidence: Vec<String>,
    /// Native event IDs, never the source file's local identifiers.
    pub episode_parents: Vec<String>,
    /// Opaque archive references, distinct from authenticated account IDs.
    pub participants: Vec<String>,
    /// Original source clock, which may be an artifact creation timestamp.
    pub source_time_ms: Option<i64>,
    /// Explicit semantic dates only. Local SQLite DATETIME has no UTC offset.
    pub valid_from_ms: Option<i64>,
    pub valid_until_ms: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArchiveValue {
    Entity {
        name: String,
    },
    Triple {
        subject: String,
        predicate: String,
        object: String,
    },
}

/// Local graph annotations. These are not catalog entries. Never turn an
/// endpoint into an account identity, independent assertion or model input.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArchiveLink {
    pub event: String,
    pub evidence: Vec<String>,
    pub paragraphs: Vec<String>,
    pub value: ArchiveValue,
}

pub(super) fn verified(
    scope: &Scope,
    event: &str,
    namespace: &str,
    stored: &str,
) -> Result<Placed> {
    let row = checked_record(scope, event, namespace, stored)?;
    if !row.item.status.available() {
        return Err(StoreError::Format);
    }
    Ok(row)
}

// An administrator can inspect an unconfirmed record without admitting it
// into the semantic projection used for chat.
pub(super) fn checked_record(
    scope: &Scope,
    event: &str,
    namespace: &str,
    stored: &str,
) -> Result<Placed> {
    let row: Placed = serde_json::from_str(stored)?;
    let id = key(namespace, &row.item.key)?;
    if row.scope != *scope || event != format!("archive/{id}/{}", digest(&row)?) {
        return Err(StoreError::Format);
    }
    Ok(row)
}

fn seconds(value: &Value) -> Option<i64> {
    value
        .as_f64()
        .filter(|v| v.is_finite() && v.abs() < 9.22e15)
        .map(|v| (v * 1000.).round() as i64)
}

fn times(item: &Material) -> (Option<i64>, Option<i64>) {
    let m = &item.metadata;
    let (from, until) = match item.category.as_str() {
        "paragraph" => {
            let time = &m["time_meta"];
            (
                seconds(&time["event_time_start"]).or_else(|| seconds(&time["event_time"])),
                seconds(&time["event_time_end"]),
            )
        }
        "episode" => (
            seconds(&m["event_time_start"]).or_else(|| seconds(&m["event_time"])),
            seconds(&m["event_time_end"]),
        ),
        "claim" => (seconds(&m["valid_from"]), seconds(&m["valid_to"])),
        "image-occurrence" => (seconds(&m["occurrence"]["occurred_at"]), None),
        _ => (None, None),
    };
    if from.zip(until).is_some_and(|(a, b)| b <= a) {
        (None, None)
    } else {
        (from, until)
    }
}

fn participants(namespace: &str, item: &Material) -> Result<Vec<String>> {
    let mut ids = BTreeSet::new();
    if let Some(actor) = &item.actor {
        ids.insert(format!("archived/{}", key(namespace, actor)?));
    }
    for source in [&item.metadata, &item.metadata["metadata"]] {
        for field in ["person_ids", "participants_json", "participants"] {
            if let Some(items) = source[field].as_array() {
                for (ordinal, participant) in items.iter().enumerate() {
                    let confirmed_id = if field == "person_ids" {
                        participant
                    } else {
                        &participant["person_id"]
                    };
                    let reference = match confirmed_id {
                        Value::String(s) if !s.trim().is_empty() => key(namespace, s)?,
                        Value::Number(n) if n.is_i64() || n.is_u64() => {
                            key(namespace, &n.to_string())?
                        }
                        // Bare participant names must never link two accounts.
                        _ if participant.as_str().is_some_and(|s| !s.trim().is_empty()) => {
                            digest(&(namespace, &item.key, field, ordinal, participant))?
                        }
                        _ => continue,
                    };
                    ids.insert(format!("archived/{reference}"));
                }
            }
        }
    }
    Ok(ids.into_iter().collect())
}

/// Enrich an already authorized, current catalog item inside the host's read
/// transaction. The caller still checks source permissions, audience and the
/// complete evidence at disclosure. A manual revision uses its own text.
/// Individually reviewed messages use their separate reviewed projection.
pub fn semantic_projection(db: &Connection, item: &Learned) -> Result<Option<ArchiveProjection>> {
    let Some(event) = item.evidence.first().filter(|e| e.starts_with("archive/")) else {
        return Ok(None);
    };
    if item.version != 1 || !matches!(item.basis, Basis::Inherited | Basis::Continued) {
        return Ok(None);
    }
    let scope = serde_json::to_string(&item.scope)?;
    let stored: Option<(String, String)> = db
        .query_row(
            "SELECT namespace,record FROM archive_objects WHERE event=?1 AND scope=?2
         AND status IN ('active','protected')",
            params![event, scope],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((namespace, stored)) = stored else {
        return Ok(None);
    };
    let row = verified(&item.scope, event, &namespace, &stored)?;
    let material = &row.item;
    if material.projection != Some(item.kind)
        || item.label != material.title
        || item.detail != material.text
        || item.detail.trim().is_empty()
        || item.id != format!("archive-{}", key(&namespace, &material.key)?)
        || item.speaker != archive_speaker(&namespace, material, &row.mapped_actor)?
        || item.evidence.len() != material.parents.len() + 1
        || (item.basis == Basis::Continued && material.category != "legacy-message")
    {
        return Ok(None);
    }
    let mut episode_parents = Vec::new();
    let mut evidence = item.evidence.clone();
    let mut visited = BTreeSet::from([event.clone()]);
    let mut queue = std::collections::VecDeque::from([(true, material.parents.clone())]);
    while let Some((direct, parents)) = queue.pop_front() {
        for (index, parent) in parents.iter().enumerate() {
            let hash = key(&namespace, parent)?;
            let found: Option<(String, String)> = db.query_row(
                "SELECT event,record FROM archive_objects WHERE key_hash=?1 AND namespace=?2 AND scope=?3 AND status IN ('active','protected')",
                params![hash, namespace, scope], |r| Ok((r.get(0)?,r.get(1)?)),
            ).optional()?;
            let Some((native, stored)) = found else {
                return Ok(None);
            };
            if direct && item.evidence[index + 1] != native {
                return Ok(None);
            }
            if !visited.insert(native.clone()) {
                continue;
            }
            let source = verified(&item.scope, &native, &namespace, &stored)?.item;
            if source.key != *parent {
                return Ok(None);
            }
            if direct && material.category == "episode" && source.category == "episode" {
                episode_parents.push(native.clone());
            }
            if !direct {
                evidence.push(native);
            }
            if evidence.len() > 4096 {
                return Ok(None);
            }
            if !source.parents.is_empty() {
                queue.push_back((false, source.parents));
            }
        }
    }
    let (valid_from_ms, valid_until_ms) = times(material);
    Ok(Some(ArchiveProjection {
        event: event.clone(),
        category: material.category.clone(),
        title: item.label.clone(),
        body: item.detail.clone(),
        evidence,
        participants: participants(&namespace, material)?,
        episode_parents,
        valid_from_ms,
        valid_until_ms,
        source_time_ms: material.source_time_ms,
    }))
}

fn value(item: &Material) -> Option<ArchiveValue> {
    let m = &item.metadata;
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match item.category.as_str() {
        "extracted-entity" => Some(ArchiveValue::Entity {
            name: text(&m["value"])?,
        }),
        "entity" => Some(ArchiveValue::Entity {
            name: text(&m["name"])?,
        }),
        "extracted-triple" if m["value"].as_array()?.len() == 3 => Some(ArchiveValue::Triple {
            subject: text(&m["value"][0])?,
            predicate: text(&m["value"][1])?,
            object: text(&m["value"][2])?,
        }),
        "relation" => Some(ArchiveValue::Triple {
            subject: text(&m["subject"])?,
            predicate: text(&m["predicate"])?,
            object: text(&m["object"])?,
        }),
        _ => None,
    }
}

/// Read the restricted local graph in one scope. Both the annotation and
/// every supporting paragraph must be visible to the current recipient.
/// Names alone never join rows, namespaces or conversations.
pub fn semantic_links(
    db: &Connection,
    scope: &Scope,
    mut permits: impl FnMut(&str) -> bool,
) -> Result<Vec<ArchiveLink>> {
    let mut query = db.prepare(
        "SELECT event,namespace,record FROM archive_objects WHERE scope=?1
         AND status IN ('active','protected')
         AND json_extract(record,'$.item.category') IN
           ('paragraph','extracted-entity','extracted-triple','relation','entity')
         ORDER BY rowid",
    )?;
    let mut rows = query.query([serde_json::to_string(scope)?])?;
    let mut paragraphs = BTreeMap::new();
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let event: String = row.get(0)?;
        if !permits(&event) {
            continue;
        }
        let namespace: String = row.get(1)?;
        let stored: String = row.get(2)?;
        let item = verified(scope, &event, &namespace, &stored)?.item;
        if item.category == "paragraph"
            && item.projection == Some(Kind::Memory)
            && !item.text.trim().is_empty()
            && item.parents.is_empty()
        {
            paragraphs.insert(key(&namespace, &item.key)?, event);
        } else if !item.parents.is_empty() && item.projection.is_none() {
            if let Some(value) = value(&item) {
                pending.push((event, namespace, item.parents, value));
            }
        }
    }
    let mut links = Vec::new();
    for (event, namespace, parents, value) in pending {
        let mut sources = Vec::new();
        for parent in &parents {
            if let Some(id) = paragraphs.get(&key(&namespace, parent)?) {
                sources.push(id.clone());
            }
        }
        if sources.len() == parents.len() {
            let mut evidence = vec![event.clone()];
            evidence.extend(sources.iter().cloned());
            links.push(ArchiveLink {
                event,
                evidence,
                paragraphs: sources,
                value,
            });
        }
    }
    Ok(links)
}
