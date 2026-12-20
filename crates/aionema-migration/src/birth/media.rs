//! Verified assets are staged by content digest and streamed into the ledger
//! at review and commit. User-supplied member paths never become local paths.
use super::*;
use aionema_runtime::store::archive::validate_original;
use aionema_runtime::store::archive::{MAX_ARCHIVE_MEDIA, validate_image};
use portable_zip::backup::Backup;
use std::io::Write;

pub(crate) enum Files<'a> {
    Backup(&'a mut Backup),
    Directory(&'a Path, &'a mut BTreeMap<String, String>),
}

impl Files<'_> {
    fn bytes(&mut self, path: &str) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Backup(zip) => {
                if !zip.members.contains_key(path) {
                    return Ok(None);
                }
                zip.read(path, MAX_ARCHIVE_MEDIA as u64).map(Some)
            }
            Self::Directory(root, hashes) => {
                let data = backup::local_read(root, path, MAX_ARCHIVE_MEDIA as u64)?;
                if let Some(data) = &data {
                    hashes.insert(path.to_string(), sha(data));
                }
                Ok(data)
            }
        }
    }
}
use std::sync::Arc;

pub(super) const LIBRARY: &str = "maibot-media";

#[derive(Debug)]
pub(crate) struct Media {
    pub(crate) dir: tempfile::TempDir,
    pub(crate) ids: BTreeSet<String>,
}

impl Media {
    fn new() -> Result<Self> {
        Ok(Self {
            dir: private_dir()?,
            ids: BTreeSet::new(),
        })
    }
    fn original(&mut self, files: &mut Files<'_>, path: &str, hash: &str) -> Result<&'static str> {
        if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Ok("invalid_image_digest");
        }
        let dest = self.dir.path().join(hash);
        let bytes = match files {
            Files::Backup(zip) => {
                let Some(&size) = zip.members.get(path) else {
                    return Ok("missing_image_resource");
                };
                if size > MAX_ARCHIVE_MEDIA as u64 {
                    return Ok("image_too_large");
                }
                if self.ids.contains(hash) {
                    let bytes = zip.read(path, MAX_ARCHIVE_MEDIA as u64)?;
                    if sha(&bytes) != hash {
                        return Ok("digest_mismatch");
                    }
                    bytes
                } else {
                    if let Err(e) = zip.copy_media(path, &dest, hash) {
                        return match e {
                            Error::Invalid("backup media digest mismatch") => Ok("digest_mismatch"),
                            other => Err(other),
                        };
                    }
                    std::fs::read(&dest)?
                }
            }
            Files::Directory(..) => {
                let Some(bytes) = files.bytes(path)? else {
                    return Ok("missing_image_resource");
                };
                if sha(&bytes) != hash {
                    return Ok("digest_mismatch");
                }
                if !self.ids.contains(hash) {
                    std::fs::File::create_new(&dest)?.write_all(&bytes)?;
                }
                bytes
            }
        };
        let status = if validate_image(&bytes).is_ok() {
            "original"
        } else if validate_original(&bytes).is_ok() {
            "original_only"
        } else {
            if !self.ids.contains(hash) {
                std::fs::remove_file(dest)?;
            }
            return Ok("unsupported_image");
        };
        self.ids.insert(hash.to_owned());
        Ok(status)
    }

    fn preview(&mut self, files: &mut Files<'_>, hash: &str) -> Result<Option<String>> {
        let path = format!("data/emoji_thumbnails/{hash}.webp");
        let Some(data) = files.bytes(&path)? else {
            return Ok(None);
        };
        let Ok(image) = validate_image(&data) else {
            return Ok(None);
        };
        if image.mime != "image/webp" {
            return Ok(None);
        }
        if self.ids.insert(image.digest.clone()) {
            std::fs::File::create_new(self.dir.path().join(&image.digest))?.write_all(&data)?;
        }
        Ok(Some(image.digest))
    }
}

pub(crate) fn stage(
    mut files: Files<'_>,
    intake: &mut Intake,
    stats: &mut Summary,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let mut store = Media::new()?;
    let count = intake
        .entries
        .iter()
        .filter(|e| matches!(e.item.category.as_str(), "legacy-image" | "legacy-emoji"))
        .count();
    let mut completed = 0;
    let mut seen = BTreeSet::new();
    progress("media", 0, count as u64);
    for row in &mut intake.entries {
        let v = &mut row.item;
        let emoji = match v.category.as_str() {
            "legacy-emoji" => true,
            "legacy-image" => false,
            _ => continue,
        };
        completed += 1;
        if emoji {
            stats.emoji_records += 1
        } else {
            stats.image_records += 1
        }
        // Images in MaiBot's global table have no authoritative conversation.
        // Keep them separate from chats, including when a digest is reused.
        row.origins = vec![Origin {
            key: LIBRARY.into(),
            audience: Some(Audience::Group),
        }];
        let hash = bundle::string(&v.metadata, "image_hash").to_ascii_lowercase();
        let path = bundle::string(&v.metadata, "full_path");
        let issue = bundle::string(&v.metadata, "resource_status");
        let mut status = if issue == "unchecked" {
            seen.insert(path.to_owned());
            store.original(&mut files, path, &hash)?
        } else {
            issue
        };
        if status == "original_only" {
            v.status = Status::Active;
            v.projection = Some(Kind::Memory);
            v.image = Some(hash);
            stats.large_originals += 1;
            if emoji {
                stats.stickers += 1
            } else {
                stats.images += 1
            }
        } else if status == "original" {
            v.image = Some(hash);
            v.status = Status::Active;
            if emoji {
                stats.stickers += 1
            } else {
                stats.images += 1
            }
        } else if matches!(status, "upstream_missing_image" | "missing_image_resource") {
            if let Some(preview) = store.preview(&mut files, &hash)? {
                // A derivative is an operator preview only. Never send it as
                // the original sticker, even if it has a valid WebP header.
                status = "thumbnail_only";
                v.image = Some(preview);
                stats.thumbnails += 1;
            } else if !v.text.trim().is_empty() {
                stats.descriptions_only += 1;
            } else if status == "upstream_missing_image" {
                stats.metadata_only += 1;
            } else {
                stats.media_skipped += 1;
            }
            v.projection = Some(Kind::Memory);
            if v.image.is_some() || !v.text.trim().is_empty() {
                v.status = Status::Active
            }
        } else {
            stats.media_skipped += 1;
        }
        v.title = match (emoji, status) {
            (true, "original") => "Imported sticker",
            (true, "thumbnail_only") => "Imported sticker preview",
            (true, _) => "Imported sticker description",
            (false, "original" | "original_only") => "Imported image",
            (false, _) => "Imported image description",
        }
        .into();
        if emoji && status == "original" && !v.text.trim().is_empty() {
            v.title = v
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(64)
                .collect();
        }
        if status == "missing_image_resource" && v.image.is_none() && v.text.is_empty() {
            row.unresolved.push(status.to_owned());
        }
        v.metadata["resource_status"] = json!(status);
        progress("media", completed, count as u64);
    }
    // Count unrelated media without treating every avatar and thumbnail
    // generated by the old UI as a failed chat attachment.
    if let Files::Backup(zip) = files {
        stats.media_skipped += zip
            .members
            .keys()
            .filter(|path| path.starts_with("data/media/") && !seen.contains(*path))
            .count();
    }
    if !store.ids.is_empty() {
        intake.media = Some(Arc::new(store));
    }
    Ok(())
}
