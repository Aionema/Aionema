//! Keep the inventory separate from chat scopes. A hash can occur both
//! as an emoji and as a picture, or more than once in a damaged export.
use super::*;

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
                Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "mpo" | "tmp")
            )
    })
}

pub(super) fn inventory(
    db: &mut Snapshot,
    out: &mut Intake,
    mut file: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
) -> Result<()> {
    let mut lookup = BTreeMap::new();
    let private = db.sample.is_some();
    for r in db.rows(
        out,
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
        let image_type = string(&r, "image_type");
        let (category, title, projection) = match image_type {
            "EMOJI" => ("legacy-emoji", "Imported emoji description", Kind::Sticker),
            _ => ("legacy-image", "Imported image description", Kind::Memory),
        };
        let mut m = record(
            &r,
            "images",
            category,
            title,
            string(&r, "description"),
            projection,
        )?;
        let path = string(&r, "full_path");
        let hash = string(&r, "image_hash").to_ascii_lowercase();
        let valid_hash = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        if valid_hash && matches!(image_type, "IMAGE" | "EMOJI") {
            let missing = match r["no_file_flag"].as_i64() {
                Some(1) => Some(true),
                Some(0) => Some(false),
                _ => None,
            };
            lookup
                .entry((image_type.to_ascii_lowercase(), hash.clone()))
                .and_modify(|row| *row = None)
                .or_insert(Some((m.key.clone(), missing)));
        }
        let issue = if r["is_banned"] == 1 {
            m.status = Status::Inactive;
            Some("banned")
        } else if !matches!(image_type, "IMAGE" | "EMOJI") {
            m.projection = None;
            Some("unsupported_image_type")
        } else if !valid_hash {
            Some("invalid_image_digest")
        } else if !image_path(path) {
            Some("unsupported_image_path")
        } else if r["no_file_flag"] == 1 {
            Some("upstream_missing_image")
        } else if private {
            // The streaming importer checks individual members after SQLite
            // closes. No image bytes are needed for this pass.
            None
        } else if let Some(data) = file(path)? {
            if sha(&data) != hash {
                Some("image_digest_mismatch")
            } else if aionema_runtime::store::archive::validate_image(&data).is_err() {
                Some("unsupported_image_bytes")
            } else {
                m.image = Some(hash.clone());
                out.images.insert(hash, data);
                None
            }
        } else {
            Some("missing_image_resource")
        };
        m.metadata["resource_status"] =
            json!(issue.unwrap_or(if private { "unchecked" } else { "verified" }));
        let mut e = entry(m, vec![]);
        if let Some(code) = issue {
            out.note(code, &e.item.key);
            if !private {
                e.unresolved.push(code.into());
            }
        }
        out.entries.push(e);
    }
    for e in &mut out.entries {
        if let Some(refs) = e
            .item
            .metadata
            .get_mut("media_refs")
            .and_then(Value::as_array_mut)
        {
            for reference in refs {
                let key = (
                    string(reference, "type").to_owned(),
                    string(reference, "hash").to_owned(),
                );
                let source = lookup.get(&key).and_then(Option::as_ref);
                reference["source_key"] = json!(source.map(|(key, _)| key));
                reference["upstream_missing"] = json!(source.and_then(|(_, flag)| *flag));
            }
        }
    }
    Ok(())
}
