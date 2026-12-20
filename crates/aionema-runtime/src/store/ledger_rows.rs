//! Ordered, transaction-local storage for the unbounded portions of a live actor.
//! Only the head uses this layout. A checkpoint or portable archive remains a
//! complete, independently verifiable Snapshot.

use super::*;
use aionema_memory::{Fact, learning::Library};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

mod layout;
mod upgrade;
pub(super) use upgrade::{legacy_snapshot, migrate, preflight};
#[cfg(test)]
mod tests;

pub(super) const LEGACY: i64 = 25;
pub(super) const SPLIT: i64 = 26;
// Fail closed even for an older process which opened the database before
// identity enrollment. Its Snapshot decoder cannot retain the new journal.
const IDENTITY: i64 = 33;

// An already-open older writer must reject a compact header instead of
// mistaking it for a valid actor with no retained history.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored<T> {
    layout: i64,
    snapshot: T,
}

fn create(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE ledger_head(
           singleton INTEGER PRIMARY KEY CHECK(singleton=1),
           life TEXT NOT NULL UNIQUE,
           revision INTEGER NOT NULL CHECK(revision>0),
           watermark INTEGER NOT NULL CHECK(watermark>=0),
           checksum TEXT NOT NULL);
         CREATE TABLE ledger_rows(
           position INTEGER PRIMARY KEY CHECK(position>0),
           life TEXT NOT NULL REFERENCES ledger_head(life) ON DELETE CASCADE,
           kind TEXT NOT NULL CHECK(kind IN ('event','fact','catalog','trace')),
           payload TEXT NOT NULL,
           source TEXT GENERATED ALWAYS AS (
              CASE WHEN kind IN ('event','catalog') THEN json_extract(payload,'$.id')
                   ELSE json_extract(payload,'$.event') END) STORED NOT NULL,
           version INTEGER GENERATED ALWAYS AS (json_extract(payload,'$.version')) VIRTUAL);
         CREATE UNIQUE INDEX ledger_event ON ledger_rows(life,source) WHERE kind='event';
         CREATE INDEX ledger_versions ON ledger_rows(life,kind,source,version);",
    )?;
    Ok(())
}

pub(super) fn clear(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("DELETE FROM ledger_rows", [])?;
    tx.execute("DELETE FROM ledger_head", [])?;
    Ok(())
}

#[derive(Default)]
pub(super) struct History {
    events: BTreeMap<String, Event>,
    facts: Memory,
    catalog: Library,
    trace: Vec<Trace>,
}

impl History {
    // Keep an exact before-image only while the write transaction is open.
    // In particular, never infer immutability from an operation name.
    pub(super) fn capture(s: &Subject) -> Self {
        Self {
            events: s.events.clone(),
            facts: s.memory.clone(),
            catalog: s.library.clone(),
            trace: s.trace.clone(),
        }
    }

    fn detach(s: &mut Subject) -> Self {
        let catalog = std::mem::take(&mut s.library);
        if let Some(settings) = catalog.life_settings() {
            s.library.set_life_settings(settings.clone());
        }
        Self {
            events: std::mem::take(&mut s.events),
            facts: std::mem::take(&mut s.memory),
            catalog,
            trace: std::mem::take(&mut s.trace),
        }
    }
}

struct Row {
    position: i64,
    payload: String,
}

#[derive(Default)]
pub(super) struct Rows {
    watermark: i64,
    events: BTreeMap<String, Row>,
    facts: Vec<Row>,
    catalog: Vec<Row>,
    trace: Vec<Row>,
}

// Each ledger has one life. Positions increase across all four streams. Erasing
// a prefix leaves holes and never renumbers unrelated evidence or decision rows.
struct Writer<'a> {
    insert: rusqlite::Statement<'a>,
    update: rusqlite::Statement<'a>,
    delete: rusqlite::Statement<'a>,
    life: String,
    watermark: i64,
}

impl Writer<'_> {
    fn append(&mut self, kind: &str, value: &impl Serialize) -> Result<Row> {
        self.watermark = self.watermark.checked_add(1).ok_or(StoreError::Format)?;
        let payload = serde_json::to_string(value)?;
        if self
            .insert
            .execute(params![self.watermark, self.life, kind, payload])?
            != 1
        {
            return Err(StoreError::Format);
        }
        Ok(Row {
            position: self.watermark,
            payload,
        })
    }

    fn erase(&mut self, row: Row) -> Result<()> {
        if self.delete.execute(params![self.life, row.position])? != 1 {
            return Err(StoreError::Format);
        }
        Ok(())
    }

    fn revise<T: Eq + Serialize>(&mut self, mut row: Row, old: &T, new: &T) -> Result<Row> {
        if old != new {
            row.payload = serde_json::to_string(new)?;
            if self
                .update
                .execute(params![row.payload, self.life, row.position])?
                != 1
            {
                return Err(StoreError::Format);
            }
        }
        Ok(row)
    }

    fn sequence<'a, T: Eq + Serialize + 'a>(
        &mut self,
        kind: &str,
        rows: &mut Vec<Row>,
        old: impl Iterator<Item = &'a T>,
        new: impl Iterator<Item = &'a T>,
        same_key: impl Fn(&T, &T) -> bool,
    ) -> Result<()> {
        let mut prior = std::mem::take(rows).into_iter().zip(old);
        for item in new {
            // Collections append, edit in place and retain in order. Even a
            // replacement of an entire suffix is represented in the new order.
            let row = loop {
                match prior.next() {
                    Some((row, before)) if same_key(before, item) => {
                        break self.revise(row, before, item)?;
                    }
                    Some((row, _)) => self.erase(row)?,
                    None => break self.append(kind, item)?,
                }
            };
            rows.push(row);
        }
        for (row, _) in prior {
            self.erase(row)?;
        }
        Ok(())
    }
}

impl Rows {
    fn sync(&mut self, writer: &mut Writer<'_>, before: &History, after: &History) -> Result<()> {
        for (key, old) in &before.events {
            if after.events.get(key) == Some(old) {
                continue;
            }
            let row = self.events.remove(key).ok_or(StoreError::Format)?;
            if let Some(event) = after.events.get(key) {
                if key != &event.id {
                    return Err(StoreError::Format);
                }
                self.events
                    .insert(key.clone(), writer.revise(row, old, event)?);
            } else {
                writer.erase(row)?;
            }
        }
        // The trace records reception order, whereas the public map encodes in
        // sorted order. Preserve both when an import adds many records at once.
        for key in after
            .trace
            .iter()
            .map(|t| &t.event)
            .chain(after.events.keys())
        {
            if !self.events.contains_key(key) {
                let event = after.events.get(key).ok_or(StoreError::Format)?;
                if key != &event.id {
                    return Err(StoreError::Format);
                }
                self.events
                    .insert(key.clone(), writer.append("event", event)?);
            }
        }
        writer.sequence(
            "fact",
            &mut self.facts,
            before.facts.versions(),
            after.facts.versions(),
            |x: &Fact, y| x.event == y.event && x.version == y.version,
        )?;
        writer.sequence(
            "catalog",
            &mut self.catalog,
            before.catalog.versions(),
            after.catalog.versions(),
            |x, y| x.scope == y.scope && x.id == y.id && x.version == y.version,
        )?;
        writer.sequence(
            "trace",
            &mut self.trace,
            before.trace.iter(),
            after.trace.iter(),
            |x, y| x.event == y.event,
        )?;
        self.watermark = writer.watermark;
        Ok(())
    }

    // An archive's native_history anchor describes its original host, before
    // grant stripping. Keep a separate local binding for the actual live state.
    fn checksum(&self, content: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(b"aionema-ledger-v26");
        h.update(content);
        h.update(self.watermark.to_be_bytes());
        for rows in [
            self.events.len(),
            self.facts.len(),
            self.catalog.len(),
            self.trace.len(),
        ] {
            h.update((rows as u64).to_be_bytes());
        }
        for row in self
            .events
            .values()
            .chain(&self.facts)
            .chain(&self.catalog)
            .chain(&self.trace)
        {
            h.update(row.position.to_be_bytes());
        }
        format!("{:x}", h.finalize())
    }

    pub(super) fn commit(
        mut self,
        tx: &Transaction<'_>,
        mut snapshot: Snapshot,
        before: History,
    ) -> Result<String> {
        let life = snapshot.birth().life_id.to_string();
        let after = History::detach(&mut snapshot.subject);
        let mut writer = Writer {
            insert: tx.prepare(
                "INSERT INTO ledger_rows(position,life,kind,payload) VALUES(?1,?2,?3,?4)",
            )?,
            update: tx
                .prepare("UPDATE ledger_rows SET payload=?1 WHERE life=?2 AND position=?3")?,
            delete: tx.prepare("DELETE FROM ledger_rows WHERE life=?1 AND position=?2")?,
            life,
            watermark: self.watermark,
        };
        self.sync(&mut writer, &before, &after)?;
        let header = serde_json::to_string(&Stored {
            layout: if snapshot.identity.empty() {
                SPLIT
            } else {
                IDENTITY
            },
            snapshot: &snapshot,
        })?;
        let mut hash = Sha256::new();
        self.expand(&header, &mut hash)?;
        let digest = hash.finalize();
        let checksum = self.checksum(&digest);
        if tx.execute("UPDATE life SET snapshot=?1 WHERE singleton=1", [header])? != 1
            || tx.execute(
                "UPDATE ledger_head SET revision=?1, watermark=?2, checksum=?3 WHERE life=?4",
                params![snapshot.revision, self.watermark, checksum, writer.life],
            )? != 1
        {
            return Err(StoreError::Format);
        }
        Ok(format!("{digest:x}"))
    }
}

fn seed(tx: &Transaction<'_>, snapshot: &Snapshot) -> Result<()> {
    tx.execute(
        "INSERT INTO ledger_head VALUES(1,?1,?2,0,'')",
        params![snapshot.birth().life_id.to_string(), snapshot.revision],
    )?;
    let hash = Rows::default().commit(tx, snapshot.clone(), History::default())?;
    if hash != archive::digest(snapshot)? {
        return Err(StoreError::Format);
    }
    Ok(())
}

pub(super) fn install(tx: &Transaction<'_>, snapshot: &Snapshot, floor: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO life(singleton,snapshot,wall_floor) VALUES(1,'',?1)",
        [floor],
    )?;
    seed(tx, snapshot)
}

pub(super) fn load(db: &Connection) -> Result<(Snapshot, Rows)> {
    read_history(db, true)
}

pub(super) fn snapshot(db: &Connection) -> Result<Snapshot> {
    Ok(read_history(db, false)?.0)
}

fn read_history(db: &Connection, keep_rows: bool) -> Result<(Snapshot, Rows)> {
    let (header, life, revision, watermark, checksum): (String, String, i64, i64, String) = db
        .query_row(
            "SELECT l.snapshot,h.life,h.revision,h.watermark,h.checksum
            FROM life l JOIN ledger_head h USING(singleton)
            WHERE l.singleton=1 AND h.revision=(SELECT max(revision) FROM journal)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
    let mut rows = Rows {
        watermark,
        ..Rows::default()
    };
    let mut stmt = db.prepare(
        "SELECT position,kind,payload,source,life=?1 FROM ledger_rows ORDER BY position",
    )?;
    let mut cursor = stmt.query([&life])?;
    while let Some(record) = cursor.next()? {
        let row = Row {
            position: record.get(0)?,
            payload: record.get(2)?,
        };
        if row.position > watermark || !record.get::<_, bool>(4)? {
            return Err(StoreError::Format);
        }
        match record.get::<_, String>(1)?.as_str() {
            "event" => {
                if rows.events.insert(record.get(3)?, row).is_some() {
                    return Err(StoreError::Format);
                }
            }
            "fact" => rows.facts.push(row),
            "catalog" => rows.catalog.push(row),
            "trace" => rows.trace.push(row),
            _ => return Err(StoreError::Format),
        }
    }
    let mut expanded = Vec::new();
    rows.expand(&header, &mut expanded)?;
    if rows.checksum(&Sha256::digest(&expanded)) != checksum {
        return Err(StoreError::Format);
    }
    let sizes = (
        rows.events.len(),
        rows.facts.len(),
        rows.catalog.len(),
        rows.trace.len(),
    );
    // Readers need the verified actor only. Release the serialized rows
    // before allocating all of its events, trace and catalog a second time.
    if !keep_rows {
        rows = Rows::default();
    }
    let snapshot = Ledger::decode(std::str::from_utf8(&expanded).map_err(|_| StoreError::Format)?)?;
    if snapshot.birth().life_id.to_string() != life
        || snapshot.revision != revision
        || sizes
            != (
                snapshot.subject.events.len(),
                snapshot.subject.memory.versions().count(),
                snapshot.subject.library.versions().count(),
                snapshot.trace().len(),
            )
    {
        return Err(StoreError::Format);
    }
    Ok((snapshot, rows))
}
