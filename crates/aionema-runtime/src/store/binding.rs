//! Each life has one versioned model selection. The caller's room controls which
//! evidence can be compared and which conversation the provider may receive.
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

/// One reference per native life. Credentials stay in the local operator registry.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelBinding {
    pub version: i64,
    pub target: Option<ModelRef>,
}

/// The global selection viewed from an authorized conversation.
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
    tx.execute_batch("CREATE TABLE IF NOT EXISTS model_changes(life TEXT NOT NULL,version INTEGER NOT NULL,record TEXT NOT NULL,PRIMARY KEY(life,version));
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
    pub(crate) fn model_version(&self, _scope: &Scope) -> i64 {
        self.model_binding.as_ref().map_or(0, |b| b.version)
    }
}
impl Snapshot {
    pub fn global_model_binding(&self) -> ModelBinding {
        self.subject.model_binding.clone().unwrap_or_default()
    }

    pub fn model_binding(&self, scope: &Scope) -> Result<RoomBinding> {
        if self.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        let binding = self.global_model_binding();
        Ok(RoomBinding {
            scope: scope.clone(),
            version: binding.version,
            target: binding.target,
        })
    }

    /// Project the same selection over every current grant, including newly added rooms.
    pub fn model_bindings(&self) -> Vec<RoomBinding> {
        let binding = self.global_model_binding();
        self.grants()
            .iter()
            .map(|g| RoomBinding {
                scope: g.scope.clone(),
                version: binding.version,
                target: binding.target.clone(),
            })
            .collect()
    }
}
struct Update<'a> {
    operation: &'static str,
    operator: &'a str,
    checkpoint: Option<i64>,
    review: Option<&'a str>,
}

// Host provisioning has no browser session. A console login must be checked
// in the same transaction that changes the selection for the entire life.
enum Operator<'a> {
    Host(&'a str),
    Login(&'a editor::EditorIdentity),
}

impl<'a> Operator<'a> {
    fn authorize(self, tx: &Transaction<'_>, state: &Snapshot, at: i64) -> Result<&'a str> {
        match self {
            Self::Host(name) => Ok(name),
            Self::Login(who) => {
                editor::life_operator(tx, state, who, at)?;
                Ok(&who.operator)
            }
        }
    }
}
fn write(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    target: Option<ModelRef>,
    at: i64,
    update: Update<'_>,
) -> Result<()> {
    let old = state.global_model_binding();
    let new = ModelBinding {
        version: old.version.checked_add(1).ok_or(StoreError::Stale)?,
        target: target.clone(),
    };
    if new.target.is_none() {
        tx.execute("DELETE FROM personality_cache", [])?;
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
        "INSERT INTO model_changes(life,version,record) VALUES(?1,?2,?3)",
        params![
            state.birth().life_id.to_string(),
            new.version,
            serde_json::to_string(&record)?
        ],
    )?;
    // Close only model comparisons. Existing research edits keep their own authorization.
    tx.execute(
        "UPDATE research_sessions SET active=0 WHERE id IN (SELECT session FROM model_reviews)",
        [],
    )?;
    state.invalidate_initiatives(None);
    state.subject.model_binding = Some(new);
    if let Some(attention) = &mut state.attention {
        attention.stop(&mut state.subject, at);
    }
    state.subject.cancel_work(at);
    Ok(())
}
fn history(db: &Connection, life: LifeId, scope: &Scope, limit: usize) -> Result<Vec<Change>> {
    // A model change is global. Its comparison and samples remain visible only
    // through the original review scope while the evidence is still retained.
    let mut q = db.prepare(
        "SELECT c.record, EXISTS(SELECT 1 FROM model_reviews m
         WHERE m.id=json_extract(c.record,'$.review') AND m.scope=?2 AND m.applied=1)
         FROM model_changes c WHERE c.life=?1 ORDER BY c.version DESC LIMIT ?3",
    )?;
    let rows = q.query_map(
        params![
            life.to_string(),
            serde_json::to_string(scope)?,
            limit as i64
        ],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
    )?;
    rows.map(|r| {
        let (encoded, visible) = r?;
        let mut change: Change = serde_json::from_str(&encoded)?;
        if !visible {
            change.review = None;
        }
        Ok(change)
    })
    .collect()
}
impl Ledger {
    pub fn model_history(&self, scope: &Scope) -> Result<Vec<Change>> {
        let state = self.snapshot()?;
        state.model_binding(scope)?;
        history(&self.connection, state.birth().life_id, scope, 50)
    }
    /// Detach the active reference if its locally managed profile changed or disappeared.
    pub fn sync_model_registry(&mut self, registry: &Registry, clock: &impl Clock) -> Result<()> {
        self.transact(clock, "model_registry", true, |tx, s, at| {
            let changed = s
                .subject
                .model_binding
                .as_ref()
                .and_then(|b| b.target.as_ref())
                .is_some_and(|p| registry.get(&p.name) != Some(p));
            if changed {
                write(
                    tx,
                    s,
                    None,
                    at,
                    Update {
                        operation: "profile_changed",
                        operator: "host",
                        checkpoint: None,
                        review: None,
                    },
                )?;
            }
            review::invalidate_profiles(tx, registry, at)?;
            let retired = s.retire_changed_replyer(registry, at)?;
            Ok(((), changed || retired))
        })
    }
    /// Trusted local host provisioning. Console requests must use `select_room_model_as`.
    pub fn select_room_model(
        &mut self,
        scope: &Scope,
        expected: i64,
        target: Option<ModelRef>,
        operator: &str,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.select_model(scope, expected, target, Operator::Host(operator), clock)
    }

    /// Provision the life once, or detach its active model from all conversations.
    pub fn select_room_model_as(
        &mut self,
        scope: &Scope,
        expected: i64,
        target: Option<ModelRef>,
        who: &editor::EditorIdentity,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.select_model(scope, expected, target, Operator::Login(who), clock)
    }

    fn select_model(
        &mut self,
        scope: &Scope,
        expected: i64,
        target: Option<ModelRef>,
        operator: Operator<'_>,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.transact(clock, "model_selection", true, |tx, s, at| {
            let operator = operator.authorize(tx, s, at)?;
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
                    return Err(StoreError::Research(
                        "请先用所选会话的资料比较模型，再为整个主体切换绑定。",
                    ));
                }
            }
            let op = if target.is_some() {
                "initial"
            } else {
                "detach"
            };
            write(
                tx,
                s,
                target,
                at,
                Update {
                    operation: op,
                    operator,
                    checkpoint: None,
                    review: None,
                },
            )?;
            Ok((s.model_binding(scope)?, true))
        })
    }
    /// Trusted local host rollback. Console requests must use `rollback_room_model_as`.
    pub fn rollback_room_model(
        &mut self,
        scope: &Scope,
        expected: i64,
        restore_version: Option<i64>,
        registry: &Registry,
        operator: &str,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.rollback_model(
            scope,
            expected,
            restore_version,
            registry,
            Operator::Host(operator),
            clock,
        )
    }

    /// Restore the previous model reference while retaining all subsequent life events.
    pub fn rollback_room_model_as(
        &mut self,
        scope: &Scope,
        expected: i64,
        restore_version: Option<i64>,
        registry: &Registry,
        who: &editor::EditorIdentity,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.rollback_model(
            scope,
            expected,
            restore_version,
            registry,
            Operator::Login(who),
            clock,
        )
    }

    fn rollback_model(
        &mut self,
        scope: &Scope,
        expected: i64,
        restore_version: Option<i64>,
        registry: &Registry,
        operator: Operator<'_>,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.change(clock, "model_rollback", |tx, s, at| {
            let operator = operator.authorize(tx, s, at)?;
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
                        "SELECT record FROM model_changes WHERE life=?1 AND version=?2",
                        params![s.birth().life_id.to_string(), previous],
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
            write(
                tx,
                s,
                target,
                at,
                Update {
                    operation: "rollback",
                    operator,
                    checkpoint: Some(checkpoint),
                    review: None,
                },
            )?;
            Ok((s.model_binding(scope)?, true))
        })
    }
}

#[cfg(test)]
mod tests;
