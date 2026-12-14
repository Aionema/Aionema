//! Exact search over the active room. Only the observations and vectors are
//! persisted here. Captions and media references always come from the ledger.
use super::*;

pub(super) fn can_recall(s: &Subject, question: &Event) -> bool {
    s.retrieve_for(question)
        && aionema_memory::learning::PersonalQuery::parse(&question.text).is_none()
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

// Adjacent Han characters make useful local terms without requiring a
// tokenizer service. Keep the work per message bounded, even for long OCR.
fn terms(text: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for token in text.split(|c: char| !c.is_alphanumeric()) {
        if keys.len() >= 96 {
            break;
        }
        if token.len() < 2
            || matches!(
                token,
                "the"
                    | "is"
                    | "do"
                    | "of"
                    | "it"
                    | "in"
                    | "on"
                    | "an"
                    | "my"
                    | "for"
                    | "to"
                    | "that"
                    | "what"
                    | "where"
                    | "when"
                    | "did"
                    | "you"
                    | "can"
                    | "was"
                    | "this"
                    | "at"
                    | "does"
                    | "image"
                    | "picture"
                    | "photo"
            )
        {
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

fn read_item(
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
        scope: scope.clone(),
        digest,
        at: row.get(2)?,
        caption: event.text.clone(),
        picture,
    }))
}

impl Ledger {
    pub fn lookup_picture(
        &self,
        generation: &str,
        scope: &Scope,
        id: &str,
    ) -> Result<Option<VisualItem>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if !room_allowed(&tx, &state, generation, scope, state.committed_at)? {
            return Ok(None);
        }
        let mut stmt = tx.prepare(
            "SELECT event,digest,at,picture FROM visual_sources
             WHERE generation=?1 AND scope=?2 AND event=?3 AND picture IS NOT NULL",
        )?;
        let mut rows = stmt.query(params![generation, serde_json::to_string(scope)?, id])?;
        match rows.next()? {
            Some(row) => read_item(row, &Sources::new(&state.subject), scope),
            None => Ok(None),
        }
    }

    pub fn has_visual_index(&self, generation: &str, scope: &Scope) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        if !room_allowed(&tx, &s, generation, scope, s.committed_at)? {
            return Ok(false);
        }
        let mut stmt=tx.prepare(
            "SELECT event FROM visual_sources WHERE generation=?1 AND scope=?2 AND embedding IS NOT NULL",
        )?;
        let mut rows = stmt.query(params![generation, serde_json::to_string(scope)?])?;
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
            "SELECT event,digest,at,picture FROM visual_sources WHERE generation=?1 AND scope=?2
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
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        if !eligible(&tx, &s, generation, scope, id, s.committed_at)? {
            return Ok(vec![]);
        }
        let event = s.event(id).ok_or(StoreError::Stale)?;
        let referenced = match &event.kind {
            EventKind::Message {
                reply_to: Some(link),
                ..
            } if !link.to_subject => link.event.as_deref(),
            _ => None,
        };
        let text = event.text.trim().to_lowercase();
        let recall = can_recall(&s.subject, event) && !text.is_empty();
        let keys = terms(&text);
        let vector = query
            .filter(|_| recall)
            .and_then(|v| norm(v).map(|len| (v, len)));
        let mut stmt = tx.prepare(
            "SELECT event,digest,at,picture,CASE WHEN ?4 THEN embedding END
             FROM visual_sources WHERE generation=?1 AND scope=?2 AND picture IS NOT NULL
             AND (?5 OR event=?3 OR event=?6)
             AND revision<=(SELECT revision FROM visual_sources WHERE event=?3)
             ORDER BY revision DESC",
        )?;
        let mut rows = stmt.query(params![
            generation,
            serde_json::to_string(scope)?,
            id,
            vector.is_some(),
            recall,
            referenced,
        ])?;
        let mut selected = Vec::new();
        let sources = Sources::new(&s.subject);
        while let Some(row) = rows.next()? {
            let Some(item) = read_item(row, &sources, scope)? else {
                continue;
            };
            let score = if item.event == id {
                4.0
            } else if Some(item.event.as_str()) == referenced {
                3.0
            } else if recall {
                let source =
                    format!("{}\n{}", item.caption, item.picture.index_text()).to_lowercase();
                let lexical = if source.contains(&text) {
                    1.0
                } else {
                    let count = keys
                        .iter()
                        .filter(|key| source.contains(key.as_str()))
                        .count();
                    count as f64 / keys.len().max(1) as f64
                };
                let similarity = match (vector, row.get_ref(4)?) {
                    (Some((v, len)), rusqlite::types::ValueRef::Blob(b)) => {
                        cosine(b, v, len).filter(|d| *d >= 0.60).unwrap_or_default()
                    }
                    _ => 0.0,
                };
                lexical + similarity
            } else {
                0.0
            };
            if score > 0.0 {
                // SQL returns newest first. Stable ties keep that order.
                selected.push((score, item));
                selected.sort_by(|a, b| b.0.total_cmp(&a.0));
                selected.truncate(3);
            }
        }
        Ok(selected.into_iter().map(|(_, item)| item).collect())
    }
}
