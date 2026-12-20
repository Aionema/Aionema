//! Optional diagnostics for one local Life. Configuration and rows never
//! enter the event journal, a portable archive, or a planning input.
use super::*;
use crate::{EventKind, Stage, provider::diagnostics::Call};
use aionema_life::Scope;
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod evidence;
mod export;
pub use export::{LogExport, LogFormat};
#[cfg(test)]
mod tests;

const MIB: i64 = 1_048_576;
const DAY: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Off,
    Error,
    Info,
    Developer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Policy {
    pub life: LifeId,
    pub version: i64,
    pub level: Level,
    pub max_mib: u16,
    pub days: u16,
    // Settings can remain unchanged while a source is withdrawn or edited.
    #[serde(skip)]
    generation: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub life: LifeId,
    pub version: i64,
    pub level: Level,
    pub max_mib: u16,
    pub days: u16,
}

/// Install after the ordinary migrations. The singleton also keeps a local
/// time floor, independent of the authoritative ledger's clock.
pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS diagnostic_settings(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            version INTEGER NOT NULL DEFAULT 0,
            level TEXT NOT NULL DEFAULT 'info' CHECK(level IN ('off','error','info','developer')),
            max_mib INTEGER NOT NULL DEFAULT 64 CHECK(max_mib BETWEEN 1 AND 1024),
            days INTEGER NOT NULL DEFAULT 7 CHECK(days BETWEEN 1 AND 365),
            generation TEXT NOT NULL DEFAULT (hex(randomblob(16))),
            floor INTEGER NOT NULL DEFAULT -9223372036854775808,
            used INTEGER NOT NULL DEFAULT 0 CHECK(used>=0));
         INSERT OR IGNORE INTO diagnostic_settings(singleton) VALUES(1);
         CREATE TABLE IF NOT EXISTS diagnostic_calls(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            meta TEXT NOT NULL, permit TEXT, body TEXT,
            at_ms INTEGER AS (json_extract(meta,'$.at_ms')) STORED,
            batch TEXT AS (json_extract(meta,'$.group')) STORED,
            bytes INTEGER AS (length(CAST(meta AS BLOB)) +
                COALESCE(length(CAST(permit AS BLOB)),0) +
                COALESCE(length(CAST(body AS BLOB)),0)) STORED,
            CHECK ((permit IS NULL)=(body IS NULL)));
         CREATE INDEX IF NOT EXISTS diagnostic_time ON diagnostic_calls(at_ms);
         CREATE INDEX IF NOT EXISTS diagnostic_batch ON diagnostic_calls(batch);
         CREATE INDEX IF NOT EXISTS diagnostic_source
            ON diagnostic_calls(json_extract(permit,'$.ids[0]')) WHERE permit IS NOT NULL;
         CREATE TRIGGER IF NOT EXISTS diagnostic_read_expired AFTER DELETE ON lm_reads BEGIN
            UPDATE diagnostic_calls SET body=NULL,permit=NULL
                WHERE permit IS NOT NULL AND json_extract(permit,'$.ids[0]')=OLD.event;
         END;
         CREATE TRIGGER IF NOT EXISTS diagnostic_added AFTER INSERT ON diagnostic_calls BEGIN
            UPDATE diagnostic_settings SET used=used+NEW.bytes WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS diagnostic_removed AFTER DELETE ON diagnostic_calls BEGIN
            UPDATE diagnostic_settings SET used=used-OLD.bytes WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS diagnostic_resized AFTER UPDATE ON diagnostic_calls BEGIN
            UPDATE diagnostic_settings SET used=used-OLD.bytes+NEW.bytes WHERE singleton=1;
         END;",
    )?;
    // These local grants can rotate outside transact_impl. Their deletion
    // must also retire in-flight captures and remove old developer bodies.
    for table in ["visual_access", "image_access", "lm_dense_grants"] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS diagnostic_revoke_{table} AFTER DELETE ON {table}
             WHEN (SELECT level='developer' FROM diagnostic_settings WHERE singleton=1) BEGIN
                UPDATE diagnostic_calls SET body=NULL,permit=NULL WHERE body IS NOT NULL;
                UPDATE diagnostic_settings SET generation=hex(randomblob(16)) WHERE singleton=1;
             END;"
        ))?;
    }
    Ok(())
}

pub(super) fn invalidate(db: &Connection) -> Result<()> {
    if db.is_autocommit() {
        let tx = db.unchecked_transaction()?;
        invalidate(&tx)?;
        tx.commit()?;
        return Ok(());
    }
    db.execute_batch(
        "UPDATE diagnostic_calls SET body=NULL,permit=NULL WHERE body IS NOT NULL;
         UPDATE diagnostic_settings SET generation=hex(randomblob(16)) WHERE singleton=1;",
    )?;
    Ok(())
}

pub(super) fn clear(db: &Connection) -> Result<()> {
    if db.is_autocommit() {
        let tx = db.unchecked_transaction()?;
        clear(&tx)?;
        tx.commit()?;
        return Ok(());
    }
    db.execute_batch(
        "DELETE FROM diagnostic_calls;
         DELETE FROM diagnostic_settings;
         INSERT INTO diagnostic_settings(singleton) VALUES(1);",
    )?;
    Ok(())
}

fn read(db: &Connection, life: LifeId) -> Result<Policy> {
    let (version,level,max_mib,days,generation):(i64,String,u16,u16,String)=db.query_row(
        "SELECT version,level,max_mib,days,generation FROM diagnostic_settings WHERE singleton=1",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    let level = match level.as_str() {
        "off" => Level::Off,
        "error" => Level::Error,
        "info" => Level::Info,
        "developer" => Level::Developer,
        _ => return Err(StoreError::Format),
    };
    Ok(Policy {
        life,
        version,
        level,
        max_mib,
        days,
        generation,
    })
}

fn used(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT used FROM diagnostic_settings WHERE singleton=1",
        [],
        |r| r.get(0),
    )?)
}

fn floor(db: &Connection, at: i64) -> Result<i64> {
    Ok(db.query_row(
        "SELECT max(?1,wall_floor,floor) FROM life,diagnostic_settings
        WHERE life.singleton=1 AND diagnostic_settings.singleton=1",
        [at],
        |r| r.get(0),
    )?)
}

fn prune(db: &Connection, policy: &Policy, at: i64) -> Result<()> {
    let at = floor(db, at)?;
    db.execute(
        "DELETE FROM diagnostic_calls WHERE at_ms<=?1",
        [at.saturating_sub(i64::from(policy.days) * DAY)],
    )?;
    let mut excess = used(db)? - i64::from(policy.max_mib) * MIB;
    if excess > 0 {
        // Stop at the first fitting suffix. A full table scan on every
        // small append would be costly once a busy log reaches its cap.
        let cutoff = {
            let mut query = db.prepare("SELECT id,bytes FROM diagnostic_calls ORDER BY id")?;
            let mut rows = query.query([])?;
            loop {
                let row = rows.next()?.ok_or(StoreError::Format)?;
                excess -= row.get::<_, i64>(1)?;
                if excess <= 0 {
                    break row.get::<_, i64>(0)?;
                }
            }
        };
        db.execute("DELETE FROM diagnostic_calls WHERE id<=?1", [cutoff])?;
    }
    Ok(())
}

/// Expiry is enforced on reads, appends, policy changes and host activity.
/// A source restriction can remove a quote or a state dependency in another
/// conversation, so sensitive transitions discard every saved body.
pub(super) fn retire(
    tx: &Transaction<'_>,
    state: &Snapshot,
    operation: &str,
    _room: Option<&Scope>,
    at: i64,
) -> Result<()> {
    if state.lifecycle() == Lifecycle::Terminated || operation == "terminate" {
        return clear(tx);
    }
    let policy = read(tx, state.birth().life_id)?;
    if policy.level == Level::Developer {
        let changed = match operation {
            "observe" | "chat_observe" => state
                .trace()
                .iter()
                .rev()
                .find(|r| r.stage == Stage::Observed)
                .and_then(|r| state.event(&r.event))
                .is_some_and(|e| {
                    matches!(
                        e.kind,
                        EventKind::Withdraw { .. }
                            | EventKind::Statement {
                                replaces: Some(_),
                                ..
                            }
                    )
                }),
            "model_selection"
            | "model_switch"
            | "model_rollback"
            | "model_registry"
            | "chat_replyer"
            | "chat_learner"
            | "chat_parameters"
            | "chat_recall"
            | "knowledge_revocation"
            | "sharing_mode"
            | "catalog_repair"
            | "picture_edit"
            | "picture_repair"
            | "review_archive_entry"
            | "import_archive"
            | "erase_evidence"
            | "system_prompts"
            | "identity_settings"
            | "identity_commit"
            | "configure_retrieval"
            | "suspend"
            | "archive"
            | persona::OPERATION
            | access::OPERATION
            | learning::OPERATION
            | personality::OPERATION
            | options::OPERATION => true,
            _ => false,
        };
        if changed {
            invalidate(tx)?;
        }
    }
    if used(tx)? > 0 {
        prune(tx, &policy, at)?;
    }
    Ok(())
}

fn logged(db: &Connection, state: &Snapshot, at: i64) -> Result<(Policy, i64)> {
    if state.is_shadow() || state.lifecycle() == Lifecycle::Terminated {
        return Err(Error::Scope.into());
    }
    let policy = read(db, state.birth().life_id)?;
    let now = floor(db, at.max(state.committed_at))?;
    prune(db, &policy, now)?;
    Ok((policy, now))
}

fn safe_tag(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && !s.chars().any(char::is_control)
        && !s.contains("://")
        && !s.contains('=')
        && !s.to_ascii_lowercase().contains("bearer ")
}

fn metadata(call: &Call, at: i64, batch: &str) -> Result<String> {
    // Only fixed codes belong in the overview. Never substitute response text
    // or a provider error message for a missing reason.
    let reason = call.reason.as_deref().filter(|s| {
        s.len() <= 128
            && s.split(',').all(|code| {
                matches!(
                    code,
                    "http_error"
                        | "transport"
                        | "response_incomplete"
                        | "timeout"
                        | "response_too_large"
                        | "provider_error"
                        | "invalid_json"
                        | "incomplete"
                        | "tool_error"
                        | "call_limit"
                        | "body_limit"
                        | "redaction_limit"
                        | "refused"
                        | "review_invalid"
                )
            })
    });
    let tag = |s: &String| {
        if safe_tag(s) {
            s.clone()
        } else {
            "[redacted]".into()
        }
    };
    Ok(serde_json::to_string(&json!({
        "at_ms":at,"group":batch,"role":tag(&call.role),"provider":tag(&call.provider),
        "model":tag(&call.model),"status":call.status,"duration_ms":call.duration_ms,
        "ok":call.ok,"reason":reason,
    }))?)
}

impl Ledger {
    pub fn log_settings(&mut self, clock: &impl Clock) -> Result<Policy> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let (policy, _) = logged(&tx, &state, clock.now())?;
        tx.commit()?;
        Ok(policy)
    }

    /// The host verifies deployment ownership. The ledger also checks the
    /// active login, Life, settings version and every local research lock.
    pub fn update_log_settings(
        &mut self,
        who: &editor::EditorIdentity,
        update: Update,
        clock: &impl Clock,
    ) -> Result<Policy> {
        if !(1..=1024).contains(&update.max_mib) || !(1..=365).contains(&update.days) {
            return Err(Error::InvalidEvent.into());
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        state.active()?;
        let at = clock.now();
        state.check_time(at)?;
        if at < floor(&tx, at)? {
            return Err(Error::Clock.into());
        }
        editor::life_operator(&tx, &state, who, at)?;
        let old = read(&tx, state.birth().life_id)?;
        if old.life != update.life || old.version != update.version {
            return Err(StoreError::Stale);
        }
        if (old.level, old.max_mib, old.days) != (update.level, update.max_mib, update.days) {
            let next = old.version.checked_add(1).ok_or(StoreError::Stale)?;
            let name = serde_json::to_value(update.level)?;
            tx.execute("UPDATE diagnostic_settings SET version=?1,level=?2,max_mib=?3,days=?4,floor=?5 WHERE singleton=1",
                params![next,name.as_str(),update.max_mib,update.days,at])?;
            if update.level != Level::Developer {
                invalidate(&tx)?;
            }
            match update.level {
                Level::Off => {
                    tx.execute("DELETE FROM diagnostic_calls", [])?;
                }
                Level::Error => {
                    tx.execute(
                        "DELETE FROM diagnostic_calls WHERE json_extract(meta,'$.ok')<>0",
                        [],
                    )?;
                }
                Level::Info | Level::Developer => {}
            }
        }
        let current = read(&tx, old.life)?;
        prune(&tx, &current, at)?;
        tx.commit()?;
        Ok(current)
    }

    /// Append one completed chain without changing the Life revision or its
    /// billing, or touching the journal, wall clock or operator permissions.
    pub fn append_log(
        &mut self,
        expected: &Policy,
        scope: &Scope,
        ids: &[String],
        calls: Vec<Call>,
        clock: &impl Clock,
    ) -> Result<()> {
        if calls.is_empty() || expected.level == Level::Off {
            return Ok(());
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let (policy, at) = logged(&tx, &state, clock.now())?;
        if expected != &policy {
            return Err(StoreError::Stale);
        }
        let batch = Uuid::new_v4().simple().to_string();
        let authority = if policy.level == Level::Developer
            && calls
                .iter()
                .any(|c| c.request.is_some() || c.response.is_some())
        {
            evidence::issue(&tx, &state, scope, ids, &calls, &policy)
                .and_then(|p| serde_json::to_string(&p).ok())
        } else {
            None
        };
        let limit = i64::from(policy.max_mib) * MIB;
        let mut inserted = false;
        for mut call in calls.into_iter().take(128) {
            if call.role=="group_review" && call.ok && ids.iter().any(|id|
                state.trace().iter().any(|r| r.event==*id && matches!(&r.stage,
                    Stage::GroupReview(read) if matches!(read.result,group_planning::Outcome::Invalid
                      |group_planning::Outcome::Budget|group_planning::Outcome::Unavailable|group_planning::Outcome::Stale)))){
                call.ok=false;
                call.reason=Some("review_invalid".into());
            }
            if policy.level == Level::Error && call.ok {
                continue;
            }
            let mut meta = metadata(&call, at, &batch)?;
            let body = authority.as_ref().and_then(|pass| {
                if call.request.is_none() && call.response.is_none() {
                    return None;
                }
                let details = serde_json::to_string(&(&call.request, &call.response)).ok()?;
                (meta.len() + pass.len() + details.len() <= limit as usize).then_some(details)
            });
            if authority.is_some()
                && (call.request.is_some() || call.response.is_some())
                && body.is_none()
            {
                call.reason = Some("body_limit".into());
                meta = metadata(&call, at, &batch)?;
            }
            let permit = body.as_ref().and(authority.as_ref());
            tx.execute(
                "INSERT INTO diagnostic_calls(meta,permit,body) VALUES(?1,?2,?3)",
                params![meta, permit, body],
            )?;
            inserted = true;
        }
        if inserted {
            tx.execute(
                "UPDATE diagnostic_settings SET floor=?1 WHERE singleton=1",
                [at],
            )?;
            prune(&tx, &policy, at)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn log_overview(&mut self, clock: &impl Clock) -> Result<Value> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let (policy, _) = logged(&tx, &state, clock.now())?;
        let rows = {
            let mut query = tx.prepare(
                "SELECT id,meta,permit,batch FROM
                   (SELECT id,meta,permit,batch FROM diagnostic_calls ORDER BY id DESC LIMIT 100)
                 ORDER BY max(id) OVER (PARTITION BY batch) DESC,id",
            )?;
            query
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut entries = Vec::new();
        let mut checked = BTreeMap::new();
        for (id, meta, proof, batch) in rows {
            let mut row: Value = serde_json::from_str(&meta)?;
            row["id"] = json!(id);
            let mut visible = false;
            if let Some(proof) = proof {
                visible = *checked
                    .entry(batch.clone())
                    .or_insert_with(|| evidence::current(&tx, &state, &policy, &proof));
                if !visible {
                    remove_body(&tx, &batch)?;
                }
            }
            row["has_bodies"] = json!(visible);
            entries.push(row);
        }
        let mut info = serde_json::to_value(policy)?;
        info["entries"] = Value::Array(entries);
        info["used_bytes"] = json!(used(&tx)?);
        tx.commit()?;
        Ok(info)
    }

    /// The host authorizes this individual body read for the current owner.
    pub fn log_body(&mut self, life: LifeId, id: i64, clock: &impl Clock) -> Result<Value> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let (policy, _) = logged(&tx, &state, clock.now())?;
        if policy.life != life || policy.level != Level::Developer {
            return Err(Error::Scope.into());
        }
        let entry: Option<(String, String)> = tx
            .query_row(
                "SELECT batch,permit FROM diagnostic_calls WHERE id=?1 AND permit IS NOT NULL",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((batch, proof)) = entry else {
            tx.commit()?;
            return Err(Error::Scope.into());
        };
        if !evidence::current(&tx, &state, &policy, &proof) {
            remove_body(&tx, &batch)?;
            tx.commit()?;
            return Err(Error::Scope.into());
        }
        let body: String =
            tx.query_row("SELECT body FROM diagnostic_calls WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        let (request, response): (Option<String>, Option<String>) = serde_json::from_str(&body)?;
        tx.commit()?;
        Ok(json!({"life":life,"version":policy.version,"id":id,
            "request":request.unwrap_or_default(),"response":response.unwrap_or_default()}))
    }
}

fn remove_body(db: &Connection, batch: &str) -> Result<()> {
    db.execute(
        "UPDATE diagnostic_calls SET body=NULL,permit=NULL WHERE batch=?1 AND body IS NOT NULL",
        [batch],
    )?;
    Ok(())
}
