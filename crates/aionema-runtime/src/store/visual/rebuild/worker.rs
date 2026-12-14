//! Every external request has one durable claim. Results stay in the local
//! queue until the whole authorized window can be merged in one transaction.
use super::*;

struct Item {
    id: String,
    digest: String,
    picture: Option<String>,
    embedding: Option<Vec<u8>>,
    vector: Option<Vec<u8>>,
}

impl Item {
    fn next(tx: &Transaction<'_>) -> Result<Option<Self>> {
        Ok(tx
            .query_row(
                "SELECT event,digest,picture,embedding,vector FROM visual_queue
             WHERE status='queued' ORDER BY rowid LIMIT 1",
                [],
                |r| {
                    Ok(Self {
                        id: r.get(0)?,
                        digest: r.get(1)?,
                        picture: r.get(2)?,
                        embedding: r.get(3)?,
                        vector: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    fn missing(&self, r: &Record) -> Option<Kind> {
        if self.picture.is_none() {
            Some(Kind::Describe)
        } else if r.semantic && self.embedding.is_none() {
            Some(Kind::Text)
        } else if r.image_generation.is_some() && self.vector.is_none() {
            Some(Kind::Image)
        } else {
            None
        }
    }

    // Only the image description and image vector are independent of text.
    // Reuse text vectors only for identical captions and identical observations.
    fn reuse(
        &mut self,
        tx: &Transaction<'_>,
        r: &Record,
        sources: &Sources<'_>,
        event: &Event,
    ) -> Result<()> {
        // A manual correction belongs only to its source. Neither it nor a
        // conflicting cached description can seed another occurrence.
        let corrected: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM visual_sources
             WHERE scope=?1 AND digest=?2 AND generation=?3 AND version>1)",
            params![
                serde_json::to_string(&r.job.scope)?,
                self.digest,
                r.generation
            ],
            |row| row.get(0),
        )?;
        let mut stmt = tx.prepare(
            "SELECT s.event,s.picture,s.embedding,i.vector FROM visual_sources s
             LEFT JOIN image_embeddings i ON i.event=s.event AND i.generation=?4
             WHERE s.scope=?1 AND s.digest=?2 AND s.generation=?3 AND s.picture IS NOT NULL
             UNION ALL
             SELECT event,picture,embedding,vector FROM visual_queue
             WHERE digest=?2 AND picture IS NOT NULL AND event<>?5",
        )?;
        let mut rows = stmt.query(params![
            serde_json::to_string(&r.job.scope)?,
            self.digest,
            r.generation,
            r.image_generation,
            self.id
        ])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let Some(other) = sources
                .subject
                .event(&id)
                .filter(|e| e.scope == r.job.scope && sources.valid(e))
            else {
                continue;
            };
            let picture: String = row.get(1)?;
            if !corrected
                && self.picture.get_or_insert_with(|| picture.clone()) == &picture
                && self.embedding.is_none()
                && r.semantic
                && other.text == event.text
            {
                self.embedding = row.get(2)?;
            }
            if self.vector.is_none() && r.image_generation.is_some() {
                self.vector = row.get(3)?;
            }
            if self.missing(r).is_none() {
                break;
            }
        }
        Ok(())
    }

    fn input(&self, tx: &Transaction<'_>, event: &Event, kind: &Kind) -> Result<Input> {
        match kind {
            Kind::Text => {
                let picture: Picture =
                    serde_json::from_str(self.picture.as_deref().ok_or(StoreError::Format)?)?;
                picture.validate().map_err(|_| StoreError::Format)?;
                let mut text = picture.index_text();
                if !event.text.trim().is_empty() {
                    text.push('\n');
                    text.extend(event.text.chars().take(500));
                }
                Ok(Input::Text(text))
            }
            Kind::Describe | Kind::Image => {
                let EventKind::Message {
                    media: Some(media), ..
                } = &event.kind
                else {
                    return Err(StoreError::Stale);
                };
                let bytes: Vec<u8> = tx.query_row(
                    "SELECT data FROM chat_media WHERE scope=?1 AND digest=?2
                     AND mime=?3 AND length(data)=?4",
                    params![
                        serde_json::to_string(&event.scope)?,
                        media.digest,
                        media.mime,
                        media.bytes as i64
                    ],
                    |r| r.get(0),
                )?;
                if bytes.len() > chat::MAX_MEDIA || archive::sha(&bytes) != self.digest {
                    return Err(StoreError::Format);
                }
                Ok(if matches!(kind, Kind::Image) {
                    Input::Image(bytes)
                } else {
                    Input::Describe(bytes)
                })
            }
        }
    }
}

fn source<'a>(s: &Sources<'a>, scope: &Scope, id: &str, digest: &str) -> Option<&'a Event> {
    s.subject.event(id).filter(|e| {
        e.scope == *scope
            && s.valid(e)
            && matches!(&e.kind,EventKind::Message{media:Some(m),..} if m.digest==digest)
    })
}

impl Record {
    fn review(
        &mut self,
        tx: &Transaction<'_>,
        state: &Snapshot,
        spec: &GrantSpec,
        at: i64,
    ) -> Result<bool> {
        if !self.matches(spec)
            || !current(tx, state, &self.generation)?
            || image_index::generation(tx, &self.generation)? != self.image_generation
            || !scope_permitted(&self.generation, &self.job.scope)
            || !state
                .subject
                .grant(&self.job.scope)
                .is_some_and(|g| g.can_send)
            || state.is_shadow()
        {
            self.close(tx, "cancelled", Some("grant_changed"))?;
            return Ok(false);
        }
        if state.lifecycle != Lifecycle::Active
            || editor::locked(tx, &self.job.scope, at)?
            || at < state.committed_at
            || tx.execute("UPDATE life SET wall_floor=?1 WHERE wall_floor<=?1", [at])? != 1
        {
            if self.pending.take().is_some() {
                self.transition("interrupted", Some("interrupted"));
            } else {
                self.transition("paused", Some("paused"));
            }
            self.save(tx)?;
            return Ok(false);
        }
        Ok(true)
    }

    fn claim(
        &mut self,
        tx: &Transaction<'_>,
        state: &Snapshot,
        spec: &GrantSpec,
        at: i64,
    ) -> Result<Option<Work>> {
        if !self.review(tx, state, spec, at)? {
            return Ok(None);
        }
        let sources = Sources::new(&state.subject);
        while let Some(mut item) = Item::next(tx)? {
            let Some(event) = source(&sources, &self.job.scope, &item.id, &item.digest) else {
                tx.execute("DELETE FROM visual_queue WHERE event=?1", [item.id])?;
                continue;
            };
            item.reuse(tx, self, &sources, event)?;
            let kind = item.missing(self);
            let status = if kind.is_none() { "done" } else { "queued" };
            tx.execute(
                "UPDATE visual_queue SET picture=?1,embedding=?2,vector=?3,status=?4 WHERE event=?5",
                params![item.picture, item.embedding, item.vector, status, item.id],
            )?;
            let Some(kind) = kind else {
                continue;
            };
            self.refresh(tx)?;
            if spec.daily_limit == 0 || !charge(tx, at, spec.daily_limit)? {
                self.transition("budget", Some("budget"));
                self.save(tx)?;
                return Ok(None);
            }
            let input = item.input(tx, event, &kind)?;
            let token = Uuid::new_v4().to_string();
            self.pending = Some(Pending {
                event: item.id,
                kind,
                token: token.clone(),
            });
            self.job.used += 1;
            self.save(tx)?;
            return Ok(Some(Work {
                scope: self.job.scope.clone(),
                input,
                token,
            }));
        }
        self.advance(tx, &sources)?;
        Ok(None)
    }

    fn settle(&mut self, tx: &Transaction<'_>, state: &Snapshot, output: Output) -> Result<()> {
        let pending = self.pending.take().ok_or(StoreError::Stale)?;
        let sources = Sources::new(&state.subject);
        let id = pending.event;
        let digest: String = tx.query_row(
            "SELECT digest FROM visual_queue WHERE event=?1 AND status='queued'",
            [&id],
            |r| r.get(0),
        )?;
        if source(&sources, &self.job.scope, &id, &digest).is_none() {
            tx.execute("DELETE FROM visual_queue WHERE event=?1", [&id])?;
        } else {
            let accepted = match (pending.kind, output) {
                (Kind::Describe, Output::Picture(p)) if p.validate().is_ok() => {
                    tx.execute(
                        "UPDATE visual_queue SET picture=?1 WHERE event=?2 AND picture IS NULL",
                        params![serde_json::to_string(&p)?, id],
                    )? == 1
                }
                (Kind::Text, Output::Vector(v)) => stage_vector(tx, &id, &v, false)?,
                (Kind::Image, Output::Vector(v)) => stage_vector(tx, &id, &v, true)?,
                _ => false,
            };
            if accepted {
                tx.execute(
                    "UPDATE visual_queue SET status='done' WHERE event=?1 AND picture IS NOT NULL
                     AND (?2 OR embedding IS NOT NULL) AND (?3 OR vector IS NOT NULL)",
                    params![id, !self.semantic, self.image_generation.is_none()],
                )?;
            } else {
                tx.execute(
                    "UPDATE visual_queue SET status='failed' WHERE event=?1",
                    [&id],
                )?;
            }
        }
        self.advance(tx, &sources)
    }

    fn advance(&mut self, tx: &Transaction<'_>, sources: &Sources<'_>) -> Result<()> {
        self.refresh(tx)?;
        let job = &self.job;
        if job.status != "running" || job.done + job.failed + job.skipped < job.total {
            return self.save(tx);
        }
        if job.failed > 0 {
            self.transition("failed", Some("request_failed"));
            return self.save(tx);
        }
        // Recheck even the earliest result. A room can change during any of
        // the subsequent model requests, including on another connection.
        let mut q = tx.prepare("SELECT event,digest FROM visual_queue")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let digest: String = row.get(1)?;
            if source(sources, &self.job.scope, &id, &digest).is_none() {
                return self.close(tx, "cancelled", Some("source_changed"));
            }
        }
        if !dimensions_match(tx)? {
            return self.close(tx, "cancelled", Some("grant_changed"));
        }
        tx.execute(
            "INSERT INTO visual_sources(event,scope,revision,at,generation,digest,picture,embedding)
             SELECT q.event,o.scope,o.revision,o.at,?1,q.digest,q.picture,q.embedding
             FROM visual_queue q JOIN visual_origins o USING(event) WHERE q.status='done'
             ON CONFLICT(event) DO UPDATE SET
               picture=coalesce(visual_sources.picture,excluded.picture),waiting_for=NULL,
               embedding=coalesce(visual_sources.embedding,excluded.embedding)
             WHERE visual_sources.generation=excluded.generation AND visual_sources.scope=excluded.scope
             AND visual_sources.digest=excluded.digest
             AND (visual_sources.picture IS NULL OR visual_sources.picture=excluded.picture)",
            [&self.generation],
        )?;
        tx.execute(
            "DELETE FROM visual_calls WHERE event IN (SELECT event FROM visual_queue)
             AND status IN ('failed','cancelled') AND
             (kind='describe' OR (kind='embed' AND ?1))",
            [self.semantic],
        )?;
        if let Some(key) = &self.image_generation {
            tx.execute(
                "INSERT INTO image_embeddings(event,generation,status,vector)
                 SELECT event,?1,'done',vector FROM visual_queue WHERE vector IS NOT NULL
                 ON CONFLICT(event) DO UPDATE SET status='done',vector=excluded.vector
                 WHERE image_embeddings.generation=excluded.generation
                 AND image_embeddings.status IN ('failed','cancelled')",
                [key],
            )?;
        }
        self.close(tx, "completed", None)
    }
}

// Pin dimensions for each service independently, without changing either
// live index until all calls succeed. Compare again against concurrent writes.
fn stage_vector(tx: &Transaction<'_>, id: &str, vector: &[f32], image: bool) -> Result<bool> {
    let Ok(bytes) = search::encode(vector) else {
        return Ok(false);
    };
    let sql = if image {
        "UPDATE visual_queue SET vector=?1 WHERE event=?2 AND vector IS NULL
         AND NOT EXISTS(SELECT 1 FROM image_access WHERE dimensions<>?3)
         AND NOT EXISTS(SELECT 1 FROM visual_queue WHERE length(vector)<>?3*4)"
    } else {
        "UPDATE visual_queue SET embedding=?1 WHERE event=?2 AND embedding IS NULL
         AND NOT EXISTS(SELECT 1 FROM visual_access WHERE dimensions<>?3)
         AND NOT EXISTS(SELECT 1 FROM visual_queue WHERE length(embedding)<>?3*4)"
    };
    Ok(tx.execute(sql, params![bytes, id, vector.len() as i64])? == 1)
}

fn dimensions_match(tx: &Transaction<'_>) -> Result<bool> {
    let valid: bool = tx.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM visual_queue,visual_access
                           WHERE length(embedding)<>dimensions*4)
            AND NOT EXISTS(SELECT 1 FROM visual_queue,image_access
                           WHERE length(vector)<>dimensions*4)",
        [],
        |r| r.get(0),
    )?;
    if valid {
        tx.execute_batch(
            "UPDATE visual_access SET dimensions=(SELECT length(embedding)/4 FROM visual_queue WHERE embedding IS NOT NULL LIMIT 1)
               WHERE dimensions IS NULL;
             UPDATE image_access SET dimensions=(SELECT length(vector)/4 FROM visual_queue WHERE vector IS NOT NULL LIMIT 1)
               WHERE dimensions IS NULL;")?;
    }
    Ok(valid)
}

impl Ledger {
    /// Resolve free cache hits, then reserve at most one metered request.
    pub fn claim_rebuild(&mut self, spec: &GrantSpec, clock: &impl Clock) -> Result<Option<Work>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut r) =
            Record::load(&tx)?.filter(|r| r.job.status == "running" && r.pending.is_none())
        else {
            return Ok(None);
        };
        let work = r.claim(&tx, &Self::read(&tx)?, spec, clock.now())?;
        tx.commit()?;
        Ok(work)
    }

    /// Accept only the outstanding request and publish only a fully successful window.
    pub fn finish_rebuild(
        &mut self,
        spec: &GrantSpec,
        work: &Work,
        output: Output,
        clock: &impl Clock,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut r = Record::load(&tx)?
            .filter(|r| {
                r.job.scope == work.scope
                    && r.pending.as_ref().is_some_and(|p| p.token == work.token)
            })
            .ok_or(StoreError::Stale)?;
        let state = Self::read(&tx)?;
        if !r.review(&tx, &state, spec, clock.now())? {
            tx.commit()?;
            return Err(StoreError::Stale);
        }
        r.settle(&tx, &state, output)?;
        tx.commit()?;
        Ok(())
    }
}
