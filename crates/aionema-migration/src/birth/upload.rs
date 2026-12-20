//! Backpressure is provided by the caller. The spool is anonymous and
//! snapshots and selected media are scoped to this review.
use super::*;
use portable_zip::backup::Backup;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufWriter, Write};

pub struct Upload {
    spool: BufWriter<File>,
    size: u64,
    hash: Sha256,
}

pub(crate) fn webui(path: &Path) -> Result<bool> {
    let mut file = File::open(path)?;
    let mut magic = [0; 2];
    if file.read(&mut magic)? != 2 || &magic != b"PK" {
        return Ok(false);
    }
    drop(file);
    let mut zip = Backup::open(File::open(path)?)?;
    if !zip.members.contains_key("manifest.json") {
        return Ok(false);
    }
    let manifest: Value = serde_json::from_slice(&zip.read("manifest.json", 2 * 1024 * 1024)?)?;
    Ok(manifest["format"] == "maibot-data-archive")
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
            .ok_or(Error::Zip)?;
        self.spool.write_all(chunk)?;
        self.hash.update(chunk);
        Ok(())
    }
    pub fn from_file(path: &Path, progress: &mut Progress<'_>) -> Result<Self> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(bad("expected a regular source file"));
        }
        let mut upload = Self::new()?;
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            upload.push(&buffer[..n])?;
            progress("upload", upload.size, meta.len());
        }
        if upload.size != meta.len() {
            return Err(bad("source changed during intake"));
        }
        Ok(upload)
    }
    pub fn inspect(self, studio: Scope, clock: &impl Clock) -> Result<Reviewed> {
        self.inspect_with_progress(studio, clock, &mut |_, _, _| {})
    }
    pub fn inspect_with_progress(
        self,
        studio: Scope,
        clock: &impl Clock,
        progress: &mut Progress<'_>,
    ) -> Result<Reviewed> {
        self.review(studio, clock, usize::MAX, progress)
    }
    #[cfg(test)]
    pub(super) fn inspect_recent(
        self,
        studio: Scope,
        clock: &impl Clock,
        limit: usize,
    ) -> Result<Reviewed> {
        self.review(studio, clock, limit, &mut |_, _, _| {})
    }
    fn review(
        self,
        studio: Scope,
        clock: &impl Clock,
        limit: usize,
        progress: &mut Progress<'_>,
    ) -> Result<Reviewed> {
        let (source, summary) = self.parse(limit, false, progress)?;
        assemble(source, studio, clock, summary, progress)
    }
    pub fn source(self, progress: &mut Progress<'_>) -> Result<Intake> {
        Ok(self.scan(progress)?.0)
    }
    pub fn scan(self, progress: &mut Progress<'_>) -> Result<(Intake, Summary)> {
        self.parse(usize::MAX, true, progress)
    }
    /// The existing-Life picker also accepts exchange bundles named .zip.
    /// Keep their separate inline bounds and validation rules.
    pub fn scan_browser(
        mut self,
        progress: &mut Progress<'_>,
    ) -> Result<(Intake, Option<Summary>)> {
        if self.size <= 2 * 1024 * 1024 && !self.recognizes()? {
            use std::io::Seek;
            let mut reader = self.spool.into_inner().map_err(|e| e.into_error())?;
            reader.rewind()?;
            let bytes = read_bounded(reader, 2 * 1024 * 1024)?;
            return Ok((inspect_upload("exchange.zip", &bytes)?, None));
        }
        let (source, summary) = self.scan(progress)?;
        Ok((source, Some(summary)))
    }

    pub(crate) fn recognizes(&mut self) -> Result<bool> {
        self.spool.flush()?;
        let mut zip = Backup::open(self.spool.get_ref().try_clone()?)?;
        if !zip.members.contains_key("manifest.json") {
            return Ok(false);
        }
        let manifest: Value = serde_json::from_slice(&zip.read("manifest.json", 2 * 1024 * 1024)?)?;
        Ok(manifest["format"] == "maibot-data-archive")
    }
    fn parse(
        self,
        limit: usize,
        exchanges: bool,
        progress: &mut Progress<'_>,
    ) -> Result<(Intake, Summary)> {
        progress("directory", 0, 0);
        let file = self.spool.into_inner().map_err(|e| e.into_error())?;
        if file.metadata()?.len() != self.size {
            return Err(Error::Zip);
        }
        let mut zip = Backup::open(file)?;
        let manifest: Value = serde_json::from_slice(&zip.read("manifest.json", 2 * 1024 * 1024)?)?;
        if manifest["format"] != "maibot-data-archive" || manifest["format_version"] != 1 {
            return Err(bad("expected a MaiBot WebUI data backup, format version 1"));
        }
        let parts = backup::inventory(&zip.members, &manifest)?;
        let hash = format!("{:x}", self.hash.finalize());
        let mut source = Intake::new(hash.clone(), "maibot-data-archive", 1);
        let mut summary = Summary {
            sha256: hash,
            maibot_version: version(bundle::string(&manifest, "maibot_version")),
            ..Summary::default()
        };
        source.source.manifest = json!({"maibot_version":summary.maibot_version, "included":manifest["included"],
            "inventory":parts,"created_at":manifest["created_at"]});
        if zip.members.contains_key(instance::DATABASE) {
            progress("database", 0, 0);
            let (dir, digest) = zip.database()?;
            let current = summary
                .maibot_version
                .as_deref()
                .is_some_and(|v| matches!(v, "1.4.9" | "v1.4.9"));
            let (child, stats) = instance::scan_private_with_progress(
                dir,
                digest,
                current,
                limit,
                &mut |done, total| progress("messages", done as u64, total as u64),
            )?;
            source.source.manifest["database"] =
                json!({"path":instance::DATABASE,"sha256":child.source.sha256,"snapshot":"sealed"});
            source.source.manifest["rooms"] = child.source.manifest["rooms"].clone();
            source.source.components.push(instance::DATABASE.into());
            source.entries = child.entries;
            source.source.notes = child.source.notes;
            summary.messages_total = stats.total;
            summary.messages_scanned = stats.scanned;
            summary.message_limit = if stats.limit == usize::MAX {
                0
            } else {
                stats.limit
            };
            summary.truncated = stats.truncated;
            summary.wal_recovered = zip.members.get(backup::WAL).is_some_and(|s| *s > 0);
        }
        if zip.members.contains_key("config/bot_config.toml") {
            let (nickname, profiles) =
                exchange::birth_config(&zip.read("config/bot_config.toml", 32 * 1024 * 1024)?);
            summary.persona = profiles
                .iter()
                .any(|e| e.item.key == "persona-config/current");
            summary.saved_personas = profiles
                .iter()
                .filter(|r| r.item.key.starts_with("persona-saved/"))
                .count();
            summary.suggested_name = nickname.as_deref().and_then(name).or_else(|| {
                profiles
                    .iter()
                    .find(|r| r.item.key == "persona-config/current")
                    .and_then(|r| name(r.item.metadata["selected_profile"].as_str()?))
            });
            source
                .source
                .components
                .push("config/bot_config.toml".into());
            source.entries.extend(profiles);
        }
        media::stage(
            media::Files::Backup(&mut zip),
            &mut source,
            &mut summary,
            progress,
        )?;
        if exchanges {
            let mut keys = source.entries.iter().map(|e| e.item.key.clone()).collect();
            for member in zip
                .members
                .keys()
                .filter(|p| p.starts_with("data/") && p.ends_with(".amembundle"))
                .cloned()
                .collect::<Vec<_>>()
            {
                let bytes = zip.read(&member, portable_zip::MAX_MEMBER)?;
                let mut nested = portable_zip::Archive::open(&bytes)?;
                let m: Value =
                    serde_json::from_slice(&nested.read("manifest.json", 2 * 1024 * 1024)?)?;
                if m["format"] != "a-memorix-memory-bundle" {
                    return Err(bad("nested file is not a memory bundle"));
                }
                backup::append(
                    &mut source,
                    &mut keys,
                    bundle::scan(&bytes, sha(&bytes))?,
                    &member,
                )?;
            }
        }
        progress("mapping", 0, 0);
        Ok((source, summary))
    }
}
