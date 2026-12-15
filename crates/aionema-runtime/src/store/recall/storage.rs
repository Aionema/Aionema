//! Native long-term derivatives are updated atomically with the ledger head.
//! IDs and source pointers bind complete versions. Jobs contain no source text.
use super::*;

pub(in crate::store) fn migrate(tx: &Transaction<'_>, version: i64) -> Result<()> {
    if version <= 26 {
        tx.execute_batch(
        "CREATE TABLE lm_views(
            partition TEXT PRIMARY KEY, life TEXT NOT NULL REFERENCES ledger_head(life) ON DELETE CASCADE,
            generation INTEGER NOT NULL, authorization INTEGER NOT NULL, revision INTEGER NOT NULL);
         CREATE TABLE lm_records(
            partition TEXT NOT NULL REFERENCES lm_views(partition) ON DELETE CASCADE,
            id TEXT NOT NULL, version TEXT NOT NULL, kind TEXT NOT NULL,
            seq INTEGER NOT NULL, recorded_at INTEGER NOT NULL,
            status TEXT NOT NULL, digest TEXT NOT NULL, document TEXT NOT NULL,
            PRIMARY KEY(partition,id,version)) WITHOUT ROWID;
         CREATE INDEX lm_chronology ON lm_records(partition,recorded_at,seq);
         CREATE INDEX lm_by_kind ON lm_records(partition,kind,status);
         CREATE TABLE lm_evidence(
            partition TEXT NOT NULL,id TEXT NOT NULL, version TEXT NOT NULL,
            event TEXT NOT NULL, direction TEXT NOT NULL, amendment TEXT NOT NULL,
            PRIMARY KEY(partition,id,version,event,direction,amendment),
            FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;
         CREATE INDEX lm_reverse ON lm_evidence(event,partition,id,version);
         CREATE TABLE lm_parents(
            partition TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,
            parent TEXT NOT NULL, parent_version TEXT NOT NULL,
            PRIMARY KEY(partition,id,version,parent,parent_version),
            FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;
         CREATE INDEX lm_ancestors ON lm_parents(partition,parent,parent_version);
         CREATE TABLE lm_index_jobs(
            partition TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,
            revision INTEGER NOT NULL, digest TEXT NOT NULL, authorization INTEGER NOT NULL,
            PRIMARY KEY(partition,id,version),
            FOREIGN KEY(partition,id,version) REFERENCES lm_records ON DELETE CASCADE) WITHOUT ROWID;"
    )?;
        sparse::prepare(tx)?;
    }
    records::prepare(tx)?;
    dense::prepare(tx)?;
    rerank::prepare(tx)?;
    if version <= 27 {
        network::prepare(tx)?;
    }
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
    rerank::clear(tx)?;
    tx.execute_batch("DELETE FROM lm_views;")?;
    sparse::reset(tx)
}

fn keys(db: &Connection, p: &str) -> Result<BTreeMap<RecordRef, String>> {
    let mut stmt = db.prepare("SELECT id,version,digest FROM lm_records WHERE partition=?1")?;
    let mut cursor = stmt.query([p])?;
    let mut keys = BTreeMap::new();
    while let Some(row) = cursor.next()? {
        let version = row
            .get::<_, String>(1)?
            .parse()
            .map_err(|_| StoreError::Format)?;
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

fn refresh(tx: &Transaction<'_>, state: &Snapshot, scope: &Scope, rebuild: bool) -> Result<()> {
    let partition = partition(state, scope);
    let p = serde_json::to_string(&partition)?;
    let access = state.source_access(scope)?;
    let allowed = access.mode != access::Mode::Disabled;
    let mut stored = keys(tx, &p)?;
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
        projection::Sources::new(state, scope, None).project(tx)?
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
            sparse::remove(tx, &partition, key)?;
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
        sparse::remove(tx, &partition, &key)?;
        delete.execute(params![p, key.id, key.version.to_string()])?;
    }
    if rebuild || changed || previous != Some(access.version) {
        network::write(tx, state, &p, &docs)?;
        tx.execute(
            "UPDATE lm_views SET generation=?2 WHERE partition=?1",
            params![p, state.revision],
        )?;
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM lm_dense_grants WHERE part=?1)",
        [&p],
        |r| r.get::<_, bool>(0),
    )? {
        let current = docs
            .values()
            .filter(|d| d.recommendable(state))
            .map(|d| d.record.clone())
            .collect::<Vec<_>>();
        dense::reconcile(
            tx,
            state,
            &partition,
            &current,
            access.mode == access::Mode::Active && !state.is_shadow(),
        )?;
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
    for grant in state.grants() {
        if global || room.is_none_or(|s| s == &grant.scope) {
            refresh(tx, state, &grant.scope, operation == "migrate")?;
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
    let life = network::lifecycles(db, &partition)?;
    let display = docs
        .iter()
        .map(|(key, d)| {
            let l = life
                .get(key)
                .cloned()
                .unwrap_or_else(|| policy::Lifecycle::new(&d.record));
            let stage = l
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
pub(super) fn index(db: &Connection, p: &Partition, limit: usize) -> Result<usize> {
    let id = serde_json::to_string(p)?;
    let jobs = {
        let mut stmt = db.prepare(
            "SELECT j.revision,j.authorization,j.digest,r.document FROM lm_index_jobs j
             JOIN lm_records r USING(partition,id,version) JOIN lm_views v USING(partition)
             WHERE j.partition=?1 AND j.authorization=v.authorization AND j.digest=r.digest
             ORDER BY j.revision DESC, r.seq DESC LIMIT ?2",
        )?;
        stmt.query_map(
            params![id, i64::try_from(limit).map_err(|_| StoreError::Format)?],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    if jobs.is_empty() {
        return Ok(0);
    }
    let mut prepared = Vec::with_capacity(jobs.len());
    for (revision, auth, digest, source) in jobs {
        if archive::sha(source.as_bytes()) != digest {
            return Err(StoreError::Format);
        }
        let doc: Document = serde_json::from_str(&source)?;
        let r = doc.record;
        if r.partition != *p || r.validate().is_err() {
            return Err(StoreError::Format);
        }
        prepared.push((revision, auth, digest, r));
    }
    let tx = db.unchecked_transaction()?;
    let count = prepared.len();
    let state = Ledger::read(&tx)?;
    let visual = VisualDependencies::new(&state);
    for (revision, auth, digest, r) in prepared {
        let changed=tx.execute(
            "DELETE FROM lm_index_jobs WHERE partition=?1 AND id=?2 AND version=?3 AND revision=?4
             AND authorization=?5 AND digest=?6 AND EXISTS(SELECT 1 FROM lm_views WHERE partition=?1 AND authorization=?5)",
             params![id,r.key.id,r.key.version.to_string(),revision,auth,digest])?;
        if changed == 1 {
            if visual.allows(&r) {
                sparse::upsert(&tx, &r)?;
            } else {
                sparse::remove(&tx, p, &r.key)?;
            }
        }
    }
    tx.commit()?;
    Ok(count)
}

pub(super) fn rebuild_room(tx: &Transaction<'_>, state: &Snapshot, p: &Partition) -> Result<()> {
    let partition = serde_json::to_string(p)?;
    for key in keys(tx, &partition)?.into_keys() {
        sparse::remove(tx, p, &key)?;
    }
    tx.execute("DELETE FROM lm_records WHERE partition=?1", [&partition])?;
    refresh(tx, state, &p.scope, true)
}
