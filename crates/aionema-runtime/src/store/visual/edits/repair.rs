//! A preview reserves the exact branch version. Confirmation publishes one
//! mainline revision even if the researcher saved several intermediate drafts.
use super::*;

impl Detail {
    fn candidate(&self, version: u64) -> Result<VisualItem> {
        if self.item.version != version {
            return Err(StoreError::Stale);
        }
        if self.edits.is_empty() || self.item.picture == self.main.picture {
            return Err(StoreError::Research(
                "save a changed picture before preparing a repair",
            ));
        }
        let mut after = self.item.clone();
        after.version = self.main.version.checked_add(1).ok_or(StoreError::Format)?;
        Ok(after)
    }
}

impl Ledger {
    pub fn prepare_picture_repair(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        event: &str,
        expected_version: u64,
        clock: &impl Clock,
    ) -> Result<Preview> {
        self.change(clock, "picture_preview", |tx, s, at| {
            let view = View::open(tx, s, who, scope, at)?;
            let detail = view.detail(tx, s, event)?;
            let after = detail.candidate(expected_version)?;
            let (branch, spec) = view.experiment()?;
            let (token, expires_at) = editor::reserve_repair(
                tx,
                s,
                branch,
                spec,
                &format!("picture:{event}"),
                expected_version,
                at,
            )?;
            let preview = Preview {
                before: detail.main,
                after,
                token,
                life_id: s.birth().life_id,
                main_revision: s.revision,
                expires_at,
            };
            Ok((preview, false))
        })
    }

    pub fn apply_picture_repair(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        event: &str,
        token: &str,
        confirm_life: LifeId,
        clock: &impl Clock,
    ) -> Result<VisualItem> {
        self.change_in_room(clock, "picture_repair", scope, |tx, s, at| {
            let view = View::open(tx, s, who, scope, at)?;
            if s.birth().life_id != confirm_life {
                return Err(StoreError::Stale);
            }
            let (branch, spec) = view.experiment()?;
            let version = editor::repair_version(
                tx,
                s,
                branch,
                scope,
                &format!("picture:{event}"),
                token,
                at,
            )?;
            let detail = view.detail(tx, s, event)?;
            let after = detail.candidate(version)?;
            let draft = detail.edits.last().ok_or(StoreError::Stale)?;
            publish(
                tx,
                s,
                &view,
                &after,
                &spec.operator,
                draft.reason.as_deref().ok_or(StoreError::Format)?,
                at,
            )?;
            Ok((after, true))
        })
    }
}

/// Publish exactly one version and invalidate stale text indexes and dependent answers.
pub(super) fn publish(
    tx: &Transaction<'_>,
    s: &mut Snapshot,
    view: &View,
    after: &VisualItem,
    operator: &str,
    reason: &str,
    at: i64,
) -> Result<()> {
    let scope = &view.scope;
    let event = after.event.as_str();
    let previous = after.version.checked_sub(1).ok_or(StoreError::Format)?;
    let picture = serde_json::to_string(&after.picture)?;
    let next = i64::try_from(after.version).map_err(|_| StoreError::Format)?;
    if previous == 1 {
        tx.execute(
            "INSERT INTO visual_history(event,version,picture,at)
                     SELECT event,version,picture,at FROM visual_sources WHERE event=?1",
            [event],
        )?;
    }
    let updated = tx.execute(
        "UPDATE visual_sources SET picture=?1,version=?2,embedding=NULL
                 WHERE event=?3 AND revision=?4 AND version=?5 AND generation=?6",
        params![
            picture,
            next,
            event,
            after.source_revision,
            previous as i64,
            view.generation
        ],
    )?;
    if updated != 1 {
        return Err(StoreError::Stale);
    }
    tx.execute(
        "INSERT INTO visual_history VALUES(?1,?2,?3,?4,?5,?6)",
        params![event, next, picture, operator, reason, at],
    )?;
    // A late text embedding cannot complete against the new wording.
    // Independent image vectors still describe the unchanged original.
    tx.execute(
        "DELETE FROM visual_calls WHERE event=?1 AND kind='embed'",
        [event],
    )?;
    tx.execute(
        "DELETE FROM research_sessions WHERE id IN (
                    SELECT b.session FROM research_branches b JOIN visual_branch_sources f
                    ON f.branch=b.id WHERE f.event=?1)",
        [event],
    )?;
    invalidate_picture_outputs(tx, s, scope, event)?;
    Ok(())
}
