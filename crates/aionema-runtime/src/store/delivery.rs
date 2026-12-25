use super::*;
use crate::{Receipt, Sender, Stage};

/// Opaque capability for this process and generation of the life actor.
#[derive(Debug)]
pub struct Lease {
    life: LifeId,
    instance: Uuid,
    generation: i64,
    pub(super) started_monotonic: u64,
}

impl Lease {
    pub fn instance(&self) -> Uuid {
        self.instance
    }
    pub fn generation(&self) -> i64 {
        self.generation
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Rejected(String),
    Uncertain,
    Delivered(String),
    Suppressed,
}

/// A trusted adapter can recover an existing receipt by its original action key.
pub trait ReceiptLookup {
    fn lookup(&mut self, idempotency_key: &str) -> Receipt;
}

impl Ledger {
    pub fn acquire(&mut self, until: i64, clock: &impl Clock) -> Result<Lease> {
        self.change(clock, "lease", |tx, state, at| {
            state.active()?;
            if until <= at {
                return Err(StoreError::Lease);
            }
            let instance = Uuid::new_v4();
            let generation: Option<i64> = tx
                .query_row(
                    "UPDATE life SET holder=?1, expires=?2, generation=generation+1
                 WHERE holder IS NULL OR expires<=?3 RETURNING generation",
                    params![instance.to_string(), until, at],
                    |r| r.get(0),
                )
                .optional()?;
            state.activity.lease_elapsed_ms = 0;
            Ok((
                Lease {
                    life: state.birth().life_id,
                    instance,
                    generation: generation.ok_or(StoreError::Lease)?,
                    started_monotonic: clock.monotonic_ms(),
                },
                true,
            ))
        })
    }

    pub fn release(&mut self, lease: &Lease, clock: &impl Clock) -> Result<()> {
        self.change(clock, "release", |tx, state, at| {
            Self::permit(tx, state, lease, at)?;
            tx.execute("UPDATE life SET holder=NULL,expires=NULL", [])?;
            Ok(((), true))
        })
    }

    pub(super) fn permit(
        tx: &Transaction<'_>,
        state: &Snapshot,
        lease: &Lease,
        at: i64,
    ) -> Result<()> {
        state.active()?;
        let valid: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM life WHERE holder=?1 AND generation=?2 AND expires>?3)",
            params![lease.instance.to_string(), lease.generation, at],
            |r| r.get(0),
        )?;
        if lease.life != state.birth().life_id || !valid {
            return Err(StoreError::Lease);
        }
        Ok(())
    }

    fn delivery(connection: &Connection, id: &str) -> Result<Option<DeliveryStatus>> {
        let json: Option<String> = connection
            .query_row(
                "SELECT status FROM deliveries WHERE question=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(json.as_deref().map(serde_json::from_str).transpose()?)
    }

    pub fn delivery_status(&self, id: &str) -> Result<Option<DeliveryStatus>> {
        Self::delivery(&self.connection, id)
    }

    pub fn uncertain_deliveries(&self) -> Result<Vec<String>> {
        let mut query = self
            .connection
            .prepare("SELECT question FROM deliveries WHERE status=?1 ORDER BY question")?;
        let rows = query.query_map(
            [serde_json::to_string(&DeliveryStatus::Uncertain)?],
            |row| row.get(0),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn record_delivery(
        tx: &Transaction<'_>,
        id: &str,
        status: &DeliveryStatus,
    ) -> Result<()> {
        tx.execute(
            "INSERT INTO deliveries VALUES (?1,?2)
            ON CONFLICT(question) DO UPDATE SET status=excluded.status",
            params![id, serde_json::to_string(status)?],
        )?;
        Ok(())
    }

    /// Commit the claim before handoff. A crash at any later instruction leaves an
    /// inspectable attempt that requires reconciliation. The synchronous sender
    /// must return after a bounded handoff and honor the action's idempotency key.
    pub fn dispatch(
        &mut self,
        id: &str,
        lease: &Lease,
        clock: &impl Clock,
        sender: &mut impl Sender,
    ) -> Result<Option<DeliveryStatus>> {
        let queued = self.change(clock, "claim", |tx, state, at| {
            Self::permit(tx, state, lease, at)?;
            // A retry must not consume the draft or reserve a delivery slot
            // before its fixed deadline. The caller can wait outside SQLite.
            if state.reply_wait_ms(id, at) != 0 {
                return Ok((None, false));
            }
            let Some(queued) = state.subject.outbox.remove(id) else {
                return Ok((None, false));
            };
            super::editor::writable(tx, &queued.action.scope, at)?;
            if let Some(a) = &mut state.attention {
                a.claimed_for_delivery(id);
            }
            if !state.initiative_valid(id, at)
                || !recall::delivery_current(tx, state, &queued, at).unwrap_or(false)
                || !state.visual_current(tx, &queued.action.scope, queued.visual_basis.as_ref())?
            {
                state
                    .subject
                    .log(at, id, Stage::EvidenceChanged, queued.evidence);
                Self::record_delivery(tx, id, &DeliveryStatus::Suppressed)?;
                return Ok((None, true));
            }
            if let Some((stage, evidence)) = state.subject.block_delivery(&queued, at) {
                state.subject.log(at, id, stage, evidence);
                Self::record_delivery(tx, id, &DeliveryStatus::Suppressed)?;
                return Ok((None, true));
            }
            if let Some(reason) = state.participation_hold(&queued, at) {
                state
                    .subject
                    .log(at, id, Stage::ParticipationHeld(reason), queued.evidence);
                Self::record_delivery(tx, id, &DeliveryStatus::Suppressed)?;
                return Ok((None, true));
            }
            let sources = state.outbound(&queued.action.scope, queued.knowledge.iter())?;
            Self::record_delivery(tx, id, &DeliveryStatus::Uncertain)?;
            state
                .subject
                .log(at, id, Stage::Dispatching, queued.evidence.clone());
            Ok((Some((queued, sources)), true))
        })?;
        let Some((queued, sources)) = queued else {
            return self.delivery_status(id);
        };

        // Serialize the final permission check and adapter invocation with stop,
        // corrections and lease replacement on every connection to this database.
        self.change(clock, "handoff", |tx, state, at| {
            if Self::delivery(tx, id)? != Some(DeliveryStatus::Uncertain) {
                return Ok((Self::delivery(tx, id)?, false));
            }
            match Self::permit(tx, state, lease, at) {
                Ok(()) => {}
                Err(StoreError::Inactive | StoreError::Lease) => {
                    state
                        .subject
                        .log(at, id, Stage::SendDenied, queued.evidence);
                    Self::record_delivery(tx, id, &DeliveryStatus::Suppressed)?;
                    return Ok((Some(DeliveryStatus::Suppressed), true));
                }
                Err(error) => return Err(error),
            }
            if !sources.current(state)
                || !recall::delivery_current(tx, state, &queued, at).unwrap_or(false)
                || super::editor::locked(tx, &queued.action.scope, at)?
                || !state.initiative_valid(id, at)
                || !state.visual_current(tx, &queued.action.scope, queued.visual_basis.as_ref())?
            {
                state
                    .subject
                    .log(at, id, Stage::SendDenied, queued.evidence);
                Self::record_delivery(tx, id, &DeliveryStatus::Suppressed)?;
                return Ok((Some(DeliveryStatus::Suppressed), true));
            }
            let status = if let Some((stage, evidence)) = state.subject.block_delivery(&queued, at)
            {
                state.subject.log(at, id, stage, evidence);
                DeliveryStatus::Suppressed
            } else if let Some(reason) = state.participation_hold(&queued, at) {
                state
                    .subject
                    .log(at, id, Stage::ParticipationHeld(reason), queued.evidence);
                DeliveryStatus::Suppressed
            } else {
                let receipt = sender.send(&queued.action);
                if matches!(receipt, Receipt::Delivered(_)) {
                    state
                        .subject
                        .commit_delivered_language(id, queued.pending_language, at);
                }
                state
                    .subject
                    .log(at, id, Stage::Receipt(receipt.clone()), queued.evidence);
                match receipt {
                    Receipt::Delivered(reference) => DeliveryStatus::Delivered(reference),
                    Receipt::Rejected(reason) => DeliveryStatus::Rejected(reason),
                    Receipt::Unknown => DeliveryStatus::Uncertain,
                }
            };
            Self::record_delivery(tx, id, &status)?;
            Ok((Some(status), true))
        })
    }

    /// Reconcile without invoking the send operation, including after a restart.
    pub fn reconcile(
        &mut self,
        id: &str,
        clock: &impl Clock,
        adapter: &mut impl ReceiptLookup,
    ) -> Result<Option<DeliveryStatus>> {
        self.change(clock, "reconcile", |tx, state, at| {
            let status = Self::delivery(tx, id)?;
            if status != Some(DeliveryStatus::Uncertain) {
                return Ok((status, false));
            }
            let key = format!("{}/{}", state.birth().life_id, id);
            let Receipt::Delivered(reference) = adapter.lookup(&key) else {
                return Ok((status, false));
            };
            let evidence = state
                .trace()
                .iter()
                .rev()
                .find(|t| t.event == id && t.stage == Stage::Dispatching)
                .map(|t| t.evidence.clone())
                .unwrap_or_default();
            state.subject.log(
                at,
                id,
                Stage::Receipt(Receipt::Delivered(reference.clone())),
                evidence,
            );
            state.subject.trace.last_mut().unwrap().reconciled = true;
            let status = DeliveryStatus::Delivered(reference);
            Self::record_delivery(tx, id, &status)?;
            Ok((Some(status), true))
        })
    }
}
