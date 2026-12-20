//! MaiBot WebUI personality and learning exchange formats.
use super::*;
use aionema_life::persona::Persona;
use serde::Deserialize;
use serde_json::Number;

const PERSONA_LIMIT: usize = 65_536;
const JSON_LIMIT: usize = 32 * 1024 * 1024;
const FIELDS: &[&str] = &[
    "name",
    "personality",
    "behavior_style",
    "reply_style",
    "group_chat_prompt",
    "private_chat_prompts",
    "multiple_reply_style",
    "multiple_probability",
];

fn trim_js(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    name: String,
    personality: String,
    behavior_style: String,
    reply_style: String,
    group_chat_prompt: String,
    private_chat_prompts: String,
    #[serde(default)]
    multiple_reply_style: Vec<String>,
    #[serde(default = "zero")]
    multiple_probability: Number,
}
fn zero() -> Number {
    0.into()
}

fn persona(raw: &Value) -> Result<Persona> {
    let v: Profile = serde_json::from_value(raw.clone())
        .map_err(|_| bad("invalid fields in personality profile"))?;
    let name = trim_js(&v.name);
    if name.is_empty()
        || v.multiple_probability
            .as_f64()
            .is_none_or(|n| !(0.0..=1.0).contains(&n))
    {
        return Err(bad("invalid persona name or alternative style probability"));
    }
    Ok(Persona {
        name: name.to_owned(),
        description: v.personality,
        behavior: v.behavior_style,
        style: v.reply_style,
        group_guidance: v.group_chat_prompt,
        direct_guidance: v.private_chat_prompts,
        alternatives: v.multiple_reply_style,
        probability: v.multiple_probability,
    })
}

pub fn export_personality(p: &Persona) -> Value {
    json!({"format":"maibot.personality","version":1,"profile":{"name":p.name,"personality":p.description,"behavior_style":p.behavior,
        "reply_style":p.style,"group_chat_prompt":p.group_guidance,"private_chat_prompts":p.direct_guidance,
        "multiple_reply_style":p.alternatives,"multiple_probability":p.probability}})
}

fn put_persona(out: &mut Intake, id: String, p: Persona, metadata: Value) {
    let mut m = material(id, "persona", &p.name, "", None);
    m.persona = Some(p);
    m.metadata = metadata;
    out.entries.push(entry(
        m,
        vec![Origin {
            key: "persona-library".into(),
            audience: None,
        }],
    ));
}
fn profile_json(raw: &Value, original: &str, hash: String) -> Result<Intake> {
    if original.encode_utf16().count() > PERSONA_LIMIT {
        return Err(bad("personality import exceeds 65536 UTF-16 code units"));
    }
    if raw["version"].as_f64() != Some(1.0) || raw.as_object().is_none_or(|o| o.len() != 3) {
        return Err(bad("unsupported personality envelope"));
    }
    let p = persona(&raw["profile"])?;
    let id = key(
        "persona",
        &sha(&serde_json::to_vec(&export_personality(&p))?),
    );
    let mut out = Intake::new(hash, "maibot.personality", 1);
    put_persona(
        &mut out,
        id,
        p,
        json!({"original":original,"role":"exchange"}),
    );
    Ok(out)
}
pub(super) fn pick(v: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|&k| v.get(k).map(|vv| (k.to_owned(), vv.clone())))
            .collect(),
    )
}
fn from_config(text: &str, hash: String) -> Result<Intake> {
    let doc: toml::Value = toml::from_str(text).map_err(|_| bad("invalid TOML configuration"))?;
    config_profiles(&doc, hash)
}

// Parse the active profile and each named profile independently so a malformed
// optional entry cannot discard the selected persona or the message database.
pub(super) fn birth_config(bytes: &[u8]) -> (Option<String>, Vec<Entry>) {
    let Some(mut doc) = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| toml::from_str::<toml::Value>(s).ok())
    else {
        return (None, Vec::new());
    };
    let nickname = doc
        .get("bot")
        .and_then(|t| t.get("nickname"))
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    let Some(section) = doc
        .get_mut("personality")
        .and_then(toml::Value::as_table_mut)
    else {
        return (nickname, Vec::new());
    };
    let saved = section.remove("profiles");
    let selected = section
        .get("selected_profile")
        .and_then(toml::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut all = config_profiles(&doc, String::new())
        .unwrap_or_else(|_| Intake::new(String::new(), "maibot.bot_config", 1));
    let mut names = BTreeSet::new();
    for raw in saved
        .as_ref()
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        let Ok(value) = serde_json::to_value(raw) else {
            continue;
        };
        let Ok(profile) = persona(&pick(&value, FIELDS)) else {
            continue;
        };
        if !names.insert(profile.name.clone()) {
            continue;
        }
        let key = key("persona-saved", &sha(profile.name.as_bytes()));
        put_persona(&mut all, key, profile, json!({"role":"saved"}));
    }
    if !all
        .entries
        .iter()
        .any(|e| e.item.key == "persona-config/current")
    {
        if let Some(mut current) = all
            .entries
            .iter()
            .find(|e| e.item.title == selected)
            .cloned()
        {
            current.item.key = "persona-config/current".into();
            current.item.metadata = json!({"role":"current","selected_profile":selected});
            all.entries.insert(0, current);
        }
    }
    (nickname, all.entries)
}

fn config_profiles(doc: &toml::Value, hash: String) -> Result<Intake> {
    let section = doc
        .get("personality")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| bad("TOML has no personality section"))?;
    let mut out = Intake::new(hash, "maibot.bot_config", 1);
    let mut active = serde_json::Map::new();
    let selected = section
        .get("selected_profile")
        .and_then(toml::Value::as_str)
        .unwrap_or("");
    active.insert(
        "name".into(),
        json!(if selected.trim().is_empty() {
            "Current profile"
        } else {
            selected
        }),
    );
    let reply = doc.get("chat").and_then(|v| v.get("reply_style"));
    for &f in &FIELDS[1..] {
        let value = if matches!(f, "group_chat_prompt" | "private_chat_prompts") {
            reply.and_then(|r| r.get(f))
        } else {
            section.get(f)
        };
        if let Some(value) = value {
            active.insert(f.into(), serde_json::to_value(value)?);
        }
    }
    match persona(&Value::Object(active)) {
        Ok(p) => put_persona(
            &mut out,
            key("persona-config", "current"),
            p,
            json!({"role":"current","selected_profile":selected}),
        ),
        Err(_) => out.note("incomplete_current_profile", "personality"),
    }
    let mut names = BTreeSet::new();
    if let Some(values) = section.get("profiles") {
        for raw in values
            .as_array()
            .ok_or_else(|| bad("invalid saved profile list"))?
        {
            let p = persona(&pick(&serde_json::to_value(raw)?, FIELDS))?;
            if !names.insert(p.name.clone()) {
                return Err(bad("duplicate saved profile name"));
            }
            let id = key("persona-saved", &sha(p.name.as_bytes()));
            put_persona(&mut out, id, p, json!({"role":"saved"}));
        }
    }
    out.note("only_personality_fields_read", "bot_config");
    Ok(out)
}
fn required<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| bad("missing required learning field"))
}
fn target(v: &Value) -> Result<Origin> {
    let audience = match v["type"].as_str() {
        Some("group") => Audience::Group,
        Some("private") => Audience::Direct,
        _ => return Err(bad("invalid jargon target audience")),
    };
    let label = composite(
        "target",
        &[
            required(v, "platform")?,
            v["account_id"].as_str().unwrap_or(""),
            required(v, "type")?,
            required(v, "id")?,
        ],
    );
    Ok(Origin {
        key: label,
        audience: Some(audience),
    })
}
fn learning(raw: &Value, hash: String, fmt: &str, version: u64) -> Result<Intake> {
    let expr = fmt == "maibot.expression.export";
    let field = if expr { "expressions" } else { "jargons" };
    if !(version == 1 || (!expr && version == 2)) {
        return Err(bad("unsupported learning exchange version"));
    }
    let rows = raw[field]
        .as_array()
        .ok_or_else(|| bad("missing learning exchange entries"))?;
    if raw
        .get("count")
        .is_some_and(|v| v.as_u64() != Some(rows.len() as u64))
    {
        return Err(bad("learning export count mismatch"));
    }
    let mut out = Intake::new(hash, fmt, version);
    out.source.manifest = pick(
        raw,
        &[
            "exported_at",
            "source_chat_name",
            "include_chat_info",
            "count",
        ],
    );
    let mut frequencies = BTreeMap::<String, usize>::new();
    for row in rows {
        let (kind, title, detail, fields) = if expr {
            (
                Kind::Expression,
                required(row, "situation")?,
                required(row, "style")?,
                &[
                    "content_list",
                    "count",
                    "last_active_time",
                    "create_time",
                    "checked",
                    "modified_by",
                ][..],
            )
        } else {
            (
                Kind::Jargon,
                required(row, "content")?,
                row["meaning"].as_str().unwrap_or(""),
                &[
                    "scope_kind",
                    "group_name",
                    "count",
                    "is_jargon",
                    "is_complete",
                    "is_global",
                    "allow_update",
                    "created_by",
                    "targets",
                ][..],
            )
        };
        let mut origins = vec![];
        if !expr && !row["targets"].is_null() {
            for t in row["targets"]
                .as_array()
                .ok_or_else(|| bad("invalid jargon target list"))?
            {
                origins.push(target(t)?);
            }
        }
        origins.sort_by(|a, b| a.key.cmp(&b.key));
        origins.dedup();
        let fallback = unspecified(&out.source.sha256);
        let source_key = if origins.is_empty() {
            vec![fallback]
        } else {
            origins
        };
        let stable_scopes = source_key
            .iter()
            .map(|v| {
                if v.key.starts_with("unscoped/") {
                    "unscoped"
                } else {
                    v.key.as_str()
                }
            })
            .collect::<Vec<_>>();
        let identity = sha(&serde_json::to_vec(&(
            fmt,
            title,
            if expr { detail } else { "" },
            stable_scopes,
        ))?);
        let sequence = frequencies.entry(identity.clone()).or_default();
        *sequence += 1;
        let category = if expr { "expression" } else { "jargon" };
        let mut m = material(
            key(category, &format!("{identity}/{}", *sequence)),
            category,
            title,
            detail,
            Some(kind),
        );
        m.metadata = pick(row, fields);
        if !expr
            && (detail.trim().is_empty()
                || row["is_jargon"].as_bool() != Some(true)
                || !row["is_complete"].as_bool().unwrap_or(false))
        {
            m.status = Status::Inactive;
            if version == 1
                && row["is_jargon"] == false
                && detail.trim().is_empty()
                && row["is_complete"] != true
            {
                m.metadata["is_jargon"] = Value::Null;
            }
        }
        out.entries.push(entry(m, source_key));
    }
    Ok(out)
}
pub(super) fn scan(name: &str, text: &str, hash: String) -> Result<Intake> {
    if text.len() > JSON_LIMIT {
        return Err(bad("exchange file exceeds 32 MiB"));
    }
    if name.to_ascii_lowercase().ends_with(".toml") {
        return from_config(text, hash);
    }
    let trimmed = trim_js(text);
    let source = if let Some(rest) = trimmed.strip_prefix("\x60\x60\x60") {
        let (lang, body) = rest
            .split_once('\n')
            .ok_or_else(|| bad("incomplete JSON fence"))?;
        if !lang.trim().is_empty() && !lang.trim().eq_ignore_ascii_case("json") {
            return Err(bad("unsupported exchange fence"));
        }
        body.strip_suffix("\n\x60\x60\x60")
            .ok_or_else(|| bad("incomplete JSON fence"))?
    } else {
        trimmed
    };
    let raw: Value = serde_json::from_str(source)?;
    if raw["format"] == "maibot.personality" {
        return profile_json(&raw, text, hash);
    }
    match raw["type"].as_str() {
        Some(fmt @ ("maibot.expression.export" | "maibot.jargon.export")) => {
            learning(&raw, hash, fmt, raw["version"].as_u64().unwrap_or(0))
        }
        _ => Err(bad(
            "unrecognized exchange format; use a versioned MaiBot export",
        )),
    }
}
