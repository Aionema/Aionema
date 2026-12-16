//! Exact search over the active room. Only the observations and vectors are
//! persisted here. Captions and media references always come from the ledger.
use super::*;

const IMAGE_SIMILARITY: f64 = 0.85;

enum Related<'a> {
    Recall(Option<&'a [f32]>),
    Similar,
}

pub(super) fn can_recall(s: &Subject, question: &Event) -> bool {
    s.retrieve_for(question)
        && !s.social.holds.contains_key(&question.id)
        && !s.social.superseded.contains_key(&question.id)
}

fn norm(vector: &[f32]) -> Option<f64> {
    if !(1..=16_384).contains(&vector.len()) {
        return None;
    }
    let length = vector
        .iter()
        .map(|&x| f64::from(x).powi(2))
        .sum::<f64>()
        .sqrt();
    (length.is_finite() && length > 0.0).then_some(length)
}

pub(super) fn encode(vector: &[f32]) -> Result<Vec<u8>> {
    norm(vector).ok_or(Error::InvalidEvent)?;
    Ok(vector
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect())
}

fn cosine(bytes: &[u8], query: &[f32], length: f64) -> Option<f64> {
    if bytes.len() != query.len() * 4 {
        return None;
    }
    let (mut dot, mut squared) = (0.0, 0.0);
    for (part, &q) in bytes.chunks_exact(4).zip(query) {
        let v = f64::from(f32::from_le_bytes(part.try_into().ok()?));
        dot += v * f64::from(q);
        squared += v * v;
    }
    let score = dot / (squared.sqrt() * length);
    score.is_finite().then_some(score)
}

fn decode(bytes: &[u8]) -> Option<(Vec<f32>, f64)> {
    let chunks = bytes.chunks_exact(4);
    if !chunks.remainder().is_empty() || chunks.len() > 16_384 {
        return None;
    }
    let vector: Vec<_> = chunks
        .map(|part| f32::from_le_bytes(part.try_into().expect("four-byte chunk")))
        .collect();
    let length = norm(&vector)?;
    Some((vector, length))
}

// Adjacent Han characters make useful local terms without requiring a
// tokenizer service. Keep the work per message bounded, even for long OCR.
fn terms(text: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for token in text.split(|c: char| !c.is_alphanumeric()) {
        if keys.len() >= 96 {
            break;
        }
        if token.is_empty() {
            continue;
        }
        if token
            .chars()
            .any(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
        {
            for (a, b) in token
                .chars()
                .zip(token.chars().skip(1))
                .take(96 - keys.len())
            {
                keys.insert(format!("{a}{b}"));
            }
        } else {
            keys.insert(token.to_owned());
        }
    }
    keys
}

pub(super) fn read_item(
    row: &rusqlite::Row<'_>,
    sources: &Sources<'_>,
    scope: &Scope,
) -> Result<Option<VisualItem>> {
    let id: String = row.get(0)?;
    let digest: String = row.get(1)?;
    let Some(event) = sources
        .subject
        .event(&id)
        .filter(|e| e.scope == *scope && sources.valid(e))
    else {
        return Ok(None);
    };
    if !matches!(&event.kind,EventKind::Message{media:Some(m),..} if m.digest==digest) {
        return Ok(None);
    }
    let picture: Picture = serde_json::from_str(&row.get::<_, String>(3)?)?;
    picture.validate().map_err(|_| StoreError::Format)?;
    Ok(Some(VisualItem {
        event: id,
        source_revision: row.get(4)?,
        version: u64::try_from(row.get::<_, i64>(5)?).map_err(|_| StoreError::Format)?,
        scope: scope.clone(),
        digest,
        at: row.get(2)?,
        caption: event.text.clone(),
        picture,
        match_kind: None,
        similarity_milli: None,
    }))
}

/// A query cannot be authorized by an unaccepted or future vector.
pub(super) fn index_available(
    db: &Connection,
    s: &Snapshot,
    generation: &str,
    scope: &Scope,
    before: Option<&str>,
) -> Result<bool> {
    let mut statement=db.prepare(
        "SELECT event FROM visual_sources WHERE generation=?1 AND scope=?2 AND embedding IS NOT NULL
         AND (?3 IS NULL OR revision<(SELECT revision FROM visual_sources WHERE event=?3))",
    )?;
    let mut rows = statement.query(params![generation, serde_json::to_string(scope)?, before])?;
    let sources = Sources::new(&s.subject);
    while let Some(row) = rows.next()? {
        if s.event(&row.get::<_, String>(0)?)
            .is_some_and(|e| e.scope == *scope && sources.valid(e))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Ledger {
    pub fn lookup_picture(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
    ) -> Result<Option<VisualItem>> {
        self.lookup_authorized_picture(generation, scope, id, None)
    }

    /// The current model may inspect its own temporary description only.
    pub fn planning_picture(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<Option<VisualItem>> {
        self.lookup_authorized_picture(generation, scope, id, Some(clock.now()))
    }

    fn lookup_authorized_picture(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
        for_turn: Option<i64>,
    ) -> Result<Option<VisualItem>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if !room_allowed(
            &tx,
            &state,
            generation,
            scope,
            for_turn.unwrap_or(state.committed_at),
        )? {
            return Ok(None);
        }
        let mut stmt = tx.prepare(
            "SELECT event,digest,at,picture,revision,version FROM visual_sources
             WHERE generation=?1 AND scope=?2 AND event=?3 AND picture IS NOT NULL",
        )?;
        let mut rows = stmt.query(params![generation, serde_json::to_string(scope)?, id])?;
        match rows.next()? {
            Some(row) => {
                let sources = if let Some(at) = for_turn {
                    Sources::for_turn(&state, id, at)
                } else {
                    Sources::new(&state.subject)
                };
                read_item(row, &sources, scope)
            }
            None => Ok(None),
        }
    }

    pub fn has_visual_index(&self, generation: &str, scope: &Scope) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        if !room_allowed(&tx, &s, generation, scope, s.committed_at)? {
            return Ok(false);
        }
        index_available(&tx, &s, generation, scope, None)
    }

    /// Operator inspection is a local substring search. It cannot issue queries
    /// to a model or change the interaction history.
    pub fn list_pictures(
        &self,
        generation: &str,
        scope: &Scope,
        search: &str,
    ) -> Result<Vec<VisualItem>> {
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        if !room_allowed(&tx, &s, generation, scope, s.committed_at)? {
            return Ok(vec![]);
        }
        let mut stmt = tx.prepare(
            "SELECT event,digest,at,picture,revision,version FROM visual_sources WHERE generation=?1 AND scope=?2
             AND picture IS NOT NULL ORDER BY revision DESC",
        )?;
        let mut rows = stmt.query(params![generation, serde_json::to_string(scope)?])?;
        let needle = search.trim().to_lowercase();
        let mut results = Vec::new();
        let sources = Sources::new(&s.subject);
        while let Some(row) = rows.next()? {
            if let Some(item) = read_item(row, &sources, scope)? {
                if needle.is_empty()
                    || item.caption.to_lowercase().contains(&needle)
                    || item.picture.index_text().to_lowercase().contains(&needle)
                {
                    results.push(item);
                    if results.len() == 50 {
                        break;
                    }
                }
            }
        }
        Ok(results)
    }

    /// Prioritize this attachment and an explicit quote. Long-term search
    /// observes the subject's recall controller and the incoming event horizon.
    pub fn recall_pictures(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
        query: Option<&[f32]>,
    ) -> Result<Vec<VisualItem>> {
        self.related_pictures(generation, scope, id, Related::Recall(query))
    }

    /// Compare a room's current pictures with an admitted original event.
    /// This local operator search may include pictures that arrived later.
    pub fn similar_pictures(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
    ) -> Result<Vec<VisualItem>> {
        self.related_pictures(generation, scope, id, Related::Similar)
    }

    fn related_pictures(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
        mode: Related<'_>,
    ) -> Result<Vec<VisualItem>> {
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        let similar = matches!(mode, Related::Similar);
        if !readable(&tx, &s, generation, scope, id, s.committed_at, similar)? {
            return Ok(vec![]);
        }
        let event = s.event(id).ok_or(StoreError::Stale)?;
        let EventKind::Message {
            media, reply_to, ..
        } = &event.kind
        else {
            return Ok(vec![]);
        };
        let digest = media.as_ref().map(|m| m.digest.as_str());
        if similar && digest.is_none() {
            return Ok(vec![]);
        }
        // A lexical match, shared image digest or cosine hit must not bring
        // an unrelated conversation back into a focused text exchange.
        // The operator's independent picture search keeps its room-wide scope.
        let thread = if !similar {
            s.reply_context_ids(id)
        } else {
            None
        };
        let referenced = reply_to
            .as_ref()
            .filter(|link| !similar && !link.to_subject)
            .and_then(|link| link.event.as_deref());
        let recall = !similar && can_recall(&s.subject, event);
        let text = event.text.trim().to_lowercase();
        let lexical = recall && !text.is_empty();
        let related = digest.is_some() && (similar || recall);
        let keys = if lexical {
            terms(&text)
        } else {
            BTreeSet::new()
        };
        let text_vector = match mode {
            Related::Recall(Some(query)) if lexical => norm(query).map(|len| (query, len)),
            _ => None,
        };
        let image_generation = if related {
            image_index::generation(&tx, generation)?
        } else {
            None
        };
        let image_vector = if let Some(key) = &image_generation {
            let bytes: Option<Vec<u8>> = tx.query_row(
                "SELECT vector FROM image_embeddings WHERE event=?1 AND generation=?2 AND status='done'",
                params![id, key],
                |r| r.get(0),
            ).optional()?;
            bytes.as_deref().and_then(decode)
        } else {
            None
        };
        let mut stmt = tx.prepare(
            "SELECT s.event,s.digest,s.at,s.picture,s.revision,s.version,CASE WHEN ?4 THEN s.embedding END,e.vector
             FROM visual_sources s LEFT JOIN image_embeddings e ON e.event=s.event AND e.generation=?8
             AND e.status='done'
             WHERE s.generation=?1 AND s.scope=?2 AND s.picture IS NOT NULL
             AND (?5 OR s.event=?3 OR s.event=?6 OR s.digest=?9 OR e.vector IS NOT NULL)
             AND ((?7 AND s.event<>?3 AND EXISTS(
                 SELECT 1 FROM visual_sources WHERE event=?3 AND picture IS NOT NULL))
                 OR (NOT ?7 AND s.revision<=(
                 SELECT revision FROM visual_sources WHERE event=?3)))
             ORDER BY s.revision DESC",
        )?;
        let mut rows = stmt.query(params![
            generation,
            serde_json::to_string(scope)?,
            id,
            text_vector.is_some(),
            lexical,
            referenced,
            similar,
            image_generation.as_ref().filter(|_| image_vector.is_some()),
            digest.filter(|_| related),
        ])?;
        let mut selected = Vec::new();
        let sources = if similar {
            Sources::new(&s.subject)
        } else {
            Sources::for_turn(&s, id, s.committed_at)
        };
        while let Some(row) = rows.next()? {
            if let Some(allowed) = &thread {
                let candidate: String = row.get(0)?;
                if candidate != id && !allowed.contains(&candidate) {
                    continue;
                }
            }
            let Some(mut item) = read_item(row, &sources, scope)? else {
                continue;
            };
            let (priority, score) = if item.event == id {
                (5, 0.0)
            } else if Some(item.event.as_str()) == referenced {
                (4, 0.0)
            } else if related && Some(item.digest.as_str()) == digest {
                item.match_kind = Some("same_file".into());
                (3, 0.0)
            } else if let Some(score) = score_image(row, image_vector.as_ref())? {
                item.match_kind = Some("visual_similarity".into());
                item.similarity_milli = Some((score.clamp(0.0, 1.0) * 1000.0).round() as u16);
                (2, score)
            } else if lexical {
                let source =
                    format!("{}\n{}", item.caption, item.picture.index_text()).to_lowercase();
                let document = terms(&source);
                let lexical =
                    keys.intersection(&document).count() as f64 / keys.len().max(1) as f64;
                let similarity = match (text_vector, row.get_ref(6)?) {
                    (Some((v, len)), rusqlite::types::ValueRef::Blob(b)) => {
                        cosine(b, v, len).filter(|d| *d >= 0.60).unwrap_or_default()
                    }
                    _ => 0.0,
                };
                let score = lexical + similarity;
                if score <= 0.0 {
                    continue;
                }
                (1, score)
            } else {
                continue;
            };
            // SQL returns newest first. Stable ties keep that order.
            selected.push((priority, score, item));
            selected.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
            selected.truncate(if similar { 50 } else { 3 });
        }
        Ok(selected.into_iter().map(|(_, _, item)| item).collect())
    }
}

fn score_image(row: &rusqlite::Row<'_>, query: Option<&(Vec<f32>, f64)>) -> Result<Option<f64>> {
    let (Some((vector, length)), rusqlite::types::ValueRef::Blob(bytes)) = (query, row.get_ref(7)?)
    else {
        return Ok(None);
    };
    Ok(cosine(bytes, vector, *length).filter(|score| *score >= IMAGE_SIMILARITY))
}
