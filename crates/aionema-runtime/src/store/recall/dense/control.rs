use super::*;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Enable { daily_limit: u32 },
    Revoke,
    Pause,
    Resume,
    Preview { limit: usize },
    Start { limit: usize, receipt: String },
    Cancel,
    Repair,
}

#[derive(Serialize)]
pub struct Preview {
    pub count: usize,
    pub bytes: usize,
    pub receipt: String,
}

#[derive(Serialize)]
pub struct Status {
    pub token: String,
    pub enabled: bool,
    pub paused: bool,
    pub failed: bool,
    pub daily_limit: u32,
    pub used: u32,
    pub ready: i64,
    pub sending: i64,
    pub indexed: i64,
    pub staged: i64,
    pub historical: i64,
    pub epoch: i64,
    pub preview: Option<Preview>,
}

pub(super) fn day(at: i64) -> i64 {
    at.div_euclid(86_400_000)
}

pub(super) fn status(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    binding: Option<&Binding>,
    at: i64,
) -> Result<Status> {
    let part = serde_json::to_string(&partition(s, scope))?;
    // Retain the owner's revoke path if any numeric field is unreadable.
    let (grant, invalid) = match Grant::read(db, &part) {
        Ok(g) => (g, false),
        Err(e) if super::super::capacity::cause(&e).is_some() => (None, true),
        Err(e) => return Err(e),
    };
    let used = db.query_row(
        "SELECT COALESCE((SELECT spent FROM lm_dense_meter WHERE source=?1 AND day=?2),0)",
        params![hash(&part), day(at)],
        |r| r.get(0),
    )?;
    // Even an enable request observed before a revoke must not be replayable.
    let serial = match &grant {
        Some(g) => g.serial.clone(),
        None if invalid => db.query_row(
            "SELECT CAST(generation AS TEXT)||':'||hex(serial) FROM lm_dense_grants WHERE part=?1",
            [&part],
            |r| r.get(0),
        )?,
        None => db
            .query_row(
                "SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name='lm_dense_grants'),0)",
                [],
                |r| r.get::<_, i64>(0),
            )?
            .to_string(),
    };
    let token = hash(serde_json::to_vec(&(
        &part,
        serial,
        binding,
        s.source_access(scope)?,
    ))?);
    let mut view = Status {
        token,
        enabled: grant.is_some() || invalid,
        paused: invalid,
        failed: invalid,
        daily_limit: if invalid { 0 } else { 100 },
        used,
        ready: 0,
        sending: 0,
        indexed: 0,
        staged: 0,
        historical: 0,
        epoch: 0,
        preview: None,
    };
    if let Some(g) = grant {
        view.paused = g.paused;
        view.failed = g.failed;
        view.daily_limit = g.cap;
        view.epoch = g.epoch;
        if !super::super::capacity::exists(db, "lm_dense_rows")? {
            view.paused = true;
            view.failed = true;
            return Ok(view);
        }
        (
            view.ready,
            view.sending,
            view.indexed,
            view.staged,
            view.historical,
        ) = db.query_row(
            "SELECT count(*) FILTER(WHERE phase='ready'),count(*) FILTER(WHERE phase='sending'),
                    count(*) FILTER(WHERE phase='live'),count(*) FILTER(WHERE phase='staged'),
                    count(*) FILTER(WHERE phase<>'live' AND historical=1)
             FROM lm_dense_rows WHERE generation=?1",
            [g.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
    }
    Ok(view)
}

fn history(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    g: &Grant,
    limit: usize,
    receipt: Option<&str>,
) -> Result<Preview> {
    if !(1..=1000).contains(&limit) {
        return Err(StoreError::Format);
    }
    let part = partition(s, scope);
    let docs = sources(db, s, &part, g, &eligible(db, s, scope)?)?;
    let old = queued(db, g)?;
    let mut batch: Vec<_> = docs
        .iter()
        .filter(|(k, doc)| !doc.recent && !old.contains_key(*k))
        .collect();
    batch.sort_by_key(|(_, doc)| std::cmp::Reverse(doc.sequence));
    batch.truncate(limit);
    let list: Vec<_> = batch.iter().map(|(key, doc)| (*key, &doc.digest)).collect();
    let preview = Preview {
        count: batch.len(),
        bytes: batch.iter().map(|(_, doc)| doc.text.len()).sum(),
        receipt: hash(serde_json::to_vec(&(
            &g.part, g.id, &g.serial, &g.binding, g.cap, limit, list,
        ))?),
    };
    if let Some(expected) = receipt {
        if expected != preview.receipt || batch.is_empty() {
            return Err(StoreError::Stale);
        }
        for (key, doc) in batch {
            db.execute(
                "INSERT INTO lm_dense_rows(generation,source,digest,historical,phase)
                        VALUES(?1,?2,?3,1,'ready')",
                params![g.id, key, doc.digest],
            )?;
        }
    }
    Ok(preview)
}

impl Ledger {
    pub fn dense_status(
        &self,
        scope: &Scope,
        binding: Option<&Binding>,
        clock: &impl Clock,
    ) -> Result<Status> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        status(&tx, &state, scope, binding, clock.now())
    }

    /// The caller checks the deployment owner and the explicit confirmation.
    pub fn dense_control(
        &mut self,
        scope: &Scope,
        binding: Option<&Binding>,
        token: &str,
        action: Action,
        clock: &impl Clock,
    ) -> Result<Status> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        let before = status(&tx, &state, scope, binding, at)?;
        if before.token != token {
            return Err(StoreError::Stale);
        }
        let part = serde_json::to_string(&partition(&state, scope))?;
        let serial = Uuid::new_v4().to_string();
        let mut preview = None;
        match action {
            Action::Revoke => {
                tx.execute("DELETE FROM lm_dense_grants WHERE part=?1", [&part])?;
                if super::super::capacity::exists(&tx, "lm_index_faults")? {
                    tx.execute(
                        "DELETE FROM lm_index_faults WHERE partition=?1 AND component='dense'",
                        [&part],
                    )?;
                }
            }
            Action::Enable { daily_limit } => {
                let b = binding.ok_or(StoreError::Stale)?;
                let access = allowed(&tx, &state, scope, at)?;
                if before.enabled
                    || !(1..=10000).contains(&daily_limit)
                    || !(1..=16384).contains(&b.dimensions)
                    || b.service.is_empty()
                    || b.model.trim().is_empty()
                {
                    return Err(StoreError::Stale);
                }
                tx.execute("INSERT INTO lm_dense_grants(part,service,model,dimensions,source_version,boundary,cap,serial)
                    VALUES(?1,?2,?3,?4,?5,(SELECT watermark FROM ledger_head WHERE singleton=1),?6,?7)",
                    params![part,b.service,b.model,b.dimensions as i64,access,daily_limit,serial])?;
            }
            other => {
                let g = Grant::read(&tx, &part)?.ok_or(StoreError::Stale)?;
                let b = binding.ok_or(StoreError::Stale)?;
                if g.binding != *b || g.access != allowed(&tx, &state, scope, at)? {
                    return Err(StoreError::Stale);
                }
                if before.sending > 0
                    && !matches!(
                        other,
                        Action::Pause | Action::Resume | Action::Preview { .. }
                    )
                {
                    return Err(StoreError::Stale);
                }
                match other {
                    Action::Pause | Action::Resume => {
                        let pause = matches!(other, Action::Pause);
                        if pause == (g.paused || g.failed) {
                            return Err(StoreError::Stale);
                        }
                        if pause {
                            hold(&tx, g.id)?;
                        } else {
                            tx.execute(
                                "UPDATE lm_dense_holds SET stop=(SELECT watermark FROM ledger_head WHERE singleton=1)
                                 WHERE generation=?1 AND stop IS NULL", [g.id])?;
                        }
                        tx.execute(
                            "UPDATE lm_dense_grants SET paused=?1,failed=0 WHERE generation=?2",
                            params![pause, g.id],
                        )?;
                        tx.execute(
                            "UPDATE lm_dense_rows SET phase='ready',ticket=NULL WHERE generation=?1
                            AND phase IN ('failed','sending')",
                            [g.id],
                        )?;
                    }
                    Action::Preview { limit } | Action::Start { limit, .. } => {
                        if before.historical > 0 || g.paused || g.failed {
                            return Err(StoreError::Stale);
                        }
                        if let Action::Start { receipt, .. } = other {
                            history(&tx, &state, scope, &g, limit, Some(&receipt))?;
                        } else {
                            preview = Some(history(&tx, &state, scope, &g, limit, None)?);
                        }
                    }
                    Action::Cancel => {
                        tx.execute("DELETE FROM lm_dense_rows WHERE generation=?1 AND historical=1 AND phase<>'live'",[g.id])?;
                    }
                    Action::Repair => index::repair(&tx, &g, at)?,
                    _ => unreachable!(),
                }
                if preview.is_none() {
                    tx.execute(
                        "UPDATE lm_dense_grants SET serial=?2 WHERE generation=?1",
                        params![g.id, serial],
                    )?;
                }
            }
        }
        let mut view = status(&tx, &state, scope, binding, at)?;
        view.preview = preview;
        tx.commit()?;
        Ok(view)
    }
}
