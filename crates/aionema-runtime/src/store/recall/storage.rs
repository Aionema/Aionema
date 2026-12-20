//! Native long-term derivatives are updated atomically with the ledger head.
//! IDs and source pointers bind complete versions. Jobs contain no source text.
use super::*;

fn prepare_views(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS lm_views(
            partition TEXT PRIMARY KEY, life TEXT NOT NULL REFERENCES ledger_head(life) ON DELETE CASCADE,
            generation INTEGER NOT NULL, authorization INTEGER NOT NULL, revision INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS lm_records(
            partition TEXT NOT NULL REFERENCES lm_views(partition) ON DELETE CASCADE,
            id TEXT NOT NULL, version TEXT NOT NULL, kind TEXT NOT NULL,
            seq INTEGER NOT NULL, recorded_at INTEGER NOT NULL,
            status TEXT NOT NULL, digest TEXT NOT NULL, document TEXT NOT NULL,
            PRIMARY KEY(partition,id,version)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS lm_chronology ON lm_records(partition,recorded_at,seq);
         CREATE INDEX IF NOT EXISTS lm_by_kind ON lm_records(partition,kind,status);
         CREATE TABLE IF NOT EXISTS lm_evidence(
            partition TEXT NOT NULL,id TEXT NOT NULL, version TEXT NOT NULL,
            event TEXT NOT NULL, direction TEXT NOT NULL, amendment TEXT NOT NULL,
            PRIMARY KEY(partition,id,version,event,direction,amendment),
            FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS lm_reverse ON lm_evidence(event,partition,id,version);
         CREATE TABLE IF NOT EXISTS lm_parents(
            partition TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,
            parent TEXT NOT NULL, parent_version TEXT NOT NULL,
            PRIMARY KEY(partition,id,version,parent,parent_version),
            FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS lm_ancestors ON lm_parents(partition,parent,parent_version);
         CREATE TABLE IF NOT EXISTS lm_index_jobs(
            partition TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,
            revision INTEGER NOT NULL, digest TEXT NOT NULL, authorization INTEGER NOT NULL,
            PRIMARY KEY(partition,id,version),
            FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;"
    )?;
    Ok(())
}

pub(in crate::store) fn migrate(tx: &Transaction<'_>, version: i64) -> Result<()> {
    if version <= 26 {
        prepare_views(tx)?;
        sparse::prepare(tx)?;
    }
    records::prepare(tx)?;
    dense::prepare(tx)?;
    capacity::prepare(tx)?;
    rerank::prepare(tx)?;
    if version <= 27 {
        network::prepare(tx)?;
    }
    Ok(())
}

/// Replace derived lexical indexes and pre-planner semantic projections.
/// Never replay an incoming utterance through an external service. Keep
/// authoritative history, grants, operator settings and accounting intact.
pub(in crate::store) fn renew_planner_projections(tx: &Transaction<'_>) -> Result<()> {
    records::clear(tx)?;
    tx.execute_batch(
        "DELETE FROM lm_views; DELETE FROM personality_cache; DELETE FROM personality_trials;",
    )?;
    capacity::clear(tx)?;
    sparse::reset(tx)?;
    if tx.query_row("SELECT EXISTS(SELECT 1 FROM life)", [], |r| {
        r.get::<_, bool>(0)
    })? {
        let state = Ledger::read(tx)?;
        synchronize(tx, &state, "migrate", None)?;
    }
    Ok(())
}

pub(in crate::store) fn clear(tx: &Transaction<'_>) -> Result<()> {
    records::clear(tx)?;
    dense::clear(tx)?;
    capacity::clear(tx)?;
    rerank::clear(tx)?;
    rank_policy::clear(tx)?;
    tx.execute_batch("DELETE FROM lm_views;")?;
    sparse::reset(tx)
}

fn keys(db: &Connection, p: &str) -> Result<BTreeMap<RecordRef, String>> {
    let mut stmt = db.prepare("SELECT id,version,digest FROM lm_records WHERE partition=?1")?;
    let mut cursor = stmt.query([p])?;
    let mut keys = BTreeMap::new();
    while let Some(row) = cursor.next()? {
        let raw: String = row.get(1)?;
        let version = raw.parse::<u64>().map_err(|_| StoreError::Format)?;
        if version == 0 || version.to_string() != raw {
            return Err(StoreError::Format);
        }
        keys.insert(
            RecordRef {
                id: row.get(0)?,
                version,
            },
            row.get(2)?,
        );
    }
    Ok(keys)
}

fn insert(
    db: &Connection,
    p: &str,
    document: &Document,
    revision: i64,
    auth: i64,
    data: &str,
    digest: &str,
) -> Result<()> {
    let row = &document.record;
    let key = &row.key;
    let version = key.version.to_string();
    db.prepare(
        "INSERT INTO lm_records(partition,id,version,kind,seq,recorded_at,status,digest,document)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
    )?
    .execute(params![
        p,
        key.id,
        version,
        serde_json::to_string(&row.kind)?,
        i64::try_from(row.sequence).map_err(|_| StoreError::Format)?,
        row.known.from,
        serde_json::to_string(&row.status)?,
        digest,
        data
    ])?;
    let mut edge = db.prepare("INSERT OR IGNORE INTO lm_evidence VALUES(?1,?2,?3,?4,?5,?6)")?;
    for r in &row.evidence {
        edge.execute(params![
            p,
            key.id,
            version,
            r.event,
            serde_json::to_string(&r.direction)?,
            serde_json::to_string(&r.amendment)?
        ])?;
    }
    let mut parents = db.prepare("INSERT OR IGNORE INTO lm_parents VALUES(?1,?2,?3,?4,?5)")?;
    for parent in &row.parents {
        parents.execute(params![
            p,
            key.id,
            version,
            parent.id,
            parent.version.to_string()
        ])?;
    }
    db.prepare("INSERT INTO lm_index_jobs VALUES(?1,?2,?3,?4,?5,?6)")?
        .execute(params![p, key.id, version, revision, digest, auth])?;
    Ok(())
}

fn refresh(
    tx: &Transaction<'_>,
    state: &Snapshot,
    scope: &Scope,
    rebuild: bool,
    visual: &VisualDependencies<'_>,
) -> Result<()> {
    let partition = partition(state, scope);
    let p = serde_json::to_string(&partition)?;
    let access = state.source_access(scope)?;
    let allowed = access.mode != access::Mode::Disabled;
    let mut stored = match keys(tx, &p) {
        Ok(keys) => keys,
        Err(error) if capacity::cause(&error).is_some() => {
            // A malformed derived key cannot identify an authoritative
            // revision. Quarantine this read view until the owner rebuilds it.
            capacity::mark(tx, &p, "records", "version")?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let mut changed = false;
    let previous: Option<i64> = tx
        .query_row(
            "SELECT authorization FROM lm_views WHERE partition=?1",
            [&p],
            |r| r.get(0),
        )
        .optional()?;
    tx.execute(
        "INSERT INTO lm_views VALUES(?1,?2,?3,?4,?3) ON CONFLICT(partition) DO UPDATE SET
                 revision=excluded.revision,authorization=excluded.authorization",
        params![
            p,
            partition.life_id.to_string(),
            state.revision,
            access.version
        ],
    )?;
    let mut docs = if allowed {
        projection::Sources::new(state, scope, None, visual).project(tx)?
    } else {
        BTreeMap::new()
    };
    if allowed {
        super::chronicle::extend(state, &partition, &mut docs, &stored)?;
    }
    let mut delete =
        tx.prepare("DELETE FROM lm_records WHERE partition=?1 AND id=?2 AND version=?3")?;
    for (key, doc) in &docs {
        let encoded = serde_json::to_string(doc)?;
        let digest = archive::sha(encoded.as_bytes());
        if let Some(old) = stored.remove(key) {
            if digest == old && previous == Some(access.version) {
                continue;
            }
            capacity::guard(tx, &p, "fts", || sparse::remove(tx, &partition, key))?;
            delete.execute(params![p, key.id, key.version.to_string()])?;
        }
        changed = true;
        insert(
            tx,
            &p,
            doc,
            state.revision,
            access.version,
            &encoded,
            &digest,
        )?;
    }
    for key in stored.into_keys() {
        changed = true;
        capacity::guard(tx, &p, "fts", || sparse::remove(tx, &partition, &key))?;
        delete.execute(params![p, key.id, key.version.to_string()])?;
    }
    if rebuild || changed || previous != Some(access.version) {
        if rebuild {
            network::write(tx, state, &p, &docs)?;
        } else {
            capacity::guard(tx, &p, "graph", || network::write(tx, state, &p, &docs))?;
        }
        tx.execute(
            "UPDATE lm_views SET generation=?2 WHERE partition=?1",
            params![p, state.revision],
        )?;
    }
    if capacity::exists(tx, "lm_dense_grants")?
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM lm_dense_grants WHERE part=?1)",
            [&p],
            |r| r.get::<_, bool>(0),
        )?
    {
        let current = docs
            .values()
            .filter(|d| d.recommendable(state))
            .map(|d| d.record.clone())
            .collect::<Vec<_>>();
        if access.mode != access::Mode::Active || state.is_shadow() {
            // Revocation does not depend on deserializing a damaged grant.
            tx.execute("DELETE FROM lm_dense_grants WHERE part=?1", [&p])?;
        } else {
            capacity::guard(tx, &p, "dense", || {
                dense::reconcile(tx, state, &partition, &current, true)
            })?;
            dense::suspend_fault(tx, &p)?;
        }
    }
    records::retire(tx, state, &partition, &docs, allowed)?;
    if !allowed {
        tx.execute("DELETE FROM lm_views WHERE partition=?1", [p])?;
    }
    Ok(())
}

pub(in crate::store) fn synchronize(
    tx: &Transaction<'_>,
    state: &Snapshot,
    operation: &str,
    room: Option<&Scope>,
) -> Result<()> {
    if state.lifecycle == Lifecycle::Terminated {
        return clear(tx);
    }
    if matches!(
        operation,
        "claim_planning"
            | "planning_failed"
            | "claim_dispatch"
            | "model_selection"
            | "model_registry"
            | "model_switch"
            | "model_rollback"
            | "chat_replyer"
            | "chat_learner"
            | "learner_start"
            | "learner_skip"
            | "chat_parameters"
            | "participation"
            | "room_options"
            | "personality_settings"
    ) {
        return Ok(());
    }
    let global = matches!(
        operation,
        "erase_evidence"
            | "knowledge_revocation"
            | "chat_recall"
            | "catalog_repair"
            | "picture_repair"
            | "picture_edit"
    );
    // All partitions are derived from the same immutable ledger head.
    // Walk the visual dependencies once, including cross-room parents.
    let visual = VisualDependencies::new(state);
    for grant in state.grants() {
        if global || room.is_none_or(|s| s == &grant.scope) {
            let id = serde_json::to_string(&partition(state, &grant.scope))?;
            if state.source_access(&grant.scope)?.mode != access::Mode::Active
                && capacity::exists(tx, "lm_dense_grants")?
            {
                tx.execute("DELETE FROM lm_dense_grants WHERE part=?1", [&id])?;
            }
            if operation == "migrate" {
                refresh(tx, state, &grant.scope, true, &visual)?;
            } else {
                capacity::guard(tx, &id, "records", || {
                    refresh(tx, state, &grant.scope, false, &visual)
                })?;
                if capacity::fault(tx, &id, "records")?.is_some() {
                    capacity::isolate(tx, &id, global)?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn read(
    db: &Connection,
    state: &Snapshot,
    scope: &Scope,
) -> Result<BTreeMap<RecordRef, Document>> {
    let partition = partition(state, scope);
    let auth = state.source_access(scope)?;
    if auth.mode == access::Mode::Disabled || state.lifecycle == Lifecycle::Terminated {
        return Err(Error::Scope.into());
    }
    let p = serde_json::to_string(&partition)?;
    let mut stmt = db.prepare(
        "SELECT id,version,digest,document FROM lm_records JOIN lm_views USING(partition)
         WHERE partition=?1 AND authorization=?2 AND revision<=?3",
    )?;
    let mut rows = stmt.query(params![p, auth.version, state.revision])?;
    let mut docs = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let data: String = row.get(3)?;
        if archive::sha(data.as_bytes()) != row.get::<_, String>(2)? {
            return Err(StoreError::Format);
        }
        let d: Document = serde_json::from_str(&data)?;
        if d.record.partition != partition
            || d.record.key.id != row.get::<_, String>(0)?
            || d.record.key.version.to_string() != row.get::<_, String>(1)?
            || d.record.validate().is_err()
        {
            return Err(StoreError::Format);
        }
        docs.insert(d.record.key.clone(), d);
    }
    VisualDependencies::new(state).restrict(&mut docs);
    let life = network::active_lifecycles(db, &partition, state, &docs).unwrap_or_default();
    let display = docs
        .iter()
        .map(|(key, d)| {
            let l = life
                .get(key)
                .cloned()
                .unwrap_or_else(|| policy::Lifecycle::new(&d.record));
            let stage = l
                .adjusted(state.subject.library.settings().preferences)
                .at(&d.record, state.committed_at, |k| {
                    docs.get(k).map(|d| &d.record)
                })
                .ok()
                .map(|a| a.stage);
            (key.clone(), stage)
        })
        .collect::<Vec<_>>();
    for (key, stage) in display {
        docs.get_mut(&key).expect("existing record").lifecycle = stage;
    }
    Ok(docs)
}

/// Fetch work outside the writer transaction. The indexer only publishes if
/// the record digest, source generation and job revision are still current.
fn index(
    db: &Connection,
    p: &Partition,
    limit: usize,
    backlog: Option<(&str, &VisualDependencies<'_>)>,
) -> Result<usize> {
    let id = serde_json::to_string(p)?;
    let limit = limit.min(capacity::ROWS);
    let jobs = {
        // The daily planner wants the latest rows first. A full rebuild
        // consumes the queue by primary key instead of sorting every suffix.
        let order = if backlog.is_some() {
            "j.id, j.version"
        } else {
            "j.revision DESC, r.seq DESC"
        };
        let mut stmt = db.prepare(&format!(
            "SELECT j.revision,j.authorization,j.digest,r.document,r.id,r.version FROM lm_index_jobs j
             JOIN lm_records r USING(partition,id,version) JOIN lm_views v USING(partition)
             WHERE j.partition=?1 AND j.authorization=v.authorization AND j.digest=r.digest
               AND length(CAST(r.document AS BLOB))<=?3
             ORDER BY {order} LIMIT ?2",
        ))?;
        let mut rows = stmt.query(params![id, limit as i64, capacity::BYTES as i64])?;
        let mut jobs = Vec::new();
        let mut total = 0usize;
        while let Some(row) = rows.next()? {
            let raw = row.get_ref(3)?.as_str().map_err(|_| StoreError::Format)?;
            if raw.len() > capacity::BYTES {
                return Err(StoreError::Budget("index payload"));
            }
            total += raw.len();
            if total > capacity::BYTES {
                break;
            }
            jobs.push((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                raw.to_owned(),
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ));
        }
        jobs
    };
    if jobs.is_empty() {
        return Ok(0);
    }
    let mut prepared = Vec::with_capacity(jobs.len());
    for (revision, auth, digest, source, key, version) in jobs {
        if archive::sha(source.as_bytes()) != digest {
            return Err(StoreError::Format);
        }
        let doc: Document = serde_json::from_str(&source)?;
        let r = doc.record;
        if r.partition != *p
            || r.validate().is_err()
            || r.key.id != key
            || r.key.version.to_string() != version
        {
            return Err(StoreError::Format);
        }
        prepared.push((revision, auth, digest, r));
    }
    // A caller may already be inside the normal ledger transaction. Keep
    // the job removal and FTS publication atomic in either case.
    db.execute_batch("SAVEPOINT lm_fts_publish")?;
    let result = (|| -> Result<usize> {
        let mut count = 0;
        // The writer may have changed between pages. Only reuse the
        // visual guard for the same verified ledger head.
        let state;
        let fresh;
        let visual = match backlog {
            Some((head, guard)) if head == head_checksum(db)? => guard,
            _ => {
                state = Ledger::read(db)?;
                fresh = VisualDependencies::new(&state);
                &fresh
            }
        };
        let mut remove = db.prepare(
            "DELETE FROM lm_index_jobs WHERE partition=?1 AND id=?2 AND version=?3 AND revision=?4
             AND authorization=?5 AND digest=?6 AND EXISTS(
                 SELECT 1 FROM lm_views WHERE partition=?1 AND authorization=?5)",
        )?;
        for (revision, auth, digest, r) in prepared {
            let changed = remove.execute(params![
                id,
                r.key.id,
                r.key.version.to_string(),
                revision,
                auth,
                digest
            ])?;
            if changed == 1 {
                if visual.allows(&r) {
                    sparse::upsert(db, &r)?;
                } else {
                    sparse::remove(db, p, &r.key)?;
                }
                count += 1;
            }
        }
        Ok(count)
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO lm_fts_publish")?;
    }
    db.execute_batch("RELEASE lm_fts_publish")?;
    result
}

/// One bounded attempt on the daily planning path.
pub(super) fn warm(db: &Connection, p: &Partition, limit: usize) -> usize {
    if capacity::blocked(db, p, "fts") || capacity::blocked(db, p, "records") {
        return 0;
    }
    match index(db, p, limit, None) {
        Ok(count) => count,
        Err(error) => {
            if let (Ok(part), Some(reason)) = (serde_json::to_string(p), capacity::cause(&error)) {
                let _ = capacity::mark(db, &part, "fts", reason);
            }
            0
        }
    }
}

fn head_checksum(db: &Connection) -> Result<String> {
    Ok(db.query_row(
        "SELECT checksum FROM ledger_head WHERE singleton=1",
        [],
        |row| row.get(0),
    )?)
}

/// Limit foreground work to the backlog observed at entry. A batch that
/// stops at the byte ceiling can be shorter than the requested row count.
pub(super) fn drain(db: &Connection, p: &Partition) -> Result<()> {
    let partition = serde_json::to_string(p)?;
    let mut remaining: i64 = db.query_row(
        "SELECT count(*) FROM lm_index_jobs WHERE partition=?1",
        [partition],
        |r| r.get(0),
    )?;
    if remaining == 0 {
        return Ok(());
    }
    // Pin the guard and its checksum in a single read view. Each page
    // publishes separately so the first search does not monopolize writes.
    let (state, head) = if db.is_autocommit() {
        let tx = db.unchecked_transaction()?;
        let pinned = (Ledger::read(&tx)?, head_checksum(&tx)?);
        tx.commit()?;
        pinned
    } else {
        (Ledger::read(db)?, head_checksum(db)?)
    };
    let guard = VisualDependencies::new(&state);
    while remaining > 0 {
        let n = index(db, p, capacity::ROWS, Some((&head, &guard)))?;
        if n == 0 {
            break;
        }
        remaining -= n as i64;
    }
    Ok(())
}

pub(super) fn rebuild_room(tx: &Transaction<'_>, state: &Snapshot, p: &Partition) -> Result<()> {
    let key = serde_json::to_string(p)?;
    prepare_views(tx)?;
    network::prepare(tx)?;
    let lost_vectors = !capacity::exists(tx, "lm_dense_rows")?;
    dense::prepare(tx)?;
    if lost_vectors {
        // A missing source directory has lost the distinction between live
        // and historical jobs. Treat every prior observation as historical.
        tx.execute("DELETE FROM lm_dense_chunks", [])?;
        tx.execute(
            "INSERT OR REPLACE INTO lm_dense_holds(generation,start,stop)
                    SELECT generation,boundary,watermark FROM lm_dense_grants,ledger_head",
            [],
        )?;
    }
    capacity::reset_fts(tx, &key)?;
    // These are derived rows. Use the partition key directly so that a
    // malformed numeric version cannot prevent rebuilding from ledger data.
    for table in [
        "lm_edge_links",
        "lm_edges",
        "lm_lifecycle",
        "lm_index_jobs",
        "lm_evidence",
        "lm_parents",
        "lm_records",
    ] {
        tx.execute(&format!("DELETE FROM {table} WHERE partition=?1"), [&key])?;
    }
    capacity::release(tx, &key)?;
    refresh(tx, state, &p.scope, true, &VisualDependencies::new(state))?;
    capacity::guard(tx, &key, "dense", || {
        dense::recover_local(tx, &key, state.committed_at)
    })?;
    dense::suspend_fault(tx, &key)?;
    Ok(())
}

/// Manual local reconstruction is separate from portable-archive clearing.
pub(super) fn rebuild_all(tx: &Transaction<'_>, state: &Snapshot) -> Result<()> {
    for grant in state.grants() {
        rebuild_room(tx, state, &partition(state, &grant.scope))?;
    }
    Ok(())
}
