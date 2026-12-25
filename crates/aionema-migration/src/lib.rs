//! Read-only adapters for offline source files. Parsing never contacts a model, platform or legacy host.
mod backup;
pub mod birth;
mod bundle;
mod canonical;
pub mod continuity;
mod exchange;
mod instance;
pub mod lifebundle;
mod portable_zip;
pub mod ranker_source;
mod semantic;
pub mod transfer;

use aionema_life::Audience;
use aionema_memory::{
    archive::{Material, Status},
    learning::Kind,
};
pub use aionema_runtime::store::archive::sha;
pub use exchange::export_personality;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::Path;

pub const REFERENCE: &str = "MaiBot v1.4.9 (8bcdd666dc6e490b41cadf0dd31532882bdea623)";
pub const MAX_INPUT: u64 = 1_077_936_128;
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("I/O: {0}")]
    Io(#[from] io::Error),
    #[error("invalid JSON at line {line}, column {column}")]
    Json { line: usize, column: usize },
    #[error("unsupported or invalid ZIP container")]
    Zip,
    #[error(transparent)]
    Store(#[from] aionema_runtime::store::StoreError),
    #[error("staging database: {0}")]
    Sql(#[from] rusqlite::Error),
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json {
            line: e.line(),
            column: e.column(),
        }
    }
}
impl From<zip::result::ZipError> for Error {
    fn from(_: zip::result::ZipError) -> Self {
        Self::Zip
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub(crate) fn bad(message: &'static str) -> Error {
    Error::Invalid(message)
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, Serialize)]
pub struct Origin {
    pub key: String,
    pub audience: Option<Audience>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub item: Material,
    pub origins: Vec<Origin>,
    pub unresolved: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Note {
    pub code: String,
    pub subject: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub sha256: String,
    pub format: String,
    pub version: u64,
    pub level: Option<String>,
    pub manifest: Value,
    pub components: Vec<String>,
    pub notes: Vec<Note>,
}
/// Counts before identity mapping, explicit selection and isolated replay.
/// Missing-material counts can overlap. No labels, claims or message text
/// are returned by this report.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Coverage {
    pub objects: usize,
    pub catalog_candidates: usize,
    pub archive_only: usize,
    pub pending_review: usize,
    pub deleted: usize,
    pub unresolved: usize,
    pub missing_parents: usize,
    pub missing_media: usize,
    pub missing_body: usize,
    pub unknown_source_time: usize,
    pub verified_vectors_unused: usize,
}

#[derive(Clone, Debug)]
pub struct Intake {
    pub source: Source,
    pub entries: Vec<Entry>,
    pub images: BTreeMap<String, Vec<u8>>,
    // The full WebUI path keeps only content-addressed handles here. Cloning
    // an intake does not duplicate its original archive or decoded images.
    media: Option<std::sync::Arc<birth::Media>>,
}
impl Intake {
    fn new(hash: String, format: &str, version: u64) -> Self {
        Self {
            source: Source {
                sha256: hash,
                format: format.into(),
                version,
                level: None,
                manifest: Value::Null,
                components: vec![],
                notes: vec![],
            },
            entries: vec![],
            images: BTreeMap::new(),
            media: None,
        }
    }
    // Keep the convenient byte map for small standalone imports. The
    // file-backed API remains identical for arbitrarily large libraries.
    fn finish(mut self) -> Result<Self> {
        if let Some(media) = &self.media {
            let mut size = 0u64;
            for id in &media.ids {
                size = size.saturating_add(media.dir.path().join(id).metadata()?.len());
                if size > 4 * 1024 * 1024 {
                    return Ok(self);
                }
            }
            for id in &media.ids {
                let bytes = self.load_image(id)?;
                self.images.insert(id.clone(), bytes);
            }
            self.media = None;
        }
        Ok(self)
    }
    fn note(&mut self, code: &str, subject: &str) {
        self.source.notes.push(Note {
            code: code.into(),
            subject: subject.into(),
        });
    }
    pub(crate) fn media_ids(&self) -> BTreeSet<&str> {
        self.images
            .keys()
            .map(String::as_str)
            .chain(
                self.media
                    .iter()
                    .flat_map(|m| m.ids.iter().map(String::as_str)),
            )
            .collect()
    }
    pub fn has_image(&self, id: &str) -> bool {
        self.images.contains_key(id) || self.media.as_ref().is_some_and(|m| m.ids.contains(id))
    }
    pub fn load_image(&self, id: &str) -> aionema_runtime::store::Result<Vec<u8>> {
        if let Some(data) = self.images.get(id) {
            return Ok(data.clone());
        }
        let store = self
            .media
            .as_ref()
            .filter(|v| v.ids.contains(id))
            .ok_or(aionema_runtime::store::StoreError::Stale)?;
        // Only generated SHA-256 names from the private store are accepted.
        let path = store.dir.path().join(id);
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(aionema_runtime::store::archive::MAX_ARCHIVE_MEDIA as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > aionema_runtime::store::archive::MAX_ARCHIVE_MEDIA || sha(&bytes) != id {
            return Err(aionema_runtime::store::StoreError::Stale);
        }
        Ok(bytes)
    }
    pub fn coverage(&self) -> Coverage {
        let keys: BTreeSet<_> = self.entries.iter().map(|e| &e.item.key).collect();
        let mut totals = Coverage {
            objects: self.entries.len(),
            verified_vectors_unused: self
                .source
                .notes
                .iter()
                .filter(|n| n.code == "verified_vectors_unused")
                .count(),
            ..Coverage::default()
        };
        for row in &self.entries {
            let item = &row.item;
            match item.status {
                Status::PendingReview => totals.pending_review += 1,
                Status::Deleted => totals.deleted += 1,
                status
                    if status.available()
                        && item.projection.is_some()
                        && row.unresolved.is_empty() =>
                {
                    totals.catalog_candidates += 1;
                }
                _ => totals.archive_only += 1,
            }
            totals.unresolved += usize::from(!row.unresolved.is_empty());
            totals.missing_parents += item
                .parents
                .iter()
                .filter(|key| !keys.contains(key))
                .count();
            if item.image.as_ref().is_some_and(|id| !self.has_image(id))
                || matches!(
                    item.metadata["resource_status"].as_str(),
                    Some("missing_image_resource" | "upstream_missing_image" | "thumbnail_only")
                )
                || row
                    .unresolved
                    .iter()
                    .any(|issue| issue == "missing_image_resource")
            {
                totals.missing_media += 1;
            }
            if matches!(
                item.category.as_str(),
                "claim" | "profile" | "episode" | "paragraph"
            ) && item.text.trim().is_empty()
            {
                totals.missing_body += 1;
            }
            if item.projection.is_some() && item.source_time_ms.is_none() {
                totals.unknown_source_time += 1;
            }
        }
        totals
    }

    pub fn report(&self, details: bool) -> Value {
        let mut categories = BTreeMap::<&str, usize>::new();
        let mut origins = BTreeSet::new();
        let objects:Vec<_>=self.entries.iter().map(|e|{
            *categories.entry(&e.item.category).or_default()+=1;
            for origin in &e.origins{origins.insert(origin.key.as_str());}
            let mut row=json!({"key":e.item.key,"category":e.item.category,"status":e.item.status,"origins":e.origins,"parents":e.item.parents,"unresolved":e.unresolved});
            if details {
                if e.item.category.starts_with("legacy-") && (!e.item.status.available() || e.item.metadata["imported_history"] == true) {
                    row["source_location"] = json!({"path":e.item.metadata["source_path"],"table":e.item.metadata["table"],"row_id":e.item.metadata["row_id"],"receipt_evidence":e.item.metadata["receipt_evidence"]});
                } else {row["material"]=json!(e.item);}
            }
            row
        }).collect();
        json!({"reference":REFERENCE,"source":self.source,"counts":categories,"coverage":self.coverage(),"origins":origins,"objects":objects})
    }
}
fn key(kind: &str, id: &str) -> String {
    format!("{kind}/{id}")
}
fn composite(kind: &str, values: &[&str]) -> String {
    key(
        kind,
        &serde_json::to_string(values).expect("serializable source key"),
    )
}
fn material(
    key: String,
    category: &str,
    title: &str,
    text: &str,
    projection: Option<Kind>,
) -> Material {
    Material {
        key,
        category: category.into(),
        title: title.into(),
        text: text.into(),
        projection,
        status: Status::Active,
        source_time_ms: None,
        actor: None,
        parents: vec![],
        metadata: Value::Null,
        image: None,
        persona: None,
    }
}
fn entry(item: Material, origins: Vec<Origin>) -> Entry {
    Entry {
        item,
        origins,
        unresolved: vec![],
    }
}
fn unspecified(hash: &str) -> Origin {
    Origin {
        key: format!("unscoped/{hash}"),
        audience: None,
    }
}
fn read_bounded(input: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut out = vec![];
    input.take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(bad("input exceeds its configured byte limit"));
    }
    Ok(out)
}
pub fn inspect_file(path: &Path) -> Result<Intake> {
    if path.is_dir() {
        return backup::directory(path)?.finish();
    }
    if !path.is_file() {
        return Err(bad("expected a regular source file"));
    }
    if birth::is_webui_file(path)? {
        return birth::Upload::from_file(path, &mut |_, _, _| {})?
            .source(&mut |_, _, _| {})?
            .finish();
    }
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > MAX_INPUT {
        return Err(bad("source exceeds archive limit"));
    }
    inspect(
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("source"),
        &read_bounded(file, MAX_INPUT)?,
    )
}
fn backup_bytes(bytes: &[u8]) -> Result<Option<Intake>> {
    if !bytes.starts_with(b"PK") {
        return Ok(None);
    }
    let mut upload = birth::Upload::new()?;
    upload.push(bytes)?;
    if !upload.recognizes()? {
        return Ok(None);
    }
    Ok(Some(upload.source(&mut |_, _, _| {})?.finish()?))
}

/// Ordinary JSON and exchange bundles use the inline request path. A
/// WebUI ZIP is always handled by the file-backed backup reader.
pub fn inspect_upload(name: &str, bytes: &[u8]) -> Result<Intake> {
    if let Some(source) = backup_bytes(bytes)? {
        return Ok(source);
    }
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(bad("browser upload exceeds 2 MiB; use the local importer"));
    }
    if bytes.starts_with(b"PK") {
        let mut archive = portable_zip::Archive::open(bytes)?;
        let mut total: u64 = archive.members.values().sum();
        let limit = 16 * 1024 * 1024;
        if total > limit {
            return Err(bad(
                "expanded archive exceeds browser limit; use the local importer",
            ));
        }
        for (member, size) in archive.members.clone() {
            if member.starts_with("data/") && member.ends_with(".amembundle") {
                let nested_bytes = archive.read(&member, size)?;
                let nested = portable_zip::Archive::open(&nested_bytes)?;
                total += nested.members.values().sum::<u64>();
                if total > limit {
                    return Err(bad(
                        "expanded components exceed browser limit; use the local importer",
                    ));
                }
            }
        }
    }
    let intake = if bytes.starts_with(b"PK") {
        bundle::scan_bounded(bytes, sha(bytes), 2000)?
    } else {
        inspect(name, bytes)?
    };
    if intake.entries.len() > 2000 {
        return Err(bad("more than 2000 objects; use the local importer"));
    }
    Ok(intake)
}
pub fn inspect(name: &str, bytes: &[u8]) -> Result<Intake> {
    if let Some(source) = backup_bytes(bytes)? {
        return Ok(source);
    }
    if bytes.is_empty() || bytes.len() as u64 > MAX_INPUT {
        return Err(bad("invalid source size"));
    }
    let hash = sha(bytes);
    if bytes.starts_with(b"PK") {
        return bundle::scan(bytes, hash);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| bad("source text must be UTF-8"))?;
    exchange::scan(name, text, hash)
}
