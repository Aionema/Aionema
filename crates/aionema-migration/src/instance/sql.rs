//! Read fixed projections from ordinary SQLite tables in a private snapshot.
use super::*;
use rusqlite::{Connection, OpenFlags, config::DbConfig, limits::Limit, types::ValueRef};
use std::io::Write;

pub(super) struct Snapshot {
    conn: Connection,
    _dir: tempfile::TempDir,
    tables: BTreeMap<String, bool>,
    remaining_rows: usize,
    pub sample: Option<Window>,
}
impl Snapshot {
    pub fn open(bytes: &[u8], out: &mut Intake, max_rows: usize) -> Result<Self> {
        let dir = crate::birth::private_dir()?;
        std::fs::File::create(dir.path().join("snapshot.db"))?.write_all(bytes)?;
        Self::open_private(dir, out, max_rows, None)
    }

    pub fn open_private(
        dir: tempfile::TempDir,
        out: &mut Intake,
        max_rows: usize,
        sample: Option<Window>,
    ) -> Result<Self> {
        let path = dir.path().join("snapshot.db");
        let mut file = std::fs::File::open(&path)?;
        let len = file.metadata()?.len();
        let mut bytes = [0u8; 100];
        if len < 100 {
            return Err(bad("invalid MaiBot SQLite snapshot"));
        }
        file.read_exact(&mut bytes)?;
        if !bytes.starts_with(b"SQLite format 3\0") {
            return Err(bad("invalid MaiBot SQLite snapshot"));
        }
        let size = u16::from_be_bytes([bytes[16], bytes[17]]);
        let page_size = if size == 1 { 65536 } else { u64::from(size) };
        let pages = u64::from(u32::from_be_bytes(
            bytes[28..32].try_into().expect("SQLite header"),
        ));
        if !(512..=65536).contains(&page_size)
            || !page_size.is_power_of_two()
            || bytes[24..28] != bytes[92..96]
            || pages * page_size != len
        {
            return Err(bad(
                "incomplete SQLite snapshot or inconsistent database header",
            ));
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        conn.set_limit(Limit::SQLITE_LIMIT_COLUMN, 256)?;
        conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        conn.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA cell_size_check=ON;",
        )?;
        if sample.is_some() {
            conn.execute_batch("PRAGMA mmap_size=0; PRAGMA cache_size=-8192;")?;
        }
        let mut tables = BTreeMap::new();
        let mut stmt = conn.prepare(
            "SELECT name, type='table' AND upper(substr(ltrim(sql),1,13))='CREATE TABLE '
             FROM sqlite_schema WHERE type IN ('table','view') ORDER BY name LIMIT 1025",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            if tables.len() >= 1024 || name.len() > 256 {
                return Err(bad("SQLite inventory exceeds limit"));
            }
            if !TABLES.contains(&name.as_str()) {
                out.note("inventory_only_table", &name);
            }
            tables.insert(name, row.get(1)?);
        }
        drop(rows);
        drop(stmt);
        if !tables.contains_key("mai_messages") && !tables.contains_key("chat_sessions") {
            return Err(bad("unrecognized MaiBot SQLite schema"));
        }
        Ok(Self {
            conn,
            _dir: dir,
            tables,
            remaining_rows: max_rows,
            sample,
        })
    }
    pub fn rows(
        &mut self,
        out: &mut Intake,
        table: &'static str,
        required: &[&str],
        optional: &[&str],
    ) -> Result<Vec<Value>> {
        let mut values = Vec::new();
        self.visit_rows(
            out,
            table,
            required,
            optional,
            &mut |_, _| {},
            |_, row, _| {
                values.push(row);
                Ok(())
            },
        )?;
        Ok(values)
    }

    pub fn visit_rows(
        &mut self,
        out: &mut Intake,
        table: &'static str,
        required: &[&str],
        optional: &[&str],
        progress: &mut dyn FnMut(usize, usize),
        mut visit: impl FnMut(&mut Intake, Value, bool) -> Result<()>,
    ) -> Result<()> {
        // Every table and column name supplied by the caller is a literal from this adapter.
        if self.tables.get(table) != Some(&true) {
            out.note("missing_or_unsupported_table", table);
            return Ok(());
        }
        let mut info = self
            .conn
            .prepare("SELECT name,hidden,pk FROM pragma_table_xinfo(?)")?;
        let mut schema = info.query([table])?;
        let mut cols = BTreeSet::new();
        let mut pk = vec![];
        while let Some(row) = schema.next()? {
            let name: String = row.get(0)?;
            if row.get::<_, i64>(1)? != 0 {
                out.note("unsupported_generated_columns", table);
                return Ok(());
            }
            if row.get::<_, i64>(2)? > 0 {
                pk.push(name.clone());
            }
            cols.insert(name);
        }
        if pk != [required[0]] || !required.iter().all(|field| cols.contains(*field)) {
            out.note("unsupported_table_schema", table);
            return Ok(());
        }
        let fields: Vec<_> = required.iter().chain(optional).copied().collect();
        let selected = fields
            .iter()
            .map(|f| {
                if cols.contains(*f) {
                    format!("\"{f}\"")
                } else {
                    "NULL".into()
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        let messages = table == "mai_messages";
        let window = self.sample.as_mut().filter(|_| messages);
        let (limit, order) = if let Some(window) = window {
            let total: i64 = self.conn.query_row(
                "SELECT count(*) FROM mai_messages NOT INDEXED",
                [],
                |row| row.get(0),
            )?;
            window.total = total.try_into().map_err(|_| bad("invalid message count"))?;
            progress(0, window.total);
            (window.limit.min(window.total) as i64, "DESC")
        } else {
            // The caller can still set an explicit object budget for small uploads.
            (-1, "ASC")
        };
        let duplicates = if messages {
            self.duplicate_messages(cols.contains("account_id"))?
        } else {
            BTreeSet::new()
        };
        let query = format!(
            "SELECT {selected} FROM \"{table}\" NOT INDEXED ORDER BY \"{}\" {order} LIMIT ?",
            required[0]
        );
        let mut stmt = self.conn.prepare(&query)?;
        let mut rows = stmt.query([limit])?;
        while let Some(row) = rows.next()? {
            self.remaining_rows = self
                .remaining_rows
                .checked_sub(1)
                .ok_or_else(|| bad("SQLite source exceeds adapter row limit"))?;
            let mut item = serde_json::Map::new();
            for (i, &f) in fields.iter().enumerate() {
                let v = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(x)
                        if matches!(
                            f,
                            "session_id"
                                | "account_id"
                                | "message_id"
                                | "user_id"
                                | "group_id"
                                | "scope_id"
                                | "person_id"
                                | "individual_id"
                                | "target_key"
                        ) =>
                    {
                        json!(x.to_string())
                    }
                    ValueRef::Integer(x) => json!(x),
                    ValueRef::Real(x) => json!(x),
                    ValueRef::Text(s) if f != "raw_content" => {
                        json!(std::str::from_utf8(s).map_err(|_| bad("SQLite text must be UTF-8"))?)
                    }
                    ValueRef::Blob(s) if f == "raw_content" => {
                        let mut raw = json!({"sha256":sha(s),"bytes":s.len()});
                        if let Some(decoded) = plain::decode(s) {
                            raw["plain"] = Value::Bool(decoded.plain);
                            raw["text"] = Value::String(decoded.text);
                            raw["media"] = Value::Array(decoded.media);
                        }
                        raw
                    }
                    _ => return Err(bad("unexpected SQLite field type")),
                };
                item.insert(f.into(), v);
            }
            let duplicate = messages && duplicates.contains(&row.get::<_, i64>(0)?);
            visit(out, Value::Object(item), duplicate)?;
            if let Some(window) = self.sample.as_mut().filter(|_| messages) {
                window.scanned += 1;
                if window.scanned % 256 == 0 {
                    progress(window.scanned, window.total);
                }
            }
        }
        if let Some(window) = self.sample.as_mut().filter(|_| messages) {
            window.truncated = window.scanned < window.total;
            if window.scanned % 256 != 0 {
                progress(window.scanned, window.total);
            }
        }
        Ok(())
    }

    // Check *all* source identities, including records outside an explicitly
    // requested window. Only colliding IDs need to survive the first pass.
    fn duplicate_messages(&self, has_account: bool) -> Result<BTreeSet<i64>> {
        let account = if has_account { "account_id" } else { "NULL" };
        let query = format!(
            "SELECT id FROM (
                SELECT id, COUNT(*) OVER (PARTITION BY
                    coalesce(CAST(session_id AS TEXT), '') COLLATE BINARY,
                    coalesce(platform, '') COLLATE BINARY,
                    coalesce(CAST({account} AS TEXT), '') COLLATE BINARY,
                    CAST(message_id AS TEXT) COLLATE BINARY
                ) AS copies
                FROM mai_messages NOT INDEXED
                WHERE trim(message_id) != ''
            ) WHERE copies > 1"
        );
        let mut stmt = self.conn.prepare(&query)?;
        Ok(stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
}
