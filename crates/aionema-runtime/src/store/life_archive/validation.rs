//! Validate native linkage, privacy boundaries and the absence of restored runnable work.
use super::*;
use crate::{EventKind, Receipt, Stage};
use serde_json::Value;

pub(super) fn hash(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(super) fn scopes(v: &Value, grants: &[Grant]) -> Result<()> {
    match v {
        Value::Array(values) => {
            for value in values {
                scopes(value, grants)?;
            }
        }
        Value::Object(object) => {
            if ["account", "audience", "conversation", "platform"]
                .iter()
                .all(|k| object.get(*k).is_some_and(Value::is_string))
            {
                let scope: Scope = serde_json::from_value(v.clone())?;
                require(grants.iter().any(|g| g.scope == scope))?;
            } else {
                for value in object.values() {
                    scopes(value, grants)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn media_ref(db: &Connection, scope: &Scope, m: &crate::MediaRef) -> Result<()> {
    let valid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM chat_media WHERE scope=?1 AND digest=?2 AND mime=?3 AND length(data)=?4)",
        params![serde_json::to_string(scope)?,m.digest,m.mime,i64::try_from(m.bytes).map_err(|_|StoreError::Format)?],|r|r.get(0))?;
    require(valid)
}

fn origins(db: &Connection, s: &Snapshot) -> Result<()> {
    let origin: Option<String> = db
        .query_row("SELECT lineage FROM archive_origin", [], |r| r.get(0))
        .optional()?;
    let origin = origin
        .as_deref()
        .map(serde_json::from_str::<archive::Lineage>)
        .transpose()?;
    let count: i64 = db.query_row("SELECT count(*) FROM continuity_registration", [], |r| {
        r.get(0)
    })?;
    require(
        s.shadow == (count == 1)
            && s.shadow
                == origin
                    .as_ref()
                    .is_some_and(|l| l.mode == archive::IdentityMode::Continue),
    )?;
    let mut expected_grants = s.birth().profile.grants.clone();
    let mut seen_inputs = BTreeSet::new();
    let mut seen_snapshots = BTreeSet::new();
    let mut advances = 0_i64;
    let mut last: Option<continuity::Advance> = None;
    let mut q=db.prepare("SELECT id,proposal,binding,input_hash,source_hash,snapshot_hash,receipt FROM continuity_advances ORDER BY id")?;
    let mut cur = q.query([])?;
    let registration = if s.shadow {
        let reg = continuity::registration(db)?;
        reg.validate()?;
        require(
            origin
                .as_ref()
                .is_some_and(|l| Some(&l.source) == reg.source_key().ok().as_ref()),
        )?;
        Some(reg)
    } else {
        None
    };
    while let Some(row) = cur.next()? {
        let reg = registration.as_ref().ok_or(StoreError::Format)?;
        let advance: continuity::Advance = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let binding: String = row.get(2)?;
        let input: String = row.get(3)?;
        let receipt: String = row.get(6)?;
        advances += 1;
        require(
            row.get::<_, i64>(0)? == advances
                && hash(&receipt)
                && hash(&input)
                && hash(&advance.source_sha256)
                && hash(&advance.snapshot_sha256)
                && advance.source_sha256 == row.get::<_, String>(4)?
                && advance.snapshot_sha256 == row.get::<_, String>(5)?
                && binding == archive::digest(&(&input, &advance.new_scopes))?
                && advance
                    .new_scopes
                    .iter()
                    .all(|sc| s.subject.grant(sc).is_some())
                && !advance.operator.trim().is_empty()
                && !advance.source_path.is_empty()
                && !advance.evidence.trim().is_empty(),
        )?;
        let batch: String = db.query_row(
            "SELECT batch_hash FROM archive_batches WHERE receipt=?1",
            [receipt],
            |r| r.get(0),
        )?;
        let mut original = advance.clone();
        original.new_scopes.clear();
        require(input == archive::digest(&(&original, &batch))?)?;
        if let Some(last) = &last {
            require(
                advance.watermark > last.watermark
                    || (advance.watermark == last.watermark
                        && advance.snapshot_sha256 == last.snapshot_sha256),
            )?;
        } else {
            require(
                advance.source_sha256 == reg.initial_sha256
                    && advance.operator == reg.operator
                    && advance.evidence == reg.evidence,
            )?;
        }
        if last
            .as_ref()
            .is_some_and(|prev| prev.watermark < advance.watermark)
        {
            require(
                !seen_inputs.contains(&advance.source_sha256)
                    && !seen_snapshots.contains(&advance.snapshot_sha256),
            )?;
        }
        seen_inputs.insert(advance.source_sha256.clone());
        seen_snapshots.insert(advance.snapshot_sha256.clone());
        expected_grants.extend(advance.new_scopes.iter().cloned().map(|scope| Grant {
            scope,
            can_send: false,
        }));
        last = Some(advance);
    }
    if s.shadow {
        let steps: i64 = db.query_row(
            "SELECT count(*) FROM journal WHERE operation='continue_archive'",
            [],
            |r| r.get(0),
        )?;
        require(steps == advances && s.grants() == expected_grants)?;
    }
    Ok(())
}

/// Receipts must follow the actual order of first-hand observations. Old
/// imports, withheld entries and simulated branch media cannot be promoted
/// to historical inference inputs by adding a row to the portable table.
fn picture_receipts(db: &Connection, head: &Snapshot) -> Result<BTreeSet<(String, String)>> {
    let mut originals = BTreeSet::new();
    let mut query = db.prepare(
        "SELECT v.event,v.scope,v.revision,v.at,j.at,j.operation
         FROM visual_origins v LEFT JOIN journal j ON j.revision=v.revision
         ORDER BY v.revision",
    )?;
    let mut rows = query.query([])?;
    let sources = visual::Sources::new(&head.subject);
    let mut observed = head
        .trace()
        .iter()
        .filter(|row| row.stage == Stage::Observed);
    let mut previous = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let event = head.event(&id).ok_or(StoreError::Format)?;
        let EventKind::Message {
            media: Some(media), ..
        } = &event.kind
        else {
            return Err(StoreError::Format);
        };
        let room = row.get::<_, String>(1)?;
        let trace = observed.find(|r| r.event == id).ok_or(StoreError::Format)?;
        let revision: i64 = row.get(2)?;
        require(
            !head.is_shadow()
                && head.lifecycle() != Lifecycle::Terminated
                && sources.valid_origin(event)
                && room == serde_json::to_string(&event.scope)?
                && revision > previous
                && revision <= head.revision()
                && row.get::<_, i64>(3)? == trace.at
                && row.get::<_, Option<i64>>(4)? == Some(trace.at)
                && matches!(
                    row.get::<_, Option<String>>(5)?.as_deref(),
                    Some("observe" | "chat_observe")
                ),
        )?;
        originals.insert((room, media.digest.clone()));
        previous = revision;
    }
    Ok(originals)
}

pub(super) fn verify(db: &Connection, head: &Snapshot) -> Result<()> {
    let (entries, minimum, maximum): (i64, Option<i64>, Option<i64>) = db.query_row(
        "SELECT count(*),min(revision),max(revision) FROM journal",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    require(entries == head.revision && minimum == Some(1) && maximum == Some(head.revision))?;
    let birth: (i64, String) = db.query_row(
        "SELECT at,operation FROM journal WHERE revision=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    require(
        birth.0 == head.birth().at
            && birth.1
                == if head.shadow {
                    "register_continuation"
                } else {
                    "birth"
                },
    )?;
    let invalid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM journal a JOIN journal b ON b.revision=a.revision-1 WHERE a.at<b.at) OR EXISTS(SELECT 1 FROM pragma_foreign_key_check)",[],|r|r.get(0))?;
    require(!invalid)?;
    let mut anchors = db.prepare("SELECT revision,state_hash FROM native_history")?;
    let mut cur = anchors.query([])?;
    let mut has_head = false;
    while let Some(row) = cur.next()? {
        let revision: i64 = row.get(0)?;
        require((1..=head.revision).contains(&revision) && hash(&row.get::<_, String>(1)?))?;
        has_head |= revision == head.revision;
    }
    require(has_head)?;
    let mut batches = db.prepare("SELECT receipt,batch_hash FROM archive_batches")?;
    let mut cur = batches.query([])?;
    while let Some(row) = cur.next()? {
        require(hash(&row.get::<_, String>(0)?) && hash(&row.get::<_, String>(1)?))?;
    }
    let invalid: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM journal WHERE revision>1 AND
        (operation IN ('birth','register_continuation') OR trim(operation)='' OR
        (?1 AND operation NOT IN ('continue_archive','review_archive_entry','erase_evidence')) OR
        (NOT ?1 AND operation='continue_archive')))",
        [head.shadow],
        |r| r.get(0),
    )?;
    require(!invalid)?;
    for table in ["erased_sources", "archive_message_sources"] {
        let q = format!("SELECT fingerprint FROM {table}");
        let mut q = db.prepare(&q)?;
        for row in q.query_map([], |r| r.get::<_, String>(0))? {
            require(hash(&row?))?;
        }
    }
    let references = media_references(head)?;
    let native = referenced_media(head, false)?;
    let mut originals = picture_receipts(db, head)?;
    let mut q = db.prepare("SELECT scope,digest,mime,data FROM chat_media")?;
    let mut cur = q.query([])?;
    while let Some(row) = cur.next()? {
        let room = row.get::<_, String>(0)?;
        let scope: Scope = serde_json::from_str(&room)?;
        let bytes = row.get_ref(3)?.as_blob().map_err(|_| StoreError::Format)?;
        let key = (room, row.get::<_, String>(1)?);
        // Keep the stricter live-chat bounds if any native source also
        // references these bytes, even when a historical copy exists.
        let mime = row.get::<_, String>(2)?;
        let media = if mime == archive::ORIGINAL_ONLY {
            require(!native.contains(&key))?;
            crate::MediaRef {
                mime: mime.clone(),
                ..archive::validate_original(bytes)?
            }
        } else if native.contains(&key) {
            chat::inspect(bytes)?
        } else {
            archive::validate_image(bytes)?
        };
        require(
            head.subject.grant(&scope).is_some()
                && references.contains(&key)
                && media.digest == key.1
                && media.mime == mime
                && (!originals.remove(&key) || crate::provider::tasks::supports_task_image(bytes)),
        )?;
    }
    require(originals.is_empty())?;
    snapshot::verify(db, head, head)?;
    if head.subject.continuation.is_some() {
        require(!head.is_shadow() && head.lifecycle() != Lifecycle::Terminated)?;
        personality::continuation::validate(&head.subject)?;
    }
    let mut q = db.prepare("SELECT revision,snapshot FROM checkpoints")?;
    let mut cur = q.query([])?;
    while let Some(row) = cur.next()? {
        let encoded: String = row.get(1)?;
        let older = Ledger::decode(&encoded)?;
        require(
            older.revision == row.get::<_, i64>(0)? && serde_json::to_string(&older)? == encoded,
        )?;
        require(older.subject.continuation.is_none())?;
        snapshot::verify(db, &older, head)?;
    }
    projections::verify(db, head)?;
    origins(db, head)?;
    let mut q = db.prepare("SELECT question,status FROM deliveries")?;
    for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, encoded) = row?;
        let status: DeliveryStatus = serde_json::from_str(&encoded)?;
        require(!head.shadow && head.event(&id).is_some())?;
        let receipt = head
            .trace()
            .iter()
            .rev()
            .filter(|row| row.event == id)
            .find_map(|r| match &r.stage {
                Stage::Receipt(receipt) => Some(receipt),
                _ => None,
            });
        require(match status {
            DeliveryStatus::Delivered(value) => receipt == Some(&Receipt::Delivered(value)),
            DeliveryStatus::Rejected(value) => receipt == Some(&Receipt::Rejected(value)),
            DeliveryStatus::Uncertain => {
                matches!(receipt, None | Some(Receipt::Unknown))
                    && head
                        .trace()
                        .iter()
                        .any(|r| r.event == id && r.stage == Stage::Dispatching)
            }
            DeliveryStatus::Suppressed => receipt.is_none(),
        })?;
    }
    reflections::verify(db, head)?;
    let mut q = db.prepare("SELECT event,scope,fingerprint FROM platform_ingress")?;
    let mut cur = q.query([])?;
    while let Some(r) = cur.next()? {
        let scope: Scope = serde_json::from_str(&r.get::<_, String>(1)?)?;
        require(
            head.event(&r.get::<_, String>(0)?)
                .is_some_and(|e| e.scope == scope && matches!(e.kind, EventKind::Message { .. }))
                && hash(&r.get::<_, String>(2)?.to_ascii_lowercase()),
        )?;
    }
    let life = head.birth().life_id.to_string();
    let mut q = db.prepare("SELECT life,version,record FROM model_changes ORDER BY version")?;
    let mut cur = q.query([])?;
    let mut version = 0;
    while let Some(r) = cur.next()? {
        version += 1;
        let change: binding::Change = serde_json::from_str(&r.get::<_, String>(2)?)?;
        require(
            r.get::<_, String>(0)? == life
                && change.version == version
                && change.version == r.get::<_, i64>(1)?
                && change.at <= head.committed_at,
        )?;
    }
    require(version == head.global_model_binding().version)?;
    Ok(())
}

pub(super) fn media_references(state: &Snapshot) -> Result<BTreeSet<(String, String)>> {
    referenced_media(state, true)
}

fn referenced_media(
    state: &Snapshot,
    include_archives: bool,
) -> Result<BTreeSet<(String, String)>> {
    let messages = state.subject.events.values().filter_map(|e| match &e.kind {
        EventKind::Message { media: Some(m), .. } => Some((&e.scope, m)),
        _ => None,
    });
    let items = state
        .subject
        .library
        .versions()
        .filter(|v| include_archives || !v.id.starts_with("archive-"))
        .filter_map(|v| Some((&v.scope, v.media.as_ref()?)));
    messages
        .chain(state.subject.output_images())
        .chain(items)
        .map(|(scope, media)| Ok((serde_json::to_string(scope)?, media.digest.clone())))
        .collect()
}
