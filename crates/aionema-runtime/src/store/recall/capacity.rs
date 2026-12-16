//! Failure containment for local, rebuildable projections. These helpers
//! never submit an external job or read from an unapproved source.
mod diagnostics;
#[cfg(test)]
mod tests;

use super::*;
use aionema_memory::long_term::graph::Edge;
use std::collections::BTreeSet;

pub(super) const ROWS: usize = 256;
pub(super) const BYTES: usize = 4 * 1024 * 1024;
pub(super) use diagnostics::report;

pub(super) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS lm_index_faults(
        partition TEXT NOT NULL, component TEXT NOT NULL, reason TEXT NOT NULL,
        PRIMARY KEY(partition,component)) WITHOUT ROWID;",
    )?;
    Ok(())
}

pub(super) fn exists(db: &Connection, table: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=?1 AND type='table')",
        [table],
        |r| r.get(0),
    )?)
}

pub(super) fn fault(db: &Connection, p: &str, component: &str) -> Result<Option<String>> {
    if !exists(db, "lm_index_faults")? {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT reason FROM lm_index_faults WHERE partition=?1 AND component=?2",
            params![p, component],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn mark(db: &Connection, p: &str, component: &str, reason: &str) -> Result<()> {
    prepare(db)?;
    db.execute(
        "INSERT OR REPLACE INTO lm_index_faults VALUES(?1,?2,?3)",
        params![p, component, reason],
    )?;
    Ok(())
}

pub(super) fn clear(db: &Connection) -> Result<()> {
    if exists(db, "lm_index_faults")? {
        db.execute("DELETE FROM lm_index_faults", [])?;
    }
    Ok(())
}

pub(super) fn release(db: &Connection, p: &str) -> Result<()> {
    if exists(db, "lm_index_faults")? {
        db.execute("DELETE FROM lm_index_faults WHERE partition=?1", [p])?;
    }
    Ok(())
}

// Restrict suppression to derived index operations. Ledger, permission,
// transaction, I/O and disk-full errors must still abort a primary write.
pub(super) fn cause(error: &StoreError) -> Option<&'static str> {
    use rusqlite::Error as Sql;
    match error {
        StoreError::Format | StoreError::Json(_) => Some("corrupt"),
        StoreError::Budget("index payload") => Some("oversize"),
        StoreError::Sql(
            Sql::InvalidColumnType(..)
            | Sql::IntegralValueOutOfRange(..)
            | Sql::FromSqlConversionFailure(..),
        ) => Some("version"),
        StoreError::Sql(Sql::SqliteFailure(code, why)) => {
            let why = why.as_deref().unwrap_or("");
            if why.contains("no such table:") && why.contains("lm_") {
                Some("missing")
            } else if why.contains("lm_fts")
                || why.contains("fts5")
                || (why.contains("lm_") && why.contains("no such column"))
                || code.code == rusqlite::ErrorCode::DatabaseCorrupt
            {
                Some("corrupt")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// A failed cache write may roll back its own statements only. The caller
/// keeps its evidence, authorization and erasure transaction open.
pub(super) fn guard(
    db: &Connection,
    p: &str,
    component: &str,
    work: impl FnOnce() -> Result<()>,
) -> Result<()> {
    db.execute_batch("SAVEPOINT lm_derived_write")?;
    match work() {
        Ok(()) => db.execute_batch("RELEASE lm_derived_write")?,
        Err(err) => {
            db.execute_batch("ROLLBACK TO lm_derived_write; RELEASE lm_derived_write")?;
            let Some(reason) = cause(&err) else {
                return Err(err);
            };
            mark(db, p, component, reason)?;
        }
    }
    Ok(())
}

pub(super) fn blocked(db: &Connection, p: &Partition, component: &str) -> bool {
    serde_json::to_string(p)
        .ok()
        .and_then(|id| fault(db, &id, component).ok())
        .is_none_or(|issue| issue.is_some())
}

/// Complete the foreground backlog when possible. A failure only disables
/// lexical results. The owner can still open the room and request a repair.
pub(super) fn fill(db: &Connection, p: &Partition) {
    if blocked(db, p, "fts") || blocked(db, p, "records") {
        return;
    }
    if let Err(e) = storage::drain(db, p) {
        if let (Some(reason), Ok(id)) = (cause(&e), serde_json::to_string(p)) {
            let _ = mark(db, &id, "fts", reason);
        }
    }
}

pub(super) fn documents(db: &Connection, s: &Snapshot, scope: &Scope) -> Result<network::Records> {
    if s.source_access(scope)?.mode == access::Mode::Disabled
        || s.lifecycle() == Lifecycle::Terminated
    {
        return Err(Error::Scope.into());
    }
    let part = partition(s, scope);
    if blocked(db, &part, "records") {
        return Ok(BTreeMap::new());
    }
    match storage::read(db, s, scope) {
        Err(err) if cause(&err).is_some() => Ok(BTreeMap::new()),
        other => other,
    }
}

pub(super) fn sparse(
    db: &Connection,
    p: &Partition,
    q: &str,
    visible: &BTreeSet<RecordRef>,
    limit: usize,
) -> Vec<sparse::Hit> {
    if blocked(db, p, "fts") || blocked(db, p, "records") {
        return Vec::new();
    }
    sparse::search(db, p, q, visible, limit).unwrap_or_default()
}

pub(super) fn graph(
    db: &Connection,
    p: &Partition,
    visible: &BTreeSet<RecordRef>,
) -> Option<Vec<Edge>> {
    if blocked(db, p, "graph") || blocked(db, p, "records") {
        return None;
    }
    network::read(db, p, visible).ok()
}

pub(super) fn dense(
    db: &Connection,
    p: &Partition,
    q: &dense::Query,
    visible: &BTreeSet<RecordRef>,
    limit: usize,
) -> Option<Vec<dense::Hit>> {
    if blocked(db, p, "dense") || blocked(db, p, "records") {
        return None;
    }
    dense::search(db, p, q, visible, limit).ok()
}

/// A failed read view cannot be used to authorize an external request. If
/// evidence was erased, clear the affected scope's derived copies as well.
pub(super) fn isolate(db: &Connection, p: &str, erasing: bool) -> Result<()> {
    if exists(db, "lm_dense_grants")?
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM lm_dense_grants WHERE part=?1)",
            [p],
            |r| r.get::<_, bool>(0),
        )?
    {
        mark(db, p, "dense", "unavailable")?;
        dense::suspend_fault(db, p)?;
        if erasing {
            for table in ["lm_dense_rows", "lm_dense_chunks", "lm_dense_questions"] {
                if exists(db, table)? {
                    db.execute(
                        &format!(
                            "DELETE FROM {table} WHERE generation IN
                        (SELECT generation FROM lm_dense_grants WHERE part=?1)"
                        ),
                        [p],
                    )?;
                }
            }
        }
    }
    if erasing {
        guard(db, p, "fts", || sparse::retire(db, p))?;
        for table in [
            "lm_edge_links",
            "lm_edges",
            "lm_lifecycle",
            "lm_index_jobs",
            "lm_evidence",
            "lm_parents",
            "lm_records",
        ] {
            if exists(db, table)? {
                guard(db, p, "records", || {
                    db.execute(&format!("DELETE FROM {table} WHERE partition=?1"), [p])?;
                    Ok(())
                })?;
            }
        }
    }
    Ok(())
}

/// Restore an unusable shared FTS directory only when its shared structure
/// is gone or fails SQLite's integrity check. Other partitions retain all
/// source versions and get local-only FTS jobs in that same transaction.
pub(super) fn reset_fts(db: &Connection, p: &str) -> Result<()> {
    let intact = if exists(db, "lm_fts")? && exists(db, "lm_fts_records")? {
        match db.execute("INSERT INTO lm_fts(lm_fts) VALUES('integrity-check')", []) {
            Ok(_) => true,
            Err(error) => {
                let error = StoreError::Sql(error);
                if cause(&error).is_none() {
                    return Err(error);
                }
                false
            }
        }
    } else {
        false
    };
    if intact {
        db.execute(
            "DELETE FROM lm_fts WHERE rowid IN(
            SELECT rid FROM lm_fts_records WHERE partition=?1)",
            [p],
        )?;
        db.execute("DELETE FROM lm_fts_records WHERE partition=?1", [p])?;
    } else {
        sparse::reset(db)?;
        db.execute(
            "INSERT OR REPLACE INTO lm_index_jobs
            SELECT partition,id,version,v.revision,r.digest,v.authorization
            FROM lm_records r JOIN lm_views v USING(partition) WHERE partition<>?1",
            [p],
        )?;
    }
    Ok(())
}
