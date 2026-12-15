//! Live operator grants contain no checkpoint or copy of a conversation.
use super::*;

pub(in crate::store) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE maintenance_sessions(
            login TEXT NOT NULL, scope TEXT NOT NULL, operator TEXT NOT NULL,
            token TEXT NOT NULL UNIQUE, opened INTEGER NOT NULL,
            source_version INTEGER NOT NULL, expires INTEGER NOT NULL, visual_generation TEXT,
            PRIMARY KEY(login,scope))",
    )?;
    Ok(())
}

pub(in crate::store) fn requested(who: &EditorIdentity) -> bool {
    who.expected_branch
        .as_deref()
        .is_some_and(|id| id.starts_with("maintenance/"))
}

pub(super) fn status(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<Option<EditorStatus>> {
    check_login(tx, who)?;
    if state.lifecycle != Lifecycle::Active || state.is_shadow() {
        return Ok(None);
    }
    let access = state.source_access(scope)?;
    if access.mode == access::Mode::Disabled {
        return Ok(None);
    }
    Ok(tx
        .query_row(
            "SELECT token,opened,expires FROM maintenance_sessions WHERE login=?1 AND operator=?2
         AND scope=?3 AND source_version=?4 AND expires>?5 AND (?6 IS NULL OR token=?6)",
            params![
                who.login,
                who.operator,
                serde_json::to_string(scope)?,
                access.version,
                at,
                who.expected_branch
            ],
            |r| {
                Ok(EditorStatus {
                    mode: "maintenance",
                    branch: r.get(0)?,
                    experiment: String::new(),
                    checkpoint: r.get(1)?,
                    expires_at: r.get(2)?,
                })
            },
        )
        .optional()?)
}

// Images in <img> tags and the initial catalog refresh use cookie-bound
// reads. Mutations always require the exact handle in addition to the login.
pub(super) fn read(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<bool> {
    if requested(who) {
        authorize(tx, state, who, scope, at)?;
        return Ok(true);
    }
    if who.expected_branch.is_none() && status(tx, state, who, scope, at)?.is_some() {
        writable(tx, scope, at)?;
        return Ok(true);
    }
    Ok(false)
}

pub(in crate::store) fn authorize(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<()> {
    if !requested(who) || status(tx, state, who, scope, at)?.is_none() {
        return Err(denied("a current maintenance session is required"));
    }
    writable(tx, scope, at)
}

/// A history rebuild after visual consent rotation can assign version one
/// to the same event again. A form from the previous grant must stay stale.
pub(in crate::store) fn authorize_picture(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<()> {
    authorize(tx, state, who, scope, at)?;
    let same_grant: bool = tx.query_row(
        "SELECT visual_generation IS (SELECT generation FROM visual_access WHERE singleton=1)
         FROM maintenance_sessions WHERE token=?1",
        [&who.expected_branch],
        |r| r.get(0),
    )?;
    if !same_grant {
        return Err(StoreError::Stale);
    }
    Ok(())
}

impl Ledger {
    /// Authorize direct, version-checked edits for one source. No room lock
    /// spans requests, and an empty catalog may receive new observations.
    pub fn enable_maintenance(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        until: i64,
        clock: &impl Clock,
    ) -> Result<EditorStatus> {
        self.change(clock, "maintenance_open", |tx, state, at| {
            state.active()?;
            if who.operator.trim().is_empty()
                || who.login.is_empty()
                || who.expected_branch.is_some()
                || until <= at
            {
                return Err(denied("invalid maintenance authorization"));
            }
            check_login(tx, who)?;
            writable(tx, scope, at)?;
            importable(tx, state, who, scope, at)?;
            let access = state.source_access(scope)?;
            if access.mode == access::Mode::Disabled {
                return Err(Error::Scope.into());
            }
            if let Some(session) = status(tx, state, who, scope, at)? {
                return Ok((session, false));
            }
            // Any experiment still bound here has expired. Remove its old handle
            // so that a late close from another tab cannot close this session.
            tx.execute(
                "DELETE FROM catalog_bindings WHERE login=?1 AND operator=?2 AND scope=?3",
                params![who.login, who.operator, serde_json::to_string(scope)?],
            )?;
            tx.execute("DELETE FROM maintenance_sessions WHERE expires<=?1", [at])?;
            let token = format!("maintenance/{}", Uuid::new_v4());
            tx.execute(
                "INSERT OR REPLACE INTO maintenance_sessions VALUES(?1,?2,?3,?4,?5,?6,?7,
                  (SELECT generation FROM visual_access WHERE singleton=1))",
                params![
                    who.login,
                    serde_json::to_string(scope)?,
                    who.operator,
                    token,
                    state.revision,
                    access.version,
                    until
                ],
            )?;
            let session = status(tx, state, who, scope, at)?.ok_or(StoreError::Stale)?;
            Ok((session, false))
        })
    }
}

/// Audit records live with the edited versions and their original evidence.
/// A recall or erasure cannot leave a separate copy of the value here.
pub(super) fn detail(state: &Snapshot, scope: &Scope, id: &str) -> Result<serde_json::Value> {
    let versions = state.item_history(scope, id);
    let current = versions.last().ok_or(StoreError::Stale)?;
    let evidence: Vec<_> = current
        .evidence
        .iter()
        .filter_map(|id| state.event(id).filter(|e| e.scope == *scope))
        .collect();
    let edits: Vec<_> = versions
        .iter()
        .filter_map(|item| {
            if item.basis != Basis::ResearchEdit {
                return None;
            }
            let event = state.event(item.evidence.last()?)?;
            let EventKind::ResearchRevision {
                item: key,
                previous_version,
                ..
            } = &event.kind
            else {
                return None;
            };
            if key != id || event.scope != *scope {
                return None;
            }
            Some(Revision {
                item: item.clone(),
                operator: event.speaker.clone(),
                reason: event.text.clone(),
                base_version: *previous_version,
            })
        })
        .collect();
    Ok(serde_json::json!({"current":current,"versions":versions,"evidence":evidence,"edits":edits}))
}
