//! Offline loading of the frozen Ethos core. Reading a bundle never executes its contents.
//!
//! The guide's v1 manifest binds each relative artifact path to its SHA-256. A core
//! bundle needs only `model.safetensors` for preencoded input. For text asset inspection,
//! the optional `text_assets` object names three additional entries in `artifacts`:
//! `encoder_weights`, `tokenizer`, and `retriever`. The latter identifies the frozen
//! retrieval configuration. This check verifies bytes and the supplied memory projection;
//! implementing the matching tokenizer, feature generation and retrieval is a host concern.

use super::{Ethos5M, PARAMETER_COUNT, PARAMETERS, Tensor};
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const MODEL: &str = "model.safetensors";
const CONFIG: &str = "model_config.json";
const FEATURES: &str = "feature_schema.json";
const ACTIONS: &str = "action_schema.json";
mod golden;
pub use golden::{VectorReport, verify_vectors};
const PROJECTION: &str = "memory_projection.safetensors";
const INITIAL: &str = "initial_state.safetensors";
const HEADER_LIMIT: usize = 1 << 20;
const STATE: &[(&str, &[usize])] = &[
    ("f", &[384]),
    ("a", &[128]),
    ("p", &[320]),
    ("i", &[192]),
    ("P", &[128, 128]),
];

/// The manifest hash pins both the selected model and the rest of its declared ABI assets.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    pub model_id: String,
    pub manifest_sha256: String,
    pub model_sha256: String,
    pub state_schema: String,
    pub feature_schema: String,
    pub action_schema: String,
    /// Omitted for the original fixed operators. Earlier readers ignored model_config.json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operators_sha256: Option<String>,
}

pub struct LoadedCore {
    config_sha256: Option<String>,
    model: Ethos5M,
    descriptor: Descriptor,
}

impl LoadedCore {
    /// Digest of the exact validated inference configuration file.
    pub fn config_sha256(&self) -> Option<&str> {
        self.config_sha256.as_deref()
    }

    pub fn model(&self) -> &Ethos5M {
        &self.model
    }

    pub fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }
}

pub struct TextAssets {
    pub descriptor: Descriptor,
    pub encoder_revision: String,
    pub memory_projection: MemoryProjection,
}

/// A frozen row-major FP32 matrix from the selected bundle, never regenerated from a seed.
pub struct MemoryProjection {
    pub sha256: String,
    values: Vec<f32>,
}

impl MemoryProjection {
    /// Project the L2-normalized mean of up to four previously authorized memory vectors.
    /// The caller selects the records and enforces their permissions before this pure call.
    pub fn project(&self, vectors: &[Vec<f32>]) -> Result<Vec<f32>> {
        if vectors.len() > 4 {
            return Err(invalid("memory retrieval allows at most four records"));
        }
        let mut mean = [0.0_f64; 384];
        if vectors.is_empty() {
            return Ok(vec![0.; 64]);
        }
        for vector in vectors {
            if vector.len() != mean.len() || vector.iter().any(|v| !v.is_finite()) {
                return Err(invalid("memory vector must contain 384 finite FP32 values"));
            }
            for (sum, &v) in mean.iter_mut().zip(vector) {
                *sum += f64::from(v);
            }
        }
        for v in &mut mean {
            *v /= vectors.len() as f64;
        }
        Ok(self.project_unit(mean, 0.))
    }

    /// Apply the training retriever's normalization threshold before and
    /// after projection. The caller has already selected and centered the rows.
    pub fn project_readout(&self, readout: &[f32]) -> Result<Vec<f32>> {
        let row: &[f32; 384] = readout
            .try_into()
            .map_err(|_| invalid("expected a 384-value memory readout"))?;
        if !row.iter().all(|v| v.is_finite()) {
            return Err(invalid("nonfinite memory readout"));
        }
        Ok(self.project_unit(row.map(f64::from), 1e-6))
    }

    fn project_unit(&self, mut mean: [f64; 384], eps: f64) -> Vec<f32> {
        normalize(&mut mean, eps);
        let mut out = [0.0_f64; 64];
        for (v, row) in mean.into_iter().zip(self.values.chunks_exact(64)) {
            for (sum, &weight) in out.iter_mut().zip(row) {
                *sum += v * f64::from(weight);
            }
        }
        normalize(&mut out, eps);
        out.into_iter().map(|v| v as f32).collect()
    }
}

// Wider accumulation preserves finite norms for the full input range of stored FP32 data.
fn normalize(values: &mut [f64], eps: f64) {
    let length = values.iter().map(|v| v * v).sum::<f64>().sqrt();
    if length > eps {
        for v in values {
            *v /= length;
        }
    } else {
        values.fill(0.);
    }
}

#[derive(Debug)]
pub struct AssetError(String);
impl From<AssetError> for super::Error {
    fn from(error: AssetError) -> Self {
        Self::new(error.0)
    }
}
impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for AssetError {}
type Result<T> = std::result::Result<T, AssetError>;

fn invalid(message: impl Into<String>) -> AssetError {
    AssetError(message.into())
}

#[derive(Deserialize)]
struct Dtypes {
    weights: String,
    state: String,
}
#[derive(Deserialize)]
struct Encoder {
    id: String,
    revision: String,
}
#[derive(Deserialize)]
struct TextPaths {
    encoder_weights: String,
    tokenizer: String,
    retriever: String,
}
#[derive(Deserialize)]
struct Manifest {
    model_id: String,
    architecture: String,
    parameter_count: usize,
    state_schema: String,
    feature_schema: String,
    action_schema: String,
    dtype: Dtypes,
    state_shapes: BTreeMap<String, Vec<usize>>,
    artifacts: BTreeMap<String, String>,
    encoder: Option<Encoder>,
    text_assets: Option<TextPaths>,
}

// ABI documents contain nested objects, including arrays of field declarations.
// Deserializing directly to Value silently discards earlier conflicting definitions.
struct Document(Value);

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Strict;
        impl<'de> Visitor<'de> for Strict {
            type Value = Document;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON with unique object keys")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Document, A::Error> {
                let mut out = serde_json::Map::new();
                while let Some((key, Document(value))) = map.next_entry::<String, Document>()? {
                    if out.insert(key, value).is_some() {
                        return Err(A::Error::custom("duplicate key"));
                    }
                }
                Ok(Document(Value::Object(out)))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Document, A::Error> {
                let mut out = Vec::new();
                while let Some(Document(value)) = seq.next_element()? {
                    out.push(value);
                }
                Ok(Document(Value::Array(out)))
            }
            fn visit_bool<E>(self, v: bool) -> std::result::Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> std::result::Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> std::result::Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_unit<E>(self) -> std::result::Result<Document, E> {
                Ok(Document(Value::Null))
            }
        }
        d.deserialize_any(Strict)
    }
}

/// Decode a bounded asset manifest, rejecting duplicate fields at any depth.
pub fn document(name: &str, bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice::<Document>(bytes)
        .map(|d| d.0)
        .map_err(|e| invalid(format!("{name}: {e}")))
}

fn fields(name: &str, actual: &Value, expected: &Value) -> Result<()> {
    for (field, value) in expected.as_object().expect("fixed schema object") {
        if actual.get(field) != Some(value) {
            return Err(invalid(format!("unsupported {name} field: {field}")));
        }
    }
    Ok(())
}

fn model_layout() -> Value {
    json!({
        "schema_version":"ethos-model-v1", "state_schema":"ethos-state-v1",
        "architecture":"GRU-multiscale-delta-plasticity", "parameter_count":PARAMETER_COUNT,
        "dims":{"event_input":512,"semantic":384,"metadata_values":32,"metadata_mask":32,
            "memory_readout":64,"enc_hidden":384,"fast":384,"affect":128,"slow":320,
            "identity":192,"readout_in":1024,"readout_out":384,"key":128,"value":128,
            "plastic_matrix":[128,128],"action_types":16,"candidate_input":416,"candidate_proj":128,
            "outcome_hidden":128,"outcome_dim":8,"affect_dim":8,"attention_dim":1,"max_candidates":32},
        "gru_gate_order":"pytorch_r_z_n"
    })
}

/// A configuration is an inference contract. Reject operators that this backend cannot execute.
fn configuration(bytes: &[u8]) -> Result<super::InferenceConfig> {
    let config = document(CONFIG, bytes)?;
    fields(CONFIG, &config, &model_layout())?;
    if config["dtype"]["weights"] != "float32"
        || config["dtype"]["state"] != "float32"
        || config["memory_projection"]["shape"] != json!([384, 64])
    {
        return Err(invalid("incompatible precision or memory projection"));
    }
    let operators: super::InferenceConfig =
        serde_json::from_value(config).map_err(|e| invalid(format!("{CONFIG}: {e}")))?;
    operators
        .validate()
        .map_err(|e| invalid(format!("{CONFIG}: {e}")))?;
    Ok(operators)
}

const EVENT_FIELDS: [&str; 32] = [
    "OBSERVATION",
    "ACTION_EXECUTED",
    "OUTCOME",
    "SELF_TICK",
    "IDLE_ADVANCE",
    "SELF_REPORT",
    "RESEARCH_INTERVENTION",
    "OTHER_EVENT",
    "log_dt_norm",
    "time_phase_sin",
    "time_phase_cos",
    "direct_mention",
    "reply_to_self",
    "group_chat",
    "private_chat",
    "self_initiated",
    "observable_novelty",
    "explicit_goal_relevance",
    "partner_reliability_est",
    "observable_action_cost",
    "observed_resource_delta",
    "observed_goal_progress",
    "observed_social_feedback",
    "observed_outcome_success",
    "semantic_vec_valid",
    "memory_readout_valid",
    "past_event_repetition",
    "past_failure_rate_est",
    "observed_resource_sufficiency",
    "observed_available_goals_norm",
    "permitted_candidates_norm",
    "reserved_v1",
];
const ACTION_TYPES: [&str; 16] = [
    "ignore",
    "wait",
    "reply",
    "initiate",
    "ask",
    "recall",
    "reflect",
    "plan",
    "accept",
    "decline",
    "defer",
    "explore",
    "continue_goal",
    "abandon_goal",
    "rest",
    "request_tool",
];

fn event_layout() -> Value {
    json!({
            "schema_version":"ethos-event-v1","event_dim":512,
            "encoder":{"model_id":"intfloat/multilingual-e5-small","prefix":"query: ",
                "max_length":256,"pooling":"attention_mask_mean","l2_normalize":true},
            "outcome_dims":["observed_resource_delta","observed_goal_progress","observed_action_cost",
                "observed_partner_feedback","info_gain_proxy","observed_latency_norm","observed_success_binary","unmet_goal_flag"],
            "affect_dims":["positive_affect","negative_affect","activation","stress","social_approach",
                "social_avoidance","goal_engagement","fatigue"],
            "segments":{
                "semantic":{"start":0,"end":384,"length":384,"l2_normalized":true},
                "metadata_values":{"start":384,"end":416,"length":32},
                "memory_readout":{"start":448,"end":512,"length":64,"l2_normalized":true,"top_k":4},
                "metadata_mask":{"start":416,"end":448,"length":32,"values":[0,1]}
            }
    })
}

fn features(bytes: &[u8]) -> Result<()> {
    let mut doc = document(FEATURES, bytes)?;
    // Both integral and floating encodings of the binary mask are valid.
    let Some(mask) = doc.pointer_mut("/segments/metadata_mask/values") else {
        return Err(invalid("missing event metadata mask values"));
    };
    if mask
        .as_array()
        .is_none_or(|a| a.len() != 2 || a[0].as_f64() != Some(0.) || a[1].as_f64() != Some(1.))
    {
        return Err(invalid("invalid event metadata mask values"));
    }
    *mask = json!([0, 1]);
    fields(FEATURES, &doc, &event_layout())?;
    let slots = doc["metadata_fields"]
        .as_array()
        .filter(|v| v.len() == EVENT_FIELDS.len())
        .ok_or_else(|| invalid("expected 32 event metadata fields"))?;
    for (index, (slot, name)) in slots.iter().zip(EVENT_FIELDS).enumerate() {
        let lo = if matches!(index, 9 | 10 | 18 | 20..=22) {
            -1.
        } else {
            0.
        };
        let hi = if index == 31 { 0. } else { 1. };
        if slot["index"] != index
            || slot["name"] != name
            || slot["range"].as_array().is_none_or(|v| {
                v.len() != 2 || v[0].as_f64() != Some(lo) || v[1].as_f64() != Some(hi)
            })
            || (index == 31
                && (slot["fixed_value"].as_f64() != Some(0.)
                    || slot["fixed_mask"].as_f64() != Some(0.)))
            || (index == 8 && slot["formula"] != "clip(log1p(dt_s)/log1p(2592000), 0, 1)")
        {
            return Err(invalid(format!("invalid event metadata field {index}")));
        }
    }
    Ok(())
}

fn candidate_layout() -> Value {
    json!({
        "schema_version":"ethos-action-v1","max_candidates":32,"candidate_dim":416,
        "candidate_segments":{
            "semantic":{"start":0,"end":384,"length":384},
            "action_type_onehot":{"start":384,"end":400,"length":16},
            "observable_values":{"start":400,"end":408,"length":8},
            "observable_mask":{"start":408,"end":416,"length":8}
        },
        "candidate_meta_fields":["cost","complexity","urgency","goal_relevance","requires_llm",
            "requires_external_effect","relationship_relevance","estimated_latency"]
    })
}

fn actions(bytes: &[u8]) -> Result<()> {
    let doc = document(ACTIONS, bytes)?;
    fields(ACTIONS, &doc, &candidate_layout())?;
    let types = doc["action_types"]
        .as_array()
        .filter(|v| v.len() == ACTION_TYPES.len())
        .ok_or_else(|| invalid("expected 16 candidate action types"))?;
    for (id, (entry, name)) in types.iter().zip(ACTION_TYPES).enumerate() {
        if entry["id"] != id || entry["name"] != name {
            return Err(invalid(format!("invalid candidate action type {id}")));
        }
    }
    Ok(())
}

fn hex_digest(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn artifact_path(root: &Path, name: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for component in name.split('/') {
        if component.is_empty()
            || matches!(component, "." | "..")
            || component.contains(['\\', ':'])
            || component.chars().any(char::is_control)
        {
            return Err(invalid(format!("invalid relative artifact path: {name:?}")));
        }
        path.push(component);
        let info = fs::symlink_metadata(&path).map_err(|e| invalid(format!("{name}: {e}")))?;
        if info.file_type().is_symlink() {
            return Err(invalid(format!("symlink in artifact path: {name}")));
        }
    }
    Ok(path)
}

pub(crate) fn open_asset(root: &Path, name: &str) -> Result<File> {
    let path = artifact_path(root, name)?;
    let checked = fs::metadata(&path).map_err(|e| invalid(format!("{name}: {e}")))?;
    if !checked.is_file() || checked.len() == 0 {
        return Err(invalid(format!("expected nonempty regular file: {name}")));
    }
    let file = File::open(&path).map_err(|e| invalid(format!("{name}: {e}")))?;
    let inside = path
        .canonicalize()
        .map_err(|e| invalid(format!("{name}: {e}")))?;
    let opened = file
        .metadata()
        .map_err(|e| invalid(format!("{name}: {e}")))?;
    if !inside.starts_with(root) || !opened.is_file() || opened.len() == 0 {
        return Err(invalid(format!("invalid installed asset: {name}")));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (checked.dev(), checked.ino()) {
            return Err(invalid(format!("asset changed while opening: {name}")));
        }
    }
    Ok(file)
}

pub(crate) fn read_small(file: File, name: &str, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| invalid(format!("{name}: {e}")))?;
    if bytes.len() > limit {
        return Err(invalid(format!("asset exceeds size bound: {name}")));
    }
    Ok(bytes)
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct Bundle {
    root: PathBuf,
    manifest: Manifest,
    manifest_sha256: String,
}

impl Bundle {
    fn open(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .map_err(|e| invalid(format!("bundle: {e}")))?;
        let bytes = read_small(
            open_asset(&root, "manifest.json")?,
            "manifest.json",
            HEADER_LIMIT,
        )?;
        let m: Manifest = serde_json::from_value(document("manifest.json", &bytes)?)
            .map_err(|e| invalid(format!("manifest.json: {e}")))?;
        if m.model_id.trim().is_empty()
            || m.architecture != "GRU-multiscale-delta-plasticity"
            || m.parameter_count != PARAMETER_COUNT
            || m.state_schema != "ethos-state-v1"
            || m.feature_schema != "ethos-event-v1"
            || m.action_schema != "ethos-action-v1"
            || m.dtype.weights != "float32"
            || m.dtype.state != "float32"
            || m.state_shapes.len() != STATE.len()
            || STATE
                .iter()
                .any(|(n, s)| m.state_shapes.get(*n).map(Vec::as_slice) != Some(*s))
        {
            return Err(invalid(
                "incompatible Ethos core or state/feature/action ABI",
            ));
        }
        if let Some(e) = &m.encoder {
            if e.id != "intfloat/multilingual-e5-small"
                || !(hex_digest(&e.revision, 40)
                    || hex_digest(&e.revision, 64)
                    || e.revision == "pinned-on-download")
            {
                return Err(invalid(
                    "encoder must identify a pinned multilingual-e5-small revision",
                ));
            }
        }
        if m.artifacts.contains_key("manifest.json")
            || m.artifacts.values().any(|v| !hex_digest(v, 64))
        {
            return Err(invalid(
                "invalid manifest artifact digest or self-reference",
            ));
        }
        Ok(Self {
            root,
            manifest: m,
            manifest_sha256: hash(&bytes),
        })
    }

    fn descriptor(&self, model: &Ethos5M) -> Result<Descriptor> {
        let m = &self.manifest;
        let model_sha256 = m
            .artifacts
            .get(MODEL)
            .ok_or_else(|| invalid("manifest does not pin model.safetensors"))?
            .clone();
        Ok(Descriptor {
            model_id: m.model_id.clone(),
            manifest_sha256: self.manifest_sha256.clone(),
            model_sha256,
            state_schema: m.state_schema.clone(),
            feature_schema: m.feature_schema.clone(),
            action_schema: m.action_schema.clone(),
            operators_sha256: model.config().fingerprint(),
        })
    }

    fn bounded_bytes(&self, name: &str, limit: usize) -> Result<Vec<u8>> {
        let expected = self
            .manifest
            .artifacts
            .get(name)
            .ok_or_else(|| invalid(format!("manifest does not pin {name}")))?;
        let bytes = read_small(open_asset(&self.root, name)?, name, limit)?;
        if hash(&bytes) != *expected {
            return Err(invalid(format!("SHA-256 mismatch: {name}")));
        }
        Ok(bytes)
    }

    fn verify_remaining(&self, except: &[&str]) -> Result<()> {
        for (name, expected) in &self.manifest.artifacts {
            if except.contains(&name.as_str()) {
                continue;
            }
            let mut file = open_asset(&self.root, name)?;
            let mut hasher = Sha256::new();
            io::copy(&mut file, &mut hasher).map_err(|e| invalid(format!("{name}: {e}")))?;
            if format!("{:x}", hasher.finalize()) != *expected {
                return Err(invalid(format!("SHA-256 mismatch: {name}")));
            }
        }
        Ok(())
    }

    fn model(&self) -> Result<Ethos5M> {
        // Earlier preencoded bundles pin only the model. Once an input
        // declaration is present, its semantics must match this host's v1 ABI.
        if self.manifest.artifacts.contains_key(FEATURES) {
            features(&self.bounded_bytes(FEATURES, HEADER_LIMIT)?)?;
        }
        if self.manifest.artifacts.contains_key(ACTIONS) {
            actions(&self.bounded_bytes(ACTIONS, HEADER_LIMIT)?)?;
        }
        let spec: Vec<_> = PARAMETERS.iter().map(|v| (v.name, v.shape)).collect();
        let bytes = self.bounded_bytes(MODEL, 8 + HEADER_LIMIT + PARAMETER_COUNT * 4)?;
        let tensors = decode(&bytes, &spec, false)?;
        let mut model =
            Ethos5M::from_tensors(tensors).map_err(|e| invalid(format!("{MODEL}: {e}")))?;
        if self.manifest.artifacts.contains_key(CONFIG) {
            let bytes = self.bounded_bytes(CONFIG, HEADER_LIMIT)?;
            model.config = configuration(&bytes)?;
        } else if self
            .root
            .join(CONFIG)
            .try_exists()
            .map_err(|e| invalid(e.to_string()))?
        {
            return Err(invalid(
                "model_config.json must be pinned in manifest.artifacts",
            ));
        }
        Ok(model)
    }

    fn initial(&self) -> Result<()> {
        if self.manifest.artifacts.contains_key(INITIAL) {
            let bytes = self.bounded_bytes(INITIAL, 8 + HEADER_LIMIT + 69_632)?;
            let tensors = decode(&bytes, STATE, false)?;
            if tensors.values().flat_map(|t| &t.values).any(|&v| v != 0.) {
                return Err(invalid("distributed initial state must be zero"));
            }
        }
        Ok(())
    }

    fn projection(&self) -> Result<MemoryProjection> {
        let bytes = self.bounded_bytes(PROJECTION, 8 + HEADER_LIMIT + 384 * 64 * 4)?;
        let matrix = decode(&bytes, &[("projection", &[384, 64])], true)?
            .into_values()
            .next()
            .expect("checked single projection matrix");
        Ok(MemoryProjection {
            sha256: self.manifest.artifacts[PROJECTION].clone(),
            values: matrix.values,
        })
    }
}

/// Load a core explicitly selected by the host. Its inputs are already encoded FP32 tensors.
pub fn load_preencoded(root: &Path) -> Result<LoadedCore> {
    let bundle = Bundle::open(root)?;
    load_core(&bundle)
}

fn load_core(bundle: &Bundle) -> Result<LoadedCore> {
    bundle.verify_remaining(&[MODEL, INITIAL, PROJECTION, CONFIG, FEATURES, ACTIONS])?;
    bundle.initial()?;
    if bundle.manifest.artifacts.contains_key(PROJECTION) {
        bundle.projection()?;
    }
    let model = bundle.model()?;
    Ok(LoadedCore {
        config_sha256: bundle.manifest.artifacts.get(CONFIG).cloned(),
        descriptor: bundle.descriptor(&model)?,
        model,
    })
}

/// Verify the manifest and the projection file independently of the model weights or text encoder.
/// The guide leaves its tensor key open; exactly one finite FP32 `[384,64]` matrix is accepted.
pub fn load_projection(root: &Path) -> Result<MemoryProjection> {
    Bundle::open(root)?.projection()
}

/// Bind the separate training snapshot to the original, unchanged Ethos manifest.
pub(super) fn paired_core(
    root: &Path,
    encoder_id: &str,
    revision: &str,
    pins: &[(&str, &str)],
) -> Result<(LoadedCore, MemoryProjection)> {
    let bundle = Bundle::open(root)?;
    let m = &bundle.manifest;
    if !m.encoder.as_ref().is_some_and(|e| {
        e.id == encoder_id && (e.revision == revision || e.revision == "pinned-on-download")
    }) || ![CONFIG, FEATURES, ACTIONS, PROJECTION]
        .iter()
        .all(|key| m.artifacts.contains_key(*key))
        || !pins
            .iter()
            .all(|(name, digest)| m.artifacts.get(*name).is_some_and(|hash| hash == digest))
    {
        return Err(invalid(
            "Ethos and E5 declarations, projection or training configuration differ",
        ));
    }
    let core = load_core(&bundle)?;
    let projection = bundle.projection()?;
    Ok((core, projection))
}

/// Inspect the declared dependencies of a raw-text frontend. This does not execute an encoder or retriever.
pub fn verify_text_assets(root: &Path) -> Result<TextAssets> {
    let bundle = Bundle::open(root)?;
    let encoder = bundle
        .manifest
        .encoder
        .as_ref()
        .filter(|e| hex_digest(&e.revision, 40) || hex_digest(&e.revision, 64))
        .ok_or_else(|| invalid("text assets lack a pinned encoder revision"))?;
    let paths = bundle
        .manifest
        .text_assets
        .as_ref()
        .ok_or_else(|| invalid("text assets lack encoder, tokenizer and retriever paths"))?;
    let required = [
        MODEL,
        PROJECTION,
        FEATURES,
        ACTIONS,
        paths.encoder_weights.as_str(),
        paths.tokenizer.as_str(),
        paths.retriever.as_str(),
    ];
    if required.iter().collect::<BTreeSet<_>>().len() != required.len()
        || required
            .iter()
            .any(|n| !bundle.manifest.artifacts.contains_key(*n))
    {
        return Err(invalid("each text asset needs a distinct, pinned path"));
    }
    let mut verified = vec![MODEL, INITIAL, PROJECTION, CONFIG, FEATURES, ACTIONS];
    for name in [&paths.tokenizer, &paths.retriever] {
        if !name.ends_with(".json") {
            continue;
        }
        let bytes = bundle.bounded_bytes(name, 32 << 20)?;
        let json = document(name, &bytes)?;
        if json.as_object().is_none_or(|o| o.is_empty()) {
            return Err(invalid(format!("expected a nonempty JSON object: {name}")));
        }
        verified.push(name.as_str());
    }
    bundle.verify_remaining(&verified)?;
    bundle.initial()?;
    let model = bundle.model()?;
    let memory_projection = bundle.projection()?;
    Ok(TextAssets {
        descriptor: bundle.descriptor(&model)?,
        encoder_revision: encoder.revision.clone(),
        memory_projection,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HeaderTensor {
    pub(super) dtype: String,
    pub(super) shape: Vec<usize>,
    data_offsets: [usize; 2],
}
#[derive(Deserialize)]
#[serde(untagged)]
enum HeaderEntry {
    Tensor(HeaderTensor),
    Metadata(BTreeMap<String, String>),
}
/// Parse and validate the common safetensors directory before interpreting any payload.
pub(super) fn tensor_blocks(bytes: &[u8]) -> Result<Vec<(String, HeaderTensor, &[u8])>> {
    let prefix = bytes
        .get(..8)
        .ok_or_else(|| invalid("truncated safetensors length"))?;
    let size = u64::from_le_bytes(prefix.try_into().expect("eight-byte prefix"));
    if size == 0 || size > HEADER_LIMIT as u64 {
        return Err(invalid("invalid safetensors header length"));
    }
    let end = 8 + size as usize;
    let header = bytes
        .get(8..end)
        .filter(|v| v.first() == Some(&b'{'))
        .ok_or_else(|| invalid("invalid safetensors header"))?;
    let entries: BTreeMap<String, HeaderEntry> =
        serde_json::from_value(document("safetensors header", header)?)
            .map_err(|e| invalid(format!("invalid safetensors header: {e}")))?;
    let data = &bytes[end..];
    let mut blocks = vec![];
    for (name, entry) in entries {
        let tensor = match (name.as_str(), entry) {
            ("__metadata__", HeaderEntry::Metadata(fields)) => {
                drop(fields);
                continue;
            }
            ("__metadata__", _) | (_, HeaderEntry::Metadata(_)) => {
                return Err(invalid("invalid safetensors metadata"));
            }
            (_, HeaderEntry::Tensor(t)) => t,
        };
        let [lo, hi] = tensor.data_offsets;
        if name.is_empty() || lo >= hi || hi > data.len() {
            return Err(invalid("invalid tensor extent"));
        }
        blocks.push((lo, hi, name, tensor));
    }
    blocks.sort_unstable_by_key(|b| b.0);
    let mut cursor = 0;
    for (lo, hi, ..) in &blocks {
        if *lo != cursor {
            return Err(invalid("noncontiguous or overlapping safetensors offsets"));
        }
        cursor = *hi;
    }
    if cursor != data.len() {
        return Err(invalid("unclaimed safetensors payload"));
    }
    Ok(blocks
        .into_iter()
        .map(|(lo, hi, name, tensor)| (name, tensor, &data[lo..hi]))
        .collect())
}

pub(super) fn fp32(name: &str, bytes: &[u8]) -> Result<Vec<f32>> {
    let mut values = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        let v = f32::from_le_bytes(chunk.try_into().expect("four-byte chunk"));
        if !v.is_finite() {
            return Err(invalid(format!("nonfinite FP32 value: {name}")));
        }
        values.push(v);
    }
    Ok(values)
}

/// Decode only after the tensor list, shapes and contiguous offsets account for the entire payload.
pub(crate) fn decode(
    bytes: &[u8],
    spec: &[(&str, &[usize])],
    unnamed_projection: bool,
) -> Result<BTreeMap<String, Tensor>> {
    let blocks = tensor_blocks(bytes)?;
    if blocks.len() != spec.len() {
        return Err(invalid("incomplete safetensors tensor list"));
    }
    let mut out = BTreeMap::new();
    for (name, tensor, block) in blocks {
        let shape = if unnamed_projection {
            Some(spec[0].1)
        } else {
            spec.iter().find(|(n, _)| *n == name).map(|p| p.1)
        };
        let shape = shape.ok_or_else(|| invalid(format!("unexpected tensor: {name}")))?;
        if tensor.dtype != "F32"
            || shape != tensor.shape
            || block.len() != shape.iter().product::<usize>() * 4
        {
            return Err(invalid(format!(
                "wrong dtype, shape or byte extent: {name}"
            )));
        }
        let values = fp32(&name, block)?;
        out.insert(
            name,
            Tensor {
                shape: tensor.shape,
                values,
            },
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_binding_preserves_defaults_and_rejects_ambiguous_documents() {
        let mut model = model_layout();
        model["dtype"] = json!({"weights":"float32","state":"float32"});
        model["memory_projection"] = json!({"shape":[384,64]});
        let defaults = serde_json::to_value(crate::ethos::InferenceConfig::default()).unwrap();
        model
            .as_object_mut()
            .unwrap()
            .extend(defaults.as_object().unwrap().clone());
        let load = |doc: &Value| configuration(&serde_json::to_vec(doc).unwrap());
        assert_eq!(load(&model).unwrap().fingerprint(), None);
        model["plasticity"]["eta"] = json!(0.15);
        let fp = load(&model).unwrap().fingerprint().unwrap();
        assert!(hex_digest(&fp, 64));
        model["half_life_seconds"]["fast"] = json!(1200);
        assert_ne!(load(&model).unwrap().fingerprint().unwrap(), fp);
        let duplicate = model.to_string().replace(
            r#""event_input":512"#,
            r#""event_input":1,"event_input":512"#,
        );
        assert!(configuration(duplicate.as_bytes()).is_err());
        assert!(document(ACTIONS, br#"{"action_types":[{"id":7,"id":2}]}"#).is_err());
        model["dims"]["slow"] = json!(321);
        assert!(load(&model).is_err());
        model["dims"]["slow"] = json!(320);
        model["layernorm_eps"] = json!(0);
        assert!(load(&model).is_err());
    }

    #[test]
    fn pinned_input_declarations_bind_segments_metadata_ranges_and_intent_order() {
        let mut event = event_layout();
        event["metadata_fields"] = Value::Array(
            EVENT_FIELDS
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    let range = match index {
                        9 | 10 | 18 | 20 | 21 | 22 => [-1, 1],
                        31 => [0, 0],
                        _ => [0, 1],
                    };
                    json!({"index":index,"name":name,"range":range})
                })
                .collect(),
        );
        event["metadata_fields"][8]["formula"] = json!("clip(log1p(dt_s)/log1p(2592000), 0, 1)");
        event["metadata_fields"][31]["fixed_value"] = json!(0);
        event["metadata_fields"][31]["fixed_mask"] = json!(0);
        event["segments"]["metadata_mask"]["values"] = json!([0.0, 1.0]);
        features(&serde_json::to_vec(&event).unwrap()).unwrap();
        for (path, wrong) in [
            ("/event_dim", json!(513)),
            ("/metadata_fields/16/range", json!([-1, 1])),
            ("/metadata_fields/31/fixed_mask", json!(1)),
            ("/segments/metadata_mask/start", json!(417)),
            ("/segments/metadata_mask/values", json!([0, 2])),
            ("/encoder/max_length", json!(512)),
            ("/outcome_dims/0", json!("future_action")),
        ] {
            let mut changed = event.clone();
            *changed.pointer_mut(path).unwrap() = wrong;
            assert!(
                features(&serde_json::to_vec(&changed).unwrap()).is_err(),
                "{path}"
            );
        }
        let mut action = candidate_layout();
        action["action_types"] = Value::Array(
            ACTION_TYPES
                .iter()
                .enumerate()
                .map(|(id, name)| json!({"id":id,"name":name}))
                .collect(),
        );
        actions(&serde_json::to_vec(&action).unwrap()).unwrap();
        for (path, wrong) in [
            ("/schema_version", json!("ethos-action-v2")),
            ("/candidate_dim", json!(415)),
            ("/action_types/15/name", json!("execute_tool")),
            ("/action_types/1/id", json!(0)),
            ("/candidate_segments/observable_mask/end", json!(415)),
        ] {
            let mut changed = action.clone();
            *changed.pointer_mut(path).unwrap() = wrong;
            assert!(
                actions(&serde_json::to_vec(&changed).unwrap()).is_err(),
                "{path}"
            );
        }
    }

    fn fixture(header: &str, values: &[f32]) -> Vec<u8> {
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header.as_bytes());
        for v in values {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn safetensors_requires_exact_unique_tensors_and_complete_disjoint_extents() {
        let first = r#""a":{"dtype":"F32","shape":[1],"data_offsets":[4,8]}"#;
        let second = r#""b":{"dtype":"F32","shape":[1],"data_offsets":[0,4]}"#;
        let spec: &[(&str, &[usize])] = &[("a", &[1]), ("b", &[1])];
        let header = format!("{{{first},{second}}}");
        let good = decode(&fixture(&header, &[2., 3.]), spec, false).unwrap();
        assert_eq!(good["a"].values, [3.]);
        assert_eq!(good["b"].values, [2.]);
        for bad in [
            format!("{{{first},{first},{second}}}"),
            header.replace("[4,8]", "[0,4]"),
            header.replace("[4,8]", "[8,12]"),
            header.replace("F32", "F64"),
            header.replace("[1]", "[2]"),
        ] {
            assert!(decode(&fixture(&bad, &[2., 3.]), spec, false).is_err());
        }
        assert!(decode(&fixture(&header, &[2., 3., 4.]), spec, false).is_err());
        assert!(decode(&fixture(&header, &[f32::NAN, 3.]), spec, false).is_err());
    }

    #[test]
    fn memory_readout_uses_supplied_matrix_then_normalizes() {
        let mut projection = MemoryProjection {
            sha256: String::new(),
            values: vec![0.; 384 * 64],
        };
        projection.values[5] = 1.;
        projection.values[64 + 7] = 0.5;
        let mut x = vec![0.; 384];
        x[0] = 3.;
        let mut y = vec![0.; 384];
        y[1] = 8.;
        let out = projection.project(&[x.clone(), y]).unwrap();
        assert!((out[5] - 0.6).abs() < 1e-6 && (out[7] - 0.8).abs() < 1e-6);
        assert_eq!(projection.project_readout(&x).unwrap()[5], 1.);
        let mut tiny = vec![0.; 384];
        tiny[0] = 1e-8;
        assert_eq!(projection.project_readout(&tiny).unwrap(), vec![0.; 64]);
        tiny[2] = 1.;
        assert_eq!(projection.project_readout(&tiny).unwrap(), vec![0.; 64]);
        assert!(projection.project_readout(&tiny[1..]).is_err());
        tiny[1] = f32::NAN;
        assert!(projection.project_readout(&tiny).is_err());
        assert_eq!(projection.project(&[]).unwrap(), vec![0.; 64]);
        assert_eq!(projection.project(&[vec![0.; 384]]).unwrap(), vec![0.; 64]);
        assert!(projection.project(&[vec![0.; 383]]).is_err());
        assert!(projection.project(&vec![x.clone(); 5]).is_err());
        x[0] = f32::INFINITY;
        assert!(projection.project(&[x]).is_err());
    }
}
