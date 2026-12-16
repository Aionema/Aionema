//! Fixed upstream train layouts. No downloader, dataset autodetection or
//! fallback from an unknown split. A repository license alone is insufficient.
use super::*;
use crate::portable_zip::Archive;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    pub schema: u16,
    #[serde(default)]
    pub synthetic_families: usize,
    pub files: Vec<Shard>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Shard {
    pub dataset: String,
    revision: String,
    path: String,
    split: String,
    language: String,
    collection: String,
    url: String,
    license: String,
    sha256: String,
    license_sha256: String,
    reviewed_by: String,
    original_rights: bool,
    derived_training: bool,
    distribution_reviewed: bool,
    holdout_disjoint: bool,
}

const CROSS: &str = "df82c9fdff91b9b130f2d6b89110d3870ba6260e";
const KD: &str = "653db76432de09a004ba708a68f8bbd5500e6bec";
const QM: &str = "83d7768c1f2b4dfeb091385d3dc7e239b8e5bb7e";

fn templates() -> Vec<Shard> {
    let entry = |dataset: &str, upstream: &str, revision: &str, path: &str, meeting: bool| Shard {
        dataset: dataset.into(),
        revision: revision.into(),
        path: path.into(),
        split: "train".into(),
        language: if meeting { "en" } else { "zh" }.into(),
        collection: if meeting { "meeting" } else { "human_dialogue" }.into(),
        url: format!("https://github.com/{upstream}/blob/{revision}/{path}"),
        license: if meeting { "MIT" } else { "Apache-2.0" }.into(),
        sha256: String::new(),
        license_sha256: String::new(),
        reviewed_by: String::new(),
        original_rights: false,
        derived_training: false,
        distribution_reviewed: false,
        holdout_disjoint: false,
    };
    let mut files = vec![
        entry(
            "crosswoz",
            "thu-coai/CrossWOZ",
            CROSS,
            "data/crosswoz/train.json.zip",
            false,
        ),
        entry(
            "qmsum",
            "Yale-LILY/QMSum",
            QM,
            "data/ALL/jsonl/train.jsonl",
            true,
        ),
    ];
    for domain in ["film", "music", "travel"] {
        files.push(entry(
            "kdconv",
            "thu-coai/KdConv",
            KD,
            &format!("data/{domain}/train.json"),
            false,
        ));
    }
    files
}

/// An unapproved template. Supply actual digests and rights determinations
/// locally. The importer accepts only the listed layouts and revisions.
pub fn catalog() -> Value {
    json!({
        "plan":Plan {schema:1, synthetic_families:0, files:templates()},
        "root":"PLAN directory / dataset / path",
        "license_file":"PLAN directory / dataset / LICENSE",
        "use":"local_training",
        "quarantined":{
            "ChMap-Data":"component revision, training split and holdout overlap unverified",
            "Overall_dialogue_review":"evaluation only",
            "PerLTQA":"noncommercial research only",
            "SGD":"share-alike review pending",
            "LongMemEval":"external holdout", "LoCoMo":"external holdout",
            "GroupMemBench":"external holdout", "OP-Bench":"external holdout"
        }
    })
}

pub(super) fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl Plan {
    pub(super) fn check(&self) -> Result<()> {
        if self.schema != 1
            || self.synthetic_families > 5000
            || self.files.len() > 5
            || (self.synthetic_families == 0 && self.files.is_empty())
        {
            return Err(bad("unsupported or empty source plan"));
        }
        let pinned = templates();
        let mut paths = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        for f in &self.files {
            if !pinned.iter().any(|p| {
                f.dataset == p.dataset
                    && f.path == p.path
                    && f.revision == p.revision
                    && f.split == p.split
                    && f.language == p.language
                    && f.collection == p.collection
                    && f.url == p.url
                    && f.license == p.license
            }) || !paths.insert(&f.path)
                || !hashes.insert(&f.sha256)
                || !digest(&f.sha256)
                || !digest(&f.license_sha256)
                || !validate::key(&f.reviewed_by)
                || !f.original_rights
                || !f.derived_training
                || !f.distribution_reviewed
                || !f.holdout_disjoint
            {
                return Err(bad("unapproved, duplicate or unpinned training shard"));
            }
        }
        Ok(())
    }

    pub(super) fn permits(&self, g: &Group) -> bool {
        if g.source_id == "original-v1" {
            return self.synthetic_families > 0
                && g.clock == "synthetic_ms"
                && g.family_id
                    .strip_prefix("story-")
                    .and_then(|v| v.parse::<usize>().ok())
                    .is_some_and(|v| v < self.synthetic_families);
        }
        self.files.iter().any(|f| {
            f.id() == g.source_id
                && f.language == g.language
                && g.clock == "ordinal"
                && g.scope.starts_with(&format!("{}-", g.source_id))
        })
    }
}

fn local(root: &Path, file: &str, hash: &str, limit: u64) -> Result<Vec<u8>> {
    let mut path = root.to_path_buf();
    for component in file.split('/') {
        path.push(component);
        if path.symlink_metadata()?.is_symlink() {
            return Err(bad("source paths cannot contain links"));
        }
    }
    let raw = bytes(&path, limit)?;
    if raw.is_empty() || raw.starts_with(b"version https://git-lfs.") || sha(&raw) != hash {
        return Err(bad("missing content or invalid source digest"));
    }
    Ok(raw)
}

impl Shard {
    fn id(&self) -> String {
        format!("{}-{}", self.dataset, &self.sha256[..16])
    }

    pub(super) fn parse(&self, base: &Path, batch: &mut Batch) -> Result<()> {
        let root = base.join(&self.dataset);
        if !root.symlink_metadata()?.is_dir() {
            return Err(bad("invalid source root"));
        }
        local(&root, "LICENSE", &self.license_sha256, 1 << 20)?;
        let raw = local(&root, &self.path, &self.sha256, 256 << 20)?;
        let before = batch.groups.len();
        match self.dataset.as_str() {
            "crosswoz" => {
                let mut zip = Archive::open(&raw)?;
                if zip.members.len() != 1 {
                    return Err(bad("expected one train.json member"));
                }
                let rows: BTreeMap<String, Dialogue> =
                    serde_json::from_slice(&zip.read("train.json", 256 << 20)?)?;
                for (id, dialogue) in rows {
                    if !validate::key(&id) {
                        return Err(bad("invalid dialogue key"));
                    }
                    self.dialogue(&id, dialogue, batch)?;
                }
            }
            "kdconv" => {
                let rows: Vec<Dialogue> = serde_json::from_slice(&raw)?;
                for (i, dialogue) in rows.into_iter().enumerate() {
                    self.dialogue(&i.to_string(), dialogue, batch)?;
                }
            }
            "qmsum" => {
                for (line, row) in raw.split(|b| *b == b'\n').enumerate() {
                    if row.iter().all(u8::is_ascii_whitespace) {
                        continue;
                    }
                    if row.len() as u64 > MAX_LINE {
                        return Err(bad("meeting exceeds input limit"));
                    }
                    self.meeting(line, serde_json::from_slice(row)?, batch)?;
                }
            }
            _ => return Err(bad("non-training source")),
        }
        if batch.groups.len() == before {
            return Err(bad("empty training shard"));
        }
        Ok(())
    }

    fn base(&self, id: &str) -> Group {
        let source_id = self.id();
        let scope = format!("{source_id}-{id}");
        Group {
            schema: 1,
            group_id: scope.clone(),
            family_id: scope.clone(),
            source_id,
            split: String::new(),
            language: self.language.clone(),
            purpose: "explicit".into(),
            scope,
            permission: "local_training".into(),
            pair_id: None,
            watermark: 0,
            clock: "ordinal".into(),
            budget: 1024,
            max_items: 4,
            query: String::new(),
            query_ref: String::new(),
            query_entities: vec![],
            events: vec![],
            relations: vec![],
            supervision: Supervision::default(),
        }
    }

    fn dialogue(&self, id: &str, dialogue: Dialogue, batch: &mut Batch) -> Result<()> {
        let cross = self.dataset == "crosswoz";
        let mut g = self.base(id);
        let rows = dialogue.messages;
        if rows.len() < 2 || rows.len() > 4096 {
            return Err(bad("invalid dialogue length"));
        }
        // One turn per conversation. Never expose the response, final goal,
        // KB values, system-relaxed state or attrs absent from visible text.
        let query = rows
            .iter()
            .enumerate()
            .skip(1)
            .rfind(|(i, turn)| {
                // The unlabelled format alternates speaker 0 and speaker 1.
                // Select the final speaker-0 turn and withhold the answer.
                if cross {
                    turn.role.as_deref() == Some("usr")
                } else {
                    i % 2 == 0
                }
            })
            .map(|(i, _)| i);
        let Some(query) = query else { return Ok(()) };
        for (i, turn) in rows.into_iter().take(query + 1).enumerate() {
            let at = i as i64 + 1;
            let source_ref = format!("{}/messages/{i}", g.scope);
            // The archive supplies these annotations. A missing annotation
            // stays absent even if another turn uses the same wording.
            let visible: BTreeSet<_> = turn
                .attrs
                .iter()
                .filter_map(|attr| attr.get("name")?.as_str())
                .chain(
                    turn.dialog_act
                        .iter()
                        .filter_map(|act| act.get(3)?.as_str()),
                )
                .chain(
                    turn.user_state
                        .iter()
                        .filter_map(|state| state.get(3)?.as_str()),
                )
                .filter(|name| !name.trim().is_empty() && turn.text.contains(name))
                .map(str::to_string)
                .collect();
            if i == query {
                g.watermark = at;
                g.query_entities = visible.into_iter().collect();
                g.query = turn.text;
                g.query_ref = source_ref;
                break;
            }
            let speaker = if cross {
                match turn.role.as_deref() {
                    Some("usr") => "speaker-0",
                    Some("sys") => "speaker-1",
                    _ => return Err(bad("unknown speaker role")),
                }
            } else if i % 2 == 0 {
                "speaker-0"
            } else {
                "speaker-1"
            };
            let fact = turn.attrs.iter().find_map(|attr| {
                let name = attr.get("name")?.as_str()?;
                let key = attr.get("attrname")?.as_str()?;
                (visible.contains(name) && !key.is_empty() && turn.text.contains(key))
                    .then(|| format!("{name}/{key}"))
            });
            g.events.push(Event {
                id: format!("{}-e{i}", g.scope),
                revision: 1,
                at,
                speaker: speaker.into(),
                text: turn.text,
                source_ref,
                entities: visible.into_iter().collect(),
                episode: Some(g.scope.clone()),
                fact,
                goal: None,
                candidate: true,
            });
        }
        // No annotated relevance or permission to mention is implied by a turn.
        batch.add(g)
    }

    fn meeting(&self, line: usize, meeting: Meeting, batch: &mut Batch) -> Result<()> {
        let mut base = self.base(&line.to_string());
        let mut speakers = BTreeMap::new();
        let count = meeting.meeting_transcripts.len();
        if count == 0 || count > 16_384 {
            return Err(bad("invalid transcript size"));
        }
        for (i, turn) in meeting.meeting_transcripts.into_iter().enumerate() {
            if turn.speaker.trim().is_empty() {
                return Err(bad("missing meeting speaker"));
            }
            let next = speakers.len();
            let speaker = *speakers.entry(turn.speaker).or_insert(next);
            // Preserve the original index even for nonverbal transcript gaps.
            if turn.content.trim().is_empty() {
                continue;
            }
            base.events.push(Event {
                id: format!("{}-e{i}", base.scope),
                revision: 1,
                at: i as i64 + 1,
                speaker: format!("speaker-{speaker}"),
                text: turn.content,
                source_ref: format!("{}/meeting_transcripts/{i}", base.scope),
                entities: vec![],
                episode: Some(base.scope.clone()),
                fact: None,
                goal: None,
                candidate: true,
            });
        }
        if base.events.is_empty() {
            return Err(bad("empty meeting"));
        }
        base.watermark = count as i64 + 1;
        for (i, question) in meeting.specific_query_list.into_iter().enumerate() {
            let mut g = base.clone();
            g.group_id = format!("{}-q{i}", g.scope);
            g.query = question.query;
            g.query_ref = format!("{}/specific_query_list/{i}", g.scope);
            let mut slots = Vec::new();
            for [start, end] in question.relevant_text_span {
                let (start, end) = (index(&start)?, index(&end)?);
                if start > end || end >= count {
                    return Err(bad("invalid QMSum evidence range"));
                }
                let mut slot = vec![];
                for event in &g.events {
                    if (start..=end).contains(&(event.at as usize - 1)) {
                        slot.push(event.id.clone());
                        g.supervision.labels.insert(
                            event.id.clone(),
                            Label::from_values([Some(1.), None, None, None], "qmsum_span", 1.),
                        );
                    }
                }
                if slot.is_empty() {
                    return Err(bad("empty QMSum evidence range"));
                }
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
            if !slots.is_empty() {
                g.supervision.slots = slots;
                g.supervision.outcome = "answerable".into();
                g.supervision.origin = "qmsum_span".into();
            }
            batch.add(g)?;
        }
        Ok(())
    }
}

fn index(v: &Value) -> Result<usize> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| v.as_str()?.parse().ok())
        .ok_or_else(|| bad("invalid transcript offset"))
}

// Unused upstream fields are deliberately ignored, including answer text.
#[derive(Deserialize)]
struct Dialogue {
    messages: Vec<Turn>,
}
#[derive(Deserialize)]
struct Turn {
    #[serde(alias = "content", alias = "message")]
    text: String,
    role: Option<String>,
    #[serde(default)]
    attrs: Vec<Value>,
    #[serde(default)]
    dialog_act: Vec<Value>,
    #[serde(default)]
    user_state: Vec<Value>,
}
#[derive(Deserialize)]
struct Meeting {
    meeting_transcripts: Vec<Utterance>,
    specific_query_list: Vec<Question>,
}
#[derive(Deserialize)]
struct Utterance {
    speaker: String,
    content: String,
}
#[derive(Deserialize)]
struct Question {
    query: String,
    #[serde(default)]
    relevant_text_span: Vec<[Value; 2]>,
}
