//! Fixed native column lists. Imported data can never supply an SQL identifier or expression.
use super::*;
use rusqlite::types::{Value, ValueRef};

pub(super) struct Table {
    pub name: &'static str,
    columns: &'static str,
    // Required Integer, Text or Blob. A lowercase field also accepts NULL.
    types: &'static str,
}

macro_rules! table {
    ($name:literal,$columns:literal,$types:literal) => {
        Table {
            name: $name,
            columns: $columns,
            types: $types,
        }
    };
}
pub(super) const TABLES: &[Table] = &[
    table!("journal", "revision,at,operation", "IIT"),
    table!("native_history", "revision,state_hash", "IT"),
    table!("checkpoints", "revision,snapshot", "IT"),
    table!("deliveries", "question,status", "TT"),
    table!("chat_media", "scope,digest,mime,data", "TTTB"),
    // Original receipt only. No provider grants, worker jobs or indexes.
    table!("visual_origins", "event,scope,revision,at", "TTII"),
    table!("platform_ingress", "event,scope,fingerprint", "TTT"),
    table!(
        "reflections",
        "scope,id,spec,versions,basis,phase,report",
        "TTTTTTt"
    ),
    table!("erased_sources", "fingerprint,recorded", "TI"),
    table!("model_changes", "life,version,record", "TIT"),
    table!(
        "archive_objects",
        "key_hash,scope,digest,status,event,record,namespace,files",
        "TTTTtttt"
    ),
    table!("archive_batches", "receipt,batch_hash", "TT"),
    table!("archive_origin", "singleton,lineage", "IT"),
    table!("archive_message_sources", "fingerprint,key_hash", "TT"),
    table!(
        "archive_reviews",
        "event,scope,source_key,namespace,actor,source_time_ms,version,projection_event",
        "TTTTtiIt"
    ),
    table!(
        "archive_review_history",
        "event,version,entry,verified_event",
        "TITt"
    ),
    table!("continuity_registration", "singleton,registration", "IT"),
    table!(
        "continuity_advances",
        "id,proposal,binding,input_hash,source_hash,snapshot_hash,receipt",
        "ITTTTTT"
    ),
];

pub(super) fn clear(tx: &Transaction<'_>) -> Result<()> {
    for table in TABLES.iter().rev() {
        tx.execute(&format!("DELETE FROM {}", table.name), [])?;
    }
    recall::clear(tx)?;
    ledger_rows::clear(tx)?;
    tx.execute("DELETE FROM life", [])?;
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Cell {
    Null,
    Integer(i64),
    Text(String),
}
pub(super) type Records = BTreeMap<String, Vec<Vec<Cell>>>;

fn hex(bytes: &[u8]) -> String {
    const CHARS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(CHARS[usize::from(byte >> 4)] as char);
        result.push(CHARS[usize::from(byte & 15)] as char);
    }
    result
}
fn decode(s: &str) -> Result<Vec<u8>> {
    if s.len() > 2 * archive::MAX_ARCHIVE_MEDIA || s.len() % 2 != 0 {
        return Err(StoreError::Format);
    }
    fn digit(c: u8) -> Result<u8> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            _ => Err(StoreError::Format),
        }
    }
    s.as_bytes()
        .chunks_exact(2)
        .map(|p| Ok(digit(p[0])? * 16 + digit(p[1])?))
        .collect()
}

pub(super) fn capture(db: &Connection) -> Result<Records> {
    let mut records = BTreeMap::new();
    for table in TABLES {
        let kind: Option<String> = db
            .query_row(
                "SELECT type FROM sqlite_schema WHERE name=?1",
                [table.name],
                |r| r.get(0),
            )
            .optional()?;
        let mut rows = Vec::new();
        if let Some(kind) = kind {
            require(kind == "table")?;
            let where_clause = if table.name == "reflections" {
                " WHERE phase='completed'"
            } else {
                ""
            };
            let mut query = db.prepare(&format!(
                "SELECT {} FROM {}{} ORDER BY rowid",
                table.columns, table.name, where_clause
            ))?;
            let mut cursor = query.query([])?;
            while let Some(row) = cursor.next()? {
                let mut values = Vec::with_capacity(table.types.len());
                for (i, t) in table.types.bytes().enumerate() {
                    let cell = match row.get_ref(i)? {
                        ValueRef::Null if t.is_ascii_lowercase() => Cell::Null,
                        ValueRef::Integer(v) if t.eq_ignore_ascii_case(&b'I') => Cell::Integer(v),
                        ValueRef::Text(s) if t.eq_ignore_ascii_case(&b'T') => Cell::Text(
                            std::str::from_utf8(s)
                                .map_err(|_| StoreError::Format)?
                                .into(),
                        ),
                        ValueRef::Blob(b) if t == b'B' && b.len() <= archive::MAX_ARCHIVE_MEDIA => {
                            Cell::Text(hex(b))
                        }
                        _ => return Err(StoreError::Format),
                    };
                    values.push(cell);
                }
                rows.push(values);
            }
        }
        records.insert(table.name.into(), rows);
    }
    Ok(records)
}

pub(super) fn install(tx: &Transaction<'_>, records: &Records) -> Result<()> {
    require(records.len() == TABLES.len())?;
    for table in TABLES {
        let rows = records.get(table.name).ok_or(StoreError::Format)?;
        let params = vec!["?"; table.types.len()].join(",");
        let mut insert = tx.prepare(&format!(
            "INSERT INTO {}({}) VALUES({params})",
            table.name, table.columns
        ))?;
        for cells in rows {
            require(cells.len() == table.types.len())?;
            let mut values = Vec::with_capacity(cells.len());
            for (cell, ty) in cells.iter().zip(table.types.bytes()) {
                let value = match (cell, ty.to_ascii_uppercase()) {
                    (Cell::Null, _) if ty.is_ascii_lowercase() => Value::Null,
                    (Cell::Integer(v), b'I') => Value::Integer(*v),
                    (Cell::Text(s), b'T') => Value::Text(s.clone()),
                    (Cell::Text(s), b'B') => Value::Blob(decode(s)?),
                    _ => return Err(StoreError::Format),
                };
                values.push(value);
            }
            insert.execute(rusqlite::params_from_iter(values))?;
        }
    }
    Ok(())
}

// A pristine destination always has the schema installed by this binary. Never
// advance over a modified database with extra triggers, views or changed tables.
pub(super) fn native_schema(db: &Connection) -> Result<bool> {
    fn definitions(db: &Connection) -> Result<Vec<(String, String)>> {
        let mut stmt =
            db.prepare("SELECT name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
    let mut clean = in_memory()?;
    let tx = clean.transaction()?;
    Ledger::initialize_schema(&tx)?;
    Ok(definitions(db)? == definitions(&tx)?)
}
