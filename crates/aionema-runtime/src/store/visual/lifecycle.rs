//! An ordinary planner may inspect its own authorized attachment before
//! deciding. Only an accepted decision turns a picture into history.
use super::*;

impl<'a> Sources<'a> {
    pub(super) fn for_turn(state: &'a Snapshot, id: &str, at: i64) -> Self {
        let mut sources = Self::new(&state.subject);
        if let Some(e) = state.event(id).filter(|e| preparing(state, e, at)) {
            sources.current = Some(&e.id);
        }
        sources
    }

    pub(super) fn accepted(&self, id: &str) -> bool {
        self.accepted
            .get_or_init(|| {
                let mut candidates = BTreeSet::new();
                let mut accepted = BTreeSet::new();
                for row in self.subject.trace() {
                    let key = row.event.as_str();
                    match &row.stage {
                        Stage::Observed
                            if !row.receive_only
                                && (row.reviewed || row.observation_offset_minutes.is_none()) =>
                        {
                            // Older native observations predate the review bit.
                            candidates.insert(key);
                        }
                        Stage::Decision {
                            model_call: Some(call),
                            ..
                        } if call.provider != "local" && candidates.remove(key) => {
                            accepted.insert(key);
                        }
                        _ => {}
                    }
                }
                accepted
            })
            .contains(id)
    }
}

pub(super) fn preparing(state: &Snapshot, event: &Event, at: i64) -> bool {
    if state.lifecycle != Lifecycle::Active
        || state.is_shadow()
        || !matches!(event.kind,EventKind::Message{deadline,..} if at.max(state.committed_at)<deadline)
        || state.subject.external_profile(&event.scope).is_none()
    {
        return false;
    }
    // A generation reservation consumes the public pending flag before
    // calling the model. A tool or Replyer can still use this same turn.
    state.needs_plan(&event.id)
        || state
            .attention
            .as_ref()
            .is_some_and(|a| a.has_planning_claim(&event.id))
        || state
            .trace()
            .iter()
            .rev()
            .find(|row| row.event == event.id)
            .is_some_and(|row| {
                matches!(
                    row.stage,
                    Stage::ModelRequested
                        | Stage::PlannerCall(_)
                        | Stage::ToolCall {
                            status: crate::ToolStatus::Requested | crate::ToolStatus::Completed,
                            ..
                        }
                )
            })
}

fn discard(tx: &Transaction<'_>, id: &str) -> Result<()> {
    // Cascades clear call state, image embeddings, drafts and queue
    // entries. The original observation, media and daily meter survive.
    tx.execute("DELETE FROM visual_sources WHERE event=?1", [id])?;
    tx.execute("DELETE FROM visual_origins WHERE event=?1", [id])?;
    Ok(())
}

/// Only examine terminal stages appended by this transaction. A later
/// blocked delivery cannot undo an earlier accepted planner decision.
pub(in crate::store) fn finish_turns(
    tx: &Transaction<'_>,
    state: &Snapshot,
    start: usize,
) -> Result<()> {
    let mut sources = None;
    for row in state.trace().get(start..).unwrap_or_default() {
        let terminal = match &row.stage {
            Stage::ToolCall { status, .. } => !matches!(
                status,
                crate::ToolStatus::Requested | crate::ToolStatus::Completed
            ),
            Stage::GroupReview(r) => r.result != crate::store::group_planning::Outcome::Focus,
            Stage::Budget(_)
            | Stage::Gated
            | Stage::Cancelled
            | Stage::DecisionUnavailable
            | Stage::ReplyStopped(_)
            | Stage::ToolStopped(_)
            | Stage::Expired
            | Stage::Answered
            | Stage::EvidenceChanged
            | Stage::SendDenied
            | Stage::DiscardedModelCall(_)
            | Stage::Decision {
                model_call: None, ..
            } => true,
            _ => false,
        };
        if terminal
            && state
                .event(&row.event)
                .is_some_and(personality::ordinary_message)
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM visual_sources WHERE event=?1)
                          OR EXISTS(SELECT 1 FROM visual_origins WHERE event=?1)",
                [&row.event],
                |r| r.get::<_, bool>(0),
            )?
            && !sources
                .get_or_insert_with(|| Sources::new(&state.subject))
                .accepted(&row.event)
        {
            discard(tx, &row.event)?;
        }
    }
    Ok(())
}

impl Ledger {
    /// Sweep abandoned preparations once when the local host starts.
    /// A concurrently running host may still own an unexpired claim.
    pub fn retire_expired_visual(&mut self, clock: &impl Clock) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        if state.is_shadow() {
            return Ok(());
        }
        let at = clock.now().max(state.committed_at);
        let sources = Sources::new(&state.subject);
        let mut statement =
            tx.prepare("SELECT event FROM visual_origins UNION SELECT event FROM visual_sources")?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(statement);
        let mut changed = false;
        for id in ids {
            if !sources.accepted(&id)
                && !state
                    .event(&id)
                    .is_some_and(|event| preparing(&state, event, at))
            {
                discard(&tx, &id)?;
                changed = true;
            }
        }
        if changed {
            rebuild::retire(&tx, &state)?;
        }
        tx.commit()?;
        Ok(())
    }
}

impl Snapshot {
    pub(in crate::store) fn turn_visual_current(
        &self,
        db: &Connection,
        scope: &Scope,
        id: &str,
        basis: Option<&crate::VisualBasis>,
    ) -> Result<bool> {
        let Some(basis) = basis else { return Ok(true) };
        turn_basis_valid(db, self, scope, basis, id)
    }
}
