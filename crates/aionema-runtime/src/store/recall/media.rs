//! Ephemeral visual projections. Only a host that has revalidated the source
//! and the exact visual grant may use them. No text index job, portable
//! snapshot, generic tool or embedding service receives this workspace view.
use super::*;
use crate::{Stage, store::visual::VisualItem};
use std::collections::{BTreeSet, HashMap};

/// Project a single already authorized visual observation. A caller admitting
/// this to visual planning must keep the original VisualBasis (including its
/// grant generation) and recheck it at settlement and handoff. This pure
/// conversion alone cannot confer permission or verify receipt time.
pub fn memory_record(
    item: &VisualItem,
    partition: &Partition,
    sequence: u64,
) -> Option<MemoryRecord> {
    if item.scope != partition.scope
        || item.source_revision <= 0
        || item.picture.validate().is_err()
    {
        return None;
    }
    let indexed = item.picture.index_text();
    if aionema_memory::knowledge::confidential(&item.caption)
        || aionema_memory::knowledge::confidential(&indexed)
    {
        return None;
    }
    let key = RecordRef {
        id: format!(
            "picture-{}",
            archive::digest(&(&item.event, item.source_revision)).ok()?
        ),
        version: item.version,
    };
    let mut evidence = EvidenceRef::new(&item.event, Direction::Media, item.source_revision as u64);
    evidence.media_sha256 = Some(item.digest.clone());
    if item.version > 1 {
        evidence.amendment = Some(key.clone());
    }
    let mut body = item.picture.description.clone();
    if !item.picture.ocr.is_empty() {
        body.push_str("\nOCR · ");
        body.push_str(&item.picture.ocr);
    }
    if !item.picture.tags.is_empty() {
        body.push_str("\n#");
        body.push_str(&item.picture.tags.join(" #"));
    }
    if !item.caption.trim().is_empty() {
        body.push_str("\nCaption · ");
        body.push_str(&item.caption);
    }
    let when = Period {
        from: item.at,
        until: None,
    };
    let record = MemoryRecord {
        schema: CONTRACT,
        partition: partition.clone(),
        key,
        kind: MemoryKind::Expressive,
        title: item.picture.category.clone(),
        body,
        participants: vec![],
        claimant: None,
        subject: None,
        evidence: vec![evidence],
        parents: vec![],
        provenance: if item.version == 1 {
            Provenance::VisualDescription
        } else {
            Provenance::ResearchEdit
        },
        confidence: if item.picture.uncertain.is_empty() {
            7000
        } else {
            5000
        },
        importance: 5000,
        valid: Some(when),
        known: when,
        sequence,
        status: Status::Current,
    };
    record.validate().ok()?;
    Some(record)
}

/// A grant reset or a new description can occur without a journal revision.
/// Return only an opaque change token, never the grant or service identifiers.
pub(super) fn token(
    tx: &Transaction<'_>,
    state: &Snapshot,
    scope: &Scope,
    generation: Option<&str>,
    at: i64,
) -> Result<Option<String>> {
    let Some(generation) = generation else {
        return Ok(None);
    };
    if !visual::room_allowed(tx, state, generation, scope, at)? {
        return Ok(None);
    }
    let watermark: (i64, i64, i64) = tx.query_row(
        "SELECT count(*),coalesce(max(revision),0),coalesce(sum(version),0) FROM visual_sources
         WHERE generation=?1 AND scope=?2 AND picture IS NOT NULL AND revision<=?3",
        params![generation, serde_json::to_string(scope)?, state.revision],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(Some(archive::digest(&(
        state.birth().life_id,
        scope,
        generation,
        watermark,
    ))?))
}

impl Ledger {
    pub fn workspace_media_token(
        &self,
        scope: &Scope,
        generation: Option<&str>,
        clock: &impl Clock,
    ) -> Result<Option<String>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let result = token(
            &tx,
            &state,
            scope,
            generation,
            clock.now().max(state.committed_at),
        )?;
        tx.commit()?;
        Ok(result)
    }
}

/// A visual generation authorizes a particular scope and source history.
/// Even a digest on an ordinary catalog row needs a matching live observation
/// before it can become a media vertex or appear in this workspace.
pub(super) fn extend(
    tx: &Transaction<'_>,
    state: &Snapshot,
    p: &Partition,
    generation: Option<&str>,
    at: i64,
    history: bool,
    docs: &mut network::Records,
) -> Result<()> {
    let mut available = HashMap::new();
    if let Some(generation) = generation {
        let order: HashMap<_, _> = state
            .trace()
            .iter()
            .enumerate()
            .filter(|(_, r)| r.stage == Stage::Observed)
            .map(|(i, r)| (r.event.as_str(), i as u64 + 1))
            .collect();
        visual::visit_workspace(tx, state, generation, &p.scope, at, |mut item| {
            let Some(&sequence) = order.get(item.event.as_str()) else {
                return Ok(());
            };
            let Some(source) = state.event(&item.event) else {
                return Ok(());
            };
            let entries = visual::edits::approved_history(tx, &item)?;
            let version = item.version;
            let mut next = None;
            for entry in entries.into_iter().rev() {
                let until = next.replace(entry.at);
                if !history && entry.version != version {
                    break;
                }
                item.version = entry.version;
                item.picture = entry.picture;
                let Some(mut record) = memory_record(&item, p, sequence) else {
                    if entry.version == version {
                        return Ok(());
                    }
                    continue;
                };
                record.known.from = entry.at;
                if let Some(time) = source.platform_time {
                    record.valid = Some(Period {
                        from: time,
                        until: None,
                    });
                }
                if let Some(end) = until {
                    record.status = Status::Superseded;
                    record.known.until = Some(end.max(entry.at.saturating_add(1)));
                } else {
                    available.insert(item.event.clone(), (item.digest.clone(), item.evidence()));
                }
                if !source.speaker.is_empty() {
                    record.participants.push(source.speaker.clone());
                }
                record.validate().map_err(|_| StoreError::Format)?;
                docs.insert(record.key.clone(), Document::new(record, Origin::Picture));
            }
            Ok(())
        })?;
    }
    // A prior release could have recorded a delivered answer containing
    // OCR. Do not recover it through an old review or quoted reply after a
    // source was retired, corrected, or removed from the current grant.
    let mut blocked = BTreeSet::new();
    for row in state.trace() {
        if matches!(row.stage, Stage::Decision { .. })
            && (row.picture_evidence.iter().any(|picture| {
                available
                    .get(&picture.event)
                    .is_none_or(|(_, active)| active != picture)
            }) || row
                .reply_evidence
                .iter()
                .any(|id| blocked.contains(id.as_str())))
        {
            blocked.insert(row.event.as_str());
        }
    }
    docs.retain(|_, d| {
        d.origin == Origin::Picture
            || d.record.evidence.iter().all(|e| {
                e.direction != Direction::Media
                    && !(matches!(e.direction, Direction::Decision | Direction::Delivery)
                        && blocked.contains(e.event.as_str()))
                    && e.media_sha256.as_ref().is_none_or(|digest| {
                        available
                            .get(&e.event)
                            .is_some_and(|(active, _)| active == digest)
                    })
            })
    });
    Ok(())
}

pub(super) fn edges(docs: &network::Records) -> Result<Vec<graph::Edge>> {
    let mut result = Vec::new();
    for doc in docs.values().filter(|d| d.origin == Origin::Picture) {
        let r = &doc.record;
        result.extend(graph::project(r).map_err(|_| StoreError::Format)?);
        if r.key.version > 1 {
            let mut prior = r.key.clone();
            prior.version -= 1;
            if docs.contains_key(&prior) {
                result.push(
                    graph::Edge::new(
                        r,
                        graph::Node::Record(r.key.clone()),
                        graph::Relation::Corrects,
                        graph::Node::Record(prior),
                    )
                    .map_err(|_| StoreError::Format)?,
                );
            }
        }
    }
    Ok(result)
}

pub(super) fn search(
    db: &Connection,
    p: &Partition,
    docs: &network::Records,
    approved: &BTreeSet<RecordRef>,
    query: &str,
) -> Result<Vec<RecordRef>> {
    let (pictures, regular): (BTreeSet<_>, BTreeSet<_>) = approved
        .iter()
        .cloned()
        .partition(|key| docs[key].origin == Origin::Picture);
    let mut hits = capacity::sparse(db, p, query, &regular, regular.len());
    if !pictures.is_empty() {
        let scratch = Connection::open_in_memory()?;
        scratch.pragma_update(None, "temp_store", "MEMORY")?;
        sparse::prepare(&scratch)?;
        let tx = scratch.unchecked_transaction()?;
        for key in &pictures {
            let mut projection = docs[key].record.clone();
            if let Some(digest) = &projection.evidence[0].media_sha256 {
                projection.title.push('\n');
                projection.title.push_str(digest);
            }
            sparse::upsert(&tx, &projection)?;
        }
        tx.commit()?;
        hits.extend(sparse::search(
            &scratch,
            p,
            query,
            &pictures,
            pictures.len(),
        )?);
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(a.key.id.cmp(&b.key.id))
                .then(b.key.version.cmp(&a.key.version))
        });
    }
    Ok(hits.into_iter().map(|hit| hit.key).collect())
}
