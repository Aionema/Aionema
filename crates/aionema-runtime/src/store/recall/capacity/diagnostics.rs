//! Scoped logical payload sizes. SQLite page slack, shared postings and
//! write-ahead logs cannot be attributed to an individual conversation.
use super::*;
use serde_json::{Value, json};

fn issue(result: Result<()>) -> Option<&'static str> {
    result.err().map(|e| match e {
        StoreError::Sql(rusqlite::Error::QueryReturnedNoRows) => "missing",
        _ => cause(&e).unwrap_or("unavailable"),
    })
}

fn sums(db: &Connection, sql: &str, part: &str) -> Result<(i64, i64)> {
    Ok(db.query_row(sql, [part], |r| {
        Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0)))
    })?)
}

fn check_records(db: &Connection, id: &str, docs: &network::Records) -> Result<()> {
    let mut stmt =
        db.prepare("SELECT id,version,digest,document FROM lm_records WHERE partition=?1")?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let version: String = row.get(1)?;
        let key = RecordRef {
            id: row.get(0)?,
            version: version.parse().map_err(|_| StoreError::Format)?,
        };
        if !docs.contains_key(&key)
            || key.version.to_string() != version
            || archive::sha(
                row.get_ref(3)?
                    .as_str()
                    .map_err(|_| StoreError::Format)?
                    .as_bytes(),
            ) != row.get::<_, String>(2)?
        {
            return Err(StoreError::Format);
        }
    }
    Ok(())
}

fn check_fts(db: &Connection, id: &str, docs: &network::Records) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT d.id,d.version,d.fingerprint,d.length,f.terms
        FROM lm_fts_records d LEFT JOIN lm_fts f ON d.rid=f.rowid WHERE d.partition=?1",
    )?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let v: String = row.get(1)?;
        let key = RecordRef {
            id: row.get(0)?,
            version: v.parse().map_err(|_| StoreError::Format)?,
        };
        let doc = docs.get(&key).ok_or(StoreError::Format)?;
        let stream = row.get_ref(4)?.as_str().map_err(|_| StoreError::Format)?;
        let pin = row.get_ref(2)?.as_blob().map_err(|_| StoreError::Format)?;
        if key.version.to_string() != v || !sparse::verified(&doc.record, pin, row.get(3)?, stream)
        {
            return Err(StoreError::Format);
        }
    }
    Ok(())
}

fn check_graph(
    db: &Connection,
    state: &Snapshot,
    p: &Partition,
    docs: &network::Records,
) -> Result<()> {
    let visible = docs.keys().cloned().collect();
    let mut expected = BTreeSet::new();
    for edge in network::edges(state, docs) {
        if edge.dependencies().all(|k| docs.contains_key(k)) {
            expected.insert(archive::digest(&edge)?);
        }
    }
    let mut references = BTreeSet::new();
    for edge in network::read(db, p, &visible)? {
        let hash = archive::digest(&edge)?;
        if !expected.remove(&hash) {
            return Err(StoreError::Format);
        }
        for dep in edge.dependencies() {
            references.insert((hash.clone(), dep.id.clone(), dep.version.to_string()));
        }
    }
    let id = serde_json::to_string(p)?;
    let mut stmt =
        db.prepare("SELECT digest,ref,ref_version FROM lm_edge_links WHERE partition=?1")?;
    let mut links = stmt.query([id])?;
    while let Some(row) = links.next()? {
        if !references.remove(&(row.get(0)?, row.get(1)?, row.get(2)?)) {
            return Err(StoreError::Format);
        }
    }
    network::lifecycles(db, p)?;
    if !expected.is_empty() || !references.is_empty() {
        return Err(StoreError::Sql(rusqlite::Error::QueryReturnedNoRows));
    }
    Ok(())
}

pub(in crate::store::recall) fn report(
    db: &Connection,
    state: &Snapshot,
    p: &Partition,
    docs: &network::Records,
) -> Result<Value> {
    let id = serde_json::to_string(p)?;
    let mut issues = BTreeMap::new();
    let mut inspect = |component: &str, check: Result<()>| {
        if let Some(reason) = fault(db, &id, component)
            .ok()
            .flatten()
            .or_else(|| issue(check).map(str::to_owned))
        {
            issues.insert(component.to_owned(), reason);
        }
    };
    // The operator overview always reports scoped totals. Avoid cloning
    // an entire large corpus for a second integrity pass on every page.
    let mut partial = false;
    let mut verify = |amount: Option<(i64, i64)>| {
        let detailed = amount.is_some_and(|(n, b)| n <= ROWS as i64 && b <= BYTES as i64);
        partial |= amount.is_some() && !detailed;
        detailed
    };
    let records = sums(
        db,
        "SELECT count(*),sum(length(CAST(document AS BLOB))) FROM lm_records WHERE partition=?1",
        &id,
    )
    .ok();
    let inspect_records = verify(records);
    inspect(
        "records",
        match records {
            Some((n, _)) if n != docs.len() as i64 => Err(StoreError::Format),
            None => Err(StoreError::Sql(rusqlite::Error::QueryReturnedNoRows)),
            _ if inspect_records => check_records(db, &id, docs),
            _ => Ok(()),
        },
    );
    let queued = sums(
        db,
        "SELECT count(*),0 FROM lm_index_jobs WHERE partition=?1",
        &id,
    )
    .ok();
    let fts = sums(
        db,
        "SELECT count(*),sum(length(CAST(f.terms AS BLOB)))
        FROM lm_fts_records d JOIN lm_fts f ON d.rid=f.rowid WHERE d.partition=?1",
        &id,
    )
    .ok();
    inspect(
        "fts",
        (if verify(fts) {
            check_fts(db, &id, docs)
        } else {
            Ok(())
        })
        .and_then(|_| {
            if fts
                .zip(queued)
                .is_some_and(|((n, _), (pending, _))| n + pending == docs.len() as i64)
            {
                Ok(())
            } else {
                Err(StoreError::Sql(rusqlite::Error::QueryReturnedNoRows))
            }
        }),
    );
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM lm_index_jobs j
            JOIN lm_records r USING(partition,id,version)
            WHERE partition=?1 AND length(CAST(r.document AS BLOB))>?2)",
            params![id, BYTES as i64],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
    {
        inspect("fts", Err(StoreError::Budget("index payload")));
    }
    let graph = sums(
        db,
        "SELECT count(*),sum(length(CAST(payload AS BLOB))) FROM lm_edges WHERE partition=?1",
        &id,
    )
    .ok();
    inspect(
        "graph",
        if graph.is_none() {
            Err(StoreError::Sql(rusqlite::Error::QueryReturnedNoRows))
        } else if verify(graph) && inspect_records {
            check_graph(db, state, p, docs)
        } else {
            Ok(())
        },
    );
    let vectors=sums(db,"SELECT count(*),sum(length(vector)) FROM lm_dense_grants JOIN lm_dense_rows USING(generation)
        WHERE part=?1 AND vector IS NOT NULL",&id).ok();
    let chunks=sums(db,"SELECT count(*),sum(length(data)) FROM lm_dense_grants JOIN lm_dense_chunks USING(generation)
        WHERE part=?1",&id).ok();
    inspect(
        "dense",
        if vectors.is_none() || chunks.is_none() {
            Err(StoreError::Sql(rusqlite::Error::QueryReturnedNoRows))
        } else if verify(vectors) && verify(chunks) {
            dense::inspect_local(db, &id)
        } else {
            Ok(())
        },
    );
    let metric =
        |v: Option<(i64, i64)>| v.map(|(count, bytes)| json!({"rows":count,"bytes":bytes}));
    Ok(
        json!({"records":metric(records),"fts":metric(fts),"graph":metric(graph),
        "vectors":metric(vectors),"chunks":metric(chunks),"issues":issues,
        "max_rows":ROWS,"max_bytes":BYTES,"partial":partial}),
    )
}
