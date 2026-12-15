//! Offline adapter for the fixed MaiBot primary database. Keys name the upstream table and primary key.
mod plain;
mod sql;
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
fn session_origin(s: &Value) -> Option<Origin> {
    let session = string(s, "session_id");
    let platform = string(s, "platform");
    let group = string(s, "group_id");
    let user = string(s, "user_id");
    if session.is_empty() || platform.is_empty() || group.is_empty() == user.is_empty() {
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
    if parts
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
    let raw = r
        .as_object_mut()
        .unwrap()
        .remove("raw_content")
        .unwrap_or(Value::Null);
    let flattened = r
        .as_object_mut()
        .unwrap()
        .remove("processed_plain_text")
        .unwrap_or(Value::Null);
    let original = raw["text"].as_str();
    let rendered = flattened.as_str().unwrap_or("");
    let text = original.unwrap_or(rendered);
    let mut m = record(
        &r,
        "mai_messages",
        "legacy-message",
        "Imported chat message",
        text,
        Kind::Memory,
    )?;
    let raw_supported = original.is_some();
    if !raw_supported {
        out.note("unmapped_message_payload", &m.key);
    }
    if text.trim().is_empty() {
        out.note("missing_message_text", &m.key);
        return Ok(());
    }
    if text.len() > 256 * 1024 {
        return Err(bad("SQLite message exceeds 256 KiB"));
    }
    let session = sessions.get(string(&r, "session_id"));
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
    } else if !raw_supported || !rendered.is_empty() && text != rendered {
        "conflict"
    } else {
        "received"
    };
    m.status = if receipt == "received" {
        Status::Active
    } else {
        Status::PendingReview
    };
    m.actor = (!sender.is_empty()).then(|| composite("actor", &[string(&r, "platform"), sender]));
    m.metadata["receipt_evidence"] = json!(receipt);
    m.metadata["direction"] = json!(if sent {
        "outbound"
    } else if receipt == "received" {
        "inbound"
    } else {
        "unknown"
    });
    m.metadata["raw_content"] = if raw.is_null() {
        Value::Null
    } else {
        json!({"sha256":raw["sha256"],"bytes":raw["bytes"],"text_components_decoded":raw_supported})
    };
    m.metadata["text_field"] = json!(if raw_supported {
        "raw_content"
    } else {
        "processed_plain_text"
    });
    let lookup = (
        string(&r, "platform").to_owned(),
        string(&r, "message_id").to_owned(),
    );
    evidence
        .messages
        .entry(lookup)
        .or_default()
        .push((m.key.clone(), receipt == "received"));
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
    if r["archived"] == 1 {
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

fn image_path(s: &str) -> bool {
    let path = s
        .strip_prefix("data/emoji/")
        .or_else(|| s.strip_prefix("data/image/"))
        .or_else(|| s.strip_prefix("data/images/"));
    path.is_some_and(|p| {
        !p.is_empty()
            && p.len() <= 1024
            && !p.contains(['\\', ':'])
            && !p.chars().any(char::is_control)
            && p.split('/').all(|v| !matches!(v, "" | "." | ".."))
            && matches!(
                p.rsplit_once('.')
                    .map(|x| x.1.to_ascii_lowercase())
                    .as_deref(),
                Some("png" | "jpg" | "jpeg" | "gif" | "webp")
            )
    })
}

pub(super) fn scan(
    bytes: &[u8],
    current: bool,
    max_rows: usize,
    file: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
) -> Result<Intake> {
    let mut out = Intake::new(sha(bytes), "maibot-instance-db", 1);
    let mut db = Snapshot::open(bytes, &mut out, max_rows)?;
    project(&mut db, out, current, file)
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
    let mut out = Intake::new(digest, "maibot-instance-db", 1);
    let mut db = Snapshot::open_private(
        dir,
        &mut out,
        50_000,
        Some(Window {
            limit,
            ..Window::default()
        }),
    )?;
    let result = project(&mut db, out, current, |_| Ok(None))?;
    Ok((result, db.sample.ok_or(Error::Zip)?))
}

fn project(
    db: &mut Snapshot,
    mut out: Intake,
    current: bool,
    mut file: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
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
        &["group_id", "user_id", "scope", "account_id"],
    )? {
        if sessions
            .insert(string(&r, "session_id").to_owned(), r)
            .is_some()
        {
            return Err(bad("duplicate source session identifier"));
        }
    }
    let mut evidence = Evidence::default();
    let messages = db.rows(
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
            "processed_plain_text",
            "raw_content",
        ],
    )?;
    let identity = |r: &Value| {
        ["session_id", "platform", "account_id", "message_id"].map(|f| string(r, f).to_owned())
    };
    let mut seen = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    for r in &messages {
        let id = identity(r);
        if !seen.insert(id.clone()) {
            ambiguous.insert(id);
        }
    }
    if let Some(first) = messages.first() {
        db.check_older(first, &seen, &mut ambiguous)?;
    }
    drop(seen);
    for r in messages {
        let key = source_key("mai_messages", &r["id"].to_string());
        let conflict = if copies.contains_key(&key) {
            Some("upstream_chat_migration_copy")
        } else if ambiguous.contains(&identity(&r)) {
            Some("duplicate_source_message")
        } else {
            None
        };
        message(
            &mut out,
            &sessions,
            &mut evidence,
            r,
            current && checked_copy_ledger,
            conflict,
        )?;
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
            "is_jargon",
            "scope_kind",
            "scope_id",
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
    let mut members: BTreeMap<String, BTreeMap<String, Origin>> = BTreeMap::new();
    for r in db.rows(
        &mut out,
        "person_info",
        &["id", "platform", "user_id", "person_id"],
        &[
            "individual_id",
            "user_nickname",
            "person_name",
            "is_known",
            "first_known_time",
            "last_known_time",
        ],
    )? {
        let mut m = record(
            &r,
            "person_info",
            "legacy-person",
            "Imported account claim",
            string(&r, "user_nickname"),
            Kind::Person,
        )?;
        m.actor = Some(composite(
            "actor",
            &[string(&r, "platform"), string(&r, "user_id")],
        ));
        let acct = (
            string(&r, "platform").to_owned(),
            string(&r, "user_id").to_owned(),
        );
        let scopes = evidence.actors.get(&acct).cloned().unwrap_or_default();
        members
            .entry(string(&r, "individual_id").into())
            .or_default()
            .extend(scopes.clone());
        out.entries.push(entry(m, scopes.into_values().collect()));
    }
    for r in db.rows(
        &mut out,
        "individuals",
        &["individual_id", "display_name"],
        &["created_at", "is_known"],
    )? {
        let m = record(
            &r,
            "individuals",
            "legacy-individual",
            "Imported individual claim",
            string(&r, "display_name"),
            Kind::Person,
        )?;
        out.entries.push(entry(
            m,
            members
                .remove(string(&r, "individual_id"))
                .unwrap_or_default()
                .into_values()
                .collect(),
        ));
    }
    let mut resource_bytes = 0usize;
    for r in db.rows(
        &mut out,
        "images",
        &["id", "image_hash", "full_path", "description"],
        &[
            "image_type",
            "is_registered",
            "is_banned",
            "is_locked",
            "no_file_flag",
            "record_time",
            "register_time",
            "last_used_time",
        ],
    )? {
        let mut m = record(
            &r,
            "images",
            "legacy-image",
            "Imported image description",
            string(&r, "description"),
            Kind::Sticker,
        )?;
        if r["is_banned"] == 1 {
            m.status = Status::Inactive;
        }
        let path = string(&r, "full_path");
        let hash = string(&r, "image_hash");
        let issue = if !image_path(path) {
            Some("unsupported_image_path")
        } else if r["no_file_flag"] == 1 {
            Some("upstream_missing_image")
        } else if let Some(data) = file(path)? {
            resource_bytes = resource_bytes
                .checked_add(data.len())
                .filter(|n| *n <= 64 * 1024 * 1024)
                .ok_or_else(|| bad("SQLite image resources exceed 64 MiB"))?;
            if sha(&data) != hash {
                Some("image_digest_mismatch")
            } else if aionema_runtime::store::archive::validate_image(&data).is_err() {
                Some("unsupported_image_bytes")
            } else {
                m.image = Some(hash.into());
                out.images.insert(hash.into(), data);
                None
            }
        } else {
            Some("missing_image_resource")
        };
        let mut e = entry(m, vec![]);
        if let Some(code) = issue {
            out.note(code, &e.item.key);
            e.unresolved.push(code.into());
        }
        out.entries.push(e);
    }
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
    out.note("inventory_only_columns","message additional_config, non-text MessagePack components, expression excerpts and individual profile_sources_json");
    Ok(out)
}
