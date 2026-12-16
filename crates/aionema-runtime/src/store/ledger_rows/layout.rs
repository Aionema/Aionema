//! Preserve the public Snapshot encoding, including field order and optional fields.
//! Borrow the four *typed* locations in the compact JSON rather than matching strings
//! that can also occur in messages or plugin data.

use super::*;
use serde_json::value::RawValue;
use std::io::Write;

#[derive(Deserialize)]
struct Header<'a> {
    #[serde(borrow)]
    subject: Fields<'a>,
    #[serde(default, borrow)]
    identity: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Fields<'a> {
    #[serde(borrow)]
    memory: Versions<'a>,
    #[serde(borrow)]
    library: Versions<'a>,
    #[serde(borrow)]
    events: &'a RawValue,
    #[serde(borrow)]
    trace: &'a RawValue,
}

#[derive(Deserialize)]
struct Versions<'a> {
    #[serde(borrow)]
    versions: &'a RawValue,
}

impl Rows {
    /// Stream old canonical bytes directly to the archive hash on writes. Only
    /// readers of the in-memory actor need to materialize the expanded state.
    pub(super) fn expand(&self, header: &str, mut out: impl Write) -> Result<()> {
        let stored: Stored<&RawValue> = serde_json::from_str(header)?;
        let header = stored.snapshot.get();
        let parsed = serde_json::from_str::<Header<'_>>(header)?;
        let required = if parsed.identity.is_some() {
            IDENTITY
        } else {
            SPLIT
        };
        if stored.layout != required {
            return Err(StoreError::Format);
        }
        let fields = parsed.subject;
        let mut start = 0;
        for (field, kind) in [
            (fields.memory.versions, "fact"),
            (fields.library.versions, "catalog"),
            (fields.events, "event"),
            (fields.trace, "trace"),
        ] {
            let placeholder = if kind == "event" { "{}" } else { "[]" };
            let raw = field.get();
            if raw != placeholder {
                return Err(StoreError::Format);
            }
            // RawValue borrows its complete input token directly from header.
            // Checked byte offsets also reject unexpected serializer reordering.
            let offset = (raw.as_ptr() as usize)
                .checked_sub(header.as_ptr() as usize)
                .ok_or(StoreError::Format)?;
            out.write_all(
                header
                    .as_bytes()
                    .get(start..offset)
                    .ok_or(StoreError::Format)?,
            )?;
            start = offset.checked_add(raw.len()).ok_or(StoreError::Format)?;
            if kind == "event" {
                out.write_all(b"{")?;
                for (i, (key, row)) in self.events.iter().enumerate() {
                    if i != 0 {
                        out.write_all(b",")?;
                    }
                    serde_json::to_writer(&mut out, key)?;
                    out.write_all(b":")?;
                    out.write_all(row.payload.as_bytes())?;
                }
                out.write_all(b"}")?;
            } else {
                let rows = match kind {
                    "fact" => &self.facts,
                    "catalog" => &self.catalog,
                    _ => &self.trace,
                };
                out.write_all(b"[")?;
                for (i, row) in rows.iter().enumerate() {
                    if i != 0 {
                        out.write_all(b",")?;
                    }
                    out.write_all(row.payload.as_bytes())?;
                }
                out.write_all(b"]")?;
            }
        }
        out.write_all(header.as_bytes().get(start..).ok_or(StoreError::Format)?)?;
        Ok(())
    }
}
