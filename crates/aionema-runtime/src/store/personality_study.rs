//! Local, branch-only personality trials. Never persist an invitation, a tensor
//! or a copy of the input history. The parent research grant owns the records.
use super::*;
use aionema_life::Scope;

#[cfg(feature = "ethos5m")]
mod experiment;
#[cfg(feature = "ethos5m")]
pub use experiment::{Completed, Experiment, Intervention, Offer, Prepared, Trial};

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS personality_trials(
            branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,
            id TEXT NOT NULL, room TEXT NOT NULL, generation INTEGER NOT NULL,
            observations INTEGER NOT NULL CHECK(observations>0), last_event TEXT NOT NULL,
            record TEXT NOT NULL, PRIMARY KEY(branch,id)
         );
         CREATE INDEX IF NOT EXISTS personality_trial_rooms ON personality_trials(room);",
    )?;
    Ok(())
}

// Every history is append-only within its consent generation. A hold or
// correction can remove an earlier row even when its original event still
// exists. In that case the last id no longer occupies the recorded ordinal.
pub(super) fn retire(
    tx: &Transaction<'_>,
    state: &Snapshot,
    operation: &str,
    scope: Option<&Scope>,
) -> Result<()> {
    if !matches!(
        operation,
        "chat_observe"
            | "observe"
            | "chat_recall"
            | "catalog_repair"
            | "grant_chat_scope"
            | personality::OPERATION
            | "knowledge_revocation"
            | "erase_evidence"
            | "terminate"
    ) {
        return Ok(());
    }
    let rooms = match scope {
        Some(scope) => vec![scope.clone()],
        None => {
            let mut query = tx.prepare("SELECT DISTINCT room FROM personality_trials")?;
            query
                .query_map([], |r| r.get::<_, String>(0))?
                .map(|r| Ok(serde_json::from_str(&r?)?))
                .collect::<Result<Vec<Scope>>>()?
        }
    };
    for scope in rooms {
        let room = serde_json::to_string(&scope)?;
        let can_send = state.subject.grant(&scope).is_some_and(|g| g.can_send);
        let enabled = state.subject.personality_enabled(&scope);
        if operation == "grant_chat_scope" && !can_send && enabled {
            // End the affected editor grant even when its first trial is
            // still computing. Restoring send access must not revive it.
            tx.execute(
                "UPDATE research_sessions SET active=0 WHERE id IN (
                   SELECT b.session FROM research_branches b
                   JOIN catalog_bindings c ON c.branch=b.id WHERE c.scope=?1)",
                [&room],
            )?;
        }
        if state.lifecycle() == Lifecycle::Terminated || !can_send || !enabled {
            if !matches!(operation, "chat_observe" | "observe") {
                tx.execute("DELETE FROM personality_trials WHERE room=?1", [&room])?;
            }
            continue;
        }
        let mut query = tx.prepare(
            "SELECT DISTINCT branch,generation,observations,last_event FROM personality_trials WHERE room=?1",
        )?;
        let recorded = query
            .query_map([&room], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if recorded.is_empty() {
            continue;
        }
        let rows = state.subject.personality_rows(&scope, None);
        for (branch, version, count, last) in recorded {
            if version != state.subject.personality_version(&scope)
                || rows
                    .get((count - 1) as usize)
                    .is_none_or(|(e, _)| e.id != last)
            {
                tx.execute("DELETE FROM personality_trials WHERE branch=?1", [&branch])?;
            }
        }
    }
    Ok(())
}
