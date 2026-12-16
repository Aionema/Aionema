//! Derived lexical index. The host chooses readable source versions and
//! coordinates writes with evidence changes in the same ledger transaction.
#[cfg(test)]
mod tests;
pub(super) mod text;

use crate::store::{Result, StoreError};
use aionema_memory::long_term::{MemoryRecord, Partition, RecordRef, Status};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hit {
    pub key: RecordRef,
    pub score: f64,
}

fn write(db: &Connection, action: impl FnOnce(&Connection) -> Result<()>) -> Result<()> {
    if !db.is_autocommit() {
        return action(db);
    }
    let tx = db.unchecked_transaction()?;
    action(&tx)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn prepare(db: &Connection) -> Result<()> {
    write(db, |db| {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS lm_fts_records(
                 rid INTEGER PRIMARY KEY,
                 partition TEXT NOT NULL, id TEXT NOT NULL, version TEXT NOT NULL,
                 fingerprint BLOB NOT NULL, length INTEGER NOT NULL CHECK(length>=1),
                 UNIQUE(partition,id,version));
             CREATE VIRTUAL TABLE IF NOT EXISTS lm_fts USING fts5(
                 terms, tokenize='ascii', detail=none, columnsize=0);
             INSERT INTO lm_fts(lm_fts,rank) VALUES('secure-delete',1);",
        )?;
        Ok(())
    })
}

/// Discard only the derived index. Repopulate from approved records before
/// the host commits its recovery transaction.
pub(super) fn reset(db: &Connection) -> Result<()> {
    write(db, |db| {
        db.execute_batch("DROP TABLE IF EXISTS lm_fts; DROP TABLE IF EXISTS lm_fts_records;")?;
        prepare(db)
    })
}

pub(super) fn retire(db: &Connection, p: &str) -> Result<()> {
    db.execute(
        "DELETE FROM lm_fts WHERE rowid IN (SELECT rid FROM lm_fts_records WHERE partition=?1)",
        [p],
    )?;
    db.execute("DELETE FROM lm_fts_records WHERE partition=?1", [p])?;
    Ok(())
}

pub(super) fn remove(db: &Connection, partition: &Partition, key: &RecordRef) -> Result<()> {
    let partition = serde_json::to_string(partition)?;
    write(db, |db| {
        let rid = db.query_row(
            "DELETE FROM lm_fts_records WHERE partition=?1 AND id=?2 AND version=?3 RETURNING rid",
            params![partition, key.id, key.version.to_string()],
            |row| row.get::<_, i64>(0),
        ).optional()?;
        if let Some(rid) = rid {
            db.execute("DELETE FROM lm_fts WHERE rowid=?1", [rid])?;
        }
        Ok(())
    })
}

fn fields(record: &MemoryRecord) -> impl Iterator<Item = &String> + Clone {
    [&record.title, &record.body]
        .into_iter()
        .chain(&record.participants)
        .chain(&record.subject)
        .chain(&record.claimant)
}

fn fingerprint(record: &MemoryRecord) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"lm-fts-v1");
    for field in fields(record) {
        digest.update((field.len() as u64).to_le_bytes());
        digest.update(field);
    }
    digest.finalize().into()
}

pub(super) fn verified(record: &MemoryRecord, pin: &[u8], length: i64, stream: &str) -> bool {
    if pin.len() == 32 {
        let (expected, n) = text::document(fields(record));
        return pin == fingerprint(record) && n as i64 == length && expected == stream;
    }
    pin.len() == 64 && pin[..32] == fingerprint(record) && pin[32..] == checksum(stream, length)
}

pub(crate) fn upsert(db: &Connection, record: &MemoryRecord) -> Result<()> {
    if matches!(
        record.status,
        Status::Erased | Status::Revoked | Status::PendingReview
    ) {
        return remove(db, &record.partition, &record.key);
    }
    record.validate().map_err(|_| StoreError::Format)?;
    let partition = serde_json::to_string(&record.partition)?;
    let key = &record.key;
    // Fact values, accepted captions and OCR arrive through title/body.
    // Evidence identifiers, version keys and branch metadata are never terms.
    let fields = fields(record);
    let source = fingerprint(record);
    write(db, |db| {
        let old = db.query_row(
            "SELECT rid,fingerprint FROM lm_fts_records WHERE partition=?1 AND id=?2 AND version=?3",
            params![partition, key.id, key.version.to_string()],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        ).optional()?;
        if old
            .as_ref()
            .is_some_and(|(_, stored)| stored.len() == 64 && stored[..32] == source)
        {
            return Ok(());
        }
        let (terms, length) = text::document(fields);
        let length = i64::try_from(length).map_err(|_| StoreError::Format)?;
        let mut fingerprint = source.to_vec();
        fingerprint.extend_from_slice(&checksum(&terms, length));
        if let Some((rid, _)) = old {
            db.execute(
                "UPDATE lm_fts_records SET fingerprint=?2,length=?3 WHERE rid=?1",
                params![rid, fingerprint, length],
            )?;
            db.execute(
                "UPDATE lm_fts SET terms=?2 WHERE rowid=?1",
                params![rid, terms],
            )?;
        } else {
            let rid: i64 = db.query_row(
                "INSERT INTO lm_fts_records(partition,id,version,fingerprint,length)
                 VALUES(?1,?2,?3,?4,?5) RETURNING rid",
                params![
                    partition,
                    key.id,
                    key.version.to_string(),
                    fingerprint,
                    length
                ],
                |r| r.get(0),
            )?;
            db.execute(
                "INSERT INTO lm_fts(rowid,terms) VALUES(?1,?2)",
                params![rid, terms],
            )?;
        }
        Ok(())
    })
}

fn checksum(stream: &str, length: i64) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(length.to_le_bytes());
    digest.update(stream);
    digest.finalize().into()
}

// A single snapshot binds lengths, corpus size and candidate rows to the
// same visible versions. FTS5 only locates postings. Its built-in rank and
// corpus-wide statistics must never reach the host.
const SEARCH: &str = "
    WITH allowed AS MATERIALIZED (
        SELECT d.rid,d.id,d.version,d.length,d.fingerprint
        FROM json_each(?1) AS v
        JOIN lm_fts_records AS d ON d.partition=?2
            AND d.id=json_extract(v.value,'$[0]')
            AND d.version=json_extract(v.value,'$[1]')
    ), corpus AS (
        SELECT count(*) AS n,sum(length) AS total FROM allowed
    )
    SELECT a.id,a.version,a.length,lm_fts.terms,c.n,c.total,a.fingerprint
    FROM allowed AS a JOIN lm_fts ON lm_fts.rowid=a.rid
    CROSS JOIN corpus AS c WHERE lm_fts MATCH ?3";

struct Candidate {
    key: RecordRef,
    length: f64,
    // Query term, observed frequency, fraction consistent with query polarity.
    counts: Vec<(usize, f64, f64)>,
}

pub(crate) fn search(
    db: &Connection,
    partition: &Partition,
    query: &str,
    visible: &BTreeSet<RecordRef>,
    limit: usize,
) -> Result<Vec<Hit>> {
    if visible.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let query = text::Query::parse(query)?;
    if query.terms.is_empty() {
        return Ok(Vec::new());
    }
    // Keep u64 revisions lossless in both SQLite and JSON1.
    let keys: Vec<_> = visible
        .iter()
        .map(|r| (&r.id, r.version.to_string()))
        .collect();
    let mut statement = db.prepare(SEARCH)?;
    let mut rows = statement.query(params![
        serde_json::to_string(&keys)?,
        serde_json::to_string(partition)?,
        query.expression()
    ])?;
    let terms: HashMap<_, _> = query
        .terms
        .iter()
        .enumerate()
        .map(|(i, (term, _))| (term.as_str(), i))
        .collect();
    let mut df = vec![0.0f64; terms.len()];
    let mut frequencies = vec![(0usize, 0usize); terms.len()];
    let mut candidates = Vec::new();
    let mut documents = 0.0f64;
    let mut average = 0.;
    while let Some(row) = rows.next()? {
        let key = RecordRef {
            id: row.get(0)?,
            version: row
                .get::<_, String>(1)?
                .parse()
                .map_err(|_| StoreError::Format)?,
        };
        if !visible.contains(&key) {
            return Err(StoreError::Format);
        }
        let length: f64 = row.get(2)?;
        let stream = row.get_ref(3)?.as_str().map_err(|_| StoreError::Format)?;
        let pin = row.get_ref(6)?.as_blob().map_err(|_| StoreError::Format)?;
        // Legacy rows carry only the 32-byte source digest. A local rebuild
        // adds an independent digest over the stored FTS token stream.
        if pin.len() != 32 && (pin.len() != 64 || pin[32..] != checksum(stream, row.get(2)?)) {
            return Err(StoreError::Format);
        }
        if documents == 0. {
            documents = row.get(4)?;
            average = row.get::<_, f64>(5)? / documents;
        }
        frequencies.fill((0, 0));
        for word in stream.split_ascii_whitespace() {
            if let Some(&i) = terms.get(word) {
                frequencies[i].0 += 1;
            } else if let Some(i) = word.strip_prefix('n').and_then(|w| terms.get(w)) {
                frequencies[*i].1 += 1;
            }
        }
        let mut counts = Vec::new();
        for (i, (tf, negated)) in frequencies.iter().copied().enumerate() {
            if negated > tf {
                return Err(StoreError::Format);
            }
            if tf > 0 {
                df[i] += 1.;
                let aligned = if query.terms[i].1 {
                    negated
                } else {
                    tf - negated
                };
                counts.push((i, tf as f64, aligned as f64 / tf as f64));
            }
        }
        if query.admits(stream) && !counts.is_empty() {
            candidates.push(Candidate {
                key,
                length,
                counts,
            });
        }
    }

    // BM25 with positive IDF. Preserve a weak contradictory match so the
    // host can still surface disagreements. Explicit exclusions are hard.
    let idf: Vec<_> = df
        .into_iter()
        .map(|n| ((documents - n + 0.5) / (n + 0.5)).ln_1p())
        .collect();
    let mut hits = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let k = 1.2 * (0.25 + 0.75 * candidate.length / average);
        let mut score = 0.;
        for (i, tf, aligned) in candidate.counts {
            score += idf[i] * tf * 2.2 / (tf + k) * (0.2 + 0.8 * aligned);
        }
        hits.push(Hit {
            key: candidate.key,
            score,
        });
    }
    let order = |a: &Hit, b: &Hit| b.score.total_cmp(&a.score).then_with(|| a.key.cmp(&b.key));
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit, order);
        hits.truncate(limit);
    }
    hits.sort_unstable_by(order);
    Ok(hits)
}
