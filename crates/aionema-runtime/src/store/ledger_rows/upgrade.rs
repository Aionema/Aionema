//! Only the immediately preceding native schema is accepted. Validate without
//! writing the source, then repeat against the locked head before cutover.

use super::*;

pub(in crate::store) fn legacy_snapshot(db: &Connection) -> Result<Snapshot> {
    let encoded: String = db.query_row("SELECT snapshot FROM life WHERE singleton=1", [], |r| {
        r.get(0)
    })?;
    Ledger::decode(&encoded)
}

fn definitions(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt =
        db.prepare("SELECT name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?;
    Ok(stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(in crate::store) fn preflight(db: &Connection) -> Result<Snapshot> {
    let mut scratch = Connection::open_in_memory()?;
    scratch.pragma_update(None, "foreign_keys", true)?;
    let tx = scratch.transaction()?;
    Ledger::initialize_legacy_schema(&tx)?;
    if definitions(db)? != definitions(&tx)?
        || db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err(StoreError::Format);
    }
    let encoded: String = db.query_row("SELECT snapshot FROM life WHERE singleton=1", [], |r| {
        r.get(0)
    })?;
    let snapshot = Ledger::decode(&encoded)?;
    let (floor, at, hash, restored): (i64, i64, String, bool) = db.query_row(
        "SELECT l.wall_floor,j.at,h.state_hash,EXISTS(
           SELECT 1 FROM archive_restore_point WHERE source_revision=j.revision
           AND source_hash=h.state_hash)
         FROM life l, journal j JOIN native_history h USING(revision)
         WHERE l.singleton=1 AND j.revision=?1 AND j.revision=(SELECT max(revision) FROM journal)",
        [snapshot.revision],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if at != snapshot.committed_at
        || floor < at
        || (!restored && hash != archive::sha(encoded.as_bytes()))
    {
        return Err(StoreError::Format);
    }
    let mut checkpoints = db.prepare("SELECT revision,snapshot FROM checkpoints")?;
    let mut cursor = checkpoints.query([])?;
    while let Some(row) = cursor.next()? {
        let checkpoint = Ledger::decode(&row.get::<_, String>(1)?)?;
        if checkpoint.revision != row.get::<_, i64>(0)?
            || checkpoint.revision > snapshot.revision
            || checkpoint.birth().life_id != snapshot.birth().life_id
        {
            return Err(StoreError::Format);
        }
    }

    // Exercise the new representation in isolation. Compare every field,
    // including denials, revisions, historical rows and their exact order.
    create(&tx)?;
    tx.execute(
        "INSERT INTO journal VALUES(?1,?2,'preflight')",
        params![snapshot.revision, at],
    )?;
    install(&tx, &snapshot, floor)?;
    if load(&tx)?.0 != snapshot {
        return Err(StoreError::Format);
    }
    Ok(snapshot)
}

pub(in crate::store) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    let populated: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM life)", [], |r| r.get(0))?;
    let original = populated.then(|| preflight(tx)).transpose()?;
    create(tx)?;
    if let Some(snapshot) = original {
        seed(tx, &snapshot)?;
        if load(tx)?.0 != snapshot {
            return Err(StoreError::Format);
        }
    }
    Ok(())
}
