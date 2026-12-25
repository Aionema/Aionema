//! Review only adjacent messages in one authorized group. A short read
//! cannot compose replies, invoke tools, promote observations or change identity.
//! Each focused message still needs its own normal, versioned planner decision.
use super::*;
use crate::{
    DialogueLine, EventKind, ModelCall, Stage,
    dialogue::Transcript,
    provider::group_review::{Input, ReviewModel, Verdict},
};
use aionema_life::{Audience, Scope};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Focus,
    Listen,
    Hold,
    Invalid,
    Stale,
    Unavailable,
    Budget,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub started_at: i64,
    pub position: u8,
    pub size: u8,
    pub result: Outcome,
    /// Only the first item carries the API meter. All items use the same
    /// turn ceiling, without multiplying the actual daily charge.
    pub model_call: Option<ModelCall>,
    pub(crate) spent: u64,
}

/// Draw uniformly over an inclusive range. UUIDv4's final four bytes have
/// no version or variant bits. Each batch freezes exactly one draw.
pub fn draw(min: u8, max: u8) -> u8 {
    if min >= max {
        return min;
    }
    let span = u32::from(max - min) + 1;
    let ceil = u32::MAX - u32::MAX % span;
    loop {
        let bits = Uuid::new_v4().as_u128() as u32;
        if bits < ceil {
            return min + (bits % span) as u8;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub size: u8,
    pub probability: u8,
    pub suggested: bool,
    pub priority: bool,
    pub selected: bool,
}

fn excerpt(text: &str, cap: usize) -> (&str, bool) {
    if cap == 0 {
        return (text, false);
    }
    match text.char_indices().nth(cap) {
        None => (text, false),
        Some((end, _)) => (&text[..end], true),
    }
}

/// Ephemeral identifiers carry no platform, account, message or room IDs.
#[derive(Default)]
struct Aliases {
    people: BTreeMap<String, usize>,
    lines: BTreeMap<(String, bool), i64>,
}

impl Aliases {
    fn row(&mut self, n: i64, line: &DialogueLine, addressed: bool, limit: usize) -> Value {
        let next = self.people.len() + 1;
        let by = if line.from_subject {
            0
        } else {
            *self.people.entry(line.speaker.clone()).or_insert(next)
        };
        let (text, short) = excerpt(&line.text, limit);
        let mut v = json!({"n":n,"by":by,"text":text});
        if !line.from_subject && line.display != line.speaker && !line.display.is_empty() {
            v["display"] = json!(excerpt(&line.display, 48).0)
        }
        if addressed {
            v["addressed"] = json!(true);
        }
        if short {
            v["truncated"] = json!(true);
        }
        if line.media.is_some() {
            v["media"] = json!(true);
        }
        if let Some(q) = &line.reply_to {
            let target = self
                .lines
                .get(&(q.event.clone(), q.from_subject))
                .copied()
                .unwrap_or(0);
            v["reply_to"] = json!(target);
            if q.from_subject {
                v["reply_self"] = json!(true);
            }
        } else if line.quote_unavailable {
            v["reply_to"] = json!(0);
        }
        self.lines
            .insert((line.event.clone(), line.from_subject), n);
        v
    }
}

impl Subject {
    pub(super) fn group_review_tokens(&self, id: &str) -> Option<u64> {
        self.trace
            .iter()
            .rev()
            .filter(|row| row.event == id)
            .take_while(|row| row.stage != Stage::Observed)
            .find_map(|r| match &r.stage {
                Stage::GroupReview(read) if read.result == Outcome::Focus => Some(read.spent),
                _ => None,
            })
    }

    /// Show later observations in a reviewed backlog, never unrelated newer
    /// messages. Their text has its own visibility and delivery dependencies.
    pub(crate) fn group_following(&self, event: &Event) -> Vec<Event> {
        let limit = self.history_limit(&event.scope);
        if limit == 0 || !personality::ordinary_message(event) {
            return vec![];
        }
        let Some(row) = self.trace.iter().rev().find(|row| {
            row.event == event.id
                && matches!(&row.stage, Stage::GroupReview(v) if v.result==Outcome::Focus)
        }) else {
            return vec![];
        };
        let view = Transcript::new(self, &event.scope, None);
        row.evidence
            .iter()
            .skip(1)
            .take(limit)
            .filter_map(|id| {
                let other = self.event(id)?;
                if other.scope != event.scope
                    || !view.has_source(id)
                    || !personality::ordinary_message(other)
                {
                    return None;
                }
                let mut item = other.clone();
                if let EventKind::Message {
                    reply_to, media, ..
                } = &mut item.kind
                {
                    // Reference and attachment authority belong to the actual
                    // target turn, never to a later contextual line.
                    *reply_to = None;
                    *media = None;
                }
                (!item.text.is_empty()).then_some(item)
            })
            .collect()
    }
}

impl Snapshot {
    pub fn group_capacity(&self, scope: &Scope) -> Result<usize> {
        if self.is_shadow()
            || self.lifecycle() != Lifecycle::Active
            || scope.audience != Audience::Group
            || self.source_access(scope)?.mode != access::Mode::Active
            || self.subject.external_profile(scope).is_none()
        {
            return Ok(0);
        }
        let max = self.room_policy(scope).group_planning.max_messages;
        Ok(if max > 1 { usize::from(max) } else { 0 })
    }

    fn review_input(
        &self,
        scope: &Scope,
        ids: &[String],
        at: i64,
        include_replies: bool,
    ) -> Result<Input> {
        if !(2..=self.group_capacity(scope)?).contains(&ids.len())
            || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
        {
            return Err(Error::Scope.into());
        }
        let s = &self.subject;
        // Match receipt order, not a platform timestamp, and reject a
        // manufactured batch that skips intervening same-room input.
        let first = s
            .trace
            .iter()
            .position(|v| v.stage == Stage::Observed && v.event == ids[0])
            .ok_or(StoreError::Stale)?;
        let observed = s.trace[first..]
            .iter()
            .filter(|r| r.stage == Stage::Observed)
            .filter_map(|r| {
                s.event(&r.event)
                    .filter(|e| e.scope == *scope)
                    .map(|e| (e, r))
            })
            .take(ids.len())
            .collect::<Vec<_>>();
        if observed.len() != ids.len()
            || observed.iter().zip(ids).any(|((e, r), id)| {
                e.id != *id
                    || r.receive_only
                    || r.reviewed
                    || (s.library.settings().planning_round_limit == 1
                        && r.sampling.is_none_or(|sample| {
                            !sample.selected || usize::from(sample.size) != ids.len()
                        }))
                    || !personality::ordinary_message(e)
                    || !self.needs_plan(id)
                    || s.closed(id, at).is_some()
                    || s.social.holds.contains_key(id)
                    || s.social.superseded.contains_key(id)
                    || s.trace.iter().any(|row| {
                        row.event == *id
                            && matches!(row.stage, Stage::GroupReview(_) | Stage::ModelRequested)
                    })
            })
        {
            return Err(StoreError::Stale);
        }
        let profile = self.room_policy(scope).group_planning;
        let count = usize::from(profile.recent_messages).min(s.history_limit(scope));
        let limit = usize::from(profile.preview_chars);
        let mut aliases = Aliases::default();
        let initial = observed[0].0;
        let prior = Transcript::new(s, scope, Some(&initial.id));
        let mut history = prior.context(None).0;
        if !include_replies {
            history.retain(|v| !v.from_subject);
        }
        let start = history.len().saturating_sub(count);
        let recent = history[start..]
            .iter()
            .enumerate()
            .map(|(i, line)| {
                aliases.row(
                    i as i64 - (history.len() - start) as i64,
                    line,
                    false,
                    limit,
                )
            })
            .collect::<Vec<_>>();
        let mut messages = Vec::with_capacity(ids.len());
        let visible = Transcript::new(s, scope, None);
        for (index, (e, row)) in observed.iter().enumerate() {
            let EventKind::Message {
                display,
                addressed,
                interaction: None,
                media,
                reply_to,
                ..
            } = &e.kind
            else {
                return Err(StoreError::Stale);
            };
            let target = reply_to.as_ref().and_then(|q| {
                let line = crate::LineRef {
                    event: q.event.clone()?,
                    from_subject: q.to_subject,
                };
                visible.contains(&line).then_some(line)
            });
            let item = DialogueLine {
                interaction: None,
                event: e.id.clone(),
                scope: scope.clone(),
                text: e.text.clone(),
                speaker: e.speaker.clone(),
                display: display.clone(),
                at: row.at,
                from_subject: false,
                media: media.clone(),
                topic: None,
                initiative: None,
                quote_unavailable: reply_to.is_some() && target.is_none(),
                reply_to: target,
            };
            messages.push(aliases.row(index as i64 + 1, &item, *addressed, limit));
        }
        let mut payload =
            json!({"name":self.birth().profile.name,"recent":recent,"messages":messages});
        if !s.aliases().is_empty() {
            payload["aliases"] = json!(s.aliases());
        }
        let mode = self.room_policy(scope).mode;
        if mode != participation::GroupMode::Open {
            payload["group_mode"] = json!(mode);
        }
        if let Some(persona) = s.persona_for(initial) {
            let mut summary = serde_json::Map::new();
            for (key, value) in [
                ("description", persona.description),
                ("style", persona.style),
                ("behavior", persona.behavior),
            ] {
                if !value.is_empty() {
                    summary.insert(key.into(), json!(excerpt(&value, 160).0));
                }
            }
            if !persona.preferences.is_empty() {
                summary.insert(
                    "preferences".into(),
                    json!(persona.preferences.iter().take(12).collect::<Vec<_>>()),
                );
            }
            if !summary.is_empty() {
                payload["persona"] = Value::Object(summary);
            }
            if !persona.audience_guidance.is_empty() {
                payload["room_prompt"] = json!(persona.audience_guidance);
            }
        }
        let prompt = s.room_prompt(initial);
        if !prompt.is_empty() {
            let initial = payload["room_prompt"].as_str().unwrap_or_default();
            payload["room_prompt"] = json!(format!("{initial}\n{prompt}").trim());
        }
        Ok(Input {
            scope: scope.clone(),
            planner: s
                .prompt_text()
                .custom(crate::provider::catalog::Prompt::Planner)
                .map(str::to_owned),
            payload,
        })
    }
}

fn authorized(s: &Snapshot, scope: &Scope, ids: &[String], at: i64, version: i64) -> bool {
    s.lifecycle() == Lifecycle::Active
        && !s.is_shadow()
        && s.subject.model_version(scope) == version
        && s.subject.external_profile(scope).is_some()
        && s.source_access(scope)
            .is_ok_and(|a| a.mode == access::Mode::Active)
        && ids.iter().all(|id| {
            s.event(id).is_some_and(|e| {
                e.scope == *scope
                    && personality::ordinary_message(e)
                    && !s.subject.social.holds.contains_key(id)
                    && !s.subject.social.superseded.contains_key(id)
                    && s.subject.closed(id, at).is_none()
            })
        })
}

fn valid_meter(p: &binding::ModelRef, m: &ModelCall) -> bool {
    m.template == "conversation-review-v1"
        && p.name == m.profile
        && p.provider == m.provider
        && p.model == m.requested_model
}

impl Ledger {
    /// Claim every reviewed opportunity before any external generation. A
    /// failed, malformed, expired or revoked read cannot be retried as full
    /// planning. On success only selected positions return to the ready queue.
    pub fn review_group(
        &mut self,
        scope: &Scope,
        ids: &[String],
        version: i64,
        include_replies: bool,
        clock: &impl Clock,
        model: &mut impl ReviewModel,
    ) -> Result<()> {
        let base = self.snapshot()?;
        let now = clock.now();
        base.active()?;
        base.check_time(now)?;
        if !authorized(&base, scope, ids, now, version) || !model.review_current() {
            return Err(StoreError::Stale);
        }
        editor::writable(&self.connection, scope, now)?;
        let input = base.review_input(scope, ids, now, include_replies)?;
        // A one-round batch has room for a full decision or a short review,
        // never both. Retain the original sample, use the most recent direct
        // address (otherwise the latest message), and consume the other
        // opportunities before the gateway visits the individual entries.
        if base.subject.library.settings().planning_round_limit == 1 {
            let focus = ids
                .iter()
                .rfind(|id| {
                    base.event(id)
                        .is_some_and(|e| base.mention_kind(e).is_some())
                })
                .or_else(|| ids.last())
                .ok_or(StoreError::Stale)?;
            return self.change_in_room(clock, "single_round_group", scope, |tx, state, at| {
                if base.revision != state.revision || !authorized(state, scope, ids, at, version) {
                    return Err(StoreError::Stale);
                }
                editor::writable(tx, scope, at)?;
                for id in ids {
                    if id != focus {
                        state.subject.pending.remove(id);
                        if let Some(a) = &mut state.attention {
                            a.claimed_for_delivery(id);
                        }
                        state.subject.log(at, id, Stage::Gated, vec![id.clone()]);
                    }
                }
                Ok(((), true))
            });
        }
        let pin = base
            .subject
            .external_profile(scope)
            .ok_or(StoreError::Stale)?;
        // A provider counter may take time. Neither credentials nor a DB
        // transaction are retained by a background queue while it runs.
        let quote = if base.attention.is_some() {
            Some(model.review_quote(&input).map_err(Error::Model)?)
        } else {
            None
        };
        if !model.review_current() {
            return Err(StoreError::Stale);
        }
        let nonce = Uuid::new_v4().simple().to_string();
        let claimed =
            self.change_in_room(clock, "claim_group_review", scope, |tx, state, at| {
                if base.revision != state.revision || !authorized(state, scope, ids, at, version) {
                    return Err(StoreError::Stale);
                }
                editor::writable(tx, scope, at)?;
                let booking = if let Some(a) = &mut state.attention {
                    let Some(b) = a.book_generation(scope, at, quote.ok_or(StoreError::Stale)?, 0)
                    else {
                        for id in ids {
                            a.claimed_for_delivery(id);
                            state.subject.log(
                                at,
                                id,
                                Stage::Budget("group_review".into()),
                                vec![id.clone()],
                            );
                        }
                        return Ok((None, true));
                    };
                    a.start_group_review(ids, &nonce, at)?;
                    Some(b)
                } else {
                    for id in ids {
                        if !state.subject.pending.remove(id) {
                            return Err(StoreError::Stale);
                        }
                    }
                    None
                };
                state
                    .subject
                    .log(at, &ids[0], Stage::ModelRequested, vec![ids[0].clone()]);
                Ok((Some((state.revision + 1, booking, at)), true))
            })?;
        let Some((revision, booking, started_at)) = claimed else {
            return Ok(());
        };
        let allowed = model.review_current()
            && self.head_revision()? == revision
            && authorized(&base, scope, ids, clock.now(), version)
            && !editor::locked(&self.connection, scope, clock.now())?;
        let response = allowed.then(|| model.review(&input));
        let current = allowed && model.review_current();
        let (decision, mut meter) = match response {
            Some(Ok((result, call))) => (result, Some(call)),
            _ => (None, None),
        };
        self.change_in_room(clock, "settle_group_review", scope, |tx, state, at| {
            let (over, spent) = if let Some(booking) = booking {
                booking.settle(
                    state.attention.as_mut().ok_or(StoreError::Stale)?,
                    scope,
                    meter.as_ref().map(|m| &m.usage),
                    allowed,
                )?
            } else {
                (false, 0)
            };
            let outcome = if !current
                || state.revision != revision
                || !authorized(state, scope, ids, at, version)
                || editor::locked(tx, scope, at)?
            {
                Outcome::Stale
            } else if over {
                Outcome::Budget
            } else if meter.is_none() {
                Outcome::Unavailable
            } else if !meter.as_ref().is_some_and(|m| valid_meter(pin, m))
                || !decision.as_ref().is_some_and(|d| d.valid(ids.len()))
            {
                Outcome::Invalid
            } else {
                Outcome::Listen
            };
            let verdict = decision.as_ref().filter(|_| outcome == Outcome::Listen);
            // Restrictions take precedence over a focus on an earlier item.
            // A compact read never creates a semantic annotation or profile.
            if let Some(Verdict { holds, .. }) = verdict {
                for hold in holds {
                    let id = &ids[hold.message - 1];
                    if let Some(e) = state.event(id).cloned() {
                        state.subject.review_hold(&e, hold.privacy, at);
                    }
                }
            }
            let mut changed = booking.is_some();
            for (i, id) in ids.iter().enumerate() {
                let present = state.event(id).is_some_and(|e| e.scope == *scope);
                let mut result = if outcome != Outcome::Listen {
                    outcome
                } else if state.subject.social.holds.contains_key(id) {
                    Outcome::Hold
                } else if verdict.is_some_and(|d| d.focus.contains(&(i + 1)))
                    || state.room_policy(scope).mode.requires_reply()
                        && state
                            .event(id)
                            .is_some_and(|e| state.mention_kind(e).is_some())
                {
                    Outcome::Focus
                } else {
                    Outcome::Listen
                };
                let promote = result == Outcome::Focus;
                if let Some(a) = &mut state.attention {
                    if !a.finish_group_review(id, &nonce, promote) {
                        result = Outcome::Stale;
                    }
                } else if promote {
                    state.subject.pending.insert(id.clone());
                }
                if !present {
                    continue;
                }
                let evidence = if result == Outcome::Focus {
                    ids[i..]
                        .iter()
                        .filter(|id| !state.subject.social.holds.contains_key(*id))
                        .cloned()
                        .collect()
                } else {
                    vec![id.clone()]
                };
                let record = Review {
                    started_at,
                    position: (i + 1) as u8,
                    size: ids.len() as u8,
                    result,
                    spent,
                    model_call: if i == 0 { meter.take() } else { None },
                };
                state
                    .subject
                    .log(at, id, Stage::GroupReview(Box::new(record)), evidence);
                changed = true;
            }
            Ok(((), changed))
        })
    }
}

/// A sample concerns whether the planner is consulted. It is never a
/// decision to participate, a semantic interpretation or a model call.
impl Ledger {
    pub fn sample_group(
        &mut self,
        scope: &Scope,
        ids: &[String],
        clock: &impl Clock,
    ) -> Result<bool> {
        self.change_in_room(clock, "sample_group", scope, |tx, state, at| {
            if scope.audience != Audience::Group
                || ids.is_empty()
                || state.is_shadow()
                || state.lifecycle() != Lifecycle::Active
                || state.source_access(scope)?.mode != access::Mode::Active
                || state.subject.external_profile(scope).is_none()
            {
                return Err(Error::Scope.into());
            }
            editor::writable(tx, scope, at)?;
            let settings = state.room_policy(scope).group_planning;
            if ids.len() > usize::from(settings.max_messages)
                || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
            {
                return Err(Error::InvalidEvent.into());
            }
            let mode = state.room_policy(scope).mode;
            let mut priority = mode.requires_reply();
            let mut indices = Vec::new();
            for id in ids {
                let event = state.event(id).ok_or(StoreError::Stale)?;
                if event.scope != *scope
                    || !personality::ordinary_message(event)
                    || !state.needs_plan(id)
                    || state.subject.closed(id, at).is_some()
                {
                    return Err(StoreError::Stale);
                }
                let index = state
                    .trace()
                    .iter()
                    .rposition(|r| r.stage == Stage::Observed && &r.event == id)
                    .ok_or(StoreError::Stale)?;
                if state.trace()[index].sampling.is_some()
                    || indices.last().is_some_and(|&prev| prev >= index)
                {
                    return Err(StoreError::Stale);
                }
                indices.push(index);
                priority |= state.mention_kind(event).is_some()
                    || matches!(
                        &event.kind,
                        EventKind::Message {
                            interaction: Some(_),
                            ..
                        }
                    );
            }
            // Never scan messages for names, keywords or sentence patterns.
            // A suggestion expires after the next batch, even when it skips.
            let previous = state.trace()[..indices[0]].iter().rev().find(|row| {
                row.stage == Stage::Observed
                    && state.event(&row.event).is_some_and(|e| e.scope == *scope)
            });
            let suggestion = previous
                .filter(|r| r.reviewed && !r.receive_only)
                .and_then(|r| state.subject.meaning(&r.event))
                .and_then(|m| m.next_attention);
            let low = settings.min_probability;
            let high = settings.max_probability;
            let probability = if priority {
                100
            } else {
                suggestion
                    .map(|v| v.clamp(low, high))
                    .unwrap_or_else(|| draw(low, high))
            };
            let selected = probability == 100 || (probability > 0 && draw(0, 99) < probability);
            let sample = Sample {
                size: ids.len() as u8,
                probability,
                suggested: !priority && suggestion.is_some(),
                priority,
                selected,
            };
            for (index, id) in indices.into_iter().zip(ids) {
                state.subject.trace[index].sampling = Some(sample);
                if !selected {
                    state.subject.pending.remove(id);
                    if let Some(a) = &mut state.attention {
                        a.claimed_for_delivery(id);
                    }
                    state.subject.log(at, id, Stage::Gated, vec![id.clone()]);
                }
            }
            Ok((selected, true))
        })
    }
}

#[cfg(test)]
mod tests;
