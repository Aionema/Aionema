//! A single operator-confirmed historical window. Only original reception
//! receipts survive a grant rotation. The queue is private to the local host.
use super::*;

mod worker;

#[derive(Clone, Serialize)]
pub struct GrantSpec {
    pub generation: String,
    pub image_generation: Option<String>,
    pub semantic: bool,
    pub daily_limit: u32,
}

#[derive(Serialize, Debug)]
pub struct Preview {
    pub receipt: String,
    pub limit: u32,
    pub eligible: usize,
    pub selected: usize,
    pub describe: usize,
    pub text: usize,
    pub image: usize,
    pub calls: usize,
    pub remaining: u32,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Job {
    pub id: String,
    pub version: i64,
    pub scope: Scope,
    pub limit: u32,
    pub status: String,
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    pub skipped: usize,
    pub used: u32,
    pub error: Option<String>,
}

pub enum Input {
    Describe(Vec<u8>),
    Image(Vec<u8>),
    Text(String),
}

pub enum Output {
    Picture(Picture),
    Vector(Vec<f32>),
    Failed,
}

pub struct Work {
    pub scope: Scope,
    pub input: Input,
    token: String,
}

#[derive(Serialize, Deserialize)]
enum Kind {
    Describe,
    Text,
    Image,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    event: String,
    token: String,
    kind: Kind,
}

#[derive(Serialize, Deserialize)]
struct Record {
    generation: String,
    image_generation: Option<String>,
    semantic: bool,
    job: Job,
    pending: Option<Pending>,
}

pub(in crate::store) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE visual_origins(
            event TEXT PRIMARY KEY,scope TEXT NOT NULL,revision INTEGER NOT NULL,at INTEGER NOT NULL);
         CREATE UNIQUE INDEX visual_origin_order ON visual_origins(scope,revision);
         CREATE TABLE visual_rebuild(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL REFERENCES visual_access(generation) ON DELETE CASCADE,
            record TEXT NOT NULL);
         CREATE TABLE visual_queue(
            event TEXT PRIMARY KEY REFERENCES visual_origins(event) ON DELETE CASCADE,
            batch INTEGER NOT NULL DEFAULT 1 REFERENCES visual_rebuild(singleton) ON DELETE CASCADE,
            digest TEXT NOT NULL, picture TEXT, embedding BLOB, vector BLOB,
            status TEXT NOT NULL DEFAULT 'queued' CHECK(status IN ('queued','done','failed')));
         CREATE INDEX visual_queue_order ON visual_queue(status);
         CREATE INDEX visual_queue_file ON visual_queue(digest);",
    )?;
    Ok(())
}

pub(super) fn reserved(db: &Connection, event: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM visual_queue WHERE event=?1)",
        [event],
        |r| r.get(0),
    )?)
}

// Admission records only the native event and its original journal order.
// Check static image compatibility locally, before a batch can be offered.
pub(super) fn admit(
    tx: &Transaction<'_>,
    event: &Event,
    media: &crate::MediaRef,
    revision: i64,
    at: i64,
) -> Result<()> {
    let room = serde_json::to_string(&event.scope)?;
    let supported = match media.mime.as_str() {
        "image/jpeg" => true,
        "image/png" | "image/webp" => tx.query_row(
            "SELECT data FROM chat_media WHERE scope=?1 AND digest=?2",
            params![room, media.digest],
            |r| {
                Ok(
                    matches!(r.get_ref(0)?, rusqlite::types::ValueRef::Blob(bytes)
                if crate::provider::tasks::supports_task_image(bytes)),
                )
            },
        )?,
        _ => false,
    };
    if supported {
        tx.execute(
            "INSERT INTO visual_origins VALUES(?1,?2,?3,?4)",
            params![event.id, room, revision, at],
        )?;
    }
    Ok(())
}

impl Record {
    fn load(db: &Connection) -> Result<Option<Self>> {
        let json: Option<String> = db
            .query_row("SELECT record FROM visual_rebuild", [], |r| r.get(0))
            .optional()?;
        Ok(json.map(|v| serde_json::from_str(&v)).transpose()?)
    }

    fn save(&self, tx: &Transaction<'_>) -> Result<()> {
        tx.execute(
            "INSERT INTO visual_rebuild VALUES(1,?1,?2)
             ON CONFLICT(singleton) DO UPDATE SET generation=excluded.generation,record=excluded.record",
            params![self.generation, serde_json::to_string(self)?],
        )?;
        Ok(())
    }

    fn active(&self) -> bool {
        !matches!(self.job.status.as_str(), "cancelled" | "completed")
    }

    fn matches(&self, spec: &GrantSpec) -> bool {
        self.generation == spec.generation
            && self.image_generation == spec.image_generation
            && self.semantic == spec.semantic
    }

    fn transition(&mut self, status: &str, error: Option<&str>) {
        self.job.status = status.into();
        self.job.version += 1;
        self.job.error = error.map(str::to_owned);
    }

    fn close(&mut self, tx: &Transaction<'_>, status: &str, error: Option<&str>) -> Result<()> {
        tx.execute("DELETE FROM visual_queue", [])?;
        self.pending = None;
        self.transition(status, error);
        self.save(tx)
    }

    fn refresh(&mut self, tx: &Transaction<'_>) -> Result<()> {
        let (left, done, failed): (u32, u32, u32) = tx.query_row(
            "SELECT count(*), count(*) FILTER(WHERE status='done'),
             count(*) FILTER(WHERE status='failed') FROM visual_queue",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        self.job.done = done as usize;
        self.job.failed = failed as usize;
        self.job.skipped = self
            .job
            .total
            .checked_sub(left as usize)
            .ok_or(StoreError::Format)?;
        if let Some(p) = &self.pending {
            if !reserved(tx, &p.event)? {
                self.pending = None;
            }
        }
        Ok(())
    }
}

pub(super) fn image_changed(tx: &Transaction<'_>, generation: &str) -> Result<()> {
    if let Some(mut r) = Record::load(tx)?.filter(|r| r.active() && r.generation == generation) {
        r.close(tx, "cancelled", Some("grant_changed"))?;
    }
    Ok(())
}

pub(super) fn suspend(tx: &Transaction<'_>) -> Result<()> {
    if let Some(mut r) = Record::load(tx)?.filter(|r| r.active()) {
        if r.pending.take().is_some() {
            r.transition("interrupted", Some("interrupted"));
        } else if r.job.status == "running" {
            r.transition("paused", Some("paused"));
        }
        r.save(tx)?;
    }
    Ok(())
}

// The source transaction has already deleted invalid origins. Cascades also
// remove staged derivatives and the remaining references to erased evidence.
pub(super) fn retire(tx: &Transaction<'_>, state: &Snapshot) -> Result<()> {
    if let Some(mut r) = Record::load(tx)?.filter(|r| r.active()) {
        r.refresh(tx)?;
        if !state
            .subject
            .grant(&r.job.scope)
            .is_some_and(|g| g.can_send)
        {
            r.close(tx, "cancelled", Some("grant_changed"))?;
        } else if r.job.skipped == r.job.total {
            r.close(tx, "completed", None)?;
        } else if r.job.status == "failed" && r.job.failed == 0 {
            r.transition("paused", None);
            r.save(tx)?;
        } else {
            r.save(tx)?;
        }
    }
    Ok(())
}

// An active queue may already have copied a description from this exact
// file. Do not let stale text or staged vectors reappear at publication.
pub(super) fn picture_changed(tx: &Transaction<'_>, scope: &Scope, event: &str) -> Result<()> {
    if let Some(mut r) = Record::load(tx)?.filter(|r| r.active() && r.job.scope == *scope) {
        let touched: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM visual_queue WHERE digest=(
               SELECT digest FROM visual_sources WHERE event=?1))",
            [event],
            |row| row.get(0),
        )?;
        if touched {
            r.close(tx, "cancelled", Some("source_changed"))?;
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Candidate {
    event: String,
    digest: String,
    version: u64,
    describe: bool,
    text: bool,
    image: bool,
}

fn plan(
    db: &Connection,
    spec: &GrantSpec,
    scope: &Scope,
    limit: u32,
    at: i64,
) -> Result<(Preview, Vec<Candidate>)> {
    let state = Ledger::read(db)?;
    state.check_time(at)?;
    if !(1..=1000).contains(&limit)
        || !(1..=10000).contains(&spec.daily_limit)
        || !room_allowed(db, &state, &spec.generation, scope, at)?
        || image_index::generation(db, &spec.generation)? != spec.image_generation
    {
        return Err(Error::Scope.into());
    }
    let previous = Record::load(db)?.map(|r| r.job.id);
    let used: u32 = db.query_row(
        "SELECT coalesce((SELECT used FROM visual_usage WHERE day=?1),0)",
        [day(at)],
        |r| r.get(0),
    )?;
    let mut preview = Preview {
        receipt: String::new(),
        limit,
        eligible: 0,
        selected: 0,
        describe: 0,
        text: 0,
        image: 0,
        calls: 0,
        remaining: spec.daily_limit.saturating_sub(used),
    };
    let mut window = Vec::new();
    let sources = Sources::new(&state.subject);
    let room = serde_json::to_string(scope)?;
    let mut q = db.prepare(
        "SELECT o.event,s.picture IS NULL,s.embedding IS NULL,i.vector IS NULL,
         s.waiting_for IS NOT NULL OR i.status IS 'pending' OR EXISTS(
           SELECT 1 FROM visual_calls WHERE event=o.event AND kind<>'query' AND status='pending'),
         coalesce(s.version,1)
         FROM visual_origins o
         LEFT JOIN visual_sources s ON s.event=o.event AND s.generation=?2
         LEFT JOIN image_embeddings i ON i.event=o.event AND i.generation=?3
         WHERE o.scope=?1 ORDER BY o.revision DESC",
    )?;
    let mut rows = q.query(params![room, spec.generation, spec.image_generation])?;
    let mut media = db.prepare(
        "SELECT EXISTS(SELECT 1 FROM chat_media WHERE scope=?1
         AND digest=?2 AND mime=?3 AND length(data)=?4)",
    )?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let Some(e) = state
            .event(&id)
            .filter(|e| e.scope == *scope && sources.valid(e))
        else {
            continue;
        };
        let EventKind::Message { media: Some(m), .. } = &e.kind else {
            continue;
        };
        if !media.query_row(params![room, m.digest, m.mime, m.bytes as i64], |r| {
            r.get::<_, bool>(0)
        })? {
            continue;
        }
        preview.eligible += 1;
        // Count complete and in-flight observations against the requested
        // recency window. Never silently reach farther into the past.
        if preview.eligible > limit as usize || row.get::<_, bool>(4)? {
            continue;
        }
        let describe: bool = row.get(1)?;
        let text = spec.semantic && row.get::<_, bool>(2)?;
        let image = spec.image_generation.is_some() && row.get::<_, bool>(3)?;
        if describe || text || image {
            preview.describe += usize::from(describe);
            preview.text += usize::from(text);
            preview.image += usize::from(image);
            window.push(Candidate {
                event: id,
                digest: m.digest.clone(),
                version: u64::try_from(row.get::<_, i64>(5)?).map_err(|_| StoreError::Format)?,
                describe,
                text,
                image,
            });
        }
    }
    preview.selected = window.len();
    preview.calls = preview.describe + preview.text + preview.image;
    preview.receipt =
        archive::digest(&(state.birth().life_id, spec, scope, limit, previous, &window))?;
    Ok((preview, window))
}

impl Ledger {
    /// Simulate a bounded window without charging, retaining input or contacting a model.
    pub fn rebuild_preview(
        &self,
        spec: &GrantSpec,
        scope: &Scope,
        limit: u32,
        clock: &impl Clock,
    ) -> Result<Preview> {
        let tx = self.connection.unchecked_transaction()?;
        Ok(plan(&tx, spec, scope, limit, clock.now())?.0)
    }

    /// Recompute the receipt under a write lock, then freeze only missing work.
    pub fn start_rebuild(
        &mut self,
        spec: &GrantSpec,
        scope: &Scope,
        limit: u32,
        receipt: &str,
        clock: &impl Clock,
    ) -> Result<Job> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if Record::load(&tx)?.is_some_and(|r| r.active()) {
            return Err(StoreError::Stale);
        }
        let (preview, window) = plan(&tx, spec, scope, limit, clock.now())?;
        if preview.receipt != receipt || window.is_empty() {
            return Err(StoreError::Stale);
        }
        let record = Record {
            generation: spec.generation.clone(),
            image_generation: spec.image_generation.clone(),
            semantic: spec.semantic,
            pending: None,
            job: Job {
                id: Uuid::new_v4().to_string(),
                version: 1,
                scope: scope.clone(),
                limit,
                status: "running".into(),
                total: window.len(),
                done: 0,
                skipped: 0,
                failed: 0,
                used: 0,
                error: None,
            },
        };
        record.save(&tx)?;
        let mut insert = tx.prepare(
            "INSERT INTO visual_queue(event,digest,picture,embedding,vector)
             SELECT o.event,?2,s.picture,s.embedding,i.vector FROM visual_origins o
             LEFT JOIN visual_sources s ON s.event=o.event AND s.generation=?3
             LEFT JOIN image_embeddings i ON i.event=o.event AND i.generation=?4
             WHERE o.event=?1",
        )?;
        for c in window {
            insert.execute(params![
                c.event,
                c.digest,
                spec.generation,
                spec.image_generation
            ])?;
        }
        drop(insert);
        tx.commit()?;
        Ok(record.job)
    }

    /// Report the latest batch, excluding source identifiers, inputs and model results.
    pub fn rebuild_job(&self) -> Result<Option<Job>> {
        Ok(Record::load(&self.connection)?.map(|r| r.job))
    }

    /// Apply a versioned pause, resume, retry or cancellation to the current batch.
    pub fn control_rebuild(
        &mut self,
        spec: &GrantSpec,
        id: &str,
        version: i64,
        action: &str,
        clock: &impl Clock,
    ) -> Result<Job> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut r = Record::load(&tx)?
            .filter(|r| r.active() && r.job.id == id && r.job.version == version)
            .ok_or(StoreError::Stale)?;
        if action == "cancel" || !r.matches(spec) {
            r.close(
                &tx,
                "cancelled",
                (!r.matches(spec)).then_some("grant_changed"),
            )?;
        } else {
            match (r.job.status.as_str(), action) {
                ("running", "pause") => r.transition("paused", None),
                ("paused" | "budget" | "interrupted", "resume") | ("failed", "retry") => {
                    let s = Self::read(&tx)?;
                    let at = clock.now();
                    s.check_time(at)?;
                    if !room_allowed(&tx, &s, &r.generation, &r.job.scope, at)?
                        || image_index::generation(&tx, &r.generation)? != r.image_generation
                    {
                        return Err(StoreError::Stale);
                    }
                    if action == "retry" {
                        tx.execute(
                            "UPDATE visual_queue SET status='queued' WHERE status='failed'",
                            [],
                        )?;
                        r.job.failed = 0;
                    }
                    r.transition("running", None);
                }
                _ => return Err(StoreError::Stale),
            }
            r.save(&tx)?;
        }
        tx.commit()?;
        Ok(r.job)
    }

    /// The caller holds the host worker lock. Only an outstanding, charged
    /// request needs operator intervention. Other progress is already durable.
    pub fn recover_rebuild(&mut self) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(mut r) = Record::load(&tx)?.filter(|r| r.pending.is_some()) {
            r.pending = None;
            r.transition("interrupted", Some("interrupted"));
            r.save(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }
}
