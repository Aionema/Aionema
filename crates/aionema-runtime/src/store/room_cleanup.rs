//! Destructive conversation operations use a fresh, principal-bound preview.
//! Content is never exposed in the preview or the journal.
use super::*;
use access::Mode;
use aionema_life::Scope;
use editor::EditorIdentity;
use std::collections::BTreeSet;

pub(super) const CLEAR: &str = "clear_room";
pub(super) const DELETE: &str = "delete_room";
pub(super) const REVOKE: &str = "delete_room_revoke_initiative";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub life: LifeId,
    pub scope: Scope,
    pub source_version: i64,
    pub mode: Mode,
    pub fingerprint: String,
    /// Currently visible transcript lines, including delivered replies.
    pub messages: usize,
    /// All native events, including recalls, notices and imported projections.
    pub observations: usize,
    /// Stored archive objects, including raw items awaiting review.
    pub archived: usize,
    pub learned: usize,
    pub media: usize,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub deleted: bool,
    pub source_version: i64,
    pub erasure: governance::Erasure,
}

struct Plan {
    preview: Preview,
    roots: BTreeSet<String>,
    archive_only: BTreeSet<String>,
}

fn plan(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<Plan> {
    state.active()?;
    editor::daily_operator(tx, state, who, scope, at)?;
    let access = state.source_access(scope)?;
    if state.room_deleted(scope) {
        return Err(StoreError::Stale);
    }
    let key = serde_json::to_string(scope)?;
    let events = state
        .subject
        .events
        .values()
        .filter(|e| e.scope == *scope)
        .collect::<Vec<_>>();
    let mut roots = events.iter().map(|e| e.id.clone()).collect::<BTreeSet<_>>();
    let mut archive_only = BTreeSet::new();
    let mut records = tx.prepare(
        "SELECT a.event,a.digest,a.status,r.version FROM archive_objects a
         LEFT JOIN archive_reviews r ON a.event=r.event
         WHERE a.scope=?1 AND a.event IS NOT NULL ORDER BY a.event",
    )?;
    let archives = records
        .query_map([&key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, _, _, _) in &archives {
        if roots.insert(id.clone()) {
            if state.event(id).is_some() {
                return Err(StoreError::Format);
            }
            archive_only.insert(id.clone());
        }
    }
    let mut media = tx.prepare("SELECT digest FROM chat_media WHERE scope=?1 ORDER BY digest")?;
    let images = media
        .query_map([&key], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut visuals = tx
        .prepare("SELECT event,version,digest FROM visual_sources WHERE scope=?1 ORDER BY event")?;
    let pictures = visuals
        .query_map([&key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let history = state
        .trace()
        .iter()
        .filter(|row| roots.contains(&row.event))
        .collect::<Vec<_>>();
    let library = &state.subject.library;
    let catalog = library
        .versions()
        .filter(|item| item.scope == *scope)
        .collect::<Vec<_>>();
    let facts = state.memory().catalog(scope).collect::<Vec<_>>();
    let life = state.birth().life_id;
    // Do not bind unrelated room writes. A new line, evidence edit, receipt,
    // settings change or different login in this room invalidates the plan.
    let fingerprint = archive::digest(&(
        "aionema-room-erase-v1",
        life,
        &who.operator,
        &who.login,
        scope,
        access,
        &events,
        &history,
        &archives,
        &images,
        &pictures,
        &catalog,
        &facts,
        (
            state.room_settings(scope),
            state.timer_revision(scope),
            state.initiative_authorized(scope),
            state.subject.knowledge_mode(scope),
        ),
    ))?;
    Ok(Plan {
        preview: Preview {
            life,
            scope: scope.clone(),
            source_version: access.version,
            mode: access.mode,
            fingerprint,
            messages: state.dialogue(scope).len(),
            observations: events.len(),
            archived: archives.len(),
            learned: library.all(scope).len(),
            media: images.len(),
        },
        roots,
        archive_only,
    })
}

impl Ledger {
    pub fn preview_room_cleanup(
        &self,
        who: &EditorIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Preview> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
        let at = clock.now().max(state.committed_at).max(floor);
        Ok(plan(&tx, &state, who, scope, at)?.preview)
    }

    /// The authenticated host verifies deployment ownership. The ledger
    /// rechecks the daily login, Life, exact scope and every version in the
    /// preview under the same writer transaction as the erasure.
    pub fn clean_room(
        &mut self,
        who: &EditorIdentity,
        expected: &Preview,
        delete: bool,
        clock: &impl Clock,
    ) -> Result<Report> {
        let scope = &expected.scope;
        let operation = if delete { DELETE } else { CLEAR };
        let mut report =
            self.transact_impl(clock, operation, true, Some(scope), |tx, state, at| {
                if expected.life != state.birth().life_id
                    || state.source_access(scope)?.version != expected.source_version
                {
                    return Err(StoreError::Stale);
                }
                let plan = plan(tx, state, who, scope, at)?;
                if &plan.preview != expected {
                    return Err(StoreError::Stale);
                }
                let key = serde_json::to_string(scope)?;
                state.cancel_room_decisions(scope, at);
                state.invalidate_initiatives(Some(scope));
                state
                    .subject
                    .social
                    .permissions
                    .retain(|permit| permit.target != *scope || !permit.allowed);
                let action = if delete {
                    governance::Erase::Delete
                } else {
                    governance::Erase::Clear
                };
                let erasure = governance::erase_set(
                    tx,
                    state,
                    scope,
                    plan.roots,
                    &plan.archive_only,
                    at,
                    action,
                )?;
                let source_version = state.reset_room_access(scope, delete)?;
                tx.execute("DELETE FROM maintenance_sessions WHERE scope=?1", [&key])?;
                tx.execute("DELETE FROM plugin_command_state WHERE room=?1", [&key])?;
                tx.execute("DELETE FROM plugin_command_calls WHERE room=?1", [&key])?;
                tx.execute("DELETE FROM operator_turns WHERE room=?1", [&key])?;
                tx.execute("DELETE FROM personality_trials WHERE room=?1", [&key])?;
                tx.execute(
                    "INSERT OR REPLACE INTO plugin_source_revocations VALUES(?1,?2)",
                    params![crate::social::room_key(scope), state.revision + 1],
                )?;
                recall::forget_partition(tx, state, scope)?;
                Ok((
                    Report {
                        deleted: delete,
                        source_version,
                        erasure,
                    },
                    true,
                ))
            })?;
        // Never invite a second destructive operation after a successful
        // commit just because a concurrent reader still pins an old WAL page.
        report.erasure.wal_truncated = self
            .connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                r.get::<_, i64>(0)
            })
            .is_ok_and(|busy| busy == 0);
        Ok(report)
    }
}
