//! Deadline-aware topic nomination and the four resource ledgers for a native host.

use super::*;
use crate::retrieval::Controller;
use crate::{Choice, Context, EventKind, Stage, TokenQuote};
use aionema_life::Scope;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    MentionsOnly,
    EveryBatch,
    Relevant,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    /// Canonical serialized event bytes retained by the life and each conversation.
    pub retained_bytes: u64,
    pub conversation_bytes: u64,
    /// Total serialized native checkpoint bytes retained for this life.
    pub checkpoint_bytes: u64,
    /// Serialized hot topic entries; full observations remain in the native ledger.
    pub hot_bytes: u64,
    /// Entire turn: settled generations plus the next complete input and output reservation.
    pub turn_tokens: u64,
    pub online_tokens_per_day: u64,
    pub calls_per_group_per_day: u64,
    pub unaddressed_replies_per_group_per_day: u64,
    pub background_jobs_per_day: u64,
    #[serde(default)]
    pub background_tokens_per_day: u64,
    pub batch_ms: i64,
    pub window_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GroupUse {
    pub scope: Scope,
    pub calls: u64,
    pub unaddressed_replies: u64,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DayUse {
    pub tokens: u64,
    pub calls: u64,
    pub background_jobs: u64,
    #[serde(default)]
    pub background_tokens: u64,
    pub background_ms: u64,
    pub groups: Vec<GroupUse>,
}

fn conversation(scope: &Scope) -> Scope {
    let mut s = scope.clone();
    s.topic = None;
    s
}

impl DayUse {
    fn group(&mut self, scope: &Scope) -> &mut GroupUse {
        let group = conversation(scope);
        if let Some(i) = self.groups.iter().position(|g| g.scope == group) {
            return &mut self.groups[i];
        }
        self.groups.push(GroupUse {
            scope: group,
            calls: 0,
            unaddressed_replies: 0,
        });
        self.groups.last_mut().unwrap()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Topic {
    root: String,
    scope: Scope,
    members: Vec<String>,
    version: u64,
    ready_at: i64,
    deadline: i64,
    addressed: bool,
    pending: bool,
    claim: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StoredScope {
    pub scope: Scope,
    pub bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Attention {
    policy: Policy,
    limits: Limits,
    topics: Vec<Topic>,
    retained: u64,
    stored: Vec<StoredScope>,
    days: BTreeMap<i64, DayUse>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BudgetView {
    pub policy: Policy,
    pub limits: Limits,
    pub by_conversation: Vec<StoredScope>,
    pub retained_bytes: u64,
    pub hot_bytes: u64,
    pub days: BTreeMap<i64, DayUse>,
}

fn day(at: i64) -> i64 {
    at.div_euclid(86_400_000)
}
fn size<T: Serialize>(v: &T) -> Result<u64> {
    Ok(serde_json::to_vec(v)?.len() as u64)
}

/// A reservation belongs to the UTC day the particular request was authorized.
#[derive(Clone, Copy)]
pub(super) struct Booking {
    charged_day: i64,
    reserved: u64,
    quote: TokenQuote,
    earlier: u64,
}

/// Missing counters preserve the reservation. Inconsistent counters can
/// only increase the charge, and invalidate the corresponding model output.
pub(super) fn settle_quote(
    quote: TokenQuote,
    reserved: u64,
    usage: Option<&crate::TokenUsage>,
) -> (bool, u64) {
    let actual = usage.and_then(|m| m.total);
    let components = usage.and_then(|m| m.input?.checked_add(m.output?));
    let mismatch = usage.is_some_and(|m| {
        m.input.is_some_and(|n| n != quote.input) || m.output.is_some_and(|n| n > quote.max_output)
    }) || actual
        .is_some_and(|n| n > reserved || components.is_some_and(|parts| n < parts));
    let settlement = match (actual, components) {
        (Some(total), Some(parts)) if mismatch => reserved.max(total).max(parts),
        (Some(total), Some(_)) => total,
        _ => reserved
            .max(actual.unwrap_or(0))
            .max(components.unwrap_or(0)),
    };
    (mismatch, settlement)
}

impl Booking {
    pub(super) fn settle(
        self,
        attention: &mut Attention,
        scope: &Scope,
        usage: Option<&crate::TokenUsage>,
        allowed: bool,
    ) -> Result<(bool, u64)> {
        let Self {
            charged_day,
            reserved,
            quote,
            earlier,
        } = self;
        let (mismatch, settlement) = settle_quote(quote, reserved, usage);
        {
            let daily = attention
                .days
                .get_mut(&charged_day)
                .ok_or(StoreError::Stale)?;
            daily.tokens = daily.tokens.saturating_sub(reserved);
            if allowed {
                daily.tokens = daily.tokens.saturating_add(settlement);
            } else {
                daily.calls = daily.calls.saturating_sub(1);
                let group = daily.group(scope);
                group.calls = group.calls.saturating_sub(1);
            }
        }
        Ok((mismatch, settlement.saturating_add(earlier)))
    }
}

impl Attention {
    pub(super) fn clear_archive_work(&mut self) {
        self.topics.clear();
    }

    pub(super) fn checkpoint_limit(&self) -> u64 {
        self.limits.checkpoint_bytes
    }
    fn storage(&mut self, event: &Event) -> Result<()> {
        self.charge_bytes(&event.scope, size(event)?)
    }
    pub(super) fn charge_bytes(&mut self, scope: &Scope, bytes: u64) -> Result<()> {
        let scope = conversation(scope);
        let old = self.stored.iter().position(|s| s.scope == scope);
        let total = self
            .retained
            .checked_add(bytes)
            .ok_or(StoreError::Budget("storage overflow"))?;
        let scoped = old
            .map_or(0, |i| self.stored[i].bytes)
            .checked_add(bytes)
            .ok_or(StoreError::Budget("scope storage overflow"))?;
        if total > self.limits.retained_bytes || scoped > self.limits.conversation_bytes {
            return Err(StoreError::Budget("retained event quota"));
        }
        self.retained = total;
        match old {
            Some(i) => self.stored[i].bytes = scoped,
            None => self.stored.push(StoredScope {
                scope,
                bytes: scoped,
            }),
        }
        Ok(())
    }

    fn remove(
        &mut self,
        subject: &mut Subject,
        index: usize,
        at: i64,
        reason: Stage,
        trigger: Option<&str>,
    ) {
        let topic = self.topics.remove(index);
        subject.outbox.remove(&topic.root);
        let mut evidence = vec![topic.root.clone()];
        if let Some(id) = trigger {
            if id != topic.root {
                evidence.push(id.into());
            }
        }
        subject.log(at, &topic.root, reason, evidence);
    }

    fn expire(&mut self, subject: &mut Subject, at: i64) {
        for i in (0..self.topics.len()).rev() {
            if self.topics[i].deadline <= at {
                self.remove(subject, i, at, Stage::Expired, None);
            }
        }
    }

    pub(super) fn stop(&mut self, subject: &mut Subject, at: i64) {
        while !self.topics.is_empty() {
            self.remove(subject, self.topics.len() - 1, at, Stage::Cancelled, None);
        }
    }

    pub(super) fn cancel_room(&mut self, subject: &mut Subject, scope: &Scope, at: i64) {
        for i in (0..self.topics.len()).rev() {
            if self.topics[i].scope == *scope {
                self.remove(subject, i, at, Stage::Cancelled, None);
            }
        }
    }

    pub(super) fn has_planning_claim(&self, id: &str) -> bool {
        self.topics
            .iter()
            .any(|t| t.root == id && t.pending && t.claim.is_some())
    }

    pub(super) fn needs_plan(&self, id: &str) -> bool {
        self.topics
            .iter()
            .any(|t| t.root == id && t.pending && t.claim.is_none())
    }

    pub(super) fn skip(&mut self, subject: &mut Subject, id: &str, at: i64) -> bool {
        if let Some(i) = self
            .topics
            .iter()
            .position(|t| t.root == id && t.pending && t.claim.is_none())
        {
            self.remove(subject, i, at, Stage::DecisionUnavailable, None);
            return true;
        }
        false
    }

    pub(super) fn observe(&mut self, subject: &mut Subject, e: Event, at: i64) -> Result<bool> {
        if subject.event(&e.id).is_some() {
            return Ok(subject.ingest(e, &Timestamp(at), false)?);
        }
        // Snapshot, topic index and the event charge are committed together by Ledger.
        self.storage(&e)?;
        subject.ingest(e.clone(), &Timestamp(at), false)?;
        self.expire(subject, at);
        let external =
            personality::ordinary_message(&e) && subject.external_profile(&e.scope).is_some();
        let host_operation =
            matches!(e.kind, EventKind::Message { .. }) && !personality::ordinary_message(&e);
        let mut nomination_evidence = vec![e.id.clone()];
        let related = |topic: &Topic, id: &str| {
            topic.scope == e.scope && (topic.root == id || topic.members.iter().any(|m| m == id))
        };
        let (addressed, relevant, deadline, follow) = match &e.kind {
            EventKind::Answer { question } | EventKind::Withdraw { question } => {
                if let Some(i) = self.topics.iter().position(|t| related(t, question)) {
                    let reason = if matches!(e.kind, EventKind::Answer { .. }) {
                        Stage::Answered
                    } else {
                        Stage::Withdrawn
                    };
                    self.remove(subject, i, at, reason, Some(&e.id));
                }
                return Ok(true);
            }
            EventKind::Initiative { .. } => return Err(Error::InvalidEvent.into()),
            EventKind::Statement { .. }
            | EventKind::ResearchRevision { .. }
            | EventKind::Inherited { .. }
            | EventKind::Continued { .. } => return Ok(true),
            _ if subject.admission_failure(&e).is_some() => return Ok(true),
            EventKind::Question {
                addressed,
                key,
                deadline,
            } => {
                let fact = if self.policy == Policy::Relevant {
                    key.as_ref()
                        .and_then(|k| subject.memory().as_of(&e.scope, k, at, at))
                } else {
                    None
                };
                let relevant = fact.is_some();
                nomination_evidence.extend(fact.map(|f| f.event.clone()));
                (*addressed, relevant, *deadline, None)
            }
            EventKind::FollowUp { question } => (
                false,
                false,
                at.saturating_add(self.limits.window_ms),
                Some(question.as_str()),
            ),
            EventKind::Message {
                addressed,
                deadline,
                ..
            } => (*addressed || host_operation, false, *deadline, None),
            EventKind::Chat => (false, false, at.saturating_add(self.limits.window_ms), None),
        };
        if deadline <= at {
            subject.log(at, &e.id, Stage::Expired, vec![e.id.clone()]);
            return Ok(true);
        }
        if matches!(e.kind, EventKind::Question { .. }) {
            if let Some((stage, evidence)) = subject.closed(&e.id, at) {
                subject.log(at, &e.id, stage, evidence);
                return Ok(true);
            }
        }
        let existing = self.topics.iter().position(|topic| match follow {
            Some(id) => related(topic, id),
            None => {
                !matches!(e.kind, EventKind::Message { .. })
                    && !host_operation
                    && e.scope.topic.is_some()
                    && e.scope == topic.scope
                    && !subject.event(&topic.root).is_some_and(|v| {
                        matches!(v.kind, EventKind::Initiative { .. })
                            || matches!(v.kind, EventKind::Message { .. })
                                && (!personality::ordinary_message(v)
                                    || subject.external_profile(&v.scope).is_some())
                    })
            }
        });
        if let Some(i) = existing {
            let topic = &mut self.topics[i];
            if matches!(e.kind, EventKind::Chat) && (!topic.pending || topic.claim.is_some()) {
                return Ok(true);
            }
            topic.members.push(e.id.clone());
            topic.version += 1;
            topic.addressed |= addressed;
            topic.deadline = topic.deadline.min(deadline);
            topic.ready_at = topic.ready_at.min(topic.deadline - 1);
            topic.pending = true;
            topic.claim = None;
            if subject.outbox.remove(&topic.root).is_some() {
                subject.log(
                    at,
                    &topic.root,
                    Stage::EvidenceChanged,
                    vec![topic.root.clone(), e.id.clone()],
                );
            }
            subject.log(
                at,
                &topic.root,
                Stage::Topic {
                    reason: "follow_up".into(),
                    version: topic.version,
                    ready_at: topic.ready_at,
                    deadline: topic.deadline,
                },
                vec![topic.root.clone(), e.id.clone()],
            );
            subject.log(
                at,
                &e.id,
                Stage::Coalesced,
                vec![topic.root.clone(), e.id.clone()],
            );
            if self.hot_reservation()? > self.limits.hot_bytes {
                self.remove(
                    subject,
                    i,
                    at,
                    Stage::Budget("hot_index".into()),
                    Some(&e.id),
                );
            }
            return Ok(true);
        }
        let eligible = matches!(e.kind, EventKind::Message { .. })
            || match self.policy {
                Policy::MentionsOnly => addressed,
                Policy::EveryBatch => true,
                Policy::Relevant => addressed || relevant,
            };
        if !eligible || follow.is_some() {
            subject.log(at, &e.id, Stage::Gated, vec![e.id.clone()]);
            return Ok(true);
        }
        self.topics.push(Topic {
            root: e.id.clone(),
            scope: e.scope,
            members: vec![],
            version: 1,
            // A live ingress handler plans this exact observation once. It
            // has no background batch poller to wake it up a second time.
            ready_at: if external || host_operation {
                at
            } else {
                at.saturating_add(self.limits.batch_ms).min(deadline - 1)
            },
            deadline,
            addressed,
            pending: true,
            claim: None,
        });
        if self.hot_reservation()? > self.limits.hot_bytes {
            self.remove(
                subject,
                self.topics.len() - 1,
                at,
                Stage::Budget("hot_index".into()),
                None,
            );
        } else {
            let initial = self.topics.last().unwrap();
            let reason = if external {
                "external_model"
            } else if addressed {
                "addressed"
            } else if self.policy == Policy::Relevant {
                "scoped_promise"
            } else {
                "batch"
            };
            subject.log(
                at,
                &e.id,
                Stage::Topic {
                    reason: reason.into(),
                    version: initial.version,
                    ready_at: initial.ready_at,
                    deadline: initial.deadline,
                },
                nomination_evidence.clone(),
            );
            subject.log(at, &e.id, Stage::Nominated, nomination_evidence);
        }
        Ok(true)
    }

    pub(super) fn recalled(
        &mut self,
        subject: &mut Subject,
        scope: &Scope,
        target: &str,
        at: i64,
        trigger: &str,
    ) {
        if let Some(i) = self.topics.iter().position(|t| {
            t.scope == *scope && (t.root == target || t.members.iter().any(|id| id == target))
        }) {
            self.remove(subject, i, at, Stage::Withdrawn, Some(trigger));
        }
    }

    pub(super) fn start_group_review(
        &mut self,
        ids: &[String],
        nonce: &str,
        at: i64,
    ) -> Result<()> {
        for id in ids {
            let topic = self
                .topics
                .iter_mut()
                .find(|t| {
                    t.root == *id
                        && t.members.is_empty()
                        && t.pending
                        && t.claim.is_none()
                        && t.ready_at <= at
                        && at < t.deadline
                })
                .ok_or(StoreError::Stale)?;
            topic.claim = Some(nonce.to_owned());
        }
        Ok(())
    }

    pub(super) fn finish_group_review(&mut self, id: &str, nonce: &str, focus: bool) -> bool {
        let Some(i) = self
            .topics
            .iter()
            .position(|t| t.root == id && t.claim.as_deref() == Some(nonce))
        else {
            return false;
        };
        if focus {
            self.topics[i].claim = None;
        } else {
            self.topics.remove(i);
        }
        true
    }

    pub(super) fn claimed_for_delivery(&mut self, id: &str) {
        self.topics.retain(|t| t.root != id);
    }

    fn hot_reservation(&self) -> Result<u64> {
        // A 32-character claim string replaces JSON null during inference.
        Ok(self.hot_size()? + self.topics.iter().filter(|t| t.claim.is_none()).count() as u64 * 30)
    }

    fn hot_size(&self) -> Result<u64> {
        self.topics.iter().map(size).sum()
    }

    fn runnable(&self, id: &str, at: i64) -> Option<&Topic> {
        self.topics.iter().find(|t| {
            t.root == id && t.pending && t.claim.is_none() && t.ready_at <= at && at < t.deadline
        })
    }

    fn context(subject: &Subject, topic: &Topic, at: i64) -> Context {
        let mut ctx = subject.context(&topic.root, at);
        if !topic.members.is_empty() {
            ctx.related = topic
                .members
                .iter()
                .filter_map(|m| subject.event(m).cloned())
                .collect();
        }
        ctx
    }

    pub(super) fn book_generation(
        &mut self,
        scope: &Scope,
        at: i64,
        quote: TokenQuote,
        used: u64,
    ) -> Option<Booking> {
        if used
            .checked_add(quote.input)?
            .checked_add(quote.max_output)?
            > self.limits.turn_tokens
        {
            return None;
        }
        let reserved = self.reserve(scope, at, quote)?;
        Some(Booking {
            charged_day: day(at),
            reserved,
            quote,
            earlier: 0,
        })
    }

    fn reserve(&mut self, scope: &Scope, at: i64, quote: TokenQuote) -> Option<u64> {
        let requested = quote.input.checked_add(quote.max_output)?;
        if requested > self.limits.turn_tokens {
            return None;
        }
        let daily = self.days.entry(day(at)).or_default();
        let charged = daily.tokens.checked_add(requested)?;
        if charged > self.limits.online_tokens_per_day {
            return None;
        }
        let group = daily.group(scope);
        if group.calls >= self.limits.calls_per_group_per_day {
            return None;
        }
        group.calls += 1;
        daily.calls += 1;
        daily.tokens = charged;
        Some(requested)
    }

    pub(super) fn start_background(&mut self, at: i64) -> Result<()> {
        let usage = self.days.entry(day(at)).or_default();
        if usage.background_jobs >= self.limits.background_jobs_per_day {
            return Err(StoreError::Budget("background job quota"));
        }
        usage.background_jobs += 1;
        Ok(())
    }
    pub(super) fn reserve_background(&mut self, at: i64, quote: TokenQuote) -> Result<u64> {
        let tokens = quote
            .input
            .checked_add(quote.max_output)
            .ok_or(StoreError::Budget("background token overflow"))?;
        let d = self.days.entry(day(at)).or_default();
        let charged = d
            .background_tokens
            .checked_add(tokens)
            .ok_or(StoreError::Budget("background token overflow"))?;
        if tokens > self.limits.turn_tokens || charged > self.limits.background_tokens_per_day {
            return Err(StoreError::Budget("background token quota"));
        }
        d.background_tokens = charged;
        Ok(tokens)
    }
    pub(super) fn settle_background(&mut self, at: i64, reserved: u64, actual: Option<u64>) {
        let d = self.days.entry(day(at)).or_default();
        d.background_tokens = d
            .background_tokens
            .saturating_sub(reserved)
            .saturating_add(actual.unwrap_or(reserved));
    }
    pub(super) fn forget_hot(&mut self, ids: &std::collections::BTreeSet<String>) {
        self.topics
            .retain(|t| !ids.contains(&t.root) && !t.members.iter().any(|id| ids.contains(id)));
    }
    pub(super) fn remeasure(&mut self, subject: &Subject, tx: &Transaction<'_>) -> Result<()> {
        self.retained = 0;
        self.stored.clear();
        for e in subject.events.values() {
            self.storage(e)?;
        }
        let mut stmt =
            tx.prepare("SELECT scope,SUM(length(data)) FROM chat_media GROUP BY scope")?;
        for entry in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (scope, bytes) = entry?;
            self.charge_bytes(&serde_json::from_str(&scope)?, bytes as u64)?;
        }
        let mut stmt=tx.prepare("SELECT scope,SUM(length(CAST(record AS BLOB))) FROM archive_objects WHERE record IS NOT NULL GROUP BY scope")?;
        for entry in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (scope, bytes) = entry?;
            self.charge_bytes(&serde_json::from_str(&scope)?, bytes as u64)?;
        }
        Ok(())
    }

    pub(super) fn finish_background(&mut self, at: i64, ms: u64) {
        self.days.entry(day(at)).or_default().background_ms += ms;
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct StorageUse {
    pub event_payload_bytes: u64,
    pub checkpoint_bytes: u64,
    pub trial_record_bytes: u64,
    pub database_page_bytes: u64,
    pub wal_bytes: u64,
}

pub(super) fn unsigned_count(row: &rusqlite::Row<'_>) -> rusqlite::Result<u64> {
    let value: i64 = row.get(0)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, value))
}

pub(super) fn checkpoint_bytes(connection: &Connection) -> Result<u64> {
    Ok(connection.query_row(
        "SELECT COALESCE(SUM(length(CAST(snapshot AS BLOB))),0) FROM checkpoints",
        [],
        unsigned_count,
    )?)
}

impl Snapshot {
    /// An admitted wake is independent of ordinary batch nominations. A
    /// scheduled life still pays its normal storage, token and reply budgets.
    pub(super) fn schedule_initiative(&mut self, id: &str, at: i64) -> Result<()> {
        let Some(a) = self.attention.as_mut() else {
            self.subject.pending.insert(id.to_owned());
            return Ok(());
        };
        // A quiet chat may be the first wake since another topic expired.
        // Free its reservation before charging this opportunity.
        a.expire(&mut self.subject, at);
        let event = self.subject.event(id).ok_or(StoreError::Format)?;
        let EventKind::Initiative { deadline, .. } = event.kind else {
            return Err(StoreError::Format);
        };
        a.storage(event)?;
        a.topics.push(Topic {
            root: id.into(),
            scope: event.scope.clone(),
            members: vec![],
            version: 1,
            ready_at: at,
            deadline,
            addressed: false,
            pending: true,
            claim: None,
        });
        if a.hot_reservation()? > a.limits.hot_bytes {
            return Err(StoreError::Budget("initiative topic capacity"));
        }
        Ok(())
    }

    pub fn retrieval_controller(&self) -> Option<&Controller> {
        self.subject.retrieval.as_ref()
    }
    pub fn outstanding_topics(&self) -> usize {
        self.attention.as_ref().map_or(0, |a| a.topics.len())
    }

    pub fn budget(&self) -> Result<Option<BudgetView>> {
        self.attention
            .as_ref()
            .map(|a| {
                Ok(BudgetView {
                    policy: a.policy,
                    limits: a.limits.clone(),
                    by_conversation: a.stored.clone(),
                    retained_bytes: a.retained,
                    hot_bytes: a.hot_size()?,
                    days: a.days.clone(),
                })
            })
            .transpose()
    }
}

impl Ledger {
    pub fn storage_usage(&self) -> Result<StorageUse> {
        let state = self.snapshot()?;
        let event_payload_bytes = state.subject.events.values().map(size).sum::<Result<_>>()?;
        let page_size: u64 =
            self.connection
                .pragma_query_value(None, "page_size", unsigned_count)?;
        let pages: u64 = self
            .connection
            .pragma_query_value(None, "page_count", unsigned_count)?;
        // Read-only inspections also support ledgers predating either trial table.
        let version = self
            .connection
            .pragma_query_value(None, "user_version", unsigned_count)?;
        let mut trial_record_bytes = 0;
        if version >= 2 {
            trial_record_bytes = self.connection.query_row(
                "SELECT COALESCE(SUM(length(CAST(result AS BLOB))),0) FROM research_trials",
                [],
                unsigned_count,
            )?;
        }
        if version >= 15 {
            trial_record_bytes += self.connection.query_row(
                "SELECT COALESCE(SUM(length(CAST(record AS BLOB))),0) FROM personality_trials",
                [],
                unsigned_count,
            )?;
        }
        let wal_bytes = match self
            .connection
            .path()
            .map(|p| std::fs::metadata(format!("{p}-wal")))
        {
            Some(Ok(info)) => info.len(),
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(StoreError::Io(e));
            }
            _ => 0,
        };
        Ok(StorageUse {
            event_payload_bytes,
            checkpoint_bytes: checkpoint_bytes(&self.connection)?,
            trial_record_bytes,
            database_page_bytes: page_size * pages,
            wal_bytes,
        })
    }

    pub fn configure_attention(
        &mut self,
        policy: Policy,
        limits: Limits,
        clock: &impl Clock,
    ) -> Result<()> {
        if limits.batch_ms < 0 || limits.window_ms <= 0 {
            return Err(StoreError::Budget("invalid batching interval"));
        }
        self.change(clock, "configure_attention", |tx, state, at| {
            if checkpoint_bytes(tx)? > limits.checkpoint_bytes {
                return Err(StoreError::Budget("checkpoint quota below current usage"));
            }
            if !matches!(
                state.lifecycle,
                Lifecycle::Staged | Lifecycle::Active | Lifecycle::Suspended
            ) {
                return Err(StoreError::Inactive);
            }
            let mut a = state.attention.take().unwrap_or_else(|| Attention {
                policy,
                limits: limits.clone(),
                topics: vec![],
                retained: 0,
                stored: vec![],
                days: BTreeMap::new(),
            });
            a.stop(&mut state.subject, at);
            state.subject.cancel_work(at);
            a.policy = policy;
            a.limits = limits;
            a.remeasure(&state.subject, tx)?;
            state.attention = Some(a);
            Ok(((), true))
        })
    }

    /// The earliest eligible deadline wins, with addressed messages first at equal deadlines.
    pub fn next_topic(&mut self, clock: &impl Clock) -> Result<Option<String>> {
        self.change(clock, "expire_topics", |_, s, at| {
            s.active()?;
            let a = s
                .attention
                .as_mut()
                .ok_or(StoreError::Budget("attention policy is unset"))?;
            let count = a.topics.len();
            a.expire(&mut s.subject, at);
            let next = a
                .topics
                .iter()
                .filter(|t| t.pending && t.claim.is_none() && t.ready_at <= at)
                .min_by_key(|t| (t.deadline, !t.addressed, t.ready_at, &t.root))
                .map(|t| t.root.clone());
            Ok((next, count != a.topics.len()))
        })
    }

    fn abandon_hook_claim(&mut self, id: &str, nonce: &str, clock: &impl Clock) -> Result<()> {
        self.change(clock, "hook_quote_failed", |_, state, at| {
            let Some(a) = state.attention.as_mut() else {
                return Ok(((), false));
            };
            let Some(i) = a
                .topics
                .iter()
                .position(|t| t.root == id && t.claim.as_deref() == Some(nonce))
            else {
                return Ok(((), false));
            };
            a.remove(&mut state.subject, i, at, Stage::DecisionUnavailable, None);
            Ok(((), true))
        })
    }

    pub(super) fn decide_scheduled(
        &mut self,
        id: &str,
        expected: Option<i64>,
        clock: &impl Clock,
        model: &mut impl Model,
    ) -> Result<()> {
        let base = self.snapshot()?;
        base.active()?;
        let at = clock.now();
        base.check_time(at)?;
        let Some(topic) = base.attention.as_ref().and_then(|a| a.runnable(id, at)) else {
            return Ok(());
        };
        let initiative = matches!(
            base.event(id).map(|e| &e.kind),
            Some(EventKind::Initiative { .. })
        );
        if initiative && !base.initiative_valid(id, at) {
            return Err(StoreError::Stale);
        }
        let binding = base.subject.model_version(&topic.scope);
        let learning = base.subject.learning_version();
        let room_generation = base.subject.room_generation(&topic.scope);
        if expected.is_some_and(|v| v != binding) {
            return Err(StoreError::Stale);
        }
        let personality = base.subject.personality_version(&topic.scope);
        let basis = model.personality_basis().cloned();
        base.check_planning_basis(&self.connection, id, expected, basis.as_ref())?;
        let earlier = base.subject.group_review_tokens(id).unwrap_or(0);
        let mut ctx = Attention::context(&base.subject, topic, at);
        self.prepare_recall(&base, &mut ctx, at, model.visual_basis());
        let sources = base.outbound(&topic.scope, ctx.knowledge.iter().map(|k| &k.permit))?;
        super::editor::writable(&self.connection, &ctx.question.scope, at)?;
        let control = base.subject.control_feedback(id);
        let host_operation = matches!(ctx.question.kind, EventKind::Message { .. })
            && !personality::ordinary_message(&ctx.question);
        let nonce = Uuid::new_v4().simple().to_string();
        let hooks = !host_operation && model.hook_generation().is_some();
        // A hook can run while constructing the exact input for the counter.
        // Own the topic durably before invoking it, even if the worker crashes.
        // The budget is still charged only after a successful quote.
        let quote_revision = if hooks {
            self.change(clock, "claim_hooks", |tx, state, at| {
                super::editor::writable(tx, &topic.scope, at)?;
                state.active()?;
                state.check_planning_basis(tx, id, expected, model.personality_basis())?;
                if (state.revision != base.revision
                    && (!Self::participation_only(tx, base.revision)?
                        || !state.same_initiative_input(&base, id, at)))
                    || model.personality_basis() != basis.as_ref()
                {
                    return Err(StoreError::Stale);
                }
                let a = state.attention.as_mut().ok_or(StoreError::Stale)?;
                let slot = a
                    .topics
                    .iter_mut()
                    .find(|t| t.root == id && t.deadline > at)
                    .ok_or(StoreError::Stale)?;
                slot.claim = Some(nonce.clone());
                Ok((state.revision + 1, true))
            })?
        } else {
            base.revision
        };
        model.planning_revision(quote_revision);
        // A provider can receive the entire prompt to count tokens. Honor
        // withdrawals even when they race acquisition of the planning slot.
        if !self.recall_current(&ctx, clock.now())
            || self.head_revision()? != quote_revision
                && (!Self::participation_only(&self.connection, quote_revision)?
                    || !self
                        .snapshot()?
                        .same_initiative_input(&base, id, clock.now()))
        {
            if hooks {
                self.abandon_hook_claim(id, &nonce, clock)?;
            }
            return Err(StoreError::Stale);
        }
        let quote = if host_operation {
            TokenQuote {
                input: 0,
                max_output: 0,
            }
        } else {
            match model.token_quote(&ctx) {
                Ok(quote) => quote,
                Err(error) => {
                    if hooks {
                        self.abandon_hook_claim(id, &nonce, clock)?;
                    }
                    return Err(Error::Model(error).into());
                }
            }
        };
        let reservation = self.change(clock, "reserve_model", |tx, state, at| {
            super::editor::writable(tx, &ctx.question.scope, at)?;
            state.active()?;
            if !sources.current(state)
                || (initiative && !state.initiative_valid(id, at))
                || ctx
                    .chat
                    .as_ref()
                    .and_then(|c| c.recall.as_ref())
                    .is_some_and(|read| {
                        !recall::tool_current(tx, state, &ctx, read, at).unwrap_or(false)
                    })
            {
                return Err(StoreError::Stale);
            }
            if hooks {
                // Only delivery restrictions may change between claim and reservation.
                if state.revision != quote_revision
                    && !Self::participation_only(tx, quote_revision)?
                {
                    return Err(StoreError::Stale);
                }
            } else {
                state.check_planning_basis(tx, id, expected, model.personality_basis())?;
            }
            if model.personality_basis() != basis.as_ref() {
                return Err(StoreError::Stale);
            }
            let a = state.attention.as_mut().ok_or(StoreError::Stale)?;
            let current = if hooks {
                a.topics
                    .iter()
                    .find(|t| t.root == id && t.claim.as_deref() == Some(&nonce) && at < t.deadline)
            } else {
                a.runnable(id, at)
            }
            .ok_or(StoreError::Stale)?;
            if state.subject.learning_version() != learning
                || state.subject.room_generation(&topic.scope) != room_generation
                || state.subject.model_version(&topic.scope) != binding
                || current.version != topic.version
                || !ctx.matches_base(Attention::context(&state.subject, current, at))
            {
                return Err(StoreError::Stale);
            }
            let amount = if host_operation {
                Some(0)
            } else {
                a.book_generation(&ctx.question.scope, at, quote, earlier)
                    .map(|b| b.reserved)
            };
            let Some(amount) = amount else {
                let i = a.topics.iter().position(|t| t.root == id).unwrap();
                a.remove(
                    &mut state.subject,
                    i,
                    at,
                    Stage::Budget("inference".into()),
                    None,
                );
                return Ok((None, true));
            };
            let current = a.topics.iter_mut().find(|t| t.root == id).unwrap();
            current.claim = Some(nonce.clone());
            if initiative || hooks && personality::ordinary_message(&ctx.question) {
                state
                    .subject
                    .log(at, id, Stage::ModelRequested, ctx.evidence());
            }
            Ok((Some((day(at), amount, state.revision + 1)), true))
        });
        if hooks && reservation.is_err() {
            self.abandon_hook_claim(id, &nonce, clock)?;
        }
        let Some((charged_day, reserved, mut reserved_revision)) = reservation? else {
            return Ok(());
        };
        // A quote can perform network I/O. Check once more after the committed
        // reservation before sending any context to the generation endpoint.
        model.planning_revision(reserved_revision);
        let now = clock.now();
        let allowed = if !self.recall_current(&ctx, now)
            || now >= topic.deadline
            || model.personality_basis() != basis.as_ref()
            || super::editor::locked(&self.connection, &topic.scope, now)?
        {
            false
        } else if basis.is_some() || initiative {
            let snapshot = self.snapshot()?;
            (snapshot.revision == reserved_revision
                || Self::participation_only(&self.connection, reserved_revision)?)
                && snapshot.subject.room_generation(&topic.scope) == room_generation
                && snapshot.lifecycle == Lifecycle::Active
                && (!initiative || snapshot.initiative_valid(id, now))
        } else if self.head_revision()? == reserved_revision {
            true
        } else {
            // A recall or correction can change an inferred topic without
            // changing any source grant. Verify the actual reserved context.
            let snapshot = self.snapshot()?;
            snapshot.lifecycle == Lifecycle::Active
                && sources.current(&snapshot)
                && snapshot.subject.model_version(&topic.scope) == binding
                && snapshot.subject.learning_version() == learning
                && snapshot.subject.room_generation(&topic.scope) == room_generation
                && snapshot.subject.personality_version(&topic.scope) == personality
                && snapshot.turn_visual_current(
                    &self.connection,
                    &topic.scope,
                    id,
                    model.visual_basis(),
                )?
                && snapshot.attention.as_ref().is_some_and(|a| {
                    a.topics.iter().any(|t| {
                        t.root == id
                            && t.claim.as_deref() == Some(&nonce)
                            && t.version == topic.version
                            && ctx.matches_base(Attention::context(&snapshot.subject, t, now))
                    })
                })
        };
        let mut generated = if !allowed {
            Err("planning authorization changed during reservation".to_owned())
        } else if let Some(reply) = control {
            Ok(crate::DecisionPlan {
                reply_to: Default::default(),
                meaning: None,
                tool: None,
                commitments: vec![],
                topic: None,
                choice: Choice::Reply(reply.into()),
                model: None,
                learning: vec![],
                knowledge: None,
            })
        } else {
            model.plan(&ctx)
        };
        let mut booking = (!host_operation).then_some(Booking {
            earlier,
            charged_day,
            reserved,
            quote,
        });
        let admitted_recall = model.memory_tools_enabled();
        let mut tool_sources = None;
        let mut composed = false;
        if let Ok(plan) = &mut generated {
            if super::tools::needs_continuation(plan, model, &ctx) {
                let Some(step) = self.continue_generation(
                    &ctx,
                    plan,
                    model,
                    clock,
                    reserved_revision,
                    booking,
                    topic.deadline,
                )?
                else {
                    return Ok(());
                };
                generated = Ok(step.plan);
                reserved_revision = step.revision;
                booking = step.booking;
                tool_sources = step.evidence;
                composed = model.replyer().is_some();
            }
        }
        let meter = generated
            .as_ref()
            .ok()
            .and_then(|p| p.model.as_ref())
            .map(|m| m.usage.clone());
        let generated = generated.and_then(|p| {
            // The continuation already checked both calls against their pinned roles.
            if !composed {
                base.subject
                    .check_model_call(&ctx.question, &p)
                    .map_err(|e| e.to_string())?;
            }
            base.subject
                .validate_plan(&p, &ctx)
                .map(|_| p)
                .map_err(|e| e.to_string())
        });
        let failed = generated.as_ref().err().cloned();
        let notes = super::turn_trace::take(model);
        let chat_current = model.chat_current();
        self.change_in_room(clock, "settle_model", &topic.scope, |tx, state, at| {
            let visual_current =
                state.turn_visual_current(tx, &topic.scope, id, model.visual_basis())?;
            let automatic_current = ctx
                .chat
                .as_ref()
                .and_then(|c| c.recall.as_ref())
                .is_none_or(|r| recall::tool_current(tx, state, &ctx, r, at).unwrap_or(false));
            let authorized = sources.current(state)
                && (!initiative || state.initiative_valid(id, at))
                && tool_sources
                    .as_ref()
                    .is_none_or(|read| read.current(tx, state, &ctx, at));
            let a = state.attention.as_mut().ok_or(StoreError::Stale)?;
            let mismatch = if let Some(b) = booking {
                b.settle(a, &topic.scope, meter.as_ref(), allowed)?.0
            } else {
                false
            };
            let Some(i) = a
                .topics
                .iter()
                .position(|t| t.root == id && t.claim.as_deref() == Some(&nonce))
            else {
                return Ok(((), true));
            };
            if !authorized
                || !chat_current
                || !automatic_current
                || !visual_current
                || state.subject.learning_version() != learning
                || state.subject.room_generation(&topic.scope) != room_generation
                || state.subject.model_version(&ctx.question.scope) != binding
                || state.subject.personality_version(&ctx.question.scope) != personality
                || state.subject.admission_failure(&ctx.question).is_some()
                || (basis.is_some()
                    && state.revision != reserved_revision
                    && !Self::independent_settings_only(tx, reserved_revision)?)
                || model.personality_basis() != basis.as_ref()
                || super::editor::locked(tx, &ctx.question.scope, at)?
                || state.lifecycle != Lifecycle::Active
                || at >= a.topics[i].deadline
                || !ctx.matches_base(Attention::context(&state.subject, &a.topics[i], at))
            {
                if tool_sources.is_some() || composed {
                    if let Ok(ref p) = generated {
                        if let Some(call) = &p.model {
                            state.subject.log(
                                at,
                                id,
                                Stage::DiscardedModelCall(Box::new(call.clone())),
                                vec![id.into()],
                            );
                        }
                    }
                }
                let reason = if at >= a.topics[i].deadline {
                    Stage::Expired
                } else {
                    Stage::EvidenceChanged
                };
                a.remove(&mut state.subject, i, at, reason, None);
                return Ok(((), true));
            }
            let Ok(plan) = generated else {
                a.remove(
                    &mut state.subject,
                    i,
                    at,
                    Stage::Budget("inference_failed".into()),
                    None,
                );
                return Ok(((), true));
            };
            if mismatch {
                if tool_sources.is_some() || composed {
                    if let Some(call) = plan.model {
                        state.subject.log(
                            at,
                            id,
                            Stage::DiscardedModelCall(Box::new(call)),
                            vec![id.into()],
                        );
                    }
                    state.subject.log(
                        at,
                        id,
                        if tool_sources.is_some() {
                            Stage::ToolStopped(crate::ToolStatus::Budget)
                        } else {
                            Stage::ReplyStopped(crate::ToolStatus::Budget)
                        },
                        vec![id.into()],
                    );
                }
                a.remove(
                    &mut state.subject,
                    i,
                    at,
                    Stage::Budget("meter_mismatch".into()),
                    None,
                );
                return Ok(((), true));
            }
            let deadline = a.topics[i].deadline;
            let addressed = a.topics[i].addressed;
            a.topics[i].pending = false;
            a.topics[i].claim = None;
            let rest = plan.choice == Choice::Rest;
            let reply = plan.choice.message().is_some();
            let bytes = serde_json::to_vec(&ctx)?.len() + ctx.recall_bytes();
            let automatic = ctx
                .chat
                .as_ref()
                .and_then(|chat| chat.recall.clone())
                .filter(|_| admitted_recall);
            let changes = state
                .subject
                .record_choice(id, at, ctx, plan, bytes, Some(deadline));
            if let Some(queued) = state.subject.outbox.get_mut(id) {
                queued.hook_generation = model.hook_generation().map(str::to_owned);
            }
            if reply && !addressed {
                let group = a.days.entry(day(at)).or_default().group(&topic.scope);
                if group.unaddressed_replies >= a.limits.unaddressed_replies_per_group_per_day {
                    a.remove(
                        &mut state.subject,
                        i,
                        at,
                        Stage::Budget("unaddressed_reply".into()),
                        None,
                    );
                } else {
                    group.unaddressed_replies += 1;
                }
            } else if !reply {
                a.topics.remove(i);
            }
            state.attach_filters(id, model);
            state.apply_commitments(id, changes, at);
            if rest {
                Self::move_life(tx, state, Lifecycle::Resting, at)?;
            }
            state.start_reply_wait(id, at);
            state.attach_images(id, model.visual_basis());
            if let Some(read) = automatic.as_ref() {
                recall::record_auto(tx, state, id, read)?;
            }
            state.attach_tool(tx, id, tool_sources)?;
            super::turn_trace::record(tx, state, id, notes)?;
            Ok(((), true))
        })?;
        if let Some(error) = failed {
            return Err(Error::Model(error).into());
        }
        Ok(())
    }
}

impl Ledger {
    pub fn configure_retrieval(
        &mut self,
        policy: Controller,
        clock: &impl crate::Clock,
    ) -> Result<()> {
        let provenance = match &policy {
            Controller::Always => None,
            Controller::Linear {
                training_sha256, ..
            } => Some(training_sha256),
            Controller::Table { module_sha256, .. } => Some(module_sha256),
        };
        if provenance.is_some_and(|p| p.len() != 64 || !p.bytes().all(|v| v.is_ascii_hexdigit())) {
            return Err(StoreError::Research(
                "expected SHA-256 controller provenance",
            ));
        }
        self.change(clock, "configure_retrieval", |_, s, _| {
            if !matches!(s.lifecycle(), Lifecycle::Staged | Lifecycle::Suspended) {
                return Err(StoreError::Inactive);
            }
            let changed = s.subject.retrieval.as_ref() != Some(&policy)
                || s.subject.retrieval_schema != Some(crate::retrieval::METADATA_SCHEMA);
            s.subject.retrieval_schema = Some(crate::retrieval::METADATA_SCHEMA);
            s.subject.retrieval = Some(policy);
            Ok(((), changed))
        })
    }
}
