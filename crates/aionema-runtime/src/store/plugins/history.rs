//! Text-only history for an explicit command. References keep both sides
//! of an exchange distinct, including when a plugin retains a derived value.
use super::*;
use crate::{LineRef, dialogue::Transcript};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recent {
    pub limit: usize,
    pub include_replies: bool,
    pub hours: f64,
}

impl Recent {
    pub fn valid(&self) -> bool {
        (1..=100).contains(&self.limit) && (0.0..=24.0).contains(&self.hours)
    }
}

/// A projection never carries account, participant, room, attachment or event IDs.
#[derive(Serialize)]
pub struct Message {
    pub role: &'static str,
    pub at_ms: i64,
    pub text: String,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Sources {
    pub commands: Vec<String>,
    pub history: Vec<LineRef>,
}

impl Sources {
    pub fn valid(&self, s: &Subject, scope: &Scope, plugin: &str) -> bool {
        self.commands.iter().all(|id| allowed(s, scope, id, plugin))
            && history_valid(s, scope, &self.history)
    }
}

/// Recheck visibility, not recency. A later message does not invalidate a
/// stored observation, but withdrawal or a correction in its ancestry does.
pub(in crate::store) fn history_valid(s: &Subject, scope: &Scope, history: &[LineRef]) -> bool {
    if history.is_empty() {
        return true;
    }
    if !s.grant(scope).is_some_and(|g| g.can_send) {
        return false;
    }
    let view = Transcript::for_plugin(s, scope, None);
    history.iter().all(|line| view.contains(line))
}

pub(crate) fn append_answers(ids: &mut Vec<String>, history: &[LineRef]) {
    for line in history {
        if line.from_subject && !ids.contains(&line.event) {
            ids.push(line.event.clone());
        }
    }
}

pub(in crate::store) fn append_sources(
    ids: &mut Vec<String>,
    commands: &[String],
    history: &[LineRef],
) {
    for id in commands
        .iter()
        .chain(history.iter().map(|line| &line.event))
    {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
}

impl Ledger {
    /// Read at most one window before the invoking command in ledger order.
    /// The caller checks the command's current install and history permission.
    pub fn recent_for_plugin(
        &mut self,
        claim: &mut CommandClaim,
        params: Recent,
        clock: &impl Clock,
    ) -> Result<Vec<Message>> {
        if claim.read || !params.valid() {
            return Err(Error::InvalidEvent.into());
        }
        let (revision, rows, refs) =
            self.change_in_room(clock, "read_plugin_history", &claim.scope, |tx, s, at| {
                if !claim.live(tx, s, at, None)? {
                    return Err(StoreError::Stale);
                }
                let cutoff = at.saturating_sub((params.hours * 3_600_000.0) as i64);
                let view = Transcript::for_plugin(&s.subject, &claim.scope, Some(&claim.event));
                let mut rows = Vec::new();
                let mut refs = Vec::new();
                let mut bytes = 0;
                let mut encoded = 0;
                for (line, time, text) in view.recent_text() {
                    if time < cutoff || time > at || (line.from_subject && !params.include_replies)
                    {
                        continue;
                    }
                    if rows.len() == params.limit.min(32) || bytes + text.len() > 16384 {
                        break;
                    }
                    let message = Message {
                        role: if line.from_subject {
                            "assistant"
                        } else {
                            "user"
                        },
                        at_ms: time,
                        text: text.into(),
                    };
                    encoded += serde_json::to_vec(&message)?.len();
                    if encoded > 48 * 1024 {
                        break;
                    }
                    refs.push(line);
                    bytes += text.len();
                    rows.push(message);
                }
                rows.reverse();
                let mut evidence = vec![claim.event.clone()];
                append_sources(&mut evidence, &[], &refs);
                s.subject.log(
                    at,
                    &claim.event,
                    Stage::PluginHistory {
                        plugin: claim.plugin.clone(),
                        messages: rows.len() as u8,
                        replies: refs.iter().filter(|line| line.from_subject).count() as u8,
                    },
                    evidence,
                );
                Ok(((s.revision + 1, rows, refs), true))
            })?;
        claim.revision = revision;
        for line in refs {
            if !claim.history.contains(&line) {
                claim.history.push(line);
            }
        }
        claim.read = true;
        Ok(rows)
    }
}
