//! Operator-only archive browsing. Never merge pending records into dialogue.
use super::*;
use serde_json::Value;

pub struct ArchiveAttachment {
    pub scope: Scope,
    pub event: String,
    pub status: String,
    pub category: String,
    pub description: String,
    pub has_file: bool,
}

pub struct ArchiveEntry {
    pub event: String,
    pub item: Material,
    pub review: Option<ReviewStatus>,
    pub attachments: Vec<ArchiveAttachment>,
}

fn readable(state: &Snapshot, scope: &Scope) -> bool {
    state.lifecycle() != Lifecycle::Terminated
        && !state.room_deleted(scope)
        && state.subject.grant(scope).is_some()
        && state
            .source_access(scope)
            .is_ok_and(|s| s.mode != access::Mode::Disabled)
}

fn attachment(scope: Scope, event: String, item: Material) -> ArchiveAttachment {
    ArchiveAttachment {
        scope,
        event,
        status: item.metadata["resource_status"]
            .as_str()
            .unwrap_or_default()
            .into(),
        category: item.category,
        description: item.text,
        has_file: item.image.is_some(),
    }
}

fn linked(
    db: &Connection,
    state: &Snapshot,
    namespace: &str,
    files: &str,
    reference: &Value,
) -> Result<Option<ArchiveAttachment>> {
    let Some(source) = reference["source_key"].as_str() else {
        return Ok(None);
    };
    let category = match reference["type"].as_str() {
        Some("image") => "legacy-image",
        Some("emoji") => "legacy-emoji",
        _ => return Ok(None),
    };
    let Some(hash) = reference["hash"].as_str().filter(|h| valid_hash(h)) else {
        return Ok(None);
    };
    // A media hash alone cannot authorize a lookup across imports or rooms.
    let row: Option<(String, String, String)> = db
        .query_row(
            "SELECT scope,event,record FROM archive_objects WHERE key_hash=?1 AND namespace=?2
         AND files=?3 AND status IN ('active','protected')",
            params![key(namespace, source)?, namespace, files],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((scope, event, raw)) = row else {
        return Ok(None);
    };
    let scope: Scope = serde_json::from_str(&scope)?;
    if !readable(state, &scope) || governance::erased(db, &scope, &event)? {
        return Ok(None);
    }
    let item = semantics::verified(&scope, &event, namespace, &raw)?.item;
    if item.category != category
        || item.key != source
        || !item.metadata["image_hash"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(hash))
    {
        return Ok(None);
    }
    Ok(Some(attachment(scope, event, item)))
}

impl Ledger {
    /// Used by the operator console to distinguish an empty live timeline
    /// from a room that already has imported records.
    pub fn has_archive_history(&self, scope: &Scope) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM archive_objects WHERE scope=?1 AND event IS NOT NULL
             AND json_extract(record,'$.item.category') IN ('legacy-message','legacy-image','legacy-emoji','persona'))",
            [serde_json::to_string(scope)?],
            |r| r.get(0),
        )?)
    }

    /// Read a bounded administrator page in reverse import order. Every
    /// media link is independently authorized on lookup and download.
    pub fn archive_history(
        &self,
        scope: &Scope,
        offset: u64,
        limit: u32,
    ) -> Result<Vec<ArchiveEntry>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if !readable(&state, scope) {
            return Err(Error::Scope.into());
        }
        let offset = i64::try_from(offset).map_err(|_| StoreError::Format)?;
        let mut stmt = tx.prepare(
            "SELECT a.event,a.namespace,a.record,a.files,
             CASE WHEN json_extract(h.entry,'$.action')='import' THEN NULL ELSE r.version END,r.projection_event
             FROM archive_objects a LEFT JOIN archive_reviews r ON a.event=r.event AND a.scope=r.scope
             LEFT JOIN archive_review_history h ON h.event=r.event AND h.version=r.version
             WHERE a.scope=?1 AND a.record IS NOT NULL AND a.event IS NOT NULL
             AND json_extract(a.record,'$.item.category') IN ('legacy-message','legacy-image','legacy-emoji','persona')
             ORDER BY a.rowid DESC LIMIT ?2 OFFSET ?3"
        )?;
        let mut rows = stmt.query(params![
            serde_json::to_string(scope)?,
            limit.min(101),
            offset
        ])?;
        let mut page = Vec::new();
        while let Some(row) = rows.next()? {
            let event: String = row.get(0)?;
            let namespace: String = row.get(1)?;
            let item =
                semantics::checked_record(scope, &event, &namespace, &row.get::<_, String>(2)?)?
                    .item;
            let files: String = row.get(3)?;
            let projection: Option<String> = row.get(5)?;
            let review = row.get::<_, Option<i64>>(4)?.map(|v| {
                if v == 0 {
                    ReviewStatus::PendingReview
                } else if projection.is_none() {
                    ReviewStatus::Revoked
                } else {
                    ReviewStatus::Verified
                }
            });
            let mut attachments = Vec::new();
            if item.category == "legacy-message" {
                for reference in item.metadata["media_refs"].as_array().into_iter().flatten() {
                    if let Some(media) = linked(&tx, &state, &namespace, &files, reference)? {
                        attachments.push(media);
                    }
                }
            } else if item.status.available() && item.image.is_some() {
                attachments.push(attachment(scope.clone(), event.clone(), item.clone()));
            }
            page.push(ArchiveEntry {
                event,
                item,
                review,
                attachments,
            });
        }
        Ok(page)
    }
}
