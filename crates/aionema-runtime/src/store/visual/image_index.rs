//! Room-local image vectors under an independent, forward-only host grant.
use super::*;

pub(in crate::store) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE image_access(
            generation TEXT PRIMARY KEY,
            visual_generation TEXT UNIQUE NOT NULL REFERENCES visual_access(generation) ON DELETE CASCADE,
            start_revision INTEGER NOT NULL,
            dimensions INTEGER CHECK(dimensions BETWEEN 1 AND 16384));
         CREATE TABLE image_embeddings(
            event TEXT PRIMARY KEY REFERENCES visual_sources(event) ON DELETE CASCADE,
            generation TEXT NOT NULL REFERENCES image_access(generation) ON DELETE CASCADE,
            status TEXT NOT NULL CHECK(status IN ('pending','done','failed','cancelled')),
            vector BLOB,
            CHECK((status='done')=(vector IS NOT NULL)));
         CREATE INDEX image_embeddings_by_generation ON image_embeddings(generation);",
    )?;
    Ok(())
}

pub(super) fn generation(db: &Connection, visual_generation: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT generation FROM image_access WHERE visual_generation=?1",
            [visual_generation],
            |r| r.get(0),
        )
        .optional()?)
}

fn eligible_image(
    db: &Connection,
    state: &Snapshot,
    visual_generation: &str,
    image_generation: &str,
    scope: &Scope,
    id: &str,
    at: i64,
) -> Result<Option<String>> {
    if !eligible(db, state, visual_generation, scope, id, at)? {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT s.digest FROM visual_sources s
         JOIN image_access a ON a.visual_generation=s.generation
         WHERE s.event=?1 AND a.generation=?2 AND s.revision>a.start_revision
         AND s.picture IS NOT NULL",
            params![id, image_generation],
            |r| r.get(0),
        )
        .optional()?)
}

impl Ledger {
    /// The current local grant identifiers, read together for host reconciliation.
    pub fn visual_generations(&self) -> Result<(Option<String>, Option<String>)> {
        Ok(self
            .connection
            .query_row(
                "SELECT v.generation,a.generation FROM visual_access v
             LEFT JOIN image_access a ON a.visual_generation=v.generation",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Start a forward-only grant for this image embedding service.
    pub fn reset_image_index(
        &mut self,
        generation: &str,
        image_generation: Option<&str>,
        clock: &impl Clock,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if image_index::generation(&tx, generation)?.as_deref() == image_generation {
            return Ok(());
        }
        rebuild::image_changed(&tx, generation)?;
        tx.execute(
            "DELETE FROM image_access WHERE visual_generation=?1",
            [generation],
        )?;
        if let Some(key) = image_generation {
            if key.trim().is_empty() || key.len() > 128 {
                return Err(Error::Scope.into());
            }
            let state = Self::read(&tx)?;
            state.active()?;
            state.check_time(clock.now())?;
            if !current(&tx, &state, generation)? {
                return Err(StoreError::Stale);
            }
            tx.execute(
                "INSERT INTO image_access(generation,visual_generation,start_revision) VALUES(?1,?2,?3)",
                params![key, generation, state.revision],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Claim one metered embedding request or copy an eligible same-file vector.
    pub fn claim_image_embedding(
        &mut self,
        generation: &str,
        image_generation: &str,
        scope: &Scope,
        id: &str,
        limit: u32,
        clock: &impl Clock,
    ) -> Result<bool> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        if limit == 0 || at < state.committed_at || rebuild::reserved(&tx, id)? {
            return Ok(false);
        }
        let Some(digest) =
            eligible_image(&tx, &state, generation, image_generation, scope, id, at)?
        else {
            return Ok(false);
        };
        let claimed = tx.execute(
            "INSERT OR IGNORE INTO image_embeddings(event,generation,status) VALUES(?1,?2,'pending')",
            params![id, image_generation],
        )?;
        if claimed != 1 {
            return Ok(false);
        }
        let cached = cached_vector(&tx, &state, scope, image_generation, &digest)?;
        if let Some(bytes) = cached {
            tx.execute(
                "UPDATE image_embeddings SET status='done',vector=?1 WHERE event=?2",
                params![bytes, id],
            )?;
            tx.commit()?;
            return Ok(false);
        }
        if tx.execute("UPDATE life SET wall_floor=?1 WHERE wall_floor<=?1", [at])? != 1
            || !charge(&tx, at, limit)?
        {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    /// Accept a result only for the current grant and an outstanding claim.
    pub fn finish_image_embedding(
        &mut self,
        generation: &str,
        image_generation: &str,
        scope: &Scope,
        id: &str,
        vector: Option<&[f32]>,
        clock: &impl Clock,
    ) -> Result<()> {
        let bytes = vector.map(search::encode).transpose()?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        state.check_time(at)?;
        if eligible_image(&tx, &state, generation, image_generation, scope, id, at)?.is_none() {
            return Err(StoreError::Stale);
        }
        if let Some(vector) = vector {
            let pinned = tx.execute(
                "UPDATE image_access SET dimensions=?1 WHERE generation=?2
                 AND (dimensions IS NULL OR dimensions=?1)",
                params![vector.len() as i64, image_generation],
            )?;
            if pinned != 1 {
                return Err(StoreError::Stale);
            }
        }
        let status = if bytes.is_some() { "done" } else { "failed" };
        if tx.execute(
            "UPDATE image_embeddings SET status=?1,vector=?2
             WHERE event=?3 AND generation=?4 AND status='pending'",
            params![status, bytes, id, image_generation],
        )? != 1
        {
            return Err(StoreError::Stale);
        }
        tx.commit()?;
        Ok(())
    }
}

fn cached_vector(
    db: &Connection,
    state: &Snapshot,
    scope: &Scope,
    image_generation: &str,
    digest: &str,
) -> Result<Option<Vec<u8>>> {
    let mut statement = db.prepare(
        "SELECT s.event,e.vector FROM visual_sources s JOIN image_embeddings e USING(event)
         WHERE s.scope=?1 AND s.digest=?2 AND e.generation=?3 AND e.status='done'
         ORDER BY s.revision DESC",
    )?;
    let mut rows = statement.query(params![
        serde_json::to_string(scope)?,
        digest,
        image_generation
    ])?;
    let sources = Sources::new(&state.subject);
    while let Some(row) = rows.next()? {
        if state
            .event(&row.get::<_, String>(0)?)
            .is_some_and(|e| sources.valid(e))
        {
            return Ok(Some(row.get(1)?));
        }
    }
    Ok(None)
}
