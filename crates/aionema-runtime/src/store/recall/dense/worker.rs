use super::*;
use uuid::Uuid;

pub enum Work<'a> {
    Question(&'a str),
    Recent,
    Manual(&'a str),
}

enum Target {
    Question(String),
    Document {
        rid: i64,
        key: String,
        digest: String,
        historical: bool,
    },
}

/// Opaque, single-use disclosure ticket. No Debug, Clone or serialization.
pub struct Call {
    grant: Grant,
    scope: Scope,
    ticket: String,
    text: String,
    target: Target,
}

impl Call {
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// A transient vector for one exact incoming question. It is never persisted.
#[derive(Clone)]
pub struct Query {
    pub(super) part: String,
    pub(super) generation: i64,
    pub(super) epoch: i64,
    pub(super) serial: String,
    pub(super) ticket: String,
    pub(super) event: String,
    pub(super) values: Vec<f32>,
}

impl Query {
    pub fn event(&self) -> &str {
        &self.event
    }
    pub fn generation(&self) -> i64 {
        self.generation
    }
}

fn question<'a>(
    db: &Connection,
    s: &'a Snapshot,
    g: &Grant,
    scope: &Scope,
    id: &str,
) -> Result<Option<&'a str>> {
    let Some(event) = s.event(id) else {
        return Ok(None);
    };
    if event.scope != *scope
        || !s.needs_plan(id)
        || !s.allows_chat_hooks(id)
        || !s.subject.retrieve_for(event)
        || !Sources::new(&s.subject).valid(event)
        || !matches!(event.kind, EventKind::Message { media: None, .. })
        || event.text.trim().is_empty()
        || event.text.len() > 8192
        || !recent_event(db, g, id)?
    {
        return Ok(None);
    }
    Ok(Some(&event.text))
}

fn charge(db: &Connection, g: &Grant, at: i64) -> Result<bool> {
    if db.execute("UPDATE life SET wall_floor=?1 WHERE wall_floor<=?1", [at])? != 1 {
        return Err(StoreError::Stale);
    }
    Ok(db.execute(
        "INSERT INTO lm_dense_meter VALUES(?1,?2,1)
        ON CONFLICT(source,day) DO UPDATE SET spent=spent+1 WHERE spent<?3",
        params![hash(&g.part), control::day(at), g.cap],
    )? == 1)
}

impl Ledger {
    pub fn claim_dense(
        &mut self,
        scope: &Scope,
        binding: &Binding,
        work: Work<'_>,
        clock: &impl Clock,
    ) -> Result<Option<Call>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        let part = partition(&state, scope);
        let Some(g) = Grant::read(&tx, &serde_json::to_string(&part)?)? else {
            return Ok(None);
        };
        g.check(&tx, &state, scope, binding, at)?;
        if let Work::Manual(token) = work {
            if control::status(&tx, &state, scope, Some(binding), at)?.token != token {
                return Err(StoreError::Stale);
            }
        }
        let docs = sources(&tx, &state, &part, &g, &eligible(&tx, &state, scope)?)?;
        refresh(&tx, &g, &docs)?;
        let ticket = Uuid::new_v4().to_string();
        let (target, text) = match work {
            Work::Question(id) => {
                let Some(text) = question(&tx, &state, &g, scope, id)? else {
                    return Ok(None);
                };
                let claimed = tx.execute(
                    "INSERT OR IGNORE INTO lm_dense_questions(generation,event,ticket)
                        SELECT ?1,?2,?3 WHERE EXISTS(SELECT 1 FROM lm_dense_rows
                            WHERE generation=?1 AND phase='live')",
                    params![g.id, id, ticket],
                )?;
                if claimed == 0 {
                    return Ok(None);
                }
                (Target::Question(id.to_string()), text.to_string())
            }
            Work::Recent | Work::Manual(_) => {
                let manual = matches!(work, Work::Manual(_));
                let next = tx.query_row(
                    "SELECT rid,source,historical FROM lm_dense_rows WHERE generation=?1
                    AND phase='ready' AND (?2 OR historical=0)
                    AND NOT EXISTS(SELECT 1 FROM lm_dense_rows WHERE generation=?1 AND phase='sending')
                    ORDER BY historical DESC,rid LIMIT 1",
                    params![g.id, manual],
                    |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?)),
                ).optional()?;
                let Some((rid, key, historical)) = next else {
                    index::publish(&tx, &g, at)?;
                    tx.commit()?;
                    return Ok(None);
                };
                let doc = docs.get(&key).ok_or(StoreError::Stale)?;
                tx.execute(
                    "UPDATE lm_dense_rows SET phase='sending',ticket=?1 WHERE rid=?2",
                    params![ticket, rid],
                )?;
                (
                    Target::Document {
                        rid,
                        key,
                        digest: doc.digest.clone(),
                        historical,
                    },
                    doc.text.clone(),
                )
            }
        };
        if !charge(&tx, &g, at)? {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(Call {
            grant: g,
            scope: scope.clone(),
            ticket,
            text,
            target,
        }))
    }

    /// The caller resolves the recipient again after the external operation.
    /// A failed provider response consumes its reservation and suspends the
    /// queue. Neither a crash nor a timeout causes a silent network retry.
    pub fn finish_dense(
        &mut self,
        call: Call,
        binding: &Binding,
        result: Option<Vec<f32>>,
        clock: &impl Clock,
    ) -> Result<Option<Query>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        let part = partition(&state, &call.scope);
        let g = Grant::read(&tx, &serde_json::to_string(&part)?)?.ok_or(StoreError::Stale)?;
        if g.id != call.grant.id || g.serial != call.grant.serial {
            return Err(StoreError::Stale);
        }
        g.check(&tx, &state, &call.scope, binding, at)?;
        let values = result.filter(|v| {
            v.len() == binding.dimensions
                && v.iter().all(|x| x.is_finite())
                && v.iter().any(|&x| x != 0.)
        });
        let failed = values.is_none();
        let mut query = None;
        match call.target {
            Target::Question(id) => {
                if question(&tx, &state, &g, &call.scope, &id)? != Some(&call.text)
                    || !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM lm_dense_questions WHERE generation=?1
                        AND event=?2 AND ticket=?3)",
                        params![g.id, id, call.ticket],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Err(StoreError::Stale);
                }
                if let Some(values) = values.filter(|_| g.epoch == call.grant.epoch) {
                    query = Some(Query {
                        part: g.part.clone(),
                        generation: g.id,
                        epoch: g.epoch,
                        serial: g.serial.clone(),
                        ticket: call.ticket,
                        event: id,
                        values,
                    });
                }
            }
            Target::Document {
                rid,
                key,
                digest,
                historical,
            } => {
                let docs = sources(&tx, &state, &part, &g, &eligible(&tx, &state, &call.scope)?)?;
                if !docs.get(&key).is_some_and(|doc| {
                    doc.digest == digest && doc.text == call.text && (historical || doc.recent)
                }) {
                    return Err(StoreError::Stale);
                }
                let bytes: Option<Vec<u8>> =
                    values.map(|v| v.into_iter().flat_map(f32::to_le_bytes).collect());
                let phase = if failed {
                    "failed"
                } else if historical {
                    "staged"
                } else {
                    "live"
                };
                if tx.execute(
                    "UPDATE lm_dense_rows SET vector=?1,checksum=?2,phase=?3,ticket=NULL
                     WHERE rid=?4 AND generation=?5 AND ticket=?6 AND phase='sending' AND digest=?7",
                    params![bytes, bytes.as_ref().map(hash), phase, rid, g.id, call.ticket, digest],
                )? != 1 {
                    return Err(StoreError::Stale);
                }
                if !failed {
                    if historical {
                        index::publish(&tx, &g, at)?
                    } else {
                        index::update(&tx, &g, rid, at)?
                    }
                }
            }
        }
        if failed {
            hold(&tx, g.id)?;
            tx.execute(
                "UPDATE lm_dense_grants SET failed=1 WHERE generation=?1",
                [g.id],
            )?;
        }
        tx.commit()?;
        Ok(query)
    }
}
