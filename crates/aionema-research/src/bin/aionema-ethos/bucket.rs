//! Export private, validated source groups. Reading and retrieval precede
//! label projection. No platform, production store, trainer or model hub.
#[path = "bucket/project.rs"]
mod project;
#[cfg(test)]
#[path = "bucket/tests.rs"]
mod tests;

use super::{Path, Result, Value, json};
use aionema_life::{
    ethos::e5::Bundle,
    memory_set::{FEATURE_SCHEMA, Input},
    recall_features::SIGNALS,
};
use aionema_migration::ranker_source::{self, Group, Supervision};
use aionema_runtime::ethos::memory_ranking::input::{self, Observation, Prefix};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufWriter, Write};

#[derive(Serialize)]
struct Example<'a> {
    group_id: &'a str,
    family_id: &'a str,
    source_id: &'a str,
    split: &'a str,
    language: &'a str,
    purpose: &'a str,
    pair_id: Option<&'a str>,
    candidate_ids: Vec<String>,
    input: Input,
    supervision: Supervision,
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct Sink {
    name: String,
    out: BufWriter<File>,
    hash: Sha256,
    bytes: u64,
    rows: usize,
}

impl Sink {
    fn new(root: &Path, name: String) -> Result<Self> {
        Ok(Self {
            out: BufWriter::new(File::create_new(root.join(&name))?),
            name,
            hash: Sha256::new(),
            bytes: 0,
            rows: 0,
        })
    }
    fn append(&mut self, row: &impl Serialize) -> Result<()> {
        let mut line = serde_json::to_vec(row)?;
        line.push(b'\n');
        self.out.write_all(&line)?;
        self.hash.update(&line);
        self.bytes += line.len() as u64;
        self.rows += 1;
        Ok(())
    }
    fn finish(mut self) -> Result<Value> {
        self.out.flush()?;
        self.out.get_ref().sync_all()?;
        Ok(
            json!({"file":self.name,"sha256":format!("{:x}",self.hash.finalize()),"bytes":self.bytes,"rows":self.rows}),
        )
    }
}

#[derive(Default)]
struct Quality {
    counts: BTreeMap<String, usize>,
    features: [usize; 24],
    relations: [usize; 16],
    labels: [usize; 4],
    eligible: usize,
    candidates: usize,
}

impl Quality {
    fn add(&mut self, key: String) {
        *self.counts.entry(key).or_default() += 1;
    }
    fn record(&mut self, row: &Example<'_>) {
        self.eligible += 1;
        self.candidates += row.candidate_ids.len();
        for (name, value) in [
            ("split", row.split),
            ("language", row.language),
            ("source", row.source_id),
            ("outcome", row.supervision.outcome.as_str()),
        ] {
            self.add(format!("{name}/{value}"));
        }
        self.add(format!("state/{}", row.input.pattern));
        if row.input.person_ok
            && row.input.rel.iter().enumerate().any(|(i, edges)| {
                edges.iter().enumerate().any(|(j, r)| {
                    i != j
                        && r[10] == 1.
                        && r[26] == 1.
                        && row.input.cap[i] > 0.
                        && row.input.cap[j] > 0.
                        && !row.input.exclude[i][j]
                })
            })
        {
            self.add("coverage/visible_goal_peers".into());
        }
        for label in row.supervision.labels.values() {
            for (counter, value) in self
                .labels
                .iter_mut()
                .zip([label.r, label.u, label.m, label.p])
            {
                *counter += usize::from(value.is_some());
            }
        }
        for (i, known) in row
            .input
            .known
            .iter()
            .enumerate()
            .take(row.candidate_ids.len())
        {
            for (n, &on) in self.features.iter_mut().zip(known) {
                *n += usize::from(on);
            }
            for edge in row.input.rel[i].iter().take(row.candidate_ids.len()) {
                for (n, &on) in self.relations.iter_mut().zip(&edge[16..]) {
                    *n += usize::from(on == 1.);
                }
            }
        }
    }
    fn report(&self) -> Value {
        json!({"groups":self.eligible,"candidates":self.candidates,"counts":self.counts,
            "known_r_u_m_p":self.labels,"measured_features":self.features,"measured_relations":self.relations,
            "release_ready":false,
            "requires":["independent review and adjudication","source and language coverage","calibration and verified deployment masks"],
            "limitations":["ordinal groups have no elapsed time or personality trajectory",
                "ordinary synthetic observations carry no identity-write authority",
                "text-only groups have no multimodal rank","absent labels are unknown"]})
    }
}

fn encode<'a>(g: &'a Group, prefix: &mut Prefix<'_>) -> Result<(Example<'a>, Value)> {
    let replay = if g.clock == "synthetic_ms" {
        let history: Vec<_> = g
            .events
            .iter()
            .map(|e| Observation {
                id: &e.source_ref,
                text: &e.text,
                at: e.at,
            })
            .collect();
        Some(prefix.replay(
            &history,
            Observation {
                id: &g.query_ref,
                text: &g.query,
                at: g.watermark,
            },
        )?)
    } else {
        None
    };
    project::group(g, replay.as_ref(), |s| Ok(prefix.embedding(s)?.to_vec()))
}

fn write(root: &Path, name: &str, value: &Value) -> Result<String> {
    let bytes = serde_json::to_vec_pretty(value)?;
    let mut file = File::create_new(root.join(name))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(sha(&bytes))
}

fn source_digest(source: &Path) -> Result<String> {
    let manifest = source.join("manifest.json");
    let stat = fs::symlink_metadata(&manifest)?;
    if !stat.is_file() || stat.len() > 4 << 20 {
        return Err("invalid source manifest".into());
    }
    Ok(sha(&fs::read(manifest)?))
}

/// Only validated train, development and calibration groups enter model
/// extraction. The sealed partition never enters the embedding cache.
pub(super) fn run(core: &Path, e5: &Path, source: &Path, output: &Path) -> Result<Value> {
    if output.symlink_metadata().is_ok() {
        return Err("output directory must be new".into());
    }
    let sources = source_digest(source)?;
    let mut groups = ranker_source::read_groups(source)?;
    if sources != source_digest(source)? {
        return Err("source manifest changed during export".into());
    }
    let mut quality = Quality::default();
    let before = groups.len();
    groups.retain(|g| g.split != "sealed");
    quality
        .counts
        .insert("omitted/sealed".into(), before - groups.len());
    // Oversized sources are quarantined as whole groups. Never silently
    // truncate a text or export only one member of a paired timeline.
    let oversized = |g: &Group| {
        g.query.chars().count() > 16_384
            || g.events.iter().any(|e| {
                (e.candidate || g.clock == "synthetic_ms") && e.text.chars().count() > 16_384
            })
    };
    let held: BTreeSet<_> = groups
        .iter()
        .filter(|g| oversized(g))
        .filter_map(|g| g.pair_id.clone())
        .collect();
    let before = groups.len();
    groups.retain(|g| !oversized(g) && g.pair_id.as_ref().is_none_or(|id| !held.contains(id)));
    quality
        .counts
        .insert("omitted/e5_length_or_pair".into(), before - groups.len());
    groups.sort_by(|a, b| {
        (&a.split, &a.source_id, &a.scope, &a.group_id).cmp(&(
            &b.split,
            &b.source_id,
            &b.scope,
            &b.group_id,
        ))
    });
    let bundle = Bundle::open(core, e5)?;
    let config = bundle
        .core
        .config_sha256()
        .ok_or("missing validated Ethos configuration")?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::tempdir_in(parent)?;
    let root = stage.path();
    let mut files = BTreeMap::<String, Sink>::new();
    let mut audit = Sink::new(root, "evidence.jsonl".into())?;
    let mut split = Sha256::new();
    let mut labels = Sha256::new();
    let mut pairs = BTreeMap::new();
    let mut owners = BTreeMap::new();
    for batch in groups
        .chunk_by(|a, b| a.split == b.split && a.source_id == b.source_id && a.scope == b.scope)
    {
        let mut prefix = Prefix::new(&bundle, &batch[0].scope)?;
        for g in batch {
            if !g.events.iter().any(|e| e.candidate) {
                quality.add("omitted/empty_pool".into());
                continue;
            }
            let (row, evidence) = encode(g, &mut prefix)?;
            let vectors = row
                .candidate_ids
                .iter()
                .zip(&row.input.v)
                .map(|(id, v)| Ok((id, sha(&serde_json::to_vec(v)?))))
                .collect::<Result<BTreeMap<_, _>>>()?;
            let mut signatures = vectors.values().collect::<Vec<_>>();
            signatures.sort_unstable();
            let content = sha(&serde_json::to_vec(&(&row.input.q, signatures))?);
            if owners
                .insert(content, row.split)
                .is_some_and(|s| s != row.split)
            {
                return Err("identical query and candidate content across partitions".into());
            }
            if let Some(pair) = row.pair_id {
                let pin = sha(&serde_json::to_vec(&(&row.input.q, vectors))?);
                if let Some(other) = pairs.remove(pair) {
                    if other != pin {
                        return Err("paired candidate pool or embedding mismatch".into());
                    }
                } else {
                    pairs.insert(pair, pin);
                }
            }
            split.update(serde_json::to_vec(&(
                row.group_id,
                row.family_id,
                row.source_id,
                row.split,
                row.pair_id,
            ))?);
            labels.update(serde_json::to_vec(&(row.group_id, &row.supervision))?);
            let name = format!("bucket-{}-{}.jsonl", row.input.valid.len(), row.split);
            if !files.contains_key(&name) {
                files.insert(name.clone(), Sink::new(root, name.clone())?);
            }
            files
                .get_mut(&name)
                .expect("initialized shard")
                .append(&row)?;
            audit.append(&evidence)?;
            quality.record(&row);
        }
    }
    if files.is_empty() || !pairs.is_empty() {
        return Err("no eligible groups or incomplete counterfactual pair".into());
    }
    let shards = files
        .into_values()
        .map(Sink::finish)
        .collect::<Result<Vec<_>>>()?;
    let report = quality.report();
    let manifest = json!({"schema":"aionema-memory-set-data-v1","shards":shards,
        "evidence":audit.finish()?,"source_manifest_sha256":sources,"quality":report,
        "generator_sha256":sha(include_str!("bucket/project.rs").replace("\r\n","\n").as_bytes()),
        "feature_schema":FEATURE_SCHEMA,"state_schema":"aionema-personality-signals-v1",
        "binding_sha256":bundle.descriptor.binding_sha256});
    let digest = write(root, "manifest.json", &manifest)?;
    let features = json!({"schema":FEATURE_SCHEMA,"features":SIGNALS,"relations":input::RELATIONS,
        "states":input::STATES,"manifest_sha256":digest,"hashes":{
            "e5":bundle.descriptor.weights_sha256,"ethos":bundle.core.descriptor().model_sha256,
            "ethos_config":config,"projection":bundle.descriptor.projection_sha256,
            "tokenizer":bundle.descriptor.tokenizer_sha256,"extractor":input::extractor_sha256(),
            "relation_dictionary":input::relation_dictionary_sha256(),"sources":sources,
            "split":format!("{:x}",split.finalize()),"labels":format!("{:x}",labels.finalize())}});
    let feature_digest = write(root, "features.json", &features)?;
    if output.symlink_metadata().is_ok() {
        return Err("output directory appeared during export".into());
    }
    fs::rename(root, output)?;
    Ok(json!({"manifest_sha256":digest,"features_sha256":feature_digest,"quality":report}))
}
