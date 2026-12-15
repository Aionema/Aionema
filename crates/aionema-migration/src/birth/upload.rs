//! The upload owns its private spool. No caller-supplied path is accepted.
use super::*;
use sha2::{Digest, Sha256};
use std::io::{BufWriter, Write};

pub struct Upload {
    spool: BufWriter<std::fs::File>,
    size: u64,
    hash: Sha256,
}

impl Upload {
    pub fn new() -> Result<Self> {
        Ok(Self {
            spool: BufWriter::with_capacity(256 * 1024, tempfile::tempfile()?),
            size: 0,
            hash: Sha256::new(),
        })
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<()> {
        self.size = self
            .size
            .checked_add(chunk.len() as u64)
            .filter(|n| *n <= STREAM_LIMIT)
            .ok_or_else(|| bad("backup upload exceeds 4 GiB"))?;
        self.spool.write_all(chunk)?;
        self.hash.update(chunk);
        Ok(())
    }

    pub fn inspect(self, studio: Scope, clock: &impl Clock) -> Result<Reviewed> {
        self.inspect_recent(studio, clock, MESSAGE_LIMIT)
    }

    pub(super) fn inspect_recent(
        self,
        studio: Scope,
        clock: &impl Clock,
        limit: usize,
    ) -> Result<Reviewed> {
        let file = self.spool.into_inner().map_err(|e| e.into_error())?;
        if file.metadata()?.len() != self.size || self.size > STREAM_LIMIT {
            return Err(Error::Zip);
        }
        let mut zip = portable_zip::backup::Backup::open(file)?;
        let manifest: Value = serde_json::from_slice(&zip.read("manifest.json", 2 * 1024 * 1024)?)?;
        if manifest["format"] != "maibot-data-archive" {
            return Err(bad("expected a MaiBot WebUI data backup, format version 1"));
        }
        backup::inventory(&zip.members, &manifest)?;
        let media_skipped = zip
            .members
            .keys()
            .filter(|file| {
                file.starts_with("data/")
                    && file.rsplit_once('.').is_some_and(|(_, ext)| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "png"
                                | "jpeg"
                                | "jpg"
                                | "gif"
                                | "webp"
                                | "mp4"
                                | "mp3"
                                | "wav"
                                | "ogg"
                                | "webm"
                        )
                    })
            })
            .count();
        let (nickname, profile) = if zip.members.contains_key("config/bot_config.toml") {
            exchange::birth_config(&zip.read("config/bot_config.toml", 2 * 1024 * 1024)?)
        } else {
            (None, None)
        };
        let mut source = Intake::new(
            format!("{:x}", self.hash.finalize()),
            "maibot-data-archive",
            1,
        );
        source.source.manifest = json!({"maibot_version":manifest["maibot_version"]});
        let window = if zip.members.contains_key(instance::DATABASE) {
            let (dir, digest) = zip.database()?;
            // Release the compressed file and all directory metadata before
            // allocating SQLite projections or building the review ledger.
            drop(zip);
            let current = manifest["maibot_version"]
                .as_str()
                .is_some_and(|v| matches!(v, "1.4.9" | "v1.4.9"));
            let (child, stats) = instance::scan_private(dir, digest, current, limit)?;
            source.source.manifest["database"] = json!({"sha256":child.source.sha256});
            source.entries = child.entries;
            stats
        } else {
            instance::Window {
                limit,
                ..Default::default()
            }
        };
        assemble(
            source,
            nickname,
            profile,
            studio,
            clock,
            window,
            media_skipped,
        )
    }
}
