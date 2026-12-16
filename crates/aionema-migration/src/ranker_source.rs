//! Offline source boundary for set ranking. No model or account access.
//! The retriever consumes the visible prefix only. Join supervision by event
//! ID after retrieval, and retain missing labels as unknown.
mod audit;
mod corpus;
mod partition;
mod review;
#[cfg(test)]
mod tests;
mod timeline;
mod validate;

use crate::{Result, bad, read_bounded};
pub use corpus::catalog;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
pub use validate::validate;

const MAX_GROUPS: usize = 100_000;
const MAX_EVENTS: usize = 2_000_000;
const MAX_LINE: u64 = 16 << 20;
const MAX_PACKAGE: u64 = 2 << 30;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub schema: u16,
    pub group_id: String,
    pub family_id: String,
    pub source_id: String,
    pub split: String,
    pub language: String,
    pub purpose: String,
    pub scope: String,
    pub permission: String,
    pub pair_id: Option<String>,
    pub watermark: i64,
    pub clock: String,
    pub budget: u32,
    pub max_items: u8,
    pub query: String,
    pub query_ref: String,
    /// Explicit, source-anchored annotations from this query's own turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub query_entities: Vec<String>,
    pub events: Vec<Event>,
    pub relations: Vec<Edge>,
    pub supervision: Supervision,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub id: String,
    pub revision: u32,
    pub at: i64,
    pub speaker: String,
    pub text: String,
    pub source_ref: String,
    pub entities: Vec<String>,
    pub episode: Option<String>,
    pub fact: Option<String>,
    pub goal: Option<String>,
    /// False for context-only observations, including paired prior histories.
    pub candidate: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub src: String,
    pub dst: String,
    pub kind: String,
    pub at: i64,
    pub evidence_refs: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub r: Option<f32>,
    pub u: Option<f32>,
    pub m: Option<f32>,
    pub p: Option<f32>,
    pub weights: [f32; 4],
    pub origins: [Option<String>; 4],
}

impl Label {
    fn values(&self) -> [Option<f32>; 4] {
        [self.r, self.u, self.m, self.p]
    }

    fn from_values(values: [Option<f32>; 4], origin: &str, weight: f32) -> Self {
        let [r, u, m, p] = values;
        Self {
            r,
            u,
            m,
            p,
            weights: values.map(|v| if v.is_some() { weight } else { 0. }),
            origins: values.map(|v| v.map(|_| origin.into())),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Supervision {
    /// Missing IDs have four unknown labels.
    pub labels: BTreeMap<String, Label>,
    /// Each inner set is one evidence slot with interchangeable alternatives.
    pub slots: Vec<Vec<String>>,
    pub acceptable: Vec<Vec<String>>,
    pub duplicates: Vec<Vec<String>>,
    pub counterevidence: Vec<Vec<String>>,
    pub requires: Vec<[String; 2]>,
    /// answerable | no_recall | miss | unknown
    pub outcome: String,
    pub origin: String,
}

impl Default for Supervision {
    fn default() -> Self {
        Self {
            labels: BTreeMap::new(),
            slots: vec![],
            acceptable: vec![],
            duplicates: vec![],
            counterevidence: vec![],
            requires: vec![],
            outcome: "unknown".into(),
            origin: "unlabeled".into(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u16,
    parser: String,
    plan: corpus::Plan,
    groups_sha256: String,
    groups: usize,
    reviews_sha256: Option<String>,
    quality: Value,
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn regular(path: &Path, limit: u64) -> Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > limit {
        return Err(bad("expected a bounded regular source file"));
    }
    Ok(File::open(path)?)
}

fn bytes(path: &Path, limit: u64) -> Result<Vec<u8>> {
    read_bounded(regular(path, limit)?, limit)
}

fn lines(path: &Path, limit: u64, mut visit: impl FnMut(&[u8]) -> Result<()>) -> Result<String> {
    let mut reader = BufReader::new(regular(path, limit)?.take(limit + 1));
    let mut digest = Sha256::new();
    let mut total = 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut reader)
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)? as u64;
        if size == 0 {
            break;
        }
        total += size;
        if size > MAX_LINE || total > limit {
            return Err(bad("source exceeds input limit"));
        }
        digest.update(&line);
        visit(&line)?;
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[derive(Default)]
struct Batch {
    groups: Vec<Group>,
    events: usize,
    size: u64,
}

impl Batch {
    fn push(&mut self, group: Group, size: u64) -> Result<()> {
        self.events += group.events.len();
        self.size += size;
        if self.groups.len() >= MAX_GROUPS
            || self.events > MAX_EVENTS
            || size > MAX_LINE
            || self.size > MAX_PACKAGE
        {
            return Err(bad("source batch exceeds limits; use fewer shards"));
        }
        self.groups.push(group);
        Ok(())
    }

    fn add(&mut self, group: Group) -> Result<()> {
        let size = serde_json::to_vec(&group)?.len() as u64 + 32;
        self.push(group, size)
    }
}

/// Generate original timelines without reading an input file.
pub fn generate(families: usize, output: &Path) -> Result<Value> {
    build(
        corpus::Plan {
            schema: 1,
            files: vec![],
            synthetic_families: families,
        },
        Path::new("."),
        output,
    )
}

/// Only explicitly approved, pinned train files next to the plan are read.
pub fn prepare(plan: &Path, output: &Path) -> Result<Value> {
    build(
        serde_json::from_slice(&bytes(plan, 1 << 20)?)?,
        plan.parent().unwrap_or(Path::new(".")),
        output,
    )
}

fn build(plan: corpus::Plan, base: &Path, output: &Path) -> Result<Value> {
    plan.check()?;
    let mut batch = Batch::default();
    for file in &plan.files {
        file.parse(base, &mut batch)?;
    }
    timeline::generate(plan.synthetic_families, &mut batch)?;
    let mut groups = batch.groups;
    let isolation = partition::assign(&mut groups, false)?;
    publish(output, plan, groups, isolation, None)
}

fn publish(
    output: &Path,
    plan: corpus::Plan,
    groups: Vec<Group>,
    isolation: Value,
    reviews: Option<review::Reviewed>,
) -> Result<Value> {
    if output.symlink_metadata().is_ok() {
        return Err(bad("source output must be new"));
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::tempdir_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut out = BufWriter::new(File::create_new(stage.path().join("groups.jsonl"))?);
    let mut digest = Sha256::new();
    let mut total = 0;
    for group in &groups {
        validate(group)?;
        let mut line = serde_json::to_vec(group)?;
        line.push(b'\n');
        total += line.len() as u64;
        if line.len() as u64 > MAX_LINE || total > MAX_PACKAGE {
            return Err(bad("source output exceeds size limit"));
        }
        digest.update(&line);
        out.write_all(&line)?;
    }
    out.flush()?;
    out.get_ref().sync_all()?;
    drop(out);
    let mut quality = audit::report(&groups);
    quality["isolation"] = isolation;
    let reviews_sha256 = if let Some(reviewed) = reviews {
        fs::write(stage.path().join("reviews.jsonl"), &reviewed.bytes)?;
        quality["review"] = reviewed.report;
        Some(sha(&reviewed.bytes))
    } else {
        None
    };
    let manifest = Manifest {
        schema: 1,
        parser: "aionema-set-source-v1".into(),
        plan,
        groups_sha256: format!("{:x}", digest.finalize()),
        groups: groups.len(),
        reviews_sha256,
        quality,
    };
    fs::write(
        stage.path().join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    fs::rename(stage.path(), output)?;
    Ok(manifest.quality)
}

fn load(root: &Path) -> Result<(Manifest, Vec<Group>)> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(bad("expected source directory"));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes(&root.join("manifest.json"), 4 << 20)?)?;
    if manifest.schema != 1 || manifest.parser != "aionema-set-source-v1" {
        return Err(bad("unsupported source schema"));
    }
    manifest.plan.check()?;
    if let Some(expected) = &manifest.reviews_sha256 {
        if &sha(&bytes(&root.join("reviews.jsonl"), review::LIMIT)?) != expected {
            return Err(bad("annotation digest mismatch"));
        }
    }
    let mut batch = Batch::default();
    let digest = lines(&root.join("groups.jsonl"), MAX_PACKAGE, |line| {
        let group: Group = serde_json::from_slice(line)?;
        validate(&group)?;
        if !manifest.plan.permits(&group) {
            return Err(bad("unregistered group source"));
        }
        batch.push(group, line.len() as u64)
    })?;
    if digest != manifest.groups_sha256 || batch.groups.len() != manifest.groups {
        return Err(bad("source group digest or count mismatch"));
    }
    let isolation = partition::assign(&mut batch.groups, true)?;
    if manifest.quality.get("isolation") != Some(&isolation) {
        return Err(bad("invalid source isolation report"));
    }
    Ok((manifest, batch.groups))
}

/// Verify a local package before export. The manifest is a checksum record,
/// not a signature. Only use packages from a trusted source preparation run.
pub fn read_groups(root: &Path) -> Result<Vec<Group>> {
    Ok(load(root)?.1)
}

pub fn audit(root: &Path) -> Result<Value> {
    let (manifest, groups) = load(root)?;
    let mut report = audit::report(&groups);
    report["isolation"] = manifest.quality["isolation"].clone();
    if let Some(review) = manifest.quality.get("review") {
        report["review"] = review.clone();
    }
    if report != manifest.quality {
        return Err(bad("source quality report mismatch"));
    }
    Ok(report)
}

pub use review::{blind, review};
