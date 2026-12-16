//! Store restricted retrieval metadata. Text, vectors and model prompts are
//! absent. Re-resolve every displayed label and every delivery dependency.
use super::{search::ReadMeta, *};
use crate::{Queued, Stage, dialogue::Transcript};
use serde_json::{Value, json};

pub(super) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS lm_reads(
        event TEXT NOT NULL,mode TEXT NOT NULL CHECK(mode IN ('automatic','tool')),
        partition TEXT NOT NULL REFERENCES lm_views(partition) ON DELETE CASCADE,
        at INTEGER NOT NULL,digest TEXT NOT NULL,payload TEXT NOT NULL,
        PRIMARY KEY(event,mode));
        CREATE INDEX IF NOT EXISTS lm_reads_source ON lm_reads(partition,at);
        CREATE TABLE IF NOT EXISTS lm_citations(
            event TEXT NOT NULL,mode TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,
            PRIMARY KEY(event,mode,id,version),
            FOREIGN KEY(event,mode) REFERENCES lm_reads ON DELETE CASCADE) WITHOUT ROWID;",
    )?;
    Ok(())
}
pub(super) fn clear(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM lm_reads", [])?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    trace: RecallTrace,
    meta: ReadMeta,
}

pub(super) fn fingerprint(d: &Document) -> Result<String> {
    // Accessibility changes with time without changing evidence.
    archive::digest(&(
        &d.record,
        d.origin,
        &d.claim,
        d.commitment,
        &d.group,
        d.shared,
        &d.imported,
    ))
}

pub(super) fn dense_proof(db: &Connection, p: &Partition, event: &str) -> Result<Option<String>> {
    let stamp:Option<(i64,String,i64,String)>=db.query_row(
        "SELECT g.generation,g.serial,g.epoch,q.ticket FROM lm_dense_grants g JOIN lm_dense_questions q USING(generation)
         WHERE g.part=?1 AND q.event=?2 AND g.paused=0 AND g.failed=0",
        params![serde_json::to_string(p)?,event],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    stamp.as_ref().map(archive::digest).transpose()
}

pub(super) fn valid(
    db: &Connection,
    state: &Snapshot,
    a: &Authority,
    meta: &ReadMeta,
    approved: Option<&network::Records>,
) -> Result<bool> {
    let scope = &a.partition.scope;
    if a.partition != partition(state, scope)
        || state.lifecycle == Lifecycle::Terminated
        || !state
            .source_access(scope)
            .is_ok_and(|v| v.mode == access::Mode::Active && v.version as u64 == a.authorization)
        || state.event(&meta.event).is_none_or(|e| e.scope != *scope)
        || state.subject.withdrawn(&meta.event)
        || state.subject.social.holds.contains_key(&meta.event)
        || state.subject.social.superseded.contains_key(&meta.event)
        || search::recipient(db, state, scope)? != a.recipient
    {
        return Ok(false);
    }
    if meta
        .set_ranker
        .as_ref()
        .is_some_and(|r| r.applies() && !r.current(db, state))
    {
        return Ok(false);
    }
    if let Some(basis) = &meta.visual {
        if !visual::turn_basis_valid(db, state, scope, basis, &meta.event)? {
            return Ok(false);
        }
    }
    if meta.dense.is_some() && meta.dense != dense_proof(db, &a.partition, &meta.event)? {
        return Ok(false);
    }
    if meta.proofs.is_empty() && meta.selected_lines.is_empty() {
        return Ok(true);
    }
    let view = Transcript::new(&state.subject, scope, Some(&meta.event));
    if meta
        .selected_lines
        .iter()
        .any(|proof| !proof.current(state, &view, scope, meta.known_at))
    {
        return Ok(false);
    }
    if meta.proofs.is_empty() {
        return Ok(true);
    }
    let loaded;
    let docs = if let Some(view) = approved {
        view
    } else {
        loaded = storage::read(db, state, scope)?;
        &loaded
    };
    for (key, stamp) in &meta.proofs {
        let Some(d) = docs.get(key) else {
            return Ok(false);
        };
        if fingerprint(d)? != *stamp
            || !d.enabled(state)
            || d.record.sequence > a.watermark
            || d.record.evidence.iter().any(|e| {
                if e.direction == Direction::Delivery && d.origin != Origin::Unconfirmed {
                    !view.contains(&crate::LineRef {
                        event: e.event.clone(),
                        from_subject: true,
                    })
                } else {
                    !view.has_source(&e.event)
                }
            })
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn read(
    db: &Connection,
    partition: &Partition,
    event: &str,
) -> Result<Vec<(String, String, Entry)>> {
    let mut stmt = db.prepare(
        "SELECT mode,digest,payload FROM lm_reads WHERE event=?1 AND partition=?2 ORDER BY mode",
    )?;
    let mut rows = stmt.query(params![event, serde_json::to_string(partition)?])?;
    let mut results = vec![];
    while let Some(row) = rows.next()? {
        let text: String = row.get(2)?;
        let digest: String = row.get(1)?;
        if archive::sha(text.as_bytes()) != digest {
            return Err(StoreError::Format);
        }
        let data: Entry = serde_json::from_str(&text)?;
        if data.meta.event != event || data.trace.authority.partition != *partition {
            return Err(StoreError::Format);
        }
        results.push((row.get(0)?, digest, data));
    }
    Ok(results)
}

fn attach(
    db: &Connection,
    state: &mut Snapshot,
    id: &str,
    turn: &TurnRecall,
    mode: &str,
) -> Result<()> {
    let Some(i) = state.subject.trace.iter().rposition(|t| {
        t.event == id
            && matches!(
                t.stage,
                Stage::Decision {
                    model_call: Some(_),
                    ..
                }
            )
    }) else {
        return Ok(());
    };
    let a = &turn.trace.authority;
    if turn.meta.event != id {
        return Err(StoreError::Stale);
    }
    // A zero-hit decision has no derived rows to bind. An unavailable
    // projection cannot suppress the external planner's choice.
    let docs = if turn.meta.proofs.is_empty() {
        network::Records::new()
    } else {
        storage::read(db, state, &a.partition.scope)?
    };
    let mut events = vec![];
    let mut answers = vec![];
    let mut catalog = vec![];
    for proof in &turn.meta.selected_lines {
        if !events.contains(&proof.line.event) {
            events.push(proof.line.event.clone());
        }
        if proof.line.from_subject {
            answers.push(proof.line.event.clone());
        }
    }
    for (key, hash) in &turn.meta.proofs {
        let doc = docs.get(key).ok_or(StoreError::Stale)?;
        if fingerprint(doc)? != *hash {
            return Err(StoreError::Stale);
        }
        if let Some(id) = &doc.catalog {
            catalog.push(id.clone());
        }
        if doc.origin == Origin::Fact {
            catalog.push(format!("fact:{}", doc.record.title));
        }
        for e in &doc.record.evidence {
            if !events.contains(&e.event) {
                events.push(e.event.clone());
            }
            if e.direction == Direction::Delivery
                && doc.origin != Origin::Unconfirmed
                && !answers.contains(&e.event)
            {
                answers.push(e.event.clone());
            }
        }
    }
    let mut entry = Entry {
        meta: turn.meta.clone(),
        trace: turn.trace.clone(),
    };
    // Observations are detachable local metadata. They are never part of
    // the evidence digest or a provider's or sender's authorization.
    let observation = if entry.meta.set_ranker.as_ref().is_some_and(|r| !r.applies()) {
        entry.meta.personality_observed = 0;
        entry.meta.set_ranker.take()
    } else {
        None
    };
    let text = serde_json::to_string(&entry)?;
    let digest = archive::sha(text.as_bytes());
    let row = &mut state.subject.trace[i];
    let mut at = row.context_evidence_count.unwrap_or(row.evidence.len());
    for event in &events {
        if let Some(pos) = row.evidence.iter().position(|v| v == event) {
            if pos < at {
                continue;
            }
            row.evidence.remove(pos);
        }
        row.evidence.insert(at, event.clone());
        at += 1;
    }
    if row.context_evidence_count.is_some() {
        row.context_evidence_count = Some(at);
    }
    for source in catalog {
        if !row.catalog_inputs.contains(&source) {
            row.catalog_inputs.push(source);
        }
    }
    for answer in &answers {
        if !row.reply_evidence.contains(answer) {
            row.reply_evidence.push(answer.clone());
        }
    }
    if let Some(q) = state.subject.outbox.get_mut(id) {
        if !events.is_empty() {
            q.recall_proofs.push(digest.clone());
        }
        for source in events {
            if !q.evidence.contains(&source) {
                q.evidence.push(source);
            }
        }
        for answer in answers {
            if !q.recalled_answers.contains(&answer) {
                q.recalled_answers.push(answer);
            }
        }
    }
    db.execute(
        "INSERT INTO lm_reads VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            id,
            mode,
            serde_json::to_string(&a.partition)?,
            row.at,
            digest,
            text
        ],
    )?;
    if let Some(view) = observation.filter(|v| v.current(db, state)) {
        let _ = db.execute(
            "INSERT OR REPLACE INTO lm_rank_observations VALUES(?1,?2,?3,?4)",
            params![
                id,
                mode,
                serde_json::to_string(&a.partition)?,
                serde_json::to_string(&view)?
            ],
        );
    }
    // Keep unacknowledged decisions until they can be checked at handoff.
    let protected: Vec<_> = state.subject.outbox.keys().collect();
    db.execute(
        "DELETE FROM lm_reads WHERE event IN (
        SELECT event FROM lm_reads GROUP BY event ORDER BY max(rowid) DESC LIMIT -1 OFFSET 256)
        AND event NOT IN (SELECT value FROM json_each(?1))",
        [serde_json::to_string(&protected)?],
    )?;
    Ok(())
}
pub(in crate::store) fn record_tool(
    db: &Connection,
    state: &mut Snapshot,
    id: &str,
    turn: &TurnRecall,
) -> Result<()> {
    attach(db, state, id, turn, "tool")
}
pub(in crate::store) fn record_auto(
    db: &Connection,
    state: &mut Snapshot,
    id: &str,
    turn: &TurnRecall,
) -> Result<()> {
    attach(db, state, id, turn, "automatic")
}

pub(in crate::store) fn delivery_current(
    db: &Connection,
    state: &Snapshot,
    q: &Queued,
    _at: i64,
) -> Result<bool> {
    if q.recall_proofs.is_empty() {
        return Ok(true);
    }
    let p = partition(state, &q.action.scope);
    let entries = read(db, &p, &q.action.question)?;
    for proof in &q.recall_proofs {
        let Some((_, _, e)) = entries.iter().find(|(_, digest, _)| digest == proof) else {
            return Ok(false);
        };
        if !valid(db, state, &e.trace.authority, &e.meta, None)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn retire(
    db: &Connection,
    s: &Snapshot,
    p: &Partition,
    docs: &network::Records,
    allowed: bool,
) -> Result<()> {
    let partition = serde_json::to_string(p)?;
    if !allowed || s.source_access(&p.scope)?.mode != access::Mode::Active {
        db.execute("DELETE FROM lm_reads WHERE partition=?1", [partition])?;
        return Ok(());
    }
    if capacity::exists(db, "lm_rank_observations")? {
        let mut stmt =
            db.prepare("SELECT event,mode,record FROM lm_rank_observations WHERE partition=?1")?;
        let rows = stmt
            .query_map([&partition], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (event, mode, text) in rows {
            let valid = serde_json::from_str::<rank_policy::Audit>(&text).is_ok_and(|v| {
                v.current(db, s)
                    && v.observed.iter().all(|(k, h)| {
                        docs.get(k).is_some_and(|d| {
                            d.enabled(s) && fingerprint(d).as_ref().ok() == Some(h)
                        })
                    })
            });
            if !valid {
                db.execute(
                    "DELETE FROM lm_rank_observations WHERE event=?1 AND mode=?2",
                    params![event, mode],
                )?;
            }
        }
    }
    let selected_view = std::cell::OnceCell::new();
    let mut list = db.prepare("SELECT event,mode,payload FROM lm_reads WHERE partition=?1")?;
    let mut drop_rows = Vec::new();
    let mut rows = list.query([&partition])?;
    while let Some(row) = rows.next()? {
        let event: String = row.get(0)?;
        let payload: String = row.get(2)?;
        let invalid = serde_json::from_str::<Entry>(&payload).map_or(true, |e| {
            e.meta.event != event
                || s.event(&event).is_none()
                || s.subject.withdrawn(&event)
                || s.subject.social.holds.contains_key(&event)
                || s.subject.social.superseded.contains_key(&event)
                || e.trace.authority.authorization
                    != s.source_access(&p.scope)
                        .map(|v| v.version as u64)
                        .unwrap_or_default()
                || e.meta.proofs.iter().any(|(key, hash)| {
                    docs.get(key)
                        .is_none_or(|d| !d.enabled(s) || fingerprint(d).as_ref().ok() != Some(hash))
                })
                || (!e.meta.selected_lines.is_empty() && {
                    // A single current-scope projection suffices for cleanup.
                    // Exact prefix and content are checked again at use time.
                    let view =
                        selected_view.get_or_init(|| Transcript::new(&s.subject, &p.scope, None));
                    e.meta
                        .selected_lines
                        .iter()
                        .any(|proof| !view.contains(&proof.line))
                })
                || e.meta.topics.iter().any(|id| s.event(id).is_none())
        });
        if invalid {
            drop_rows.push((event, row.get::<_, String>(1)?));
        }
    }
    drop(rows);
    for (event, mode) in drop_rows {
        db.execute(
            "DELETE FROM lm_reads WHERE event=?1 AND mode=?2",
            params![event, mode],
        )?;
    }
    Ok(())
}

/// A citation is a mention only after confirmed delivery, in this prefix,
/// to this audience. Do not start the cooldown at planning or injection.
pub(super) fn mentions(
    db: &Connection,
    state: &Snapshot,
    authority: &Authority,
    view: &Transcript<'_>,
    docs: &network::Records,
    now: i64,
) -> Result<BTreeMap<RecordRef, i64>> {
    let partition = &authority.partition;
    let mut stmt = db.prepare(
        "SELECT c.event,c.mode,c.id,c.version FROM lm_citations c JOIN lm_reads r USING(event,mode)
            JOIN deliveries d ON d.question=r.event
            WHERE r.partition=?1 AND json_type(d.status,'$.delivered')='text'",
    )?;
    let mut rows = stmt.query([serde_json::to_string(partition)?])?;
    let mut citations = BTreeMap::<String, Vec<(String, RecordRef)>>::new();
    while let Some(row) = rows.next()? {
        let version = row
            .get::<_, String>(3)?
            .parse()
            .map_err(|_| StoreError::Format)?;
        let key = RecordRef {
            id: row.get(2)?,
            version,
        };
        if docs.contains_key(&key) {
            citations
                .entry(row.get(0)?)
                .or_default()
                .push((row.get(1)?, key));
        }
    }
    let mut last = BTreeMap::new();
    if citations.is_empty() {
        return Ok(last);
    }
    let presentation = search::presentation(db, state, &partition.scope)?;
    for (line, at, _) in view.recent_text() {
        // Both the cooldown and the softer repeat penalty end within a day.
        if now.saturating_sub(at) >= 86_400_000 {
            break;
        }
        if !line.from_subject || at > now {
            continue;
        }
        let Some(cited) = citations.remove(&line.event) else {
            continue;
        };
        for (mode, _, entry) in read(db, partition, &line.event)? {
            let prior = &entry.trace.authority;
            if prior.authorization != authority.authorization
                || (prior.recipient != authority.recipient
                    && entry.meta.presentation.as_ref() != Some(&presentation))
                || prior.purpose != authority.purpose
                || prior.watermark >= authority.watermark
            {
                continue;
            }
            for (source, key) in &cited {
                if source != &mode
                    || last.contains_key(key)
                    || !entry
                        .trace
                        .candidates
                        .iter()
                        .any(|c| c.injected && c.key == *key)
                {
                    continue;
                }
                if entry.meta.pictures.contains(key) {
                    if let Some(basis) = &entry.meta.visual {
                        if visual::basis_valid(db, state, &partition.scope, basis)? {
                            last.insert(key.clone(), at);
                        }
                    }
                    continue;
                }
                let stamp = fingerprint(&docs[key])?;
                if entry
                    .meta
                    .proofs
                    .iter()
                    .any(|(k, h)| k == key && h == &stamp)
                {
                    last.insert(key.clone(), at);
                }
            }
        }
        if citations.is_empty() {
            break;
        }
    }
    Ok(last)
}

pub(in crate::store) fn cite(
    db: &Connection,
    s: &Snapshot,
    id: &str,
    keys: &[RecordRef],
) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let Some(event) = s.event(id) else {
        return Ok(());
    };
    let p = partition(s, &event.scope);
    for (mode, _, e) in read(db, &p, id)? {
        for key in keys {
            if e.trace
                .candidates
                .iter()
                .any(|candidate| candidate.key == *key && candidate.injected)
            {
                db.execute(
                    "INSERT OR IGNORE INTO lm_citations VALUES(?1,?2,?3,?4)",
                    params![id, mode, key.id, key.version.to_string()],
                )?;
            }
        }
    }
    Ok(())
}

pub(in crate::store) fn report(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    id: &str,
) -> Result<Value> {
    let p = partition(s, scope);
    let entries = read(db, &p, id)?;
    if entries.is_empty() {
        return Ok(json!([]));
    }
    let docs = capacity::documents(db, s, scope)?;
    let mut out = vec![];
    let view = Transcript::new(&s.subject, scope, None);
    for (mode, _, e) in entries {
        let trace = e.trace;
        let meta = e.meta;
        if !valid(db, s, &trace.authority, &meta, Some(&docs))? {
            continue;
        }
        let detached:Option<rank_policy::Audit>=db.query_row(
            "SELECT record FROM lm_rank_observations WHERE event=?1 AND mode=?2 AND partition=?3",
            params![id,mode,serde_json::to_string(&p)?],|row|row.get::<_,String>(0))
            .ok().and_then(|raw|serde_json::from_str(&raw).ok());
        let ordering = meta.set_ranker.as_ref().or(detached.as_ref()).filter(|v| {
            v.current(db, s)
                && v.observed.iter().all(|(key, hash)| {
                    docs.get(key).is_some_and(|d| {
                        d.enabled(s)
                            && fingerprint(d).as_ref().ok() == Some(hash)
                            && d.record
                                .evidence
                                .iter()
                                .all(|ev| view.has_source(&ev.event))
                    })
                })
        });
        let mut candidates = vec![];
        for c in trace.candidates {
            if meta.pictures.contains(&c.key) {
                let cited=db.query_row("SELECT EXISTS(SELECT 1 FROM lm_citations WHERE event=?1 AND mode=?2 AND id=?3 AND version=?4)",
                    params![id,mode,c.key.id,c.key.version.to_string()],|r|r.get::<_,bool>(0))?;
                candidates.push(json!({"title":"","kind":"expressive","version":c.key.version,"base":c.base,
                    "personality_delta":c.personality_delta,"score":c.score,"ranks":c.ranks,"injected":c.injected,
                    "cited":cited,"paths":0,"excluded":null}));
                continue;
            }
            let Some(d) = docs.get(&c.key).filter(|d| d.enabled(s)) else {
                continue;
            };
            let r = &d.record;
            let title = if matches!(
                d.origin,
                Origin::Message
                    | Origin::Episode
                    | Origin::Review
                    | Origin::Decision
                    | Origin::Delivered
                    | Origin::Unconfirmed
            ) || r.title == r.body
                || r.evidence
                    .iter()
                    .any(|e| s.event(&e.event).is_some_and(|ev| ev.text == r.title))
            {
                ""
            } else {
                r.title.as_str()
            };
            let exclusion = meta
                .excluded
                .iter()
                .find(|(k, _)| *k == c.key)
                .map(|(_, v)| v);
            let cited=db.query_row("SELECT EXISTS(SELECT 1 FROM lm_citations WHERE event=?1 AND mode=?2 AND id=?3 AND version=?4)",
                params![id,mode,c.key.id,c.key.version.to_string()],|r|r.get::<_,bool>(0))?;
            let position = ordering
                .and_then(|order| order.order.iter().position(|key| key == &c.key))
                .map(|i| i + 1);
            candidates.push(json!({"set_position":position,"title":title.chars().take(80).collect::<String>(),"kind":r.kind,
                "version":c.key.version,"base":c.base,"personality_delta":c.personality_delta,
                "score":c.score,"ranks":c.ranks,"injected":c.injected,"cited":cited,"paths":c.paths.len(),"excluded":exclusion}));
        }
        let topics: Vec<_> = meta
            .topics
            .iter()
            .filter(|key| view.has_source(key))
            .filter_map(|key| s.event(key))
            .filter(|ev| ev.scope == *scope)
            .map(|ev| if ev.id == id { "current" } else { "prior" })
            .collect();
        out.push(
            json!({"mode":mode,"trigger":trace.trigger,"operation":trace.operation,
            "personality_adjusted":meta.personality_adjusted,
            "personality_observed":ordering.filter(|r|r.mode==rank_policy::Setting::Observe && r.fallback.is_none()).map_or(0,|r|r.candidates),
            "set_ranker":ordering.map(rank_policy::Audit::view),
            "topics":topics,"channels":trace.channels,"candidates":candidates,"empty":trace.empty,
            "tokens":trace.tokens,"elapsed_ms":trace.elapsed_ms,"filtered":meta.filtered,
            "duplicates":meta.duplicates,"recall":meta.recall}),
        );
    }
    Ok(Value::Array(out))
}
