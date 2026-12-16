//! Host policy for memory ordering. The sending ledger must be able to
//! retire an in-flight selection even after the planning thread has gone.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    #[default]
    Disabled,
    Rules,
    Observe,
    Apply,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    pub version: i64,
    pub mode: Setting,
    pub personality_version: i64,
    pub model_version: i64,
    pub binding: Option<String>,
    pub package: Option<String>,
}

pub(in crate::store) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS lm_rank_policy(
        life TEXT PRIMARY KEY, version INTEGER NOT NULL CHECK(version>0),
        record TEXT NOT NULL CHECK(length(record)<=2048)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS lm_rank_affect(
          life TEXT NOT NULL REFERENCES personality_cache(life) ON DELETE CASCADE,
          event TEXT NOT NULL, stamp TEXT NOT NULL, payload BLOB NOT NULL CHECK(length(payload)=32),
          PRIMARY KEY(life,event)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS lm_rank_observations(
          event TEXT NOT NULL,mode TEXT NOT NULL,partition TEXT NOT NULL,record TEXT NOT NULL,
          PRIMARY KEY(event,mode),FOREIGN KEY(event,mode) REFERENCES lm_reads(event,mode) ON DELETE CASCADE
          ) WITHOUT ROWID;",
    )?;
    Ok(())
}

pub(super) fn clear(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM lm_rank_policy", [])?;
    db.execute("DELETE FROM lm_rank_affect", [])?;
    Ok(())
}

pub(in crate::store) fn read(db: &Connection, life: LifeId) -> Result<Saved> {
    let row: Option<(i64, String)> = db
        .query_row(
            "SELECT version,record FROM lm_rank_policy WHERE life=?1",
            [life.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        None => Ok(Saved::default()),
        Some((version, json)) => {
            let value: Saved = serde_json::from_str(&json)?;
            if value.version != version || version <= 0 {
                return Err(StoreError::Format);
            }
            Ok(value)
        }
    }
}

impl Saved {
    pub(crate) fn matches(&self, s: &Snapshot) -> bool {
        if self.mode == Setting::Disabled {
            return false;
        }
        let Some(g) = s.grants().first() else {
            return false;
        };
        let Ok(current) = s.personality(&g.scope) else {
            return false;
        };
        let valid = |id: &str| {
            id.len() == 64
                && id
                    .bytes()
                    .all(|v| v.is_ascii_digit() || matches!(v, b'a'..=b'f'))
        };
        cfg!(feature = "ethos5m")
            && self.version > 0
            && self.model_version == s.global_model_binding().version
            && s.subject.external_profile(&g.scope).is_some()
            && self.personality_version == current.version
            && self.binding.as_deref().is_some_and(valid)
            && (!current.enabled || self.binding == current.binding_sha256)
            && match self.mode {
                Setting::Disabled => false,
                Setting::Rules => current.enabled && self.package.is_none(),
                Setting::Observe | Setting::Apply => self.package.as_deref().is_some_and(valid),
            }
    }
}

impl Ledger {
    pub fn read_rank_policy(&self, life: LifeId) -> Result<Saved> {
        read(&self.connection, life)
    }

    /// The authenticated host supplies the exact version the owner reviewed.
    /// No policy, weight or pending authorization enters a portable archive.
    pub fn write_rank_policy(
        &mut self,
        life: LifeId,
        expected: i64,
        updated: &Saved,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let s = Self::read(&tx)?;
        s.active()?;
        let old = read(&tx, life)?;
        if s.birth().life_id != life
            || old.version != expected
            || expected.checked_add(1) != Some(updated.version)
            || updated.mode != Setting::Disabled && !updated.matches(&s)
            || updated.mode == Setting::Disabled && updated.package.is_some()
        {
            return Err(StoreError::Stale);
        }
        tx.execute(
            "INSERT INTO lm_rank_policy(life,version,record) VALUES(?1,?2,?3)
            ON CONFLICT(life) DO UPDATE SET version=excluded.version,record=excluded.record",
            params![
                life.to_string(),
                updated.version,
                serde_json::to_string(updated)?
            ],
        )?;
        tx.execute(
            "DELETE FROM lm_rank_affect WHERE life=?1",
            [life.to_string()],
        )?;
        tx.execute("DELETE FROM lm_rank_observations", [])?;
        // Applied scores never survive the policy generation that allowed
        // them. A queued handoff referencing a retired proof fails closed.
        tx.execute(
            "DELETE FROM lm_reads WHERE CASE WHEN json_valid(payload)
            THEN json_type(payload,'$.meta.set_ranker')='object' ELSE 1 END",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(feature = "ethos5m")]
pub(in crate::store) fn guard(
    db: &Connection,
    life: LifeId,
    saved: Saved,
) -> Option<Box<dyn Fn() -> bool + Send + Sync>> {
    let path = std::path::PathBuf::from(db.path()?);
    if !path.is_absolute() {
        return None;
    }
    Some(Box::new(move || {
        let Ok(other) = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
            return false;
        };
        other.busy_timeout(Duration::from_millis(10)).is_ok()
            && read(&other, life).is_ok_and(|v| v == saved)
    }))
}

/// Local diagnostics have their own proof set. Observation can become
/// uninspectable without suppressing a reply that never used its scores.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Audit {
    pub mode: Setting,
    pub version: i64,
    pub candidates: usize,
    pub order: Vec<RecordRef>,
    pub steps: usize,
    pub stopped: String,
    pub fallback: Option<String>,
    pub personal: bool,
    pub pattern: u8,
    pub observed: Vec<(RecordRef, String)>,
    pub graph: Option<(Partition, std::collections::BTreeSet<RecordRef>, String)>,
}

impl Audit {
    pub fn applies(&self) -> bool {
        self.mode == Setting::Apply && self.fallback.is_none() && self.steps > 0
    }

    pub fn current(&self, db: &Connection, s: &Snapshot) -> bool {
        read(db, s.birth().life_id)
            .is_ok_and(|v| v.version == self.version && v.mode == self.mode && v.matches(s))
            && self.graph.as_ref().is_none_or(|(partition, keys, stamp)| {
                capacity::graph(db, partition, keys)
                    .is_some_and(|edges| archive::digest(&edges).as_ref().ok() == Some(stamp))
            })
    }

    pub fn view(&self) -> serde_json::Value {
        serde_json::json!({"mode":self.mode,"candidates":self.candidates,"selected":self.order.len(),
            "steps":self.steps,"stopped":self.stopped,"fallback":self.fallback,"personal":self.personal,
            "pattern":self.pattern})
    }
}

// Past changes must be an unambiguous single observation from the same
// approved prefix. A setting replacement erases these small derived rows.
#[cfg(feature = "ethos5m")]
fn past_stamp(s: &Snapshot, saved: &Saved, event: &Event, payload: &[u8]) -> Result<String> {
    archive::digest(&(
        "rank-past-affect-v1",
        s.birth().life_id,
        saved,
        event,
        payload,
    ))
}

#[cfg(feature = "ethos5m")]
pub(in crate::store) fn remember(
    db: &Connection,
    s: &Snapshot,
    event: &personality::PersonalityEvent,
    change: [f32; 8],
) -> Result<()> {
    let life = s.birth().life_id;
    let saved = read(db, life)?;
    if saved.mode != Setting::Apply
        || !saved.matches(s)
        || change.iter().any(|v| !v.is_finite())
        || s.source_access(&event.scope)?.mode != access::Mode::Active
    {
        return Ok(());
    }
    let Some(raw) = s.event(&event.id) else {
        return Ok(());
    };
    let payload: Vec<u8> = change.into_iter().flat_map(f32::to_le_bytes).collect();
    db.execute(
        "INSERT OR REPLACE INTO lm_rank_affect VALUES(?1,?2,?3,?4)",
        params![
            life.to_string(),
            event.id,
            past_stamp(s, &saved, raw, &payload)?,
            payload
        ],
    )?;
    Ok(())
}

#[cfg(feature = "ethos5m")]
pub(super) fn past(db: &Connection, s: &Snapshot, saved: &Saved, event: &str) -> Option<[f32; 8]> {
    let raw = s.event(event)?;
    let (stamp, bytes): (String, Vec<u8>) = db
        .query_row(
            "SELECT stamp,payload FROM lm_rank_affect
        WHERE life=?1 AND event=?2 AND length(payload)=32",
            params![s.birth().life_id.to_string(), event],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()?;
    if past_stamp(s, saved, raw, &bytes).ok()? != stamp {
        return None;
    }
    let mut values = [0.; 8];
    for (v, b) in values.iter_mut().zip(bytes.chunks_exact(4)) {
        *v = f32::from_le_bytes(b.try_into().ok()?);
    }
    values.iter().all(|v| v.is_finite()).then_some(values)
}
