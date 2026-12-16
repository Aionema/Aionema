//! A cancelled draft may retain the existing review of its incoming message.
//! It must have an observed request, a prior live admission and one metered
//! cancellation. It can never also have a dispatch, receipt or active decision.
use super::*;

#[derive(Default)]
struct Admission {
    observed: bool,
    admitted: bool,
    cancelled: bool,
}

pub(super) fn verify(state: &Snapshot) -> Result<()> {
    let mut pending: BTreeMap<_, _> = state
        .trace()
        .iter()
        .filter(|row| row.cancelled_review.is_some())
        .map(|row| (row.event.as_str(), Admission::default()))
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    for row in state.trace() {
        let Some(proof) = pending.get_mut(row.event.as_str()) else {
            continue;
        };
        let own = row.evidence.first() == Some(&row.event);
        if let Some(call) = &row.cancelled_review {
            require(
                row.stage == Stage::Cancelled
                    && !proof.cancelled
                    && proof.admitted
                    && own
                    && !call.profile.trim().is_empty()
                    && !call.requested_model.trim().is_empty()
                    && !call.provider.trim().is_empty()
                    && !call.provider.trim().eq_ignore_ascii_case("local"),
            )?;
            proof.cancelled = true;
            continue;
        }
        match &row.stage {
            Stage::Observed => {
                let event = state.event(&row.event).ok_or(StoreError::Format)?;
                require(
                    !proof.observed
                        && own
                        && row.reviewed
                        && !row.receive_only
                        && personality::ordinary_message(event)
                        && matches!(event.kind,EventKind::Message{deadline,..} if row.at<deadline),
                )?;
                proof.observed = true;
            }
            Stage::ModelRequested => {
                require(proof.observed && !proof.cancelled && own)?;
                proof.admitted = true;
            }
            Stage::Topic {
                reason,
                ready_at,
                deadline,
                ..
            } if reason == "external_model" => {
                require(proof.observed && !proof.cancelled && own && ready_at < deadline)?;
                proof.admitted = true;
            }
            Stage::Decision { .. }
            | Stage::Dispatching
            | Stage::Receipt(_)
            | Stage::Cancelled
            | Stage::DecisionUnavailable
            | Stage::DiscardedModelCall(_)
            | Stage::SendDenied
            | Stage::EvidenceChanged
            | Stage::Expired => return Err(StoreError::Format),
            _ => {}
        }
    }
    require(pending.values().all(|proof| proof.cancelled))
}
