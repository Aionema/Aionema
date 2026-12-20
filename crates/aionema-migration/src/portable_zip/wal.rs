//! Recover a private SQLite copy. SQLite validates the rolling checksums;
//! we independently bound the frames it must recover so a torn log cannot
//! silently degrade to an earlier commit or to the main database alone.
use super::{Result, bad};
use rusqlite::{Connection, OpenFlags, config::DbConfig, limits::Limit};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("SQLite header"))
}

pub(super) fn active_frames(path: &Path, wal_path: &Path) -> Result<u64> {
    let mut db = File::open(path)?;
    let len = db.metadata()?.len();
    let mut main = [0; 100];
    db.read_exact(&mut main)?;
    let page = match u16::from_be_bytes([main[16], main[17]]) {
        1 => 65536,
        size => u64::from(size),
    };
    if !main.starts_with(b"SQLite format 3\0")
        || main[18..20] != [2, 2]
        || !(512..=65536).contains(&page)
        || !page.is_power_of_two()
        || len % page != 0
    {
        return Err(bad("incompatible SQLite database and WAL"));
    }

    let mut wal = BufReader::with_capacity(128 * 1024, File::open(wal_path)?);
    let mut header = [0; 32];
    wal.read_exact(&mut header)?;
    let payload = wal
        .get_ref()
        .metadata()?
        .len()
        .checked_sub(32)
        .ok_or_else(|| bad("truncated SQLite WAL"))?;
    if !matches!(word(&header, 0), 0x377f0682 | 0x377f0683)
        || word(&header, 4) != 3_007_000
        || u64::from(word(&header, 8)) != page
        || payload % (page + 24) != 0
    {
        return Err(bad("invalid or truncated SQLite WAL"));
    }
    let salt = word(&header, 16);
    let mut previous = (0, word(&header, 20));
    let mut active = 0;
    let mut committed = 0;
    let frames = payload / (page + 24);
    for i in 1..=frames {
        let mut frame = [0; 24];
        wal.read_exact(&mut frame)?;
        wal.seek_relative(page as i64)?;
        // SQLite increments salt-1 and randomizes salt-2 on each restart.
        // Old generations can survive beyond the current commit. Their
        // order must move backwards and cannot re-enter the active log.
        let age = salt.wrapping_sub(word(&frame, 8));
        let random = word(&frame, 12);
        // The checkpoint counter is connection-local when writers share
        // the database. The shared salts, not that counter, delimit reuse.
        if age < previous.0 || (age == previous.0) != (random == previous.1) {
            return Err(bad("invalid SQLite WAL frame generation"));
        }
        previous = (age, random);
        if age != 0 {
            continue;
        }
        // The WAL cannot grow the database by more pages than it supplies
        // (apart from SQLite's reserved locking page).
        let number = u64::from(word(&frame, 0));
        let pages = u64::from(word(&frame, 4));
        if number == 0 || number > len / page + frames + 1 || pages > len / page + i + 1 {
            return Err(bad("invalid SQLite WAL page number"));
        }
        active = i;
        if pages > 0 {
            committed = i;
        }
    }
    if committed == 0 || active != committed {
        return Err(bad("incomplete SQLite WAL transaction"));
    }
    Ok(committed)
}

pub(super) fn seal(path: &Path, expected: Option<u64>) -> Result<()> {
    // All side effects are confined to a fresh directory with no SHM,
    // rollback journal or other connections.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(path, flags)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA cell_size_check=ON;
         PRAGMA mmap_size=0; PRAGMA cache_size=-8192;",
    )?;
    if let Some(expected) = expected {
        // With no SHM, native recovery verifies the WAL header and every
        // rolling frame checksum before reporting the last committed frame.
        let (busy, log, copied): (i64, i64, i64) =
            db.query_row("PRAGMA main.wal_checkpoint(FULL)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        if busy != 0 || log != copied || u64::try_from(log).ok() != Some(expected) {
            return Err(bad("incomplete or corrupt SQLite WAL checkpoint"));
        }
    }
    db.execute_batch("PRAGMA query_only=ON;")?;
    if db.query_row("PRAGMA main.quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err(bad("SQLite snapshot failed validation"));
    }
    let pages: u32 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let size: u32 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    db.close().map_err(|(_, e)| e)?;
    if pages == 0 || u64::from(pages) * u64::from(size) != path.metadata()?.len() {
        return Err(bad("incomplete SQLite snapshot"));
    }
    Ok(())
}
