//! Source capabilities are separate from the life-wide planner and learning policy.
//! Keep Grant as the read/catalog and send projection for existing consumers.

use super::*;
use aionema_life::{Grant, Scope};
use std::collections::HashSet;

#[cfg(test)]
mod tests;

pub(super) const OPERATION: &str = "grant_chat_scope";
// Source revisions count explicit access edits, not earlier grant-only entries.
pub(super) const JOURNAL: &str = "source_access";
pub(super) const REVOKE: &str = "source_access_revoke_initiative";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Active,
    ReceiveOnly,
    Disabled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    pub mode: Mode,
    pub version: i64,
}

/// Birth grants start at version zero. Recording only the receive restriction
/// keeps can_send authoritative even when an archive strips live send grants.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    scope: Scope,
    version: i64,
    disabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
}

/// Text permissions include only the target and actual shared sources.
/// A changed recurrent trajectory also invalidates a claimed response.
pub(super) struct Outbound {
    versions: Vec<(Scope, i64)>,
    identity_epoch: i64,
    guidance_revision: [i64; 2],
}

impl Outbound {
    pub(super) fn current(&self, state: &Snapshot) -> bool {
        self.identity_epoch == state.identity.serial()
            && self.guidance_revision == state.subject.guidance_revision()
            && self.versions.iter().all(|(scope, version)| {
                state
                    .source_access(scope)
                    .is_ok_and(|a| a.mode == Mode::Active && a.version == *version)
            })
    }
}

impl Snapshot {
    pub(super) fn outbound<'a>(
        &self,
        scope: &Scope,
        shared: impl Iterator<Item = &'a crate::social::Use>,
    ) -> Result<Outbound> {
        let mut sources = vec![scope];
        for id in shared.flat_map(|u| &u.evidence) {
            let origin = &self.event(id).ok_or(StoreError::Stale)?.scope;
            if !sources.contains(&origin) {
                sources.push(origin);
            }
        }
        let mut versions = Vec::with_capacity(sources.len());
        for source in sources {
            let grant = self.source_access(source)?;
            if grant.mode != Mode::Active {
                return Err(Error::Scope.into());
            }
            versions.push((source.clone(), grant.version));
        }
        Ok(Outbound {
            versions,
            identity_epoch: self.identity.serial(),
            guidance_revision: self.subject.guidance_revision(),
        })
    }

    pub fn source_access(&self, scope: &Scope) -> Result<Access> {
        let grant = self.subject.grant(scope).ok_or(Error::Scope)?;
        let entry = self.access.iter().find(|row| row.scope == *scope);
        let mode = if entry.is_some_and(|row| row.disabled) {
            Mode::Disabled
        } else if grant.can_send {
            Mode::Active
        } else {
            Mode::ReceiveOnly
        };
        Ok(Access {
            mode,
            version: entry.map_or(0, |row| row.version),
        })
    }

    /// A deleted conversation stays in the source permissions list. Only a
    /// versioned edit that explicitly reopens it can clear this tombstone.
    pub fn room_deleted(&self, scope: &Scope) -> bool {
        self.access
            .iter()
            .any(|entry| entry.scope == *scope && entry.deleted)
    }

    pub(super) fn reset_room_access(&mut self, scope: &Scope, delete: bool) -> Result<i64> {
        let prior = self.source_access(scope)?;
        let version = prior.version.checked_add(1).ok_or(StoreError::Stale)?;
        if delete {
            let mut grants = self.grants().to_vec();
            grants
                .iter_mut()
                .find(|g| g.scope == *scope)
                .ok_or(Error::Scope)?
                .can_send = false;
            self.subject.grants = Some(grants);
            self.forget_room_options(scope);
        }
        self.access.retain(|row| row.scope != *scope);
        self.access.push(Entry {
            scope: scope.clone(),
            version,
            disabled: delete || prior.mode == Mode::Disabled,
            deleted: delete,
        });
        Ok(version)
    }

    pub(super) fn validate_access(&self) -> Result<()> {
        let mut scopes = HashSet::new();
        for row in &self.access {
            if self.shadow
                || !(1..self.revision).contains(&row.version)
                || !scopes.insert(&row.scope)
                || (row.deleted && !row.disabled)
                || !self
                    .subject
                    .grant(&row.scope)
                    .is_some_and(|g| !row.disabled || !g.can_send)
            {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }

    pub(super) fn verify_access(&self, db: &Connection, head: &Snapshot) -> Result<()> {
        self.validate_access()?;
        let mut changes: i64 = db.query_row(
            "SELECT count(*) FROM journal WHERE operation IN (?1,?2,?3,?4,?5) AND revision<=?6",
            params![
                JOURNAL,
                REVOKE,
                room_cleanup::CLEAR,
                room_cleanup::DELETE,
                room_cleanup::REVOKE,
                self.revision
            ],
            |r| r.get(0),
        )?;
        for entry in &self.access {
            let current = head.source_access(&entry.scope)?;
            if entry.version > changes
                || entry.version > current.version
                || (entry.version == current.version
                    && (entry.disabled != (current.mode == Mode::Disabled)
                        || entry.deleted != head.room_deleted(&entry.scope)))
            {
                return Err(StoreError::Format);
            }
            changes -= entry.version;
        }
        if changes != 0 {
            return Err(StoreError::Format);
        }
        Ok(())
    }

    fn change_access(
        &mut self,
        tx: &Transaction<'_>,
        scope: &Scope,
        mode: Mode,
        at: i64,
    ) -> Result<(Access, bool)> {
        let mut grants = self.grants().to_vec();
        let version = if let Some(grant) = grants.iter_mut().find(|g| g.scope == *scope) {
            let prior = self.source_access(scope)?;
            if prior.mode == mode {
                return Ok((prior, false));
            }
            self.cancel_room_decisions(scope, at);
            if prior.mode == Mode::Active {
                let key = serde_json::to_string(scope)?;
                tx.execute(
                    "UPDATE reflections SET phase='cancelled',ticket=NULL,report=NULL
                     WHERE scope=?1 AND phase IN ('queued','running')",
                    [&key],
                )?;
                tx.execute(
                    "UPDATE research_sessions SET active=0 WHERE id IN
                     (SELECT session FROM model_reviews WHERE scope=?1)",
                    [&key],
                )?;
            }
            grant.can_send = mode == Mode::Active;
            prior.version.checked_add(1).ok_or(StoreError::Stale)?
        } else {
            grants.push(Grant {
                scope: scope.clone(),
                can_send: mode == Mode::Active,
            });
            1
        };
        if mode == Mode::Disabled {
            self.forget_room_options(scope);
        }
        self.subject.grants = Some(grants);
        self.access.retain(|row| row.scope != *scope);
        self.access.push(Entry {
            scope: scope.clone(),
            version,
            disabled: mode == Mode::Disabled,
            deleted: false,
        });
        Ok((Access { mode, version }, true))
    }

    fn check_access_edit(&self, life: LifeId, scope: &Scope) -> Result<()> {
        self.active()?;
        if self.birth().life_id != life || !scope.is_complete() {
            return Err(Error::Scope.into());
        }
        Ok(())
    }
}

impl Ledger {
    /// Advisory dashboard view. Writes reauthorize inside their own transaction.
    pub fn editable_sources(
        &self,
        who: &editor::EditorIdentity,
        state: &Snapshot,
        clock: &impl Clock,
    ) -> Result<HashSet<Scope>> {
        let mut editable = HashSet::new();
        if state.active().is_err() {
            return Ok(editable);
        }
        let tx = self.connection.unchecked_transaction()?;
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
        let at = clock.now().max(floor).max(state.committed_at);
        for grant in state.grants() {
            match editor::daily_operator(&tx, state, who, &grant.scope, at) {
                Ok(()) => {
                    editable.insert(grant.scope.clone());
                }
                Err(StoreError::Research(_) | StoreError::Inactive) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(editable)
    }

    /// Admit the first message from an authenticated OneBot conversation.
    /// The host cannot use discovery to change an existing operator decision.
    pub fn register_qq_inbox(
        &mut self,
        life: LifeId,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Access> {
        self.change_in_room(clock, OPERATION, scope, |tx, state, at| {
            state.check_access_edit(life, scope)?;
            if scope.platform != "onebot"
                || scope.topic.is_some()
                || [&scope.account, &scope.conversation].iter().any(|id| {
                    !id.parse::<i64>()
                        .is_ok_and(|n| n > 0 && n.to_string() == **id)
                })
            {
                return Err(Error::Scope.into());
            }
            if state.subject.grant(scope).is_some() {
                return Ok((state.source_access(scope)?, false));
            }
            editor::writable(tx, scope, at)?;
            state.change_access(tx, scope, Mode::ReceiveOnly, at)
        })
    }

    /// Register exactly once. Repeating registration cannot edit an existing source.
    pub fn register_source(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        scope: &Scope,
        mode: Mode,
        clock: &impl Clock,
    ) -> Result<Access> {
        self.change_in_room(clock, OPERATION, scope, |tx, state, at| {
            state.check_access_edit(life, scope)?;
            editor::daily_operator(tx, state, who, scope, at)?;
            if state.subject.grant(scope).is_some() && state.source_access(scope)?.mode != mode {
                return Err(StoreError::Stale);
            }
            state.change_access(tx, scope, mode, at)
        })
    }

    pub fn set_source_access(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        version: i64,
        scope: &Scope,
        mode: Mode,
        clock: &impl Clock,
    ) -> Result<Access> {
        self.change_in_room(clock, OPERATION, scope, |tx, state, at| {
            state.check_access_edit(life, scope)?;
            editor::daily_operator(tx, state, who, scope, at)?;
            if state.source_access(scope)?.version != version {
                return Err(StoreError::Stale);
            }
            state.change_access(tx, scope, mode, at)
        })
    }

    /// Trusted native callers retain the two-state API. Only a versioned edit
    /// can reopen a disabled source.
    pub fn grant_chat_scope(&mut self, grant: Grant, clock: &impl Clock) -> Result<()> {
        let scope = &grant.scope;
        self.change_in_room(clock, OPERATION, scope, |tx, state, at| {
            state.check_access_edit(state.birth().life_id, scope)?;
            // The native host may revoke even during a mainline repair.
            // Any new or expanded grant still requires a writable source.
            if grant.can_send || state.subject.grant(scope).is_none() {
                editor::writable(tx, scope, at)?;
            }
            if state
                .source_access(scope)
                .is_ok_and(|a| a.mode == Mode::Disabled)
            {
                return if grant.can_send {
                    Err(StoreError::Stale)
                } else {
                    Ok(((), false))
                };
            }
            let mode = if grant.can_send {
                Mode::Active
            } else {
                Mode::ReceiveOnly
            };
            let (_, changed) = state.change_access(tx, scope, mode, at)?;
            Ok(((), changed))
        })
    }
}
