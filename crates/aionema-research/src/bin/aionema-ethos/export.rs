//! Build a deterministic, synthetic-only workstation dataset using the
//! verified, frozen text assets. The command accepts no corpus or database.
#[path = "export/retrieve.rs"]
mod retrieve;
#[path = "export/scenes.rs"]
mod scenes;
#[path = "export/timeline.rs"]
mod timeline;
use super::*;
use aionema_life::{
    ethos::e5::Bundle,
    memory_rank::{self as rank, Features, Fingerprints, Inputs},
};
use aionema_runtime::ethos::daily::ranking::SyntheticPrefix;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::BufWriter;

pub const LIVES: usize = 50;
#[derive(Serialize)]
struct Candidate {
    v: Vec<f32>,
    f: Features,
    past_change: Option<[f32; 8]>,
    labels: [Option<f32>; 4],
}
#[derive(Serialize)]
struct Group<'a> {
    family: String,
    id: String,
    q: Vec<f32>,
    z: Option<&'a [f32]>,
    affect: Option<[f32; 8]>,
    change: Option<[f32; 8]>,
    items: Vec<Candidate>,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn file_hash(file: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    std::io::copy(&mut File::open(file)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

fn extraction_contract() -> Value {
    json!({
        "schema":rank::SCHEMA,"extractor":"synthetic-prefix-v1",
        "signals":rank::SIGNALS,"features":rank::X,"state":rank::STATE,
        "bm25":{"k1":1.2,"b":0.75,"terms":"cjk_bigrams_ascii_words"},
        "candidates":"prior_same_room_only",
        "sources":{
            "export":hash(include_bytes!("export.rs")),
            "scenarios":hash(include_bytes!("export/scenes.rs")),
            "timeline":hash(include_bytes!("export/timeline.rs")),
            "retrieve":hash(include_bytes!("export/retrieve.rs")),
            "signals":hash(include_bytes!("../../../../aionema-life/src/memory_rank/features.rs")),
            "trajectory":hash(include_bytes!("../../../../aionema-runtime/src/ethos/daily/ranking.rs")),
        }
    })
}

fn finish(mut file: BufWriter<File>) -> Result<()> {
    file.flush()?;
    file.get_ref().sync_all()?;
    Ok(())
}

#[derive(Default)]
struct Coverage {
    groups: usize,
    candidates: usize,
    empty: usize,
    high: usize,
    low: usize,
    missing: usize,
}
impl Coverage {
    fn check(&mut self, g: &Group<'_>) -> Result<()> {
        if !(1..=48).contains(&g.items.len()) {
            return Err("invalid synthetic group".into());
        }
        self.groups += 1;
        self.candidates += g.items.len();
        if g.z.is_none() {
            self.missing += 1;
        }
        if g.items.iter().all(|i| i.labels[1] == Some(0.)) {
            self.empty += 1;
        }
        for item in &g.items {
            for (k, v) in item.labels.iter().enumerate() {
                match v {
                    None if k == 3 => {}
                    Some(0.0 | 0.5 | 1.0) if k != 3 || g.z.is_some() => {}
                    _ => return Err("invalid synthetic label".into()),
                }
            }
            if item.labels[3] == Some(1.) {
                self.high += 1;
            }
            if item.labels[3] == Some(0.) {
                self.low += 1;
            }
        }
        Ok(())
    }
    fn report(&self) -> Result<Value> {
        if self.empty == 0 || self.empty == self.groups || self.high == 0 || self.low == 0 {
            return Err("training split is missing a required judgment".into());
        }
        Ok(
            json!({"groups":self.groups,"candidates":self.candidates,"empty":self.empty,
           "without_personality":self.missing,"high":self.high,"low":self.low}),
        )
    }
}

fn split(
    prefix: &mut SyntheticPrefix<'_>,
    root: &Path,
    valid: bool,
    lives: usize,
) -> Result<Value> {
    let name = if valid { "valid" } else { "train" };
    let total = if valid {
        scenes::VALID.len()
    } else {
        scenes::TRAIN.len()
    };
    let output = root.join("data").join(format!("{name}.jsonl"));
    let mut file = BufWriter::new(File::create_new(&output)?);
    let mut coverage = Coverage::default();
    for family in 0..total {
        for life in 0..lives {
            let time = timeline::build(valid, family, life);
            let rows = prefix.replay(&time.events)?;
            let group_id = format!("{name}-{family:03}");
            for query in &time.queries {
                let question = &time.events[query.source];
                let q = prefix.embedding(&question.text)?.to_vec();
                let mut docs: Vec<_> = time
                    .docs
                    .iter()
                    .filter(|d| {
                        d.at < question.at
                            && d.source.is_none_or(|n| {
                                n < query.source && time.events[n].scope == question.scope
                            })
                            && query
                                .actual_target
                                .is_none_or(|account| d.person == account)
                    })
                    .collect();
                // Stable rotation prevents the display order from encoding judgments.
                let n = docs.len();
                if n == 0 {
                    continue;
                }
                docs.rotate_left((query.source * 17 + life * 3 + family) % n);
                if (life + family) % 3 == 0 {
                    docs.reverse();
                }
                let vectors = docs
                    .iter()
                    .map(|d| prefix.embedding(&d.text).map(|x| x.to_vec()))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let measured = retrieve::extract(
                    query,
                    &question.text,
                    question.at,
                    &q,
                    &docs,
                    &vectors,
                    time.committed,
                );
                let current = (life % 7 != 5).then_some(&rows[query.source]);
                let mut items = Vec::with_capacity(n);
                for ((d, v), f) in docs.iter().zip(vectors).zip(measured) {
                    let past_change = d.source.map(|i| rows[i].change);
                    let mut labels = query.judgment(d, time.committed);
                    if current.is_none() {
                        labels[3] = None;
                    }
                    Inputs::pack(&q, &v, &f, current, past_change.as_ref())?;
                    items.push(Candidate {
                        v,
                        f,
                        past_change,
                        labels,
                    });
                }
                let row = Group {
                    family: group_id.clone(),
                    id: format!("{group_id}-{life:04}-{:03}", query.source),
                    q,
                    z: current.map(|c| c.z.as_slice()),
                    affect: current.map(|c| c.affect),
                    change: current.map(|c| c.change),
                    items,
                };
                coverage.check(&row)?;
                serde_json::to_writer(&mut file, &row)?;
                file.write_all(b"\n")?;
            }
        }
        eprintln!(
            "{name}: {}/{} families, {} groups",
            family + 1,
            total,
            coverage.groups
        );
    }
    finish(file)?;
    coverage.report()
}

pub fn run(core: &Path, e5: &Path, output: &Path, lives: usize) -> Result<Value> {
    if !(1..=100).contains(&lives) {
        return Err("choose 1 to 100 synthetic lives per family".into());
    }
    if output.try_exists()? {
        return Err("choose a new output directory".into());
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let bundle = Bundle::open(core, e5)?;
    let temp = tempfile::Builder::new()
        .prefix("aionema-ranker-")
        .tempdir_in(parent)?;
    let folder = temp.path().join("data");
    std::fs::create_dir(&folder)?;
    let contract = serde_json::to_vec_pretty(&extraction_contract())?;
    std::fs::write(temp.path().join("extractor.json"), &contract)?;
    let mut prefix = SyntheticPrefix::new(&bundle);
    let training = split(&mut prefix, temp.path(), false, lives)?;
    let validation = split(&mut prefix, temp.path(), true, lives)?;
    let meta = Fingerprints {
        schema: rank::SCHEMA.into(),
        synthetic_only: true,
        ethos_sha256: bundle.core.descriptor().model_sha256.clone(),
        ethos_config_sha256: bundle
            .core
            .config_sha256()
            .ok_or("missing inference configuration")?
            .into(),
        projection_sha256: bundle.projection.sha256.clone(),
        e5_sha256: bundle.descriptor.weights_sha256.clone(),
        tokenizer_sha256: bundle.descriptor.tokenizer_sha256.clone(),
        extractor_sha256: hash(&contract),
        train_sha256: file_hash(&folder.join("train.jsonl"))?,
        valid_sha256: file_hash(&folder.join("valid.jsonl"))?,
    };
    if !meta.valid() {
        return Err("invalid feature fingerprints".into());
    }
    std::fs::write(
        folder.join("features.json"),
        serde_json::to_vec_pretty(&meta)?,
    )?;
    let audit = json!({"schema":rank::SCHEMA,"synthetic_only":true,
        "protocol":"fixed-family-split-v1","lives_per_family":lives,
        "train":training,"valid":validation,"trained":false,
        "features_sha256":file_hash(&folder.join("features.json"))?,
        "train_families":scenes::TRAIN.iter().map(|s|s.topic).collect::<Vec<_>>(),
        "valid_families":scenes::VALID.iter().map(|s|s.topic).collect::<Vec<_>>(),
    });
    std::fs::write(
        temp.path().join("audit.json"),
        serde_json::to_vec_pretty(&audit)?,
    )?;
    // Reserve the user's destination atomically. Never replace a prior dataset.
    std::fs::create_dir(output)?;
    for item in ["audit.json", "extractor.json", "data"] {
        std::fs::rename(temp.path().join(item), output.join(item))?;
    }
    Ok(audit)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_families_are_disjoint_and_the_candidate_prefix_is_authorized() {
        let mut topics = std::collections::BTreeSet::new();
        for (valid, set) in [(false, scenes::TRAIN), (true, scenes::VALID)] {
            let mut labels = [false; 4];
            for (family, scene) in set.iter().enumerate() {
                assert!(topics.insert(scene.topic));
                let timeline = timeline::build(valid, family, 0);
                assert_eq!(timeline.queries.len(), 8);
                for q in &timeline.queries {
                    let e = &timeline.events[q.source];
                    let mut useful = false;
                    for d in &timeline.docs {
                        assert!(d.at < e.at);
                        if let Some(n) = d.source {
                            assert!(n < q.source);
                            assert_eq!(timeline.events[n].scope, e.scope);
                        }
                        if q.actual_target.is_some_and(|id| d.person != id) {
                            continue;
                        }
                        let y = q.judgment(d, timeline.committed);
                        useful |= y[1] != Some(0.);
                        labels[2] |= y[3] == Some(0.);
                        labels[3] |= y[3] == Some(1.);
                    }
                    labels[usize::from(useful)] = true;
                }
            }
            assert!(labels.into_iter().all(|present| present));
        }
    }
}
