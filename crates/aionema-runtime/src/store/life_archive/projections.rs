//! Recheck imported provenance, including the distinction between an operator-only
//! source and a versioned, individually verified projection into native memory.
use super::*;
use crate::{EventKind, LearningBasis};
use aionema_memory::archive::{Placed, Status};

pub(super) fn verify(db: &Connection, s: &Snapshot) -> Result<()> {
    let mut q = db.prepare(
        "SELECT key_hash,scope,digest,status,event,record,namespace,files FROM archive_objects",
    )?;
    let mut rows = q.query([])?;
    let mut imports = BTreeSet::new();
    let mut entries = BTreeSet::new();
    // Look up each original projection once, even after subsequent edits.
    let mut first = std::collections::HashMap::new();
    for row in s.subject.library.versions() {
        first.entry((&row.scope, row.id.as_str())).or_insert(row);
    }
    let mut persona_seen = false;
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        let scope: String = r.get(1)?;
        let content: String = r.get(2)?;
        let status: String = r.get(3)?;
        let event: Option<String> = r.get(4)?;
        let record: Option<String> = r.get(5)?;
        let ns: Option<String> = r.get(6)?;
        let files: Option<String> = r.get(7)?;
        require(validation::hash(&key))?;
        if status == "erased" || status == "deleted" {
            require(
                event.is_none()
                    && record.is_none()
                    && ns.is_none()
                    && files.is_none()
                    && content.is_empty(),
            )?;
            if status == "deleted" {
                require(s.subject.grant(&serde_json::from_str(&scope)?).is_some())?;
            } else {
                require(scope.is_empty())?;
            }
            continue;
        }
        let placed: Placed = serde_json::from_str(record.as_deref().ok_or(StoreError::Format)?)?;
        let ns = ns.ok_or(StoreError::Format)?;
        let files: Vec<String> = serde_json::from_str(files.as_deref().ok_or(StoreError::Format)?)?;
        let raw = event.ok_or(StoreError::Format)?;
        let item = &placed.item;
        archive::validate_message(item)?;
        let original_only = archive::original_only(item)?;
        require(
            !files.is_empty()
                && files
                    .iter()
                    .all(|f| f.len() == 64 && f.bytes().all(|b| b.is_ascii_hexdigit()))
                && !ns.trim().is_empty()
                && ns.len() <= 160
                && !item.key.is_empty()
                && !item.category.is_empty()
                && scope == serde_json::to_string(&placed.scope)?
                && s.subject.grant(&placed.scope).is_some()
                && key == archive::digest(&(&ns, &item.key))?
                && content == archive::digest(&placed)?
                && raw == format!("archive/{key}/{content}")
                && status == serde_json::to_value(item.status)?
                && !governance::erased(db, &placed.scope, &raw)?,
        )?;
        for fingerprint in archive::source_fingerprints(&files, item)? {
            let owned:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM archive_message_sources WHERE fingerprint=?1 AND key_hash=?2)",
                params![fingerprint,key],|r|r.get(0))?;
            require(owned)?;
        }
        let mut parents = vec![];
        let pending = item.status == Status::PendingReview;
        let id = if pending {
            let projected: Option<String> = db.query_row(
                "SELECT projection_event FROM archive_reviews WHERE event=?1 AND scope=?2
                AND namespace=?3 AND source_key=?4 AND actor IS ?5 AND source_time_ms IS ?6",
                params![raw, scope, ns, item.key, item.actor, item.source_time_ms],
                |r| r.get(0),
            )?;
            require(s.event(&raw).is_none())?;
            let Some(id) = projected else { continue };
            parents.push(raw);
            id
        } else {
            for parent in &item.parents {
                let parent_key = archive::digest(&(&ns, parent))?;
                let parent_id:String=db.query_row("SELECT event FROM archive_objects WHERE key_hash=?1 AND scope=?2 AND status<>'pending_review'
                    AND (?3 OR status IN ('active','protected'))",params![parent_key,scope,!item.status.available()],|r|r.get(0))?;
                require(parent_id != raw && !parents.contains(&parent_id))?;
                parents.push(parent_id);
            }
            raw
        };
        let e = s.event(&id).ok_or(StoreError::Format)?;
        if let Some((source, persona)) = &s.subject.persona {
            if source == &id {
                require(
                    !s.shadow
                        && item.status.available()
                        && item.persona.as_ref() == Some(persona)
                        && !persona.name.trim().is_empty()
                        && persona
                            .probability
                            .as_f64()
                            .is_some_and(|p| (0.0..=1.0).contains(&p)),
                )?;
                persona_seen = true;
            }
        }
        let projection = item
            .projection
            .filter(|_| pending || item.status.available());
        let mut evidence = vec![id.clone()];
        if !pending {
            evidence.extend(parents.iter().cloned());
        }
        let (kind, basis) = archive::attribution(s, item, parents);
        require(
            e.scope == placed.scope
                && e.kind == kind
                && imports.insert(id)
                && e.speaker == archive::archive_speaker(&ns, item, &placed.mapped_actor)?
                && e.platform_time == item.source_time_ms
                && &e.text
                    == if projection.is_some() {
                        &item.text
                    } else {
                        &item.title
                    },
        )?;
        if let Some(kind) = projection {
            let catalog_id = format!("archive-{key}");
            let entry = first
                .get(&(&placed.scope, catalog_id.as_str()))
                .ok_or(StoreError::Format)?;
            require(
                entry.version == 1
                    && entry.kind == kind
                    && entry.basis == basis
                    // Older archives predate counters. A supplied counter must
                    // reproduce the original observation and carry no inference.
                    && (entry.language.is_none() || entry.language == archive::imported_language(item))
                    && entry.evidence == evidence
                    && entry.speaker == e.speaker
                    && entry.label == item.title
                    && entry.detail == item.text
                    && entry.media.as_ref().map(|m| &m.digest) == item.image.as_ref()
                    && entry
                        .media
                        .as_ref()
                        .is_some_and(|m| m.mime == archive::ORIGINAL_ONLY)
                        == original_only,
            )?;
            entries.insert(catalog_id);
        }
    }
    require(s.subject.persona.is_none() || persona_seen)?;
    for e in s.subject.events.values() {
        if matches!(
            e.kind,
            EventKind::Inherited { .. } | EventKind::Continued { .. }
        ) || e.id.starts_with("archive-reviewed/")
        {
            require(imports.contains(&e.id))?;
        }
    }
    for entry in s.subject.library.versions() {
        if matches!(
            entry.basis,
            LearningBasis::Inherited | LearningBasis::Continued
        ) || entry.id.starts_with("archive-")
        {
            require(entries.contains(&entry.id))?;
            if entry.version != 1 {
                // Research edits preserve the original count.
                let original = first
                    .get(&(&entry.scope, entry.id.as_str()))
                    .ok_or(StoreError::Format)?;
                require(
                    original.version == 1
                        && entry.basis == LearningBasis::ResearchEdit
                        && entry.language == original.language,
                )?;
            }
        }
    }
    verify_reviews(db, s)
}

fn verify_reviews(db: &Connection, s: &Snapshot) -> Result<()> {
    let invalid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM archive_reviews r JOIN archive_objects o ON o.event=r.event
        WHERE o.status<>'pending_review' OR r.scope<>o.scope OR r.version<>(SELECT count(*) FROM archive_review_history h WHERE h.event=r.event)
        OR r.version<>coalesce((SELECT max(h.version) FROM archive_review_history h WHERE h.event=r.event),0)
        OR r.projection_event IS NOT (SELECT h.verified_event FROM archive_review_history h WHERE h.event=r.event ORDER BY version DESC LIMIT 1))",[],|r|r.get(0))?;
    require(!invalid)?;
    let mut q=db.prepare("SELECT h.version,h.entry,h.verified_event,r.scope,r.event,o.key_hash,r.projection_event
        FROM archive_review_history h JOIN archive_reviews r ON r.event=h.event JOIN archive_objects o ON o.event=r.event")?;
    let mut cursor = q.query([])?;
    while let Some(r) = cursor.next()? {
        let entry: archive::ReviewEntry = serde_json::from_str(&r.get::<_, String>(1)?)?;
        let projected: Option<String> = r.get(2)?;
        let scope: Scope = serde_json::from_str(&r.get::<_, String>(3)?)?;
        let event: String = r.get(4)?;
        let key: String = r.get(5)?;
        let current: Option<String> = r.get(6)?;
        let expected = archive::digest(&(
            s.birth().life_id,
            &scope,
            &event,
            entry.version,
            entry.action,
            &entry.operator,
            entry.at,
            &entry.reason,
            &projected,
        ))?;
        require(
            i64::try_from(entry.version).ok() == Some(r.get::<_, i64>(0)?)
                && entry.version > 0
                && entry.receipt == expected
                && entry.at >= s.birth().at
                && entry.at <= s.committed_at
                && !entry.operator.trim().is_empty()
                && !entry.reason.trim().is_empty()
                && entry.reason.chars().count() <= 512
                && projected.is_some() == (entry.action != archive::ReviewAction::Revoke)
                && (entry.action != archive::ReviewAction::Import
                    || (entry.version == 1 && entry.operator == "system" && !s.is_shadow()))
                && projected.is_some() == (entry.version % 2 == 1),
        )?;
        if let Some(id) = &projected {
            require(
                id == &format!("archive-reviewed/{key}/{}", entry.version)
                    && (current == projected || governance::erased(db, &scope, id)?),
            )?;
        }
    }
    Ok(())
}
