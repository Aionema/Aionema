//! Offline adapter for the fixed MaiBot primary database. Keys name the upstream table and primary key.
mod knowledge;
mod media;
mod plain;
mod sql;
#[cfg(test)]
mod tests;
use super::*;
use crate::bundle::string;
use sql::Snapshot;

pub(super) const DATABASE: &str = "data/MaiBot.db";
const TABLES: &[&str] = &[
    "chat_migration_copies",
    "chat_sessions",
    "mai_messages",
    "expressions",
    "jargons",
    "images",
    "person_info",
    "individuals",
];
const MAX_LINKS: usize = 256;
type Sessions = BTreeMap<String, Value>;

fn source_key(table: &str, id: &str) -> String {
    format!("instance/{table}/{id}")
}
fn record(
    row: &Value,
    table: &str,
    category: &str,
    title: &str,
    text: &str,
    kind: Kind,
) -> Result<Material> {
    let id = if table == "individuals" {
        row["individual_id"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 255)
            .ok_or_else(|| bad("invalid individual identifier"))?
            .to_owned()
    } else {
        row["id"]
            .as_i64()
            .ok_or_else(|| bad("invalid SQLite row identity"))?
            .to_string()
    };
    let mut m = material(source_key(table, &id), category, title, text, Some(kind));
    m.status = Status::Frozen;
    m.metadata = row.clone();
    m.metadata["source_path"] = json!(DATABASE);
    m.metadata["table"] = json!(table);
    m.metadata["row_id"] = if table == "individuals" {
        row["individual_id"].clone()
    } else {
        row["id"].clone()
    };
    Ok(m)
}
pub(super) fn room_name(value: &str) -> Option<String> {
    let value: String = value
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(64)
        .collect();
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

pub(super) fn chat_title(audience: &Audience, data: &Value) -> Option<String> {
    match audience {
        Audience::Group => room_name(string(data, "group_name")),
        Audience::Direct if data["direction"] != "outbound" => {
            room_name(string(data, "user_cardname"))
                .or_else(|| room_name(string(data, "user_nickname")))
        }
        Audience::Direct => None,
    }
}

fn session_origin(s: &Value) -> Option<Origin> {
    let session = string(s, "session_id");
    let platform = string(s, "platform");
    let group = string(s, "group_id");
    let user = string(s, "user_id");
    if session.trim().is_empty()
        || platform.trim().is_empty()
        || group.is_empty() == user.is_empty()
    {
        return None;
    }
    let (a, t, room) = if group.is_empty() {
        (Audience::Direct, "direct", user)
    } else {
        (Audience::Group, "group", group)
    };
    let parts = [
        session,
        platform,
        string(s, "account_id"),
        string(s, "scope"),
        t,
        room,
    ];
    if room.trim().is_empty()
        || parts
            .iter()
            .any(|s| s.len() > 255 || s.chars().any(char::is_control))
    {
        return None;
    }
    Some(Origin {
        key: composite("chat", &parts),
        audience: Some(a),
    })
}
fn origins(sessions: &Sessions, id: &str) -> Vec<Origin> {
    sessions
        .get(id)
        .and_then(session_origin)
        .into_iter()
        .collect()
}

// SQLAlchemy stores naive local DATETIME strings. Keep their precision and leave the Unix time absent.
fn local_datetime(v: &Value) -> bool {
    let Some(s) = v.as_str() else { return false };
    let b = s.as_bytes();
    if b.len() < 19
        || b.len() > 26
        || !s.is_ascii()
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b' ' | b'T')
        || b[13] != b':'
        || b[16] != b':'
    {
        return false;
    }
    if b.len() > 19 && (b.len() == 20 || b[19] != b'.' || !b[20..].iter().all(u8::is_ascii_digit)) {
        return false;
    }
    let num = |a: usize, z: usize| {
        if b[a..z].iter().all(u8::is_ascii_digit) {
            s[a..z].parse::<u32>().ok()
        } else {
            None
        }
    };
    let (Some(year), Some(month), Some(day), Some(hour), Some(min), Some(sec)) = (
        num(0, 4),
        num(5, 7),
        num(8, 10),
        num(11, 13),
        num(14, 16),
        num(17, 19),
    ) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    year > 0 && day > 0 && day <= days && hour < 24 && min < 60 && sec < 60
}

#[derive(Default)]
struct Evidence {
    messages: BTreeMap<(String, String), Vec<(String, bool)>>,
    actors: BTreeMap<(String, String), BTreeMap<String, Origin>>,
}
fn message(
    out: &mut Intake,
    sessions: &Sessions,
    evidence: &mut Evidence,
    mut r: Value,
    current: bool,
    source_conflict: Option<&str>,
) -> Result<()> {
    let mut raw = r
        .as_object_mut()
        .unwrap()
        .remove("raw_content")
        .unwrap_or(Value::Null);
    let flattened = r
        .as_object_mut()
        .unwrap()
        .remove("processed_plain_text")
        .unwrap_or(Value::Null);
    let raw_text = string(&raw, "text");
    let rendered = flattened.as_str().unwrap_or("");
    let raw_supported = raw["plain"] == true && !raw_text.trim().is_empty();
    let (text, field) = if raw_supported {
        (raw_text, "raw_content")
    } else if !rendered.trim().is_empty() {
        (rendered, "processed_plain_text")
    } else if !raw_text.trim().is_empty() {
        (raw_text, "raw_text_components")
    } else {
        // The archive requires nonempty text. A type marker carries no
        // interpretation of the image and never qualifies as a receipt.
        let marker = match raw["media"][0]["type"].as_str() {
            Some("image") => "[image]",
            Some("emoji") => "[emoji]",
            _ => "[unavailable message]",
        };
        (marker, "placeholder")
    };
    let mut m = record(
        &r,
        "mai_messages",
        "legacy-message",
        "Imported chat message",
        text,
        Kind::Memory,
    )?;
    if !raw_supported && raw["media"].as_array().is_none_or(Vec::is_empty) {
        out.note("unmapped_message_payload", &m.key);
    }
    if field == "placeholder" {
        out.note("missing_message_text", &m.key);
    }
    let session = sessions
        .get(string(&r, "session_id"))
        .filter(|s| !s.is_null());
    let scope = session.and_then(session_origin);
    let sender = string(&r, "user_id");
    let acct = string(&r, "account_id");
    let session_account = session.map(|s| string(s, "account_id")).unwrap_or("");
    let sent = !sender.is_empty() && (sender == acct || sender == session_account);
    let wrong_route = session.is_some_and(|s| {
        string(&r, "platform") != string(s, "platform")
            || acct != string(s, "account_id")
            || string(&r, "scope") != string(s, "scope")
            || string(&r, "group_id") != string(s, "group_id")
            || string(s, "group_id").is_empty() && !sent && sender != string(s, "user_id")
    });
    let receipt = if source_conflict.is_some() || wrong_route || sent && !r["received_at"].is_null()
    {
        "conflict"
    } else if sent {
        "outbound"
    } else if r["received_at"].is_null() {
        "missing"
    } else if !local_datetime(&r["received_at"]) || !local_datetime(&r["timestamp"]) {
        "invalid_time"
    } else if !current
        || scope.is_none()
        || acct.is_empty()
        || sender.is_empty()
        || string(&r, "message_id").is_empty()
    {
        "unverified_route"
    } else if !raw_supported {
        "unverified_content"
    } else if !rendered.is_empty() && text != rendered {
        "conflict"
    } else {
        "received"
    };
    // Historical content can be recalled even when the platform did not log
    // receipt. Keep the original direction and timestamps as separate evidence.
    m.status = if scope.is_some() && !wrong_route && source_conflict.is_none() {
        Status::Active
    } else {
        Status::Frozen
    };
    m.actor = (!sender.is_empty()).then(|| composite("actor", &[string(&r, "platform"), sender]));
    m.metadata["receipt_evidence"] = json!(receipt);
    if receipt != "received" && m.status == Status::Active {
        m.metadata["imported_history"] = json!(true);
    }
    m.metadata["direction"] = json!(if sent {
        "outbound"
    } else if receipt == "received" {
        "inbound"
    } else {
        "unknown"
    });
    if !rendered.is_empty() && text != rendered {
        m.metadata["processed_plain_text"] = json!(rendered);
    }
    if raw["media"].as_array().is_some_and(|v| !v.is_empty()) {
        m.metadata["media_refs"] = raw["media"].take();
    }
    m.metadata["raw_content"] = if raw.is_null() {
        Value::Null
    } else {
        json!({"sha256":raw["sha256"],"bytes":raw["bytes"],"text_components_decoded":raw_supported})
    };
    m.metadata["text_field"] = json!(field);
    let lookup = (
        string(&r, "platform").to_owned(),
        string(&r, "message_id").to_owned(),
    );
    // Missing upstream message IDs are not shared evidence identities.
    if !lookup.0.trim().is_empty() && !lookup.1.trim().is_empty() {
        evidence
            .messages
            .entry(lookup)
            .or_default()
            .push((m.key.clone(), receipt == "received"));
    }
    if let Some(o) = scope
        .as_ref()
        .filter(|_| source_conflict.is_none() && !wrong_route && !sent && !sender.is_empty())
    {
        evidence
            .actors
            .entry((string(&r, "platform").into(), sender.into()))
            .or_default()
            .insert(o.key.clone(), o.clone());
    }
    let mut e = entry(m, scope.into_iter().collect());
    if let Some(reason) = source_conflict {
        e.unresolved.push(reason.into());
    }
    if wrong_route {
        e.unresolved.push("conflicting_session_route".into());
    }
    if e.origins.is_empty() {
        e.unresolved.push("missing_or_ambiguous_session".into());
    }
    out.entries.push(e);
    Ok(())
}
fn jargon(out: &mut Intake, sessions: &Sessions, evidence: &Evidence, r: Value) -> Result<()> {
    let mut m = record(
        &r,
        "jargons",
        "legacy-jargon",
        "Imported jargon",
        string(&r, "meaning"),
        Kind::Jargon,
    )?;
    let mut rooms = BTreeSet::new();
    let mut unknown = false;
    let scope_kind = string(&r, "scope_kind");
    if scope_kind == "chat" {
        rooms.insert(string(&r, "scope_id").to_owned());
    }
    for (field, object) in [("session_id_dict", true), ("contributing_chats", false)] {
        if r[field].is_null() {
            continue;
        }
        let parsed = crate::bundle::parsed(&r[field]);
        if object {
            if let Some(obj) = parsed.as_object() {
                rooms.extend(obj.keys().cloned());
            } else {
                unknown = true;
            }
        } else if let Some(list) = parsed.as_array() {
            for v in list {
                if let Some(id) = v.as_str() {
                    rooms.insert(id.into());
                } else {
                    unknown = true;
                }
            }
        } else {
            unknown = true;
        }
    }
    if rooms.len() > MAX_LINKS {
        return Err(bad("too many jargon source sessions"));
    }
    let mut scopes = vec![];
    for id in rooms {
        if let Some(o) = sessions.get(&id).and_then(session_origin) {
            scopes.push(o);
        } else {
            unknown = true;
        }
    }
    let mut refs = BTreeSet::new();
    let mut confirmed = true;
    let groups = crate::bundle::parsed(&r["evidence_messages"]);
    if let Some(groups) = groups.as_array() {
        for group in groups {
            let Some(items) = group.as_array() else {
                confirmed = false;
                continue;
            };
            if items.is_empty() {
                confirmed = false;
            }
            for item in items {
                if item.as_object().is_none_or(|o| {
                    o.len() != 2 || !o.contains_key("platform") || !o.contains_key("message_id")
                }) {
                    confirmed = false;
                }
                let platform = string(item, "platform");
                let id = string(item, "message_id");
                let found = evidence.messages.get(&(platform.into(), id.into()));
                if let Some([one]) = found.map(Vec::as_slice) {
                    refs.insert(one.0.clone());
                    confirmed &= one.1;
                } else {
                    confirmed = false;
                }
                if refs.len() > MAX_LINKS {
                    return Err(bad("too many jargon evidence references"));
                }
            }
        }
    } else {
        confirmed = false;
    }
    // Review needs the resolved source rows. Unrecognized payload fields may contain excerpts.
    m.metadata
        .as_object_mut()
        .expect("row metadata")
        .remove("evidence_messages");
    m.parents = refs.into_iter().collect();
    m.metadata["message_evidence_verified"] = json!(confirmed && !m.parents.is_empty());
    if r["archived"] == 1 || r["is_jargon"] == 0 {
        m.status = Status::Inactive;
    } else if confirmed
        && r["archived"] == 0
        && !m.parents.is_empty()
        && !unknown
        && scope_kind == "chat"
        && scopes.len() == 1
        && r["is_jargon"] == 1
        && !m.text.trim().is_empty()
    {
        m.status = Status::Active;
        m.title = string(&r, "content").into();
    }
    let mut e = entry(m, scopes);
    if unknown {
        e.unresolved.push("unresolved_contributing_session".into());
    }
    out.entries.push(e);
    Ok(())
}

pub(super) fn scan(
    bytes: &[u8],
    current: bool,
    max_rows: usize,
    file: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
) -> Result<Intake> {
    let mut out = Intake::new(sha(bytes), "maibot-instance-db", 1);
    let mut db = Snapshot::open(bytes, &mut out, max_rows)?;
    project(&mut db, out, current, file, &mut |_, _| {})
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Window {
    pub total: usize,
    pub scanned: usize,
    pub limit: usize,
    pub truncated: bool,
}

pub(super) fn scan_private(
    dir: tempfile::TempDir,
    digest: String,
    current: bool,
    limit: usize,
) -> Result<(Intake, Window)> {
    scan_private_with_progress(dir, digest, current, limit, &mut |_, _| {})
}

pub(super) fn scan_private_with_progress(
    dir: tempfile::TempDir,
    digest: String,
    current: bool,
    limit: usize,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(Intake, Window)> {
    let mut out = Intake::new(digest, "maibot-instance-db", 1);
    let mut db = Snapshot::open_private(
        dir,
        &mut out,
        usize::MAX,
        Some(Window {
            limit,
            ..Window::default()
        }),
    )?;
    let result = project(&mut db, out, current, |_| Ok(None), progress)?;
    Ok((result, db.sample.ok_or(Error::Zip)?))
}

fn project(
    db: &mut Snapshot,
    mut out: Intake,
    current: bool,
    file: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Intake> {
    let before = out.source.notes.len();
    let mut copies = BTreeMap::new();
    for r in db.rows(
        &mut out,
        "chat_migration_copies",
        &["id", "table_name", "target_key", "origin", "target"],
        &[],
    )? {
        let table = string(&r, "table_name");
        let id = string(&r, "target_key");
        if matches!(table, "mai_messages" | "expressions" | "jargons") && !id.is_empty() {
            copies.insert(source_key(table, id), r);
        }
    }
    let checked_copy_ledger = before == out.source.notes.len();
    let mut sessions = Sessions::new();
    for r in db.rows(
        &mut out,
        "chat_sessions",
        &["id", "session_id", "platform"],
        &[
            "group_id",
            "user_id",
            "scope",
            "account_id",
            "group_name",
            "user_nickname",
            "user_cardname",
        ],
    )? {
        // A non-unique route cannot authorize a message. Keep the rest of the
        // database usable and never choose between collisions by row order.
        sessions
            .entry(string(&r, "session_id").to_owned())
            .and_modify(|first| *first = Value::Null)
            .or_insert(r);
    }
    let mut evidence = Evidence::default();
    db.visit_rows(
        &mut out,
        "mai_messages",
        &[
            "id",
            "message_id",
            "platform",
            "user_id",
            "session_id",
            "timestamp",
        ],
        &[
            "group_id",
            "account_id",
            "scope",
            "received_at",
            "reply_to",
            "group_name",
            "user_cardname",
            "user_nickname",
            "processed_plain_text",
            "raw_content",
        ],
        progress,
        |out, r, duplicate| {
            let key = source_key("mai_messages", &r["id"].to_string());
            let conflict = if copies.contains_key(&key) {
                Some("upstream_chat_migration_copy")
            } else if duplicate {
                Some("duplicate_source_message")
            } else {
                None
            };
            message(
                out,
                &sessions,
                &mut evidence,
                r,
                current && checked_copy_ledger,
                conflict,
            )
        },
    )?;
    // SQLite IDs are insertion order, which can differ from conversation
    // order. Keep the upstream local timestamp intact, even without an offset.
    out.entries.sort_by_cached_key(|row| {
        let metadata = &row.item.metadata;
        let timestamp = &metadata["timestamp"];
        let mut order = [u8::MAX; 26];
        if local_datetime(timestamp) {
            let bytes = string(metadata, "timestamp").as_bytes();
            order = [b'0'; 26];
            order[..bytes.len()].copy_from_slice(bytes);
            order[10] = b' ';
            order[19] = b'.';
        }
        (order, metadata["row_id"].as_i64())
    });
    if db.sample.is_some() {
        let mut rooms = serde_json::Map::new();
        let mut fallback = Vec::new();
        for session in sessions.values() {
            let Some(origin) = session_origin(session) else {
                continue;
            };
            let Some(audience) = origin.audience else {
                continue;
            };
            if let Some(name) = chat_title(&audience, session) {
                rooms.insert(origin.key, Value::String(name));
            } else {
                let id = if audience == Audience::Group {
                    "group_id"
                } else {
                    "user_id"
                };
                fallback.push((origin.key, string(session, id)));
            }
        }
        // Fill missing session names from the most recent matching message.
        // Outgoing names and unresolved routes never identify a direct peer.
        for entry in out.entries.iter().rev() {
            let [origin] = entry.origins.as_slice() else {
                continue;
            };
            if !entry.unresolved.is_empty() || rooms.contains_key(&origin.key) {
                continue;
            }
            if let Some(title) = origin
                .audience
                .as_ref()
                .and_then(|a| chat_title(a, &entry.item.metadata))
            {
                rooms.insert(origin.key.clone(), Value::String(title));
            }
        }
        for (key, id) in fallback {
            if let Some(label) = room_name(id) {
                rooms.entry(key).or_insert(Value::String(label));
            }
        }
        // Available to both the local birth preview and the ordinary picker.
        out.source.manifest["rooms"] = Value::Object(rooms);
    }
    if db.sample.is_some_and(|window| window.truncated) {
        // Partial histories cannot establish complete provenance for derived
        // tables, including jargon with evidence outside the selected window.
        return Ok(out);
    }
    for r in db.rows(
        &mut out,
        "expressions",
        &["id", "situation", "style"],
        &[
            "session_id",
            "checked",
            "modified_by",
            "last_active_time",
            "create_time",
            "count",
        ],
    )? {
        let m = record(
            &r,
            "expressions",
            "legacy-expression",
            "Imported expression",
            string(&r, "style"),
            Kind::Expression,
        )?;
        out.entries
            .push(entry(m, origins(&sessions, string(&r, "session_id"))));
    }
    for r in db.rows(
        &mut out,
        "jargons",
        &["id", "content", "meaning"],
        &[
            "archived",
            "count",
            "is_jargon",
            "scope_kind",
            "scope_id",
            "is_global",
            "baseline_id",
            "session_id_dict",
            "evidence_messages",
            "contributing_chats",
            "created_timestamp",
            "updated_timestamp",
            "revision",
            "created_by",
        ],
    )? {
        jargon(&mut out, &sessions, &evidence, r)?;
    }
    knowledge::people(db, &mut out, &evidence)?;
    media::inventory(db, &mut out, file)?;
    for e in &mut out.entries {
        if let Some(copy) = copies.get(&e.item.key) {
            e.item.metadata["upstream_copy"] =
                json!({"origin":copy["origin"],"target":copy["target"],"ledger_row":copy["id"]});
            if e.item.category != "legacy-message" {
                e.item.status = Status::Frozen;
                e.unresolved.push("upstream_chat_migration_copy".into());
            }
        }
    }
    out.note(
        "source_time_basis",
        "SQLite DATETIME values use upstream local time without a UTC offset",
    );
    out.note("inventory_only_columns","message additional_config, quoted and forwarded payloads, expression excerpts and unrecognized individual profile fields");
    Ok(out)
}
