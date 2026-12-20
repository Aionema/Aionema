//! Registration and receipt-bound imports for an offline predecessor. No live cutover is available.
use super::archive::{Batch, Decision, Impact, digest};
use super::*;
use aionema_life::{Grant, Scope};
use std::collections::BTreeMap;

/// Operator-attested predecessor identity. The initial digest identifies the first sealed backup.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub deployment: String,
    pub source_id: String,
    pub operator: String,
    pub evidence: String,
    pub initial_sha256: String,
}

impl Registration {
    pub(super) fn validate(&self) -> Result<()> {
        if !label(&self.deployment, 256)
            || !label(&self.source_id, 256)
            || !label(&self.operator, 256)
            || !label(&self.evidence, 4096)
            || !hash(&self.initial_sha256)
        {
            return Err(invalid(
                "continuity requires an attested source, an initial SHA-256 and receive-only grants",
            ));
        }
        Ok(())
    }

    /// Canonical archive namespace for this deployment and source ID.
    pub fn source_key(&self) -> Result<String> {
        digest(&(&self.deployment, &self.source_id))
    }
}

/// One sealed input reviewed by an operator. The watermark belongs to this deployment and source.
/// The adapter fingerprints the exact input and its logical snapshot independently.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Advance {
    pub watermark: u64,
    pub source_sha256: String,
    pub snapshot_sha256: String,
    pub source_path: String,
    pub operator: String,
    pub evidence: String,
    pub new_scopes: Vec<Scope>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ContinuityStatus {
    pub life: LifeId,
    pub registration: Registration,
    pub latest: Option<Advance>,
}

fn invalid(reason: &'static str) -> StoreError {
    StoreError::Research(reason)
}

fn label(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS continuity_registration(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), registration TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS continuity_advances(
            id INTEGER PRIMARY KEY, proposal TEXT NOT NULL, binding TEXT UNIQUE NOT NULL,
            input_hash TEXT NOT NULL, source_hash TEXT NOT NULL, snapshot_hash TEXT NOT NULL,
            receipt TEXT UNIQUE NOT NULL);
         CREATE INDEX IF NOT EXISTS continuity_input_hash ON continuity_advances(input_hash);
         CREATE INDEX IF NOT EXISTS continuity_snapshot_hash ON continuity_advances(snapshot_hash);
         CREATE INDEX IF NOT EXISTS continuity_source_hash ON continuity_advances(source_hash);",
    )?;
    Ok(())
}

pub(super) fn register(tx: &Transaction<'_>, registration: &Registration) -> Result<()> {
    tx.execute(
        "INSERT INTO continuity_registration VALUES(1,?1)",
        [serde_json::to_string(registration)?],
    )?;
    tx.execute(
        "INSERT INTO archive_origin VALUES(1,?1)",
        [serde_json::to_string(&archive::Lineage {
            mode: archive::IdentityMode::Continue,
            source: registration.source_key()?,
        })?],
    )?;
    Ok(())
}

pub(super) fn registration(db: &Connection) -> Result<Registration> {
    let json: String = db.query_row(
        "SELECT registration FROM continuity_registration WHERE singleton=1",
        [],
        |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&json)?)
}

fn latest(db: &Connection) -> Result<Option<Advance>> {
    let json: Option<String> = db
        .query_row(
            "SELECT proposal FROM continuity_advances ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json.as_deref().map(serde_json::from_str).transpose()?)
}

impl Ledger {
    /// Register only at creation. Reopening the same registration leaves the existing state intact.
    pub fn create_shadow(
        path: impl AsRef<Path>,
        profile: BirthProfile,
        clock: &impl Clock,
        gate: Gate,
        registration: Registration,
    ) -> Result<Self> {
        registration.validate()?;
        if profile.grants.iter().any(|g| g.can_send) {
            return Err(invalid("continuity grants must be receive-only"));
        }
        Self::create_native(path.as_ref(), profile, clock, gate, Some(&registration))
    }

    /// Inspect the local registration and the last accepted snapshot from one read transaction.
    pub fn continuity_status(&self) -> Result<Option<ContinuityStatus>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if !state.is_shadow() {
            return Ok(None);
        }
        let status = ContinuityStatus {
            life: state.birth().life_id,
            registration: registration(&tx)?,
            latest: latest(&tx)?,
        };
        tx.commit()?;
        Ok(Some(status))
    }

    /// Preview the same attribution, scope grants and watermark that the writer will verify.
    pub fn preview_continuity(
        &self,
        expected_revision: i64,
        advance: &Advance,
        batch: &Batch,
    ) -> Result<Impact> {
        let tx = self.connection.unchecked_transaction()?;
        let mut state = Self::read(&tx)?;
        let plan = evaluate(&tx, &mut state, expected_revision, advance, batch)?.impact;
        tx.commit()?;
        Ok(plan)
    }

    /// Atomically apply a reviewed import, its receive-only grants and its attested watermark.
    pub fn apply_continuity(
        &mut self,
        expected_revision: i64,
        advance: &Advance,
        batch: &Batch,
        images: &BTreeMap<String, Vec<u8>>,
        confirmed: &str,
        clock: &impl Clock,
    ) -> Result<Impact> {
        self.apply_continuity_streamed(
            expected_revision,
            advance,
            batch,
            &mut archive::from_images(images),
            confirmed,
            clock,
        )
    }

    /// Apply a reviewed continuation without retaining the source image collection.
    pub fn apply_continuity_streamed(
        &mut self,
        expected_revision: i64,
        advance: &Advance,
        batch: &Batch,
        load: &mut dyn FnMut(&str) -> Result<Vec<u8>>,
        confirmed: &str,
        clock: &impl Clock,
    ) -> Result<Impact> {
        self.change(clock, "continue_archive", |tx, state, at| {
            let Reviewed { impact: plan, binding, input_hash } =
                evaluate(tx, state, expected_revision, advance, batch)?;
            if plan.receipt != confirmed {
                return Err(StoreError::Stale);
            }
            if plan.replayed {
                return Ok((plan, false));
            }
            if plan.results.iter().any(|r| {
                matches!(r.decision, Decision::Conflict | Decision::MissingEvidence)
            }) {
                return Err(invalid(
                    "resolve conflicts and missing evidence before advancing the snapshot",
                ));
            }
            let mut progress = |_, _| {};
            let mut input = archive::ArchiveInput::new(load, &mut progress);
            archive::write_plan(tx, state, batch, &mut input, &plan, None, at)?;
            tx.execute(
                "INSERT INTO continuity_advances(proposal,binding,input_hash,source_hash,snapshot_hash,receipt)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![serde_json::to_string(advance)?, binding, input_hash,
                        advance.source_sha256, advance.snapshot_sha256, plan.receipt],
            )?;
            Ok((plan, true))
        })
    }
}

struct Reviewed {
    impact: Impact,
    binding: String,
    input_hash: String,
}

/// Mutates only the transaction's candidate snapshot. A failed validation installs no grants.
fn evaluate(
    db: &Connection,
    state: &mut Snapshot,
    expected_revision: i64,
    advance: &Advance,
    batch: &Batch,
) -> Result<Reviewed> {
    if !state.is_shadow() || state.lifecycle() != Lifecycle::Staged {
        return Err(StoreError::Shadow);
    }
    let origin = registration(db)?;
    if batch.namespace != origin.source_key()?
        || !batch.lineage.as_ref().is_some_and(|l| {
            l.mode == archive::IdentityMode::Continue && l.source == batch.namespace
        })
        || batch.genesis.is_some()
        || batch.sources.first() != Some(&advance.source_sha256)
        || !hash(&advance.source_sha256)
        || !hash(&advance.snapshot_sha256)
        || !label(&advance.operator, 256)
        || !label(&advance.evidence, 4096)
        || !label(&advance.source_path, 4096)
    {
        return Err(invalid(
            "invalid attested source, input fingerprint or continuity lineage",
        ));
    }
    let previous = latest(db)?;
    if let Some(last) = &previous {
        if advance.watermark < last.watermark
            || (advance.watermark == last.watermark
                && advance.snapshot_sha256 != last.snapshot_sha256)
        {
            return Err(invalid("stale or conflicting continuity watermark"));
        }
    } else if advance.source_sha256 != origin.initial_sha256
        || advance.operator != origin.operator
        || advance.evidence != origin.evidence
    {
        return Err(invalid(
            "first snapshot does not match the initial registration",
        ));
    }
    let batch_hash = digest(batch)?;
    // A regenerated plan omits grants installed by the first commit. A request
    // for additional grants always requires its own revision-bound receipt.
    let mut input = advance.clone();
    input.new_scopes.clear();
    let input_hash = digest(&(&input, &batch_hash))?;
    let binding = digest(&(&input_hash, &advance.new_scopes))?;
    let receipt: Option<String> = db
        .query_row(
            "SELECT receipt FROM continuity_advances WHERE binding=?1 OR (?2 AND input_hash=?3)
             ORDER BY id DESC LIMIT 1",
            params![binding, advance.new_scopes.is_empty(), input_hash],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(receipt) = receipt {
        let mut plan = archive::evaluate(db, state, batch)?;
        plan.replayed = true;
        plan.receipt = receipt;
        return Ok(Reviewed {
            impact: plan,
            binding,
            input_hash,
        });
    }
    if expected_revision != state.revision() {
        return Err(StoreError::Stale);
    }
    if previous.is_some_and(|last| advance.watermark > last.watermark) {
        let reused: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM continuity_advances WHERE source_hash=?1 OR snapshot_hash=?2)",
            params![advance.source_sha256, advance.snapshot_sha256], |row| row.get(0))?;
        if reused {
            return Err(invalid(
                "a previously registered snapshot cannot advance the watermark",
            ));
        }
    }
    if !advance.new_scopes.is_empty() {
        let mut grants = state.grants().to_vec();
        for scope in &advance.new_scopes {
            if grants.iter().any(|g| g.scope == *scope) || !scope.is_complete() {
                return Err(invalid("invalid or duplicate continuity scope grant"));
            }
            grants.push(Grant {
                scope: scope.clone(),
                can_send: false,
            });
        }
        state.subject.grants = Some(grants);
    }
    let mut plan = archive::evaluate(db, state, batch)?;
    plan.receipt = digest(&(
        "aionema-continue-v1",
        &origin,
        expected_revision,
        &binding,
        &plan.receipt,
    ))?;
    Ok(Reviewed {
        impact: plan,
        binding,
        input_hash,
    })
}
