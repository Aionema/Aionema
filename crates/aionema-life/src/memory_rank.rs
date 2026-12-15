//! Memory Ranker v1 input contract. These local features never enter the
//! conversation model, the action head, a plugin message or a Life archive.
pub mod features;

use serde::{Deserialize, Serialize};

pub const SCHEMA: &str = "aionema-memory-ranker-features-v1";
pub const MODEL_SCHEMA: &str = "aionema-memory-ranker-v1";
pub const PARAMETERS: usize = 508_164;
pub const X: usize = 1584;
pub const STATE: usize = 410;
pub const HEADS: [&str; 4] = ["relevance", "use", "mention", "personal"];
pub const SIGNALS: [&str; 24] = [
    "exact",
    "bm25",
    "dense",
    "episode",
    "graph",
    "time",
    "multimodal",
    "same_target",
    "same_topic",
    "quoted_ancestor",
    "time_match",
    "participated",
    "shared",
    "open_goal",
    "commitment",
    "latest_revision",
    "direct_evidence",
    "conflict",
    "support",
    "recency",
    "importance",
    "accessibility",
    "explicit",
    "original",
];
pub type Features = [Option<f32>; 24];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fingerprints {
    pub schema: String,
    pub synthetic_only: bool,
    pub ethos_sha256: String,
    pub ethos_config_sha256: String,
    pub projection_sha256: String,
    pub e5_sha256: String,
    pub tokenizer_sha256: String,
    pub extractor_sha256: String,
    pub train_sha256: String,
    pub valid_sha256: String,
}

impl Fingerprints {
    pub fn valid(&self) -> bool {
        self.schema == SCHEMA
            && self.synthetic_only
            && [
                &self.ethos_sha256,
                &self.ethos_config_sha256,
                &self.projection_sha256,
                &self.e5_sha256,
                &self.tokenizer_sha256,
                &self.extractor_sha256,
                &self.train_sha256,
                &self.valid_sha256,
            ]
            .iter()
            .all(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
    }
}

/// A transient copy of one approved prefix. No serialization or Debug.
pub struct Signals {
    pub z: [f32; 384],
    pub affect: [f32; 8],
    pub change: [f32; 8],
}

pub struct Inputs {
    pub x: [f32; X],
    pub state: [f32; STATE],
}

fn unit(v: &[f32]) -> bool {
    v.len() == 384
        && (v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt() - 1.0).abs() < 1e-3
}

impl Inputs {
    /// Missing and measured zero have different masks. Query and candidate
    /// embeddings must be produced in the same frozen E5 space.
    pub fn pack(
        q: &[f32],
        v: &[f32],
        features: &Features,
        now: Option<&Signals>,
        past: Option<&[f32; 8]>,
    ) -> Result<Self, &'static str> {
        if !unit(q) || !unit(v) || features.iter().flatten().any(|f| !(0.0..=1.0).contains(f)) {
            return Err("invalid memory ranker input");
        }
        let mut x = [0.; X];
        let mut state = [0.; STATE];
        for i in 0..384 {
            x[i] = q[i];
            x[384 + i] = v[i];
            x[768 + i] = q[i] * v[i];
            x[1152 + i] = (q[i] - v[i]).abs();
        }
        for (i, f) in features.iter().enumerate() {
            if let Some(value) = f {
                x[1536 + i] = *value;
                x[1560 + i] = 1.;
            }
        }
        if let Some(current) = now {
            state[..384].copy_from_slice(&current.z);
            state[384..392].copy_from_slice(&current.affect);
            state[392..400].copy_from_slice(&current.change);
            state[408] = 1.;
        }
        if let Some(old) = past {
            state[400..408].copy_from_slice(old);
            state[409] = 1.;
        }
        if !state.iter().all(|s| s.is_finite()) {
            return Err("non-finite personality signal");
        }
        Ok(Self { x, state })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scores {
    pub relevance: f32,
    pub usefulness: f32,
    pub mention: f32,
    pub personal: f32,
}

impl Scores {
    pub fn from_logits(raw: [f32; 4], have_current: bool) -> Option<Self> {
        if !raw.iter().all(|v| v.is_finite()) {
            return None;
        }
        let [relevance, usefulness, mention, personal] = raw.map(|v| 1. / (1. + (-v).exp()));
        Some(Self {
            relevance,
            usefulness,
            mention,
            personal: if have_current { personal } else { 0.5 },
        })
    }
}

#[cfg(feature = "ethos5m")]
mod loader;
#[cfg(feature = "ethos5m")]
pub use loader::{Ranker, RankerError, RankerReport};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feature_order_and_absence_masks_are_stable() {
        let mut a = [0.; 384];
        a[3] = 1.;
        let mut b = [0.; 384];
        b[4] = 1.;
        let mut f = [None; 24];
        f[1] = Some(0.);
        f[23] = Some(0.75);
        let inputs = Inputs::pack(&a, &b, &f, None, Some(&[0.2; 8])).unwrap();
        assert_eq!(inputs.x[3], 1.);
        assert_eq!(inputs.x[388], 1.);
        assert_eq!(inputs.x[771], 0.);
        assert_eq!(inputs.x[1155], 1.);
        assert_eq!(&inputs.x[1559..1562], &[0.75, 0., 1.]);
        assert_eq!(inputs.x[1583], 1.);
        assert_eq!(&inputs.state[400..408], &[0.2; 8]);
        assert_eq!(&inputs.state[408..], &[0., 1.]);
        assert_eq!(Scores::from_logits([1.; 4], false).unwrap().personal, 0.5);
        let state = Signals {
            z: a,
            affect: [0.3; 8],
            change: [0.1; 8],
        };
        let packed = Inputs::pack(&a, &a, &f, Some(&state), None).unwrap();
        assert_eq!(&packed.state[408..], &[1., 0.]);
        assert_eq!(packed.x[771], 1.);
        f[0] = Some(f32::NAN);
        assert!(Inputs::pack(&a, &b, &f, None, None).is_err());
    }
}
