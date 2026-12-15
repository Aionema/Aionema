//! Validate an upstream bundle in memory before interpreting any of its semantic records.
use super::*;
use crate::{
    canonical,
    exchange::pick,
    portable_zip::{Archive, MAX_MEMBER},
};
use aionema_runtime::store::archive::validate_image;

pub(super) fn string<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
pub(super) fn rows<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(super) fn parsed(v: &Value) -> Value {
    if let Some(text) = v.as_str() {
        serde_json::from_str(text).unwrap_or(Value::Null)
    } else {
        v.clone()
    }
}
pub(super) fn objects<'a>(v: &'a Value, k: &str) -> Result<&'a [Value]> {
    v[k].as_array()
        .filter(|a| a.iter().all(Value::is_object))
        .map(Vec::as_slice)
        .ok_or_else(|| bad("expected an array of records"))
}
fn json_member(z: &mut Archive<'_>, name: &str, limit: u64) -> Result<Value> {
    Ok(serde_json::from_slice(&z.read(name, limit)?)?)
}
fn image_semantics(v: &Value) -> Result<Value> {
    let mut assets = Vec::new();
    let mut hashes = BTreeMap::new();
    for a in objects(v, "assets")? {
        if hashes
            .insert(string(a, "asset_id"), string(a, "content_hash"))
            .is_some()
        {
            return Err(bad("duplicate image asset ID"));
        }
        assets.push(json!({"content_hash":a["content_hash"],"mime_type":a["mime_type"],"width":a["width"].as_i64().unwrap_or(0),
            "height":a["height"].as_i64().unwrap_or(0),"byte_size":a["byte_size"].as_i64().unwrap_or(0)}));
    }
    assets.sort_by(|a, b| string(a, "content_hash").cmp(string(b, "content_hash")));
    let mut occ = objects(v, "occurrences")?.iter().collect::<Vec<_>>();
    occ.sort_by_key(|r| {
        (
            hashes.get(string(r, "asset_id")).copied().unwrap_or(""),
            string(r, "component_path"),
            string(r, "occurrence_id"),
        )
    });
    let mut occurrences = Vec::new();
    let mut ids = BTreeMap::new();
    for (i, r) in occ.into_iter().enumerate() {
        if ids
            .insert(string(r, "occurrence_id"), format!("occurrence-{i}"))
            .is_some()
        {
            return Err(bad("duplicate image occurrence ID"));
        }
        occurrences.push(json!({"asset_hash":hashes.get(string(r,"asset_id")).ok_or_else(||bad("missing image asset"))?,"component_path":string(r,"component_path")}));
    }
    let related = |table: &str, fields: &[&str], sort: &[&str]| -> Result<Vec<Value>> {
        let mut records = vec![];
        for r in objects(v, table)? {
            let mut o = serde_json::Map::new();
            for &f in fields {
                o.insert(f.into(), json!(string(r, f)));
            }
            o.insert(
                "occurrence".into(),
                json!(
                    ids.get(string(r, "occurrence_id"))
                        .map(String::as_str)
                        .unwrap_or("")
                ),
            );
            let parsed = parsed(&r["evidence_json"]);
            let mut ev = parsed.as_object().cloned().unwrap_or_default();
            for f in [
                "chat_id",
                "external_ref",
                "imported",
                "message_id",
                "source_link_id",
            ] {
                ev.remove(f);
            }
            o.insert("evidence".into(), Value::Object(ev));
            records.push(Value::Object(o));
        }
        records.sort_by(|a, b| {
            sort.iter()
                .map(|k| string(a, k))
                .cmp(sort.iter().map(|k| string(b, k)))
        });
        Ok(records)
    };
    Ok(
        json!({"assets":assets,"occurrences":occurrences,"links":related("links",&["link_kind","target_id","target_type"],&["occurrence","target_type","target_id"])?,
        "observations":related("observations",&["confirm_status","source_kind","text"],&["occurrence","source_kind","text"])?}),
    )
}
fn validate_members(z: &mut Archive<'_>, m: &Value) -> Result<BTreeMap<String, String>> {
    let sums = json_member(z, "checksums.json", 2 * 1024 * 1024)?;
    if sums["algorithm"] != "sha256" {
        return Err(bad("unsupported archive checksum algorithm"));
    }
    let hashes: BTreeMap<String, String> = serde_json::from_value(sums["files"].clone())
        .map_err(|_| bad("invalid archive checksum list"))?;
    if hashes
        .keys()
        .ne(z.members.keys().filter(|k| k.as_str() != "checksums.json"))
    {
        return Err(bad("archive checksum coverage mismatch"));
    }
    let components: Vec<String> = serde_json::from_value(m["components"].clone())
        .map_err(|_| bad("invalid archive component list"))?;
    let unique: BTreeSet<_> = components.iter().collect();
    if unique.len() != components.len()
        || unique
            .iter()
            .copied()
            .ne(hashes.keys().filter(|k| k.as_str() != "manifest.json"))
    {
        return Err(bad("archive components disagree with directory"));
    }
    for (name, expected) in &hashes {
        if &z.hash(name)? != expected {
            return Err(bad("archive member checksum mismatch"));
        }
    }
    Ok(hashes)
}
pub(super) fn scan(bytes: &[u8], hash: String) -> Result<Intake> {
    scan_bounded(bytes, hash, 50_000)
}
pub(super) fn scan_bounded(bytes: &[u8], hash: String, max_rows: usize) -> Result<Intake> {
    let mut z = Archive::open(bytes)?;
    let m = json_member(&mut z, "manifest.json", 2 * 1024 * 1024)?;
    if m["format"] == "maibot-data-archive" {
        return crate::backup::scan(z, hash, &m, max_rows);
    }
    let ver = m["format_version"].as_u64().unwrap_or(0);
    let level = string(&m, "content_level");
    let full = level == "full";
    if m["format"] != "a-memorix-memory-bundle"
        || !(1..=2).contains(&ver)
        || (!full && level != "knowledge")
    {
        return Err(bad("unsupported memory bundle format or content level"));
    }
    let hashes = validate_members(&mut z, &m)?;
    if full != hashes.contains_key("state.json") || (ver == 2) != hashes.contains_key("images.json")
    {
        return Err(bad("bundle components disagree with version or level"));
    }
    if string(&m["package"], "id").is_empty() || string(&m["package"], "version").is_empty() {
        return Err(bad("missing memory package identity"));
    }
    let knowledge = json_member(&mut z, "knowledge.json", MAX_MEMBER)?;
    if knowledge["format"] != "lpmm_openie" || knowledge["format_version"] != 1 {
        return Err(bad("unsupported knowledge format"));
    }
    let state = if full {
        let v = json_member(&mut z, "state.json", MAX_MEMBER)?;
        if v["schema"] != "a-memorix-semantic-state"
            || v["schema_version"] != 1
            || !v["tables"].is_object()
        {
            return Err(bad("unsupported semantic state schema"));
        }
        v
    } else {
        Value::Null
    };
    let mut out = Intake::new(hash, "a-memorix-memory-bundle", ver);
    out.source.level = Some(level.into());
    out.note("verified_component_format", "lpmm_openie v1");
    if full {
        out.note("verified_component_format", "a-memorix-semantic-state v1");
    } else {
        out.note("outside_content_level", "state.json");
    }
    out.source.manifest = pick(
        &m,
        &[
            "package",
            "selector",
            "counts",
            "embedding_fingerprint",
            "image_embedding_fingerprint",
            "content_digest",
            "created_at",
        ],
    );
    out.source.components = hashes.keys().cloned().collect();
    let mut payload = json!({"knowledge":knowledge,"state":state});
    let images = if ver == 2 {
        let images = json_member(&mut z, "images.json", MAX_MEMBER)?;
        payload["images"] = image_semantics(&images)?;
        let mut declared = BTreeSet::new();
        for a in objects(&images, "assets")? {
            let member = string(a, "member");
            let h = string(a, "content_hash");
            if !member.starts_with("images/assets/")
                || !declared.insert(member.to_owned())
                || hashes.get(member).map(String::as_str) != Some(h)
                || z.members.get(member).copied() != a["byte_size"].as_u64()
            {
                return Err(bad("image manifest disagrees with archive"));
            }
            let n = z.members[member];
            if n > aionema_runtime::store::chat::MAX_MEDIA as u64 {
                out.note("image_above_native_limit", h);
                continue;
            }
            let data = z.read(member, n)?;
            match validate_image(&data) {
                Ok(media) if media.mime == string(a, "mime_type") => {
                    out.images.insert(h.to_owned(), data);
                }
                _ => out.note("image_unsupported_by_host", h),
            }
        }
        if declared
            .iter()
            .ne(hashes.keys().filter(|k| k.starts_with("images/assets/")))
        {
            return Err(bad("undeclared image in archive"));
        }
        Some(images)
    } else {
        None
    };
    if canonical::hash(&payload)? != string(&m, "content_digest") {
        return Err(bad("semantic content digest mismatch"));
    }
    for name in hashes.keys() {
        match name.as_str() {
            "vectors/paragraphs.npz" | "vectors/graph.npz" | "vectors/images.npz" => {
                out.note("verified_vectors_unused", name)
            }
            "manifest.json" | "knowledge.json" | "state.json" | "images.json" => {}
            _ if name.starts_with("images/assets/") => {}
            _ => out.note("uninterpreted_component", name),
        }
    }
    crate::semantic::collect(
        &mut out,
        &payload["knowledge"],
        &payload["state"],
        images.as_ref(),
    )?;
    out.note("original_chat_history_not_supplied", "lpmm_openie");
    Ok(out)
}
