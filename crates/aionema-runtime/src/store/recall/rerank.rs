//! Optional local reranking for one Life. Configuration contains only bounded
//! numeric weights and an identifier. No paths, executable operators or URLs.
mod features;
#[cfg(test)]
mod tests;

use crate::store::{Ledger, Result, StoreError};
use aionema_life::LifeId;
use aionema_memory::long_term::{
    MemoryRecord, RecallRequest, RecordRef,
    policy::{Channels, Policy},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

const SCHEMA: &str = "aionema-local-reranker-v1";
const MAX_BYTES: usize = 8192;

pub(super) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS lm_reranker(
         life TEXT PRIMARY KEY, revision TEXT NOT NULL, enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
         config TEXT, sha256 TEXT, CHECK((config IS NULL)=(sha256 IS NULL)),
         CHECK(enabled=0 OR config IS NOT NULL));"
    )?;
    Ok(())
}

pub(super) fn clear(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM lm_reranker", [])?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Weights {
    bm25: u16,
    semantic: u16,
    coverage: u16,
    neighbors: u16,
    channels: u16,
}

impl Weights {
    fn values(&self) -> [u16; 5] {
        [
            self.bm25,
            self.semantic,
            self.coverage,
            self.neighbors,
            self.channels,
        ]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    schema: String,
    name: String,
    version: u32,
    weights: Weights,
}

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Model {
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > MAX_BYTES {
            return None;
        }
        // Struct deserialization also accepts positional arrays. Require JSON
        // objects, then parse the original bytes to catch duplicate fields.
        let shape: serde_json::Value = serde_json::from_str(raw).ok()?;
        if !shape.is_object() || !shape["weights"].is_object() {
            return None;
        }
        let model: Self = serde_json::from_str(raw).ok()?;
        let weights = model.weights.values();
        (model.schema == SCHEMA
            && model.version > 0
            && !model.name.trim().is_empty()
            && model.name.chars().count() <= 64
            && model
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
            && weights.iter().all(|&w| w <= 100)
            && weights.iter().any(|&w| w > 0))
        .then_some(model)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Preview { config: String },
    Apply { config: String, sha256: String },
    Enable { sha256: String },
    Disable,
    Remove,
}

#[derive(Serialize)]
pub struct View {
    life: LifeId,
    revision: String,
    enabled: bool,
    invalid: bool,
    model: Option<Model>,
    sha256: Option<String>,
    preview: Option<Preview>,
}

#[derive(Serialize)]
struct Preview {
    model: Model,
    sha256: String,
}

struct Stored {
    revision: String,
    enabled: bool,
    raw: Option<String>,
    sha256: Option<String>,
}

impl Stored {
    fn read(db: &Connection, life: LifeId) -> Result<Self> {
        let row = db
            .query_row(
                "SELECT revision,enabled,config,sha256 FROM lm_reranker WHERE life=?1",
                [life.to_string()],
                |r| {
                    Ok(Self {
                        revision: r.get(0)?,
                        enabled: r.get(1)?,
                        raw: r.get(2)?,
                        sha256: r.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or(Self {
            revision: "initial".into(),
            enabled: false,
            raw: None,
            sha256: None,
        }))
    }

    fn checked(&self) -> Option<Model> {
        let raw = self.raw.as_deref()?;
        if raw.len() > MAX_BYTES || digest(raw) != self.sha256.as_deref()? {
            return None;
        }
        Model::parse(raw)
    }

    fn view(self, life: LifeId) -> View {
        let model = self.checked();
        let valid = model.is_some();
        View {
            life,
            revision: self.revision,
            enabled: self.enabled && valid,
            invalid: !valid && (self.enabled || self.raw.is_some() || self.sha256.is_some()),
            model,
            sha256: self.sha256.filter(|_| valid),
            preview: None,
        }
    }

    fn change(
        mut self,
        db: &Connection,
        life: LifeId,
        revision: &str,
        change: Change,
    ) -> Result<View> {
        if self.revision != revision {
            return Err(StoreError::Stale);
        }
        match change {
            Change::Preview { config } => {
                let model = Model::parse(&config).ok_or(StoreError::Format)?;
                let mut view = self.view(life);
                view.preview = Some(Preview {
                    model,
                    sha256: digest(&config),
                });
                return Ok(view);
            }
            Change::Apply { config, sha256 } => {
                Model::parse(&config).ok_or(StoreError::Format)?;
                if digest(&config) != sha256 {
                    return Err(StoreError::Stale);
                }
                self.raw = Some(config);
                self.sha256 = Some(sha256);
                self.enabled = true;
            }
            Change::Enable { sha256 } => {
                if self.sha256.as_ref() != Some(&sha256) || self.checked().is_none() {
                    return Err(StoreError::Stale);
                }
                self.enabled = true;
            }
            Change::Disable => self.enabled = false,
            Change::Remove => {
                self.raw = None;
                self.sha256 = None;
                self.enabled = false;
            }
        }
        // Reinstalling identical bytes must still retire previous results.
        self.revision = Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO lm_reranker(life,revision,enabled,config,sha256) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(life) DO UPDATE SET revision=excluded.revision,enabled=excluded.enabled,
             config=excluded.config,sha256=excluded.sha256",
            params![
                life.to_string(),
                self.revision,
                self.enabled,
                self.raw,
                self.sha256
            ],
        )?;
        Ok(self.view(life))
    }
}

impl Ledger {
    pub fn local_reranker(&self, life: LifeId) -> Result<View> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        state.active()?;
        if state.is_shadow() || state.birth().life_id != life {
            return Err(StoreError::Stale);
        }
        Ok(Stored::read(&tx, life)?.view(life))
    }

    /// The deployment owner is authenticated at the gateway.
    pub fn configure_reranker(
        &mut self,
        life: LifeId,
        revision: &str,
        change: Change,
    ) -> Result<View> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        state.active()?;
        if state.is_shadow() || state.birth().life_id != life {
            return Err(StoreError::Stale);
        }
        let result = Stored::read(&tx, life)?.change(&tx, life, revision, change)?;
        tx.commit()?;
        Ok(result)
    }
}

/// Read in the scoring transaction and compare again before consuming a result.
/// Disabled, invalid and unavailable models all fall back to native retrieval.
pub fn fingerprint(db: &Connection, life: LifeId) -> Option<String> {
    let stored = Stored::read(db, life).ok()?;
    if !stored.enabled {
        return None;
    }
    stored.checked()?;
    Some(digest(
        serde_json::to_vec(&(life, stored.revision, stored.sha256)).ok()?,
    ))
}

/// Call only after the current host has selected an authorized prefix. The
/// returned values are basis points for Signal.rerank, never new candidates.
pub fn scores(
    db: &Connection,
    request: &RecallRequest,
    records: &[MemoryRecord],
    channels: &Channels,
    policy: &Policy,
) -> BTreeMap<RecordRef, u16> {
    Stored::read(db, request.authority.partition.life_id)
        .ok()
        .filter(|s| s.enabled)
        .and_then(|s| s.checked())
        .and_then(|m| features::rank(&m.weights, request, records, channels, policy))
        .unwrap_or_default()
}
