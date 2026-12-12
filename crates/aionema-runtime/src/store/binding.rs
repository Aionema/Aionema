//! Versioned room model bindings. The ledger owns the reference and the action fence;
//! profile definitions and credentials stay in the operator's settings database.
mod review;
use super::*;
use aionema_life::Scope;
pub(super) use review::validate_branch;
pub use review::{
    EvidenceOption, PROBE_COUNT, PROBE_OUTPUT_LIMIT, Pick, ProbePair, ReviewRequest, SwitchPreview,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelRef {
    pub name: String,
    pub generation: String,
    pub provider: String,
    pub model: String,
}
pub type Registry = BTreeMap<String, ModelRef>;
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoomBinding {
    pub scope: Scope,
    pub version: i64,
    pub target: Option<ModelRef>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub version: i64,
    pub previous: Option<ModelRef>,
    pub target: Option<ModelRef>,
    pub at: i64,
    pub operator: String,
    pub operation: String,
    pub checkpoint: Option<i64>,
    pub review: Option<String>,
}
pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS model_registry_import(singleton INTEGER PRIMARY KEY CHECK(singleton=1));
      CREATE TABLE IF NOT EXISTS model_changes(scope TEXT NOT NULL,version INTEGER NOT NULL,record TEXT NOT NULL,PRIMARY KEY(scope,version));
      CREATE TABLE IF NOT EXISTS model_reviews(id TEXT PRIMARY KEY,login TEXT NOT NULL,scope TEXT NOT NULL,request TEXT NOT NULL,
        session TEXT UNIQUE NOT NULL REFERENCES research_sessions(id) ON DELETE CASCADE,
        source_branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,
        candidate_branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,applied INTEGER NOT NULL DEFAULT 0);
      CREATE UNIQUE INDEX IF NOT EXISTS model_reviews_source ON model_reviews(source_branch);
      CREATE UNIQUE INDEX IF NOT EXISTS model_reviews_candidate ON model_reviews(candidate_branch);
      CREATE INDEX IF NOT EXISTS model_reviews_owner ON model_reviews(login,scope);")?;
    Ok(())
}
impl Subject {
    pub(crate) fn model_version(&self, scope: &Scope) -> i64 {
        self.bindings
            .iter()
            .find(|r| &r.scope == scope)
            .map_or(0, |r| r.version)
    }
}
impl Snapshot {
    pub fn model_binding(&self, scope: &Scope) -> Result<RoomBinding> {
        if self.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        Ok(self
            .subject
            .bindings
            .iter()
            .find(|b| b.scope == *scope)
            .cloned()
            .unwrap_or_else(|| RoomBinding {
                scope: scope.clone(),
                version: 0,
                target: None,
            }))
    }
    pub fn model_bindings(&self) -> &[RoomBinding] {
        &self.subject.bindings
    }
}
struct Update<'a> {
    operation: &'static str,
    operator: &'a str,
    checkpoint: Option<i64>,
    review: Option<&'a str>,
}
fn write(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    old: RoomBinding,
    target: Option<ModelRef>,
    at: i64,
    update: Update<'_>,
) -> Result<RoomBinding> {
    let new = RoomBinding {
        scope: old.scope.clone(),
        version: old.version.checked_add(1).ok_or(StoreError::Stale)?,
        target: target.clone(),
    };
    let scope = serde_json::to_string(&old.scope)?;
    if new.target.is_none() {
        tx.execute("DELETE FROM personality_cache WHERE room=?1", [&scope])?;
    }
    let record = Change {
        version: new.version,
        previous: old.target,
        target,
        at,
        operator: update.operator.into(),
        operation: update.operation.into(),
        checkpoint: update.checkpoint,
        review: update.review.map(str::to_owned),
    };
    tx.execute(
        "INSERT INTO model_changes VALUES(?1,?2,?3)",
        params![scope, new.version, serde_json::to_string(&record)?],
    )?;
    tx.execute("UPDATE research_sessions SET active=0 WHERE id IN (SELECT session FROM model_reviews WHERE scope=?1)",[scope])?;
    state.subject.bindings.retain(|b| b.scope != old.scope);
    state.subject.bindings.push(new.clone());
    if state.subject.personality_enabled(&old.scope)
        || record
            .previous
            .iter()
            .chain(record.target.iter())
            .any(|pin| pin.provider != "local")
    {
        state.cancel_room_decisions(&old.scope, at);
    } else {
        state.cancel_room_outbox(&old.scope, at);
    }
    Ok(new)
}
fn history(db: &Connection, scope: &Scope, limit: usize) -> Result<Vec<Change>> {
    let mut q = db.prepare(
        "SELECT record FROM model_changes WHERE scope=?1 ORDER BY version DESC LIMIT ?2",
    )?;
    let rows = q.query_map(params![serde_json::to_string(scope)?, limit as i64], |r| {
        r.get::<_, String>(0)
    })?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
impl Ledger {
    pub fn model_history(&self, scope: &Scope) -> Result<Vec<Change>> {
        self.snapshot()?.model_binding(scope)?;
        history(&self.connection, scope, 50)
    }
    /// Import pre-versioned bindings once and detach references whose configuration changed.
    pub fn sync_model_registry(
        &mut self,
        registry: &Registry,
        legacy: &BTreeMap<String, String>,
        clock: &impl Clock,
    ) -> Result<()> {
        self.transact(clock, "model_registry", true, |tx, s, at| {
            let first =
                tx.execute("INSERT OR IGNORE INTO model_registry_import VALUES(1)", [])? == 1;
            let mut changed = false;
            if first {
                let scopes: Vec<_> = s.grants().iter().map(|g| g.scope.clone()).collect();
                for scope in scopes {
                    if let Some(target) = legacy
                        .get(&crate::social::room_key(&scope))
                        .and_then(|n| registry.get(n))
                    {
                        let old = s.model_binding(&scope)?;
                        if old.version == 0 {
                            write(
                                tx,
                                s,
                                old,
                                Some(target.clone()),
                                at,
                                Update {
                                    operation: "upgrade",
                                    operator: "host",
                                    checkpoint: None,
                                    review: None,
                                },
                            )?;
                            changed = true;
                        }
                    }
                }
            }
            for b in s.subject.bindings.clone() {
                if b.target
                    .as_ref()
                    .is_some_and(|p| registry.get(&p.name) != Some(p))
                {
                    write(
                        tx,
                        s,
                        b,
                        None,
                        at,
                        Update {
                            operation: "profile_changed",
                            operator: "host",
                            checkpoint: None,
                            review: None,
                        },
                    )?;
                    changed = true;
                }
            }
            review::invalidate_profiles(tx, registry, at)?;
            Ok(((), changed))
        })
    }
    /// Initial provisioning or an immediate return to local operation.
    pub fn select_room_model(
        &mut self,
        scope: &Scope,
        expected: i64,
        target: Option<ModelRef>,
        operator: &str,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.transact(clock, "model_selection", true, |tx, s, at| {
            let old = s.model_binding(scope)?;
            if old.version != expected {
                return Err(StoreError::Stale);
            }
            if old.target == target {
                return Ok((old, false));
            }
            if target.is_some() {
                s.active()?;
                editor::writable(tx, scope, at)?;
                if old.version != 0 {
                    return Err(StoreError::Research("请先在当前会话比较模型，再切换绑定。"));
                }
            }
            let op = if target.is_some() {
                "initial"
            } else {
                "detach"
            };
            Ok((
                write(
                    tx,
                    s,
                    old,
                    target,
                    at,
                    Update {
                        operation: op,
                        operator,
                        checkpoint: None,
                        review: None,
                    },
                )?,
                true,
            ))
        })
    }
    /// Restore the previous model reference while retaining all subsequent life events.
    pub fn rollback_room_model(
        &mut self,
        scope: &Scope,
        expected: i64,
        restore_version: Option<i64>,
        registry: &Registry,
        operator: &str,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.change(clock, "model_rollback", |tx, s, at| {
            let old = s.model_binding(scope)?;
            if old.version != expected {
                return Err(StoreError::Stale);
            }
            let previous = restore_version.unwrap_or(expected - 1);
            if previous < 0 || previous >= expected {
                return Err(StoreError::Stale);
            }
            let target = if previous == 0 {
                None
            } else {
                let encoded: String = tx
                    .query_row(
                        "SELECT record FROM model_changes WHERE scope=?1 AND version=?2",
                        params![serde_json::to_string(scope)?, previous],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(StoreError::Stale)?;
                serde_json::from_str::<Change>(&encoded)?.target
            };
            if old.target == target {
                return Ok((old, false));
            }
            if target
                .as_ref()
                .is_some_and(|p| registry.get(&p.name) != Some(p))
            {
                return Err(StoreError::Research(
                    "上个版本的服务配置已变化，请重新比较。",
                ));
            }
            if target.is_some() {
                s.active()?;
                editor::writable(tx, scope, at)?;
            }
            let checkpoint = Self::checkpoint_tx(tx)?.revision();
            Ok((
                write(
                    tx,
                    s,
                    old,
                    target,
                    at,
                    Update {
                        operation: "rollback",
                        operator,
                        checkpoint: Some(checkpoint),
                        review: None,
                    },
                )?,
                true,
            ))
        })
    }
}

#[cfg(test)]
mod tests;
