//! Life-wide controls for automatic replies. Observations, learning and planning
//! are independent of these limits. Only the outbound adapter is gated.
use super::*;
use crate::{EventKind, Receipt, Stage};
use aionema_life::{Audience, Scope};
use std::collections::{HashMap, HashSet};

pub(super) const OPERATION: &str = "participation_settings";
pub(super) const PAUSE: &str = "pause_replies";
const MINUTE: i64 = 60_000;
const DAY: i64 = 1_440 * MINUTE;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupMode {
    #[default]
    Open,
    Addressed,
    Required,
    RequiredOnly,
    Silent,
}

/// Half-open local-time interval, with an explicit fixed offset from UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quiet {
    pub start_minute: u16,
    pub end_minute: u16,
    pub offset_minutes: i16,
    pub groups_only: bool,
    pub allow_mentions: bool,
}

impl GroupMode {
    pub fn requires_reply(self) -> bool {
        matches!(self, Self::Required | Self::RequiredOnly)
    }
    pub fn only_when_addressed(self) -> bool {
        matches!(self, Self::Addressed | Self::RequiredOnly)
    }
}

/// Zero disables the corresponding interval or daily limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub group_mode: GroupMode,
    /// Delay eligible text replies after planning, never the observations.
    #[serde(default)]
    pub burst_wait_ms: u32,
    pub group_interval_seconds: u32,
    pub direct_interval_seconds: u32,
    pub group_daily_limit: u32,
    pub quiet: Option<Quiet>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub life: LifeId,
    pub version: i64,
    pub policy: Policy,
    pub operator: Option<String>,
    pub updated_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Continued,
    Paused,
    GroupSilent,
    MentionsOnly,
    QuietHours,
    Cooldown,
    DailyLimit,
    SettingsChanged,
    SendDenied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub pause_version: i64,
    pub paused_until: Option<i64>,
    pub quiet_now: bool,
    pub today_unaddressed: u32,
    pub last_reply_at: Option<i64>,
    /// Earliest expiry of all temporary holds. None when open or manually blocked.
    pub next_reply_at: Option<i64>,
    pub reason: Option<Reason>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pause {
    scope: Scope,
    version: i64,
    revision: i64,
    operator: String,
    updated_at: i64,
    until: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Control {
    settings: Option<Settings>,
    // Last relevant ledger revision for each Kind. A direct-only change
    // must not suppress a group reply or restore an older, invalidated draft.
    changed: [i64; 3],
    pauses: Vec<Pause>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Group,
    Mention,
    Direct,
}

impl Kind {
    fn unsolicited(scope: &Scope) -> Self {
        if scope.audience == Audience::Direct {
            Self::Direct
        } else {
            Self::Group
        }
    }

    fn of(event: &Event) -> Option<Self> {
        if matches!(event.kind, EventKind::Initiative { .. }) {
            return Some(Self::unsolicited(&event.scope));
        }
        if !personality::ordinary_message(event) {
            return None;
        }
        let EventKind::Message {
            addressed,
            reply_to,
            ..
        } = &event.kind
        else {
            return None;
        };
        Some(if event.scope.audience == Audience::Direct {
            Self::Direct
        } else if *addressed || reply_to.as_ref().is_some_and(|r| r.to_subject) {
            Self::Mention
        } else {
            Self::Group
        })
    }
}

/// Effective constraints after accounting for the audience and invitation.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Rules {
    blocked: Option<Reason>,
    require_reply: bool,
    burst_wait_ms: u32,
    interval_ms: i64,
    limit: u32,
    window: Option<(u16, u16, i16)>,
}

impl Policy {
    pub(super) fn valid(self) -> bool {
        self.burst_wait_ms <= 3_000
            && self.group_interval_seconds <= 3_600
            && self.direct_interval_seconds <= 3_600
            && self.group_daily_limit <= 10_000
            && self.quiet.is_none_or(|q| {
                q.start_minute < 1_440
                    && q.end_minute < 1_440
                    && q.start_minute != q.end_minute
                    && (-720..=840).contains(&q.offset_minutes)
            })
    }

    fn rules(self, kind: Kind) -> Rules {
        let blocked = match (self.group_mode, kind) {
            (_, Kind::Direct) => None,
            (GroupMode::Silent, _) => Some(Reason::GroupSilent),
            (GroupMode::Addressed | GroupMode::RequiredOnly, Kind::Group) => {
                Some(Reason::MentionsOnly)
            }
            _ => None,
        };
        let (seconds, limit) = match kind {
            Kind::Group => (self.group_interval_seconds, self.group_daily_limit),
            Kind::Direct => (self.direct_interval_seconds, 0),
            Kind::Mention => (0, 0),
        };
        Rules {
            blocked,
            require_reply: kind != Kind::Direct && self.group_mode.requires_reply(),
            burst_wait_ms: self.burst_wait_ms,
            interval_ms: i64::from(seconds) * 1_000,
            limit,
            window: self
                .quiet
                .filter(|q| {
                    !(kind == Kind::Mention && q.allow_mentions
                        || kind == Kind::Direct && q.groups_only)
                })
                .map(|q| (q.start_minute, q.end_minute, q.offset_minutes)),
        }
    }
}

impl Rules {
    fn quiet_until(self, now: i64) -> Option<i64> {
        let (start, end, offset) = self.window?;
        let local = (now.div_euclid(MINUTE) + i64::from(offset)).rem_euclid(1_440);
        let start = i64::from(start);
        let length = (i64::from(end) - start).rem_euclid(1_440);
        let elapsed = (local - start).rem_euclid(1_440);
        (elapsed < length)
            .then(|| now.saturating_add((length - elapsed) * MINUTE - now.rem_euclid(MINUTE)))
    }
}

impl Control {
    pub(super) fn empty(&self) -> bool {
        self.settings.is_none() && self.pauses.is_empty() && self.changed == [0; 3]
    }

    fn pause(&self, scope: &Scope) -> Option<&Pause> {
        self.pauses.iter().find(|p| p.scope == *scope)
    }

    pub(super) fn policy(&self) -> Policy {
        self.settings.as_ref().map(|s| s.policy).unwrap_or_default()
    }

    pub(super) fn observation_revision(&self, event: &Event) -> i64 {
        let Some(kind) = Kind::of(event) else {
            return 0;
        };
        self.changed[kind as usize].max(self.pause(&event.scope).map_or(0, |p| p.revision))
    }

    pub(super) fn initiative_revision(&self, scope: &Scope) -> i64 {
        self.changed[Kind::unsolicited(scope) as usize]
            .max(self.pause(scope).map_or(0, |p| p.revision))
    }
}

impl Snapshot {
    /// Platform addressing is authenticated at ingress. Only the admitted
    /// planner can classify a name used in natural speech.
    pub fn mention_kind(&self, event: &Event) -> Option<&'static str> {
        if event.scope.audience != Audience::Group || !personality::ordinary_message(event) {
            return None;
        }
        let EventKind::Message {
            addressed,
            reply_to,
            ..
        } = &event.kind
        else {
            return None;
        };
        if reply_to.as_ref().is_some_and(|r| r.to_subject) {
            return Some("quote");
        }
        if *addressed {
            return Some("platform");
        }
        self.subject
            .meaning(&event.id)?
            .mention
            .as_ref()
            .map(|_| "name")
    }

    fn participation_kind(&self, event: &Event) -> Option<Kind> {
        match Kind::of(event)? {
            Kind::Group if self.mention_kind(event).is_some() => Some(Kind::Mention),
            other => Some(other),
        }
    }

    fn room_rules(&self, scope: &Scope, kind: Kind) -> Rules {
        let effective = self.room_policy(scope);
        let mut rules = Policy {
            group_mode: effective.mode,
            group_interval_seconds: effective.interval_seconds,
            direct_interval_seconds: effective.interval_seconds,
            burst_wait_ms: effective.burst_wait_ms,
            group_daily_limit: effective.group_daily_limit,
            quiet: effective.quiet,
        }
        .rules(kind);
        if kind == Kind::Direct && effective.mode == GroupMode::Silent {
            rules.blocked = Some(Reason::GroupSilent);
        }
        rules
    }

    pub(super) fn timers_allowed(&self, scope: &Scope, at: i64) -> bool {
        let rules = self.room_rules(scope, Kind::unsolicited(scope));
        rules.blocked.is_none()
            && rules.quiet_until(at).is_none()
            && self
                .participation
                .pause(scope)
                .and_then(|p| p.until)
                .is_none_or(|end| at >= end)
    }
}

#[derive(Clone, Copy, Default)]
struct Usage {
    today: u32,
    last: Option<i64>,
}

// A single interval and quota cover all topics of one conversation.
fn conversation(scope: &Scope) -> (&str, &str, &Audience, &str) {
    (
        &scope.platform,
        &scope.account,
        &scope.audience,
        &scope.conversation,
    )
}

impl Usage {
    fn include(&mut self, scope: &Scope, at: i64, now: i64) {
        self.last = Some(self.last.map_or(at, |last| last.max(at)));
        if scope.audience == Audience::Group && at.div_euclid(DAY) == now.div_euclid(DAY) {
            self.today = self.today.saturating_add(1);
        }
    }
}

impl Snapshot {
    // The readout may predate an outbound-only operation. Require an unbroken
    // journal of just those operations and recheck all other basis fields.
    pub(super) fn check_planning_basis(
        &self,
        db: &Connection,
        id: &str,
        expected: Option<i64>,
        basis: Option<&personality::PersonalityBasis>,
    ) -> Result<()> {
        if let Some(old) = basis {
            if old.revision < self.revision && Ledger::participation_only(db, old.revision)? {
                let mut current = old.clone();
                current.revision = self.revision;
                return self.check_personality_basis(id, expected, Some(&current));
            }
        }
        self.check_personality_basis(id, expected, basis)
    }

    /// Returns the single active policy for this life, including its initial defaults.
    pub fn participation(&self) -> Result<Settings> {
        self.validate_participation()?;
        Ok(self
            .participation
            .settings
            .clone()
            .unwrap_or_else(|| Settings {
                life: self.birth().life_id,
                version: 0,
                policy: Policy::default(),
                operator: None,
                updated_at: None,
            }))
    }

    // Reconstruct from the authoritative trace. Claims reserve an allowance
    // across connections and crashes. A handoff settles at its actual time.
    // Reconciliation is a lookup only and cannot shift usage to another day.
    fn visit_replies<'a>(
        &'a self,
        filter: Option<&Scope>,
        current: Option<&str>,
        mut visit: impl FnMut(&'a Scope, i64),
    ) {
        let mut pending = HashMap::new();
        for row in self.trace() {
            if current == Some(&row.event) || row.reconciled {
                continue;
            }
            if row.stage == Stage::Dispatching {
                let Some(event) = self.event(&row.event) else {
                    continue;
                };
                if filter.is_none_or(|scope| conversation(&event.scope) == conversation(scope))
                    && matches!(
                        self.participation_kind(event),
                        Some(Kind::Group | Kind::Direct)
                    )
                {
                    pending.insert(row.event.as_str(), (&event.scope, row.at));
                }
            } else if let Some((scope, _)) = pending.remove(row.event.as_str()) {
                if matches!(
                    row.stage,
                    Stage::Receipt(Receipt::Delivered(_) | Receipt::Unknown)
                ) {
                    visit(scope, row.at);
                }
            }
        }
        for (scope, at) in pending.into_values() {
            visit(scope, at);
        }
    }

    fn reply_usage(&self, scope: &Scope, now: i64, current: Option<&str>) -> Usage {
        let mut usage = Usage::default();
        self.visit_replies(Some(scope), current, |scope, at| {
            usage.include(scope, at, now)
        });
        usage
    }

    /// The same delivery accounting used by the sender, in grant order.
    /// Scan receipts once even when many chats share this Life.
    pub fn participation_overview(&self, now: i64) -> Result<Vec<(&aionema_life::Grant, Status)>> {
        self.validate_participation()?;
        let mut uses = HashMap::new();
        self.visit_replies(None, None, |scope, at| {
            uses.entry(conversation(scope))
                .or_insert_with(Usage::default)
                .include(scope, at, now);
        });
        Ok(self
            .grants()
            .iter()
            .map(|grant| {
                let usage = uses
                    .get(&conversation(&grant.scope))
                    .copied()
                    .unwrap_or_default();
                (grant, self.status_for_grant(grant, now, usage))
            })
            .collect())
    }

    /// The effective state for an ordinary unaddressed group message or a direct message.
    pub fn participation_status(&self, scope: &Scope, now: i64) -> Result<Status> {
        self.validate_participation()?;
        self.source_status(scope, now)
    }

    fn source_status(&self, scope: &Scope, now: i64) -> Result<Status> {
        self.unsolicited_status(scope, now, None)
    }

    /// Omit this call's own reservation during the final handoff.
    pub(super) fn unsolicited_status(
        &self,
        scope: &Scope,
        now: i64,
        current: Option<&str>,
    ) -> Result<Status> {
        let grant = self.subject.grant(scope).ok_or(Error::Scope)?;
        let usage = self.reply_usage(scope, now, current);
        Ok(self.status_for_grant(grant, now, usage))
    }

    fn status_for_grant(&self, grant: &aionema_life::Grant, now: i64, usage: Usage) -> Status {
        let scope = &grant.scope;
        let rules = self.room_rules(scope, Kind::unsolicited(scope));
        let mut status = self.reply_status(scope, now, rules, usage);
        if !grant.can_send {
            status.reason = Some(Reason::SendDenied);
            status.next_reply_at = None;
        }
        status
    }

    fn reply_status(&self, scope: &Scope, now: i64, rules: Rules, usage: Usage) -> Status {
        let pause = self.participation.pause(scope);
        let paused_until = pause.and_then(|p| p.until).filter(|end| *end > now);
        let quiet_now = rules.quiet_until(now).is_some();
        let cooldown = usage
            .last
            .map(|at| at.saturating_add(rules.interval_ms))
            .filter(|end| *end > now && rules.interval_ms != 0);
        let daily_limit = rules.limit > 0 && usage.today >= rules.limit;
        let reason = if paused_until.is_some() {
            Some(Reason::Paused)
        } else if rules.blocked.is_some() {
            rules.blocked
        } else if quiet_now {
            Some(Reason::QuietHours)
        } else if daily_limit {
            Some(Reason::DailyLimit)
        } else {
            cooldown.map(|_| Reason::Cooldown)
        };
        let next_reply_at = if reason.is_some() && rules.blocked.is_none() {
            let day_end = if daily_limit {
                now.saturating_add(DAY - now.rem_euclid(DAY))
            } else {
                now
            };
            let next = day_end
                .max(paused_until.unwrap_or(now))
                .max(cooldown.unwrap_or(now));
            Some(rules.quiet_until(next).unwrap_or(next))
        } else {
            None
        };
        Status {
            pause_version: pause.map_or(0, |p| p.version),
            paused_until,
            quiet_now,
            today_unaddressed: usage.today,
            last_reply_at: usage.last,
            next_reply_at,
            reason,
        }
    }

    pub(super) fn participation_hold(&self, queued: &crate::Queued, now: i64) -> Option<Reason> {
        if queued.burst == Some(Burst::Continued) {
            return Some(Reason::Continued);
        }
        let id = queued.action.question.as_str();
        let event = self.event(id)?;
        let kind = self.participation_kind(event)?;
        let rules = self.room_rules(&event.scope, kind);
        let scope = &event.scope;
        let usage = if rules.limit > 0 || rules.interval_ms > 0 {
            self.reply_usage(scope, now, Some(id))
        } else {
            Usage::default()
        };
        if let Some(reason) = self.reply_status(scope, now, rules, usage).reason {
            return Some(reason);
        }
        let revision = self.participation.observation_revision(event);
        if revision != 0 || self.subject.room_generation(scope) > 0 {
            let Some(seen) = self
                .trace()
                .iter()
                .rev()
                .find(|row| row.event == id && row.stage == Stage::Observed)
                .filter(|row| row.participation_revision == revision)
            else {
                return Some(Reason::SettingsChanged);
            };
            // Use the host observation time. Platform timestamps can be delayed
            // or supplied by the sender and do not authorize a deferred reply.
            if self
                .participation
                .pause(scope)
                .and_then(|p| p.until)
                .is_some_and(|end| seen.at < end)
            {
                return Some(Reason::Paused);
            }
            if rules.quiet_until(seen.at).is_some() {
                return Some(Reason::QuietHours);
            }
        }
        None
    }
}

impl Ledger {
    pub(super) fn participation_only(db: &Connection, revision: i64) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM journal WHERE revision=?1) AND
             NOT EXISTS(SELECT 1 FROM journal WHERE revision>?1 AND operation NOT IN (?2,?3,?4,?5,?6,?7))",
            params![revision, OPERATION, PAUSE, initiative::SETTINGS, initiative::AUTHORIZE, initiative::DISMISS,options::OPERATION],
            |r| r.get(0),
        )?)
    }

    /// Atomically replace one life-wide policy using its last observed version.
    pub fn set_participation(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        expected_version: i64,
        policy: Policy,
        clock: &impl Clock,
    ) -> Result<Settings> {
        self.change(clock, OPERATION, |tx, state, at| {
            state.active()?;
            if state.birth().life_id != life {
                return Err(Error::Scope.into());
            }
            editor::life_operator(tx, state, who, at)?;
            let old = state.participation()?;
            if old.version != expected_version {
                return Err(StoreError::Stale);
            }
            if !policy.valid() {
                return Err(StoreError::Research("invalid participation policy"));
            }
            if old.policy == policy {
                return Ok((old, false));
            }
            let settings = Settings {
                life,
                version: old.version.checked_add(1).ok_or(StoreError::Stale)?,
                policy,
                operator: Some(who.operator.clone()),
                updated_at: Some(at),
            };
            for kind in [Kind::Direct, Kind::Group, Kind::Mention] {
                if old.policy.rules(kind) != policy.rules(kind) {
                    if kind != Kind::Mention {
                        state.clear_commitment_menus_for(kind);
                    }
                    state.participation.changed[kind as usize] = state.revision + 1;
                }
            }
            state.participation.settings = Some(settings.clone());
            Ok((settings, true))
        })
    }

    /// Pause automatic replies in one exact source for at most 24 hours. Zero cancels.
    pub fn pause_replies(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        scope: &Scope,
        expected_version: i64,
        minutes: u32,
        clock: &impl Clock,
    ) -> Result<Status> {
        self.change_in_room(clock, PAUSE, scope, |tx, state, at| {
            state.active()?;
            if state.birth().life_id != life || state.subject.grant(scope).is_none() {
                return Err(Error::Scope.into());
            }
            editor::daily_operator(tx, state, who, scope, at)?;
            let old = state.participation.pause(scope);
            if old.map_or(0, |p| p.version) != expected_version {
                return Err(StoreError::Stale);
            }
            let until = match minutes {
                0 => None,
                1..=1_440 => Some(
                    at.checked_add(i64::from(minutes) * MINUTE)
                        .ok_or(StoreError::Research("invalid reply pause"))?,
                ),
                _ => return Err(StoreError::Research("invalid reply pause")),
            };
            if old.and_then(|p| p.until).filter(|end| *end > at) == until {
                return Ok((state.participation_status(scope, at)?, false));
            }
            let pause = Pause {
                scope: scope.clone(),
                version: expected_version.checked_add(1).ok_or(StoreError::Stale)?,
                revision: state.revision + 1,
                operator: who.operator.clone(),
                updated_at: at,
                until,
            };
            state.participation.pauses.retain(|p| p.scope != *scope);
            state.participation.pauses.push(pause);
            state.clear_commitment_menus(Some(scope));
            Ok((state.source_status(scope, at)?, true))
        })
    }
}

impl Snapshot {
    fn clear_commitment_menus_for(&mut self, kind: Kind) {
        let scopes = self
            .grants()
            .iter()
            .filter(|g| Kind::unsolicited(&g.scope) == kind && self.initiative_authorized(&g.scope))
            .map(|g| g.scope.clone())
            .collect::<Vec<_>>();
        for scope in scopes {
            self.clear_commitment_menus(Some(&scope));
        }
    }

    pub(super) fn validate_participation(&self) -> Result<()> {
        let c = &self.participation;
        if c.empty() {
            return Ok(());
        }
        let valid_at = |at| (self.birth().at..=self.committed_at).contains(&at);
        let valid_revision = |rev| (2..=self.revision).contains(&rev);
        if self.shadow || c.changed.iter().any(|&v| v != 0 && !valid_revision(v)) {
            return Err(StoreError::Format);
        }
        if let Some(s) = &c.settings {
            if s.life != self.birth().life_id
                || !(1..self.revision).contains(&s.version)
                || !s.policy.valid()
                || s.operator.as_ref().is_none_or(|o| o.trim().is_empty())
                || !s.updated_at.is_some_and(valid_at)
                || c.changed == [0; 3]
            {
                return Err(StoreError::Format);
            }
        } else if c.changed != [0; 3] {
            return Err(StoreError::Format);
        }
        let mut scopes = HashSet::new();
        for p in &c.pauses {
            if !valid_revision(p.revision)
                || !(1..p.revision).contains(&p.version)
                || p.operator.trim().is_empty()
                || !valid_at(p.updated_at)
                || self.subject.grant(&p.scope).is_none()
                || !scopes.insert(&p.scope)
                || p.until.is_some_and(|end| {
                    let duration = end.saturating_sub(p.updated_at);
                    !(MINUTE..=DAY).contains(&duration) || duration % MINUTE != 0
                })
            {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }

    pub(super) fn verify_participation(&self, db: &Connection, head: &Snapshot) -> Result<()> {
        self.validate_participation()?;
        let c = &self.participation;
        let latest = &head.participation;
        let (version, revision, at): (i64, i64, Option<i64>) = db.query_row(
            "SELECT count(*),coalesce(max(revision),0),max(at) FROM journal WHERE operation=?1 AND revision<=?2",
            params![OPERATION, self.revision], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        )?;
        if version != c.settings.as_ref().map_or(0, |s| s.version)
            || at != c.settings.as_ref().and_then(|s| s.updated_at)
            || revision != *c.changed.iter().max().unwrap()
            || c.changed
                .iter()
                .zip(latest.changed)
                .any(|(&old, new)| old > new)
            || c.settings.as_ref().is_some_and(|old| {
                latest.settings.as_ref().is_none_or(|new| {
                    old.version > new.version
                        || old.version == new.version && (old != new || c.changed != latest.changed)
                })
            })
        {
            return Err(StoreError::Format);
        }
        let count: i64 = db.query_row(
            "SELECT count(*) FROM journal WHERE operation=?1 AND revision<=?2",
            params![PAUSE, self.revision],
            |r| r.get(0),
        )?;
        if c.pauses
            .iter()
            .try_fold(0i64, |n, p| n.checked_add(p.version))
            != Some(count)
        {
            return Err(StoreError::Format);
        }
        for p in &c.pauses {
            let valid: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM journal WHERE operation=?1 AND revision=?2 AND at=?3)",
                params![PAUSE, p.revision, p.updated_at],
                |r| r.get(0),
            )?;
            if !valid
                || latest.pause(&p.scope).is_none_or(|new| {
                    p.revision > new.revision
                        || p.version > new.version
                        || p.version == new.version && p != new
                })
            {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }
}

mod burst;
#[cfg(test)]
mod tests;
pub(crate) use burst::Burst;
