//! Local v5 cache envelope. The header binds the order and completeness
//! of the vector pages against the owner, consent generation and exact trajectory.
//! Digests detect corruption. Only the ledger can authorize use of the cache.

use super::*;
use crate::ethos::daily::checkpoint::{Checkpoint, Page, STATE_LEN};
use personality::{PersonalityEvent, PersonalitySettings};
use sha2::{Digest, Sha256};

const MAGIC: &[u8; 8] = b"AE5DAY\0\x05";
const HEAD_LEN: usize = MAGIC.len() + STATE_LEN + 32;

fn manifest(
    settings: &PersonalitySettings,
    last: &str,
    count: usize,
    cache: &Checkpoint,
) -> Result<Vec<u8>> {
    let mut sha = Sha256::new();
    sha.update(MAGIC);
    serde_json::to_writer(
        &mut sha,
        &(
            settings.life,
            settings.version,
            &settings.binding_sha256,
            last,
            count,
            cache.pages.len(),
        ),
    )?;
    sha.update(&cache.state);
    for page in &cache.pages {
        sha.update(page.digest);
    }
    let mut head = Vec::with_capacity(HEAD_LEN);
    head.extend_from_slice(MAGIC);
    head.extend_from_slice(&cache.state);
    head.extend_from_slice(&sha.finalize());
    Ok(head)
}

/// Read the head and pages in the same SQLite snapshot, including when
/// called outside a planning transaction. A miss never publishes a partial state.
pub(in crate::store) fn load_checkpoint(
    db: &Connection,
    settings: &PersonalitySettings,
    events: &[PersonalityEvent],
) -> Result<Option<Box<Checkpoint>>> {
    if db.is_autocommit() {
        let tx = db.unchecked_transaction()?;
        return load_checkpoint(&tx, settings, events);
    }
    // A nonempty seed can have a checkpoint before observation one.
    // The empty string is reserved: native observation IDs are never empty.
    let last = events.last().map_or("", |e| e.id.as_str());
    let life = settings.life.to_string();
    let head: Option<Vec<u8>> = db
        .query_row(
            "SELECT payload FROM personality_cache WHERE life=?1 AND generation=?2
         AND binding=?3 AND last_event=?4 AND frame_count=?5 AND typeof(payload)='blob'
         AND length(payload) BETWEEN 1 AND 33554432",
            params![
                life,
                settings.version,
                settings.binding_sha256,
                last,
                events.len() as i64
            ],
            |r| r.get(0),
        )
        .optional()?;
    let Some(head) = head else { return Ok(None) };
    if !head.starts_with(MAGIC) {
        // v3/v4 checkpoints still require the original full prefix and tensor
        // checks. Read-only inspection of an older schema needs no new table.
        return Ok(Some(Box::new(Checkpoint {
            state: head,
            pages: Vec::new(),
        })));
    }
    if head.len() != HEAD_LEN {
        return Ok(None);
    }
    let mut cache = Checkpoint {
        state: head[MAGIC.len()..MAGIC.len() + STATE_LEN].to_vec(),
        pages: vec![],
    };
    let mut stmt = db.prepare(
        "SELECT page,digest,payload FROM personality_cache_pages WHERE life=?1 ORDER BY page",
    )?;
    let mut rows = stmt.query([&life])?;
    while let Some(row) = rows.next()? {
        let i = cache.pages.len();
        if i >= Checkpoint::row_limit(events.len())
            || row.get_ref(0)?.as_i64().ok() != Some(i as i64)
        {
            return Ok(None);
        }
        let Some(page) = row.get_ref(2)?.as_blob().ok().and_then(|b| Page::new(i, b)) else {
            return Ok(None);
        };
        if row.get_ref(1)?.as_blob().ok() != Some(page.digest.as_slice()) {
            return Ok(None);
        }
        cache.pages.push(page);
    }
    if head != manifest(settings, last, events.len(), &cache)? {
        return Ok(None);
    }
    Ok(Some(Box::new(cache)))
}

/// A skipped turn can leave several observations after the last checkpoint.
/// Only the incremental path may resume this shorter prefix. A read-only
/// ranking or inspection always uses load_checkpoint for an exact match.
pub(super) fn load_prefix(
    db: &Connection,
    settings: &PersonalitySettings,
    prefix: &[PersonalityEvent],
) -> Result<Option<Box<Checkpoint>>> {
    let tx = db.unchecked_transaction()?;
    let count: Option<i64> = tx
        .query_row(
            "SELECT frame_count FROM personality_cache WHERE life=?1
         AND typeof(frame_count)='integer' AND frame_count BETWEEN 0 AND ?2",
            params![settings.life.to_string(), prefix.len() as i64],
            |r| r.get(0),
        )
        .optional()?;
    match count {
        Some(n) => load_checkpoint(&tx, settings, &prefix[..n as usize]),
        None => Ok(None),
    }
}

/// Atomic replacement. A full, unchanged page is never rewritten. Compare
/// payloads too, so a replay can heal corruption even with an intact old hash.
pub(in crate::store) fn save_checkpoint(
    tx: &Transaction<'_>,
    settings: &PersonalitySettings,
    last: &str,
    count: usize,
    cache: &Checkpoint,
) -> Result<()> {
    if (count == 0) != last.is_empty()
        || cache.state.len() != STATE_LEN
        || cache.pages.len() > Checkpoint::row_limit(count)
    {
        return Err(StoreError::Format);
    }
    let life = settings.life.to_string();
    let head = manifest(settings, last, count, cache)?;
    tx.execute(
        "INSERT INTO personality_cache(life,generation,binding,last_event,frame_count,payload)
         VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(life) DO UPDATE SET generation=excluded.generation,
         binding=excluded.binding,last_event=excluded.last_event,frame_count=excluded.frame_count,payload=excluded.payload",
        params![life,settings.version,settings.binding_sha256,last,count as i64,head],
    )?;
    tx.execute(
        "DELETE FROM personality_cache_pages WHERE life=?1 AND page>=?2",
        params![life, cache.pages.len() as i64],
    )?;
    let mut write = tx.prepare(
        "INSERT INTO personality_cache_pages(life,page,digest,payload) VALUES(?1,?2,?3,?4)
         ON CONFLICT(life,page) DO UPDATE SET digest=excluded.digest,payload=excluded.payload
         WHERE digest IS NOT excluded.digest OR payload IS NOT excluded.payload",
    )?;
    for (index, page) in cache.pages.iter().enumerate() {
        write.execute(params![
            life,
            index as i64,
            page.digest.as_slice(),
            page.payload.as_ref()
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
