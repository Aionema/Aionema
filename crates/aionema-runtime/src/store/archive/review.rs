//! Operator verification of receipt for individually attributed source messages.
use super::*;
use aionema_memory::learning::Kind;
use rusqlite::Row;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    /// Legacy archive upgrade. Does not attest that a platform delivered the message.
    Import,
    Verify,
    Revoke,
}
/// A version-checked decision for one source entry.
#[derive(Clone, Copy, Debug)]
pub struct ReviewChange<'a> {
    pub version: u64,
    pub action: ReviewAction,
    pub reason: &'a str,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    PendingReview,
    Imported,
    Verified,
    Revoked,
}

/// Metadata suitable for a scoped operator listing. Raw content is read by detail only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ArchiveReview {
    pub event: String,
    pub status: ReviewStatus,
    pub version: u64,
    pub projection_event: Option<String>,
    pub namespace: String,
    pub source_key: String,
    pub actor: Option<String>,
    pub source_time_ms: Option<i64>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReviewEntry {
    pub version: u64,
    pub action: ReviewAction,
    pub operator: String,
    pub at: i64,
    pub reason: String,
    pub receipt: String,
}
#[derive(Debug, Serialize)]
pub struct ArchiveReviewDetail {
    pub review: ArchiveReview,
    pub archive: Archived,
    pub history: Vec<ReviewEntry>,
}

pub(in crate::store) fn migrate_reviews(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS archive_message_sources(
            fingerprint TEXT PRIMARY KEY, key_hash TEXT NOT NULL REFERENCES archive_objects(key_hash));
        CREATE TABLE IF NOT EXISTS archive_reviews(
            event TEXT PRIMARY KEY REFERENCES archive_objects(event), scope TEXT NOT NULL,
            source_key TEXT NOT NULL, namespace TEXT NOT NULL, actor TEXT, source_time_ms INTEGER,
            version INTEGER NOT NULL DEFAULT 0, projection_event TEXT UNIQUE);
        CREATE INDEX IF NOT EXISTS archive_reviews_scope ON archive_reviews(scope);
        CREATE TABLE IF NOT EXISTS archive_review_history(
            event TEXT NOT NULL REFERENCES archive_reviews(event) ON DELETE CASCADE,
            version INTEGER NOT NULL, entry TEXT NOT NULL, verified_event TEXT UNIQUE,
            PRIMARY KEY(event,version));
    ",
    )?;
    Ok(())
}

pub(in crate::store) fn validate_message(item: &Material) -> Result<()> {
    if item.status != Status::PendingReview && item.category != "legacy-message" {
        return Ok(());
    }
    let metadata = &item.metadata;
    let located = ["source_path", "table"]
        .iter()
        .all(|k| metadata[k].as_str().is_some_and(|s| !s.trim().is_empty()))
        && metadata["row_id"].is_i64();
    let evidence = metadata["receipt_evidence"].as_str();
    let documented = match item.status {
        Status::PendingReview => evidence.is_some_and(|v| !v.is_empty() && v != "received"),
        Status::Active => match evidence {
            Some("received") => !metadata["received_at"].is_null(),
            Some(
                "missing" | "outbound" | "conflict" | "invalid_time" | "unverified_route"
                | "unverified_content",
            ) => metadata["imported_history"] == true,
            _ => false,
        },
        // Native withdrawal/tombstone semantics also apply to imported records.
        Status::Deleted => return Ok(()),
        _ => false,
    };
    if item.category != "legacy-message"
        || !documented
        || !located
        || item.projection != Some(Kind::Memory)
        || !item.parents.is_empty()
        || item.image.is_some()
        || item.persona.is_some()
        || item.text.trim().is_empty()
    {
        return Err(bad(
            "a legacy message requires a directly located source and valid receipt evidence",
        ));
    }
    Ok(())
}

/// The archive namespace identifies the operator's logical source across backups. A file-row
/// fingerprint also recognizes the identical physical source when a backup is renamed or repacked.
pub(in crate::store) fn source_fingerprints(
    sources: &[String],
    item: &Material,
) -> Result<BTreeSet<String>> {
    let mut identities = BTreeSet::new();
    if item.category == "legacy-message" && item.status != Status::Deleted {
        let metadata = &item.metadata;
        let member = metadata["backup_member"]["sha256"].as_str();
        for file in sources.iter().map(String::as_str).chain(member) {
            if !valid_hash(file) {
                return Err(bad("invalid source file digest"));
            }
            identities.insert(digest(&(
                file.to_ascii_lowercase(),
                &metadata["source_path"],
                &metadata["table"],
                &metadata["row_id"],
            ))?);
        }
    }
    Ok(identities)
}

pub(super) fn file_owner(db: &Connection, fingerprint: &str) -> Result<Option<(String, String)>> {
    Ok(db
        .query_row(
            "SELECT k.key_hash,a.status FROM archive_message_sources k
        JOIN archive_objects a ON a.key_hash=k.key_hash WHERE k.fingerprint=?1",
            [fingerprint],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn read_review(row: &Row<'_>) -> rusqlite::Result<ArchiveReview> {
    let stored = row.get::<_, i64>(1)?;
    let version =
        u64::try_from(stored).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, stored))?;
    let projection_event: Option<String> = row.get(2)?;
    Ok(ArchiveReview {
        event: row.get(0)?,
        version,
        status: if projection_event.is_some() {
            if row.get::<_, bool>(7)? {
                ReviewStatus::Imported
            } else {
                ReviewStatus::Verified
            }
        } else if version == 0 {
            ReviewStatus::PendingReview
        } else {
            ReviewStatus::Revoked
        },
        projection_event,
        namespace: row.get(3)?,
        source_key: row.get(4)?,
        actor: row.get(5)?,
        source_time_ms: row.get(6)?,
    })
}

fn detail(db: &Connection, scope: &Scope, event: &str) -> Result<Option<ArchiveReviewDetail>> {
    let stored = db.query_row(
        "SELECT r.event,r.version,r.projection_event,r.namespace,r.source_key,r.actor,r.source_time_ms,
         EXISTS(SELECT 1 FROM archive_review_history h WHERE h.event=r.event AND h.version=r.version AND json_extract(h.entry,'$.action')='import'),
         a.files,a.record
         FROM archive_reviews r JOIN archive_objects a ON a.event=r.event
         WHERE r.event=?1 AND r.scope=?2",
        params![event,serde_json::to_string(scope)?],
        |r| Ok((read_review(r)?, r.get::<_, String>(8)?, r.get::<_, String>(9)?)),
    ).optional()?;
    let Some((review, files, raw)) = stored else {
        return Ok(None);
    };
    let row = semantics::checked_record(scope, event, &review.namespace, &raw)?;
    let archive = Archived {
        event: event.into(),
        namespace: review.namespace.clone(),
        archive_sha256: serde_json::from_str(&files)?,
        material: row.item,
        mapped_actor: row.mapped_actor,
    };
    let mut query =
        db.prepare("SELECT entry FROM archive_review_history WHERE event=?1 ORDER BY version")?;
    let history = query
        .query_map([event], |r| r.get::<_, String>(0))?
        .map(|r| Ok(serde_json::from_str(&r?)?))
        .collect::<Result<_>>()?;
    Ok(Some(ArchiveReviewDetail {
        review,
        archive,
        history,
    }))
}

/// Resolve an original or any reviewed projection (including a revoked version) for erasure.
pub(in crate::store) fn review_source(
    db: &Connection,
    scope: &Scope,
    id: &str,
) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT event FROM archive_reviews WHERE scope=?1 AND
        (event=?2 OR event=(SELECT event FROM archive_review_history WHERE verified_event=?2))",
            params![serde_json::to_string(scope)?, id],
            |r| r.get(0),
        )
        .optional()?)
}

fn can_read(db: &Connection, scope: &Scope) -> Result<bool> {
    if Ledger::read(db)?.subject.grant(scope).is_none() {
        return Err(Error::Scope.into());
    }
    Ok(db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? >= 10)
}

impl Ledger {
    /// Bring untouched historical chat rows from older hosts into the same
    /// recall path as new imports. Previously revoked or erased rows stay out.
    pub fn import_pending_chat_history(&mut self, clock: &impl Clock) -> Result<usize> {
        if !self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM archive_reviews WHERE version=0)",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(0);
        }
        self.transact(clock, "import_chat_history", false, |tx, state, at| {
            if state.is_shadow() || state.lifecycle() == Lifecycle::Terminated {
                return Ok((0, false));
            }
            // Freeze just the source IDs before writing to the review table.
            let mut query = tx.prepare(
                "SELECT r.scope,r.event FROM archive_reviews r
                 JOIN archive_objects o ON o.event=r.event AND o.scope=r.scope
                 WHERE r.version=0 AND r.projection_event IS NULL
                 AND o.status='pending_review' AND o.record IS NOT NULL ORDER BY o.rowid",
            )?;
            let pending = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut materials = Vec::with_capacity(pending.len());
            let mut update = tx.prepare(
                "UPDATE archive_reviews SET version=1,projection_event=?1 WHERE event=?2 AND version=0",
            )?;
            let mut insert = tx.prepare(
                "INSERT INTO archive_review_history(event,version,entry,verified_event) VALUES(?1,1,?2,?3)",
            )?;
            for (scope, event) in pending {
                let scope: Scope = serde_json::from_str(&scope)?;
                if state.room_deleted(&scope) || state.subject.grant(&scope).is_none()
                    || state.source_access(&scope)?.mode == access::Mode::Disabled
                    || governance::erased(tx, &scope, &event)?
                {
                    continue;
                }
                let candidate = detail(tx, &scope, &event)?.ok_or(StoreError::Format)?;
                let (projection, material) = project(tx, state, &scope, &candidate.archive, 1, at)?;
                materials.push(material);
                let action = ReviewAction::Import;
                let operator = "system";
                let reason = "Imported historical chat";
                let receipt = digest(&(state.birth().life_id, &scope, &event, 1u64, action,
                    operator, at, reason, Some(&projection)))?;
                let entry = ReviewEntry {
                    version: 1, action, operator: operator.into(), at, reason: reason.into(), receipt,
                };
                if update.execute(params![projection,event])? != 1 { return Err(StoreError::Stale); }
                insert.execute(params![event,serde_json::to_string(&entry)?,projection])?;
            }
            let count = materials.len();
            if count > 0 {
                state.subject.library.import_attributed_batch(materials).map_err(bad)?;
                if let Some(policy) = &mut state.attention {
                    policy.remeasure(&state.subject, tx)?;
                }
            }
            Ok((count,count>0))
        })
    }

    pub fn archive_reviews(&self, scope: &Scope) -> Result<Vec<ArchiveReview>> {
        self.list_archive_reviews(scope, None, 0, -1)
    }

    pub fn archive_reviews_page(
        &self,
        scope: &Scope,
        status: Option<ReviewStatus>,
        offset: u64,
        limit: u32,
    ) -> Result<Vec<ArchiveReview>> {
        if !(1..=200).contains(&limit) {
            return Err(bad("page size must be between 1 and 200"));
        }
        self.list_archive_reviews(
            scope,
            status,
            i64::try_from(offset).map_err(|_| bad("page offset out of range"))?,
            i64::from(limit),
        )
    }

    fn list_archive_reviews(
        &self,
        scope: &Scope,
        status: Option<ReviewStatus>,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<ArchiveReview>> {
        let tx = self.connection.unchecked_transaction()?;
        if !can_read(&tx, scope)? {
            return Ok(vec![]);
        }
        let filter = match status {
            None => "",
            Some(ReviewStatus::PendingReview) => " AND version=0",
            Some(ReviewStatus::Verified) => " AND projection_event IS NOT NULL AND NOT auto_import",
            Some(ReviewStatus::Imported) => " AND auto_import",
            Some(ReviewStatus::Revoked) => " AND version>0 AND projection_event IS NULL",
        };
        let mut query = tx.prepare(&format!(
            "SELECT event,version,projection_event,namespace,source_key,actor,source_time_ms,
            EXISTS(SELECT 1 FROM archive_review_history h WHERE h.event=r.event AND h.version=r.version AND json_extract(h.entry,'$.action')='import') AS auto_import
            FROM archive_reviews r WHERE scope=?1{filter} ORDER BY rowid LIMIT ?2 OFFSET ?3"
        ))?;
        let rows = query
            .query_map(
                params![serde_json::to_string(scope)?, limit, offset],
                read_review,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn archive_review(
        &self,
        scope: &Scope,
        event: &str,
    ) -> Result<Option<ArchiveReviewDetail>> {
        let tx = self.connection.unchecked_transaction()?;
        if !can_read(&tx, scope)? {
            return Ok(None);
        }
        detail(&tx, scope, event)
    }

    /// The authenticated host supplies the operator and login. Only an explicit daily-mode
    /// action at the current review version can change a source's eligibility for recall.
    pub fn review_archive_entry(
        &mut self,
        who: &editor::EditorIdentity,
        scope: &Scope,
        event: &str,
        change: ReviewChange<'_>,
        clock: &impl Clock,
    ) -> Result<ArchiveReviewDetail> {
        let ReviewChange {
            version: expected_version,
            action,
            reason,
        } = change;
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > 512 {
            return Err(bad("a bounded review reason is required"));
        }
        let revoking = action == ReviewAction::Revoke;
        self.transact(clock, "review_archive_entry", revoking, |tx, state, at| {
            if state.subject.grant(scope).is_none() {
                return Err(Error::Scope.into());
            }
            editor::daily_operator(tx,state,who,scope,at)?;

            let mut candidate = detail(tx, scope, event)?.ok_or(bad("unknown archive entry in this scope"))?;
            if candidate.review.version != expected_version {
                return Err(StoreError::Stale);
            }
            let version = expected_version.checked_add(1).ok_or(StoreError::Stale)?;
            let stored_version = i64::try_from(version).map_err(|_| StoreError::Stale)?;
            let projection = match (action, candidate.review.projection_event.as_deref()) {
                (ReviewAction::Verify, None) => {
                    if !matches!(state.lifecycle(), Lifecycle::Active | Lifecycle::Staged | Lifecycle::Suspended) {
                        return Err(StoreError::Inactive);
                    }
                    let (projection,material) = project(tx, state, scope, &candidate.archive, version, at)?;
                    state.subject.library.import_attributed(material).map_err(bad)?;
                    if let Some(policy) = &mut state.attention {policy.remeasure(&state.subject,tx)?;}
                    Some(projection)
                }
                (ReviewAction::Revoke, Some(old)) => {
                    governance::erase_native(tx, state, state.birth().life_id, scope, old, at, false)?;
                    None
                }
                _ => return Err(StoreError::Stale),
            };
            let receipt = digest(&(
                state.birth().life_id, scope, event, version, action, &who.operator, at, reason, &projection,
            ))?;
            let entry = ReviewEntry {
                version, action, operator: who.operator.clone(), at, reason: reason.into(), receipt,
            };
            tx.execute(
                "UPDATE archive_reviews SET version=?1,projection_event=?2 WHERE event=?3",
                params![stored_version, projection, event],
            )?;
            tx.execute(
                "INSERT INTO archive_review_history(event,version,entry,verified_event) VALUES(?1,?2,?3,?4)",
                params![event, stored_version, serde_json::to_string(&entry)?, projection],
            )?;
            candidate.review.version = version;
            candidate.review.status = if revoking { ReviewStatus::Revoked } else { ReviewStatus::Verified };
            candidate.review.projection_event = projection;
            candidate.history.push(entry);
            Ok((candidate, true))
        })
    }
}

/// Verification records a source attribution without synthesizing a platform observation or receipt.
fn project(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    scope: &Scope,
    archive: &Archived,
    version: u64,
    at: i64,
) -> Result<(String, Learned)> {
    let item = &archive.material;
    validate_message(item)?;
    let native_key = key(&archive.namespace, &item.key)?;
    let id = format!("archive-reviewed/{native_key}/{version}");
    if item.status != Status::PendingReview
        || state.event(&id).is_some()
        || governance::erased(tx, scope, &id)?
    {
        return Err(StoreError::Stale);
    }
    let speaker = archive_speaker(&archive.namespace, item, &archive.mapped_actor)?;
    let (kind, basis) = attribution(state, item, vec![archive.event.clone()]);
    let e = Event {
        version: EVENT_VERSION,
        id: id.clone(),
        scope: scope.clone(),
        speaker: speaker.clone(),
        platform_time: item.source_time_ms,
        text: item.text.clone(),
        kind,
    };
    state.subject.events.insert(id.clone(), e);
    state
        .subject
        .log(at, &id, Stage::Imported, vec![id.clone()]);
    let material = Learned {
        language: None,
        basis,
        claims: vec![],
        id: format!("archive-{native_key}"),
        scope: scope.clone(),
        speaker,
        kind: Kind::Memory,
        label: item.title.clone(),
        detail: item.text.clone(),
        version: 1,
        at: item.source_time_ms.unwrap_or(at),
        evidence: vec![id.clone()],
        media: None,
    };
    Ok((id, material))
}
