use super::*;
use aionema_memory::vector::{Index, Row, Space, Stamp};

pub(super) const SIZE: i64 = 128;

#[derive(Clone, Debug)]
pub struct Hit {
    pub key: RecordRef,
    pub score: f64,
}

fn space(g: &Grant, segment: i64) -> Space {
    Space {
        partition: format!("{}:{segment}", g.part),
        model: g.binding.model.clone(),
        model_generation: g.binding.service.clone(),
        authorization_generation: g.id as u64,
        dimensions: g.binding.dimensions,
        preprocessing: "aionema-memory-title-body-utf8-8192-v1".into(),
    }
}

fn original(db: &Connection, g: &Grant, id: &str) -> Result<Vec<f32>> {
    let (bytes, checksum): (Vec<u8>, String) = db.query_row(
        "SELECT vector,checksum FROM lm_dense_rows
         WHERE generation=?1 AND source=?2 AND phase='live' AND length(vector)=?3 AND length(checksum)=64",
        params![g.id, id,(g.binding.dimensions*4) as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if bytes.len() != g.binding.dimensions * 4 || hash(&bytes) != checksum {
        return Err(StoreError::Format);
    }
    let values: Vec<_> = bytes
        .chunks_exact(4)
        .map(|p| f32::from_le_bytes(p.try_into().expect("four-byte chunk")))
        .collect();
    if values.iter().any(|x| !x.is_finite()) || values.iter().all(|&x| x == 0.) {
        return Err(StoreError::Format);
    }
    Ok(values)
}

fn members(db: &Connection, g: &Grant, segment: i64) -> Result<Vec<String>> {
    let mut stmt = db.prepare(
        "SELECT source FROM lm_dense_rows WHERE generation=?1 AND phase='live'
                             AND rid>=?2 AND rid<?3 ORDER BY rid",
    )?;
    Ok(stmt
        .query_map(params![g.id, segment * SIZE, (segment + 1) * SIZE], |r| {
            r.get(0)
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn row(db: &Connection, g: &Grant, id: String) -> Result<Row> {
    let key: RecordRef = serde_json::from_str(&id)?;
    Ok(Row {
        values: original(db, g, &id)?,
        id,
        version: key.version,
    })
}

fn build(db: &Connection, g: &Grant, segment: i64, at: i64) -> Result<()> {
    let ids = members(db, g, segment)?;
    let rows = ids
        .into_iter()
        .map(|id| row(db, g, id))
        .collect::<Result<Vec<_>>>()?;
    let watermark: i64 = db.query_row(
        "SELECT watermark FROM ledger_head WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let stamp = Stamp {
        generation: g.epoch as u64,
        watermark: watermark as u64,
        generated_at: at,
    };
    let mut index =
        Index::rebuild(space(g, segment), stamp, rows, true).map_err(|_| StoreError::Format)?;
    // Navigation uses i8 codes. Exact source vectors are separately checksummed.
    drop(index.take_cold_rows());
    let bytes = index.encode().map_err(|_| StoreError::Format)?;
    db.execute(
        "INSERT OR REPLACE INTO lm_dense_chunks VALUES(?1,?2,?3,?4)",
        params![g.id, segment, serde_json::to_string(&stamp)?, bytes],
    )?;
    Ok(())
}

// Even a full 128-row, 16,384-dimensional i8 navigation segment fits
// comfortably within this envelope. Read the size before allocating.
const MAX_CHUNK: i64 = 8 * 1024 * 1024;

fn load(db: &Connection, g: &Grant, segment: i64) -> Result<Option<Index>> {
    let cached: Option<(String, Vec<u8>)> = db
        .query_row(
            "SELECT stamp,data FROM lm_dense_chunks WHERE generation=?1 AND segment=?2
             AND length(data)<=?3 AND length(stamp)<=512",
            params![g.id, segment, MAX_CHUNK],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(cached.and_then(|(stamp, data)| {
        let stamp: Stamp = serde_json::from_str(&stamp).ok()?;
        if stamp.generation == 0 || stamp.generation > g.epoch as u64 {
            return None;
        }
        Index::decode(&space(g, segment), stamp, &data).ok()
    }))
}

pub(super) fn inspect(db: &Connection, g: &Grant) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT rid/?2,count(*) FROM lm_dense_rows
        WHERE generation=?1 AND phase='live' GROUP BY rid/?2",
    )?;
    let mut segments = stmt.query(params![g.id, SIZE])?;
    while let Some(row) = segments.next()? {
        let segment: i64 = row.get(0)?;
        if !(0..(i64::MAX / SIZE)).contains(&segment) {
            return Err(StoreError::Format);
        }
        let index = load(db, g, segment)?.ok_or(StoreError::Format)?;
        if index.len() as i64 != row.get::<_, i64>(1)? {
            return Err(StoreError::Format);
        }
        for id in members(db, g, segment)? {
            let _: RecordRef = serde_json::from_str(&id)?;
            original(db, g, &id)?;
        }
    }
    Ok(())
}

pub(super) fn repair(db: &Connection, g: &Grant, at: i64) -> Result<()> {
    db.execute("DELETE FROM lm_dense_chunks WHERE generation=?1", [g.id])?;
    let mut stmt = db.prepare(
        "SELECT DISTINCT rid/?2 FROM lm_dense_rows WHERE generation=?1 AND phase='live'",
    )?;
    let segments = stmt
        .query_map(params![g.id, SIZE], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for segment in segments {
        if !(0..(i64::MAX / SIZE)).contains(&segment) {
            return Err(StoreError::Format);
        }
        for id in members(db, g, segment)? {
            match row(db, g, id.clone()) {
                Ok(_) => {}
                Err(
                    StoreError::Format
                    | StoreError::Json(_)
                    | StoreError::Sql(rusqlite::Error::QueryReturnedNoRows),
                ) => {
                    // A corrupted original is not reconstructible locally.
                    // Keep the source marker, prevent automatic retransmission.
                    db.execute(
                        "UPDATE lm_dense_rows SET phase='failed',historical=1,
                        vector=NULL,checksum=NULL,ticket=NULL WHERE generation=?1 AND source=?2",
                        params![g.id, id],
                    )?;
                }
                Err(error) => return Err(error),
            }
        }
        if !members(db, g, segment)?.is_empty() {
            build(db, g, segment, at)?
        }
    }
    Ok(())
}

/// Publish a staged historical batch as one SQLite commit. Live incremental
/// segments remain searchable throughout the externally executed calls.
pub(super) fn publish(db: &Connection, g: &Grant, at: i64) -> Result<()> {
    let pending: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM lm_dense_rows
        WHERE generation=?1 AND historical=1 AND phase NOT IN ('live','staged'))",
        [g.id],
        |r| r.get(0),
    )?;
    if pending {
        return Ok(());
    }
    let mut stmt = db.prepare(
        "UPDATE lm_dense_rows SET phase='live'
         WHERE generation=?1 AND phase='staged' RETURNING rid",
    )?;
    let segments = stmt
        .query_map([g.id], |r| Ok(r.get::<_, i64>(0)? / SIZE))?
        .collect::<rusqlite::Result<BTreeSet<i64>>>()?;
    if !segments.is_empty() {
        db.execute(
            "UPDATE lm_dense_grants SET epoch=epoch+1 WHERE generation=?1",
            [g.id],
        )?;
        let next = Grant::read(db, &g.part)?.ok_or(StoreError::Stale)?;
        for segment in segments {
            build(db, &next, segment, at)?
        }
    }
    Ok(())
}

pub(super) fn update(db: &Connection, g: &Grant, rid: i64, at: i64) -> Result<()> {
    build(db, g, rid / SIZE, at)
}

/// No text or embedding is carried by this authorization check.
pub fn current(db: &Connection, part: &Partition, query: &Query) -> Result<bool> {
    let key = serde_json::to_string(part)?;
    if query.part != key {
        return Ok(false);
    }
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM lm_dense_grants g JOIN lm_dense_questions q USING(generation)
        WHERE g.part=?1 AND generation=?2 AND g.serial=?3 AND g.epoch=?4 AND g.paused=0 AND g.failed=0
        AND q.event=?5 AND q.ticket=?6)",
        params![key,query.generation,query.serial,query.epoch,query.event,query.ticket],|r|r.get(0))?)
}

fn score_segment(
    db: &Connection,
    g: &Grant,
    segment: i64,
    query: &Query,
    visible: &BTreeSet<RecordRef>,
    limit: usize,
) -> Result<Vec<Hit>> {
    if !(0..(i64::MAX / SIZE)).contains(&segment) {
        return Err(StoreError::Format);
    }
    let space = space(g, segment);
    let valid = |id: &str, version: u64| {
        serde_json::from_str::<RecordRef>(id)
            .is_ok_and(|key| key.version == version && visible.contains(&key))
    };
    let index = load(db, g, segment).ok().flatten();
    let matches = if let Some(index) = index {
        index
            .search_with(&space, &query.values, limit, valid, |id, _| {
                original(db, g, id).ok()
            })
            .map_err(|_| StoreError::Format)?
    } else {
        // A withdrawal invalidates all links in its segment immediately. A
        // missing or damaged graph falls back to the remaining visible rows.
        let mut rows = Vec::new();
        for id in members(db, g, segment)? {
            if visible.contains(&serde_json::from_str::<RecordRef>(&id)?) {
                rows.push(row(db, g, id)?)
            }
        }
        let stamp = Stamp {
            generation: g.epoch as u64,
            watermark: 0,
            generated_at: 0,
        };
        Index::rebuild(space.clone(), stamp, rows, false)
            .map_err(|_| StoreError::Format)?
            .search(&space, &query.values, SIZE as usize, valid)
            .map_err(|_| StoreError::Format)?
    };
    matches
        .into_iter()
        .take(limit)
        .map(|hit| {
            Ok(Hit {
                key: serde_json::from_str(&hit.id)?,
                score: hit.score,
            })
        })
        .collect()
}

pub fn search(
    db: &Connection,
    part: &Partition,
    query: &Query,
    visible: &BTreeSet<RecordRef>,
    limit: usize,
) -> Result<Vec<Hit>> {
    if db.is_autocommit() {
        let tx = db.unchecked_transaction()?;
        return search(&tx, part, query, visible, limit);
    }
    let limit = limit.min(64);
    if limit == 0 || visible.is_empty() || !current(db, part, query)? {
        return Ok(Vec::new());
    }
    let grant = Grant::read(db, &query.part)?.ok_or(StoreError::Stale)?;
    let mut stmt = db.prepare(
        "SELECT DISTINCT rid/?2 FROM lm_dense_rows WHERE generation=?1 AND phase='live'",
    )?;
    let segments = stmt.query_map(params![grant.id, SIZE], |r| r.get::<_, i64>(0))?;
    let mut hits = Vec::new();
    for segment in segments {
        let Ok(found) = score_segment(db, &grant, segment?, query, visible, limit) else {
            continue;
        };
        hits.extend(found);
        hits.sort_unstable_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.key.cmp(&b.key)));
        hits.truncate(limit);
    }
    Ok(hits)
}
