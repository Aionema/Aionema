//! Local operator preferences for an exact conversation and topic.
//! Only the prompt and the bounded history belong in a planning request.
use super::*;
use aionema_life::{Audience, Scope};
use participation::{GroupMode, Policy, Quiet};

pub(super) const OPERATION: &str = "room_options";
use learning::{GroupPlanning, MemoryPreferences};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuietMode {
    #[default]
    Inherit,
    Off,
    Custom,
}

/// A single specified endpoint fixes that range. Fully omitted ranges
/// track the Life, including subsequent changes to its limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlanningOverrides {
    pub min_messages: Option<u8>,
    pub max_messages: Option<u8>,
    pub min_probability: Option<u8>,
    pub max_probability: Option<u8>,
    pub wait_ms: Option<u16>,
    pub recent_messages: Option<u8>,
    pub preview_chars: Option<u16>,
}

impl PlanningOverrides {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn apply(self, base: GroupPlanning) -> GroupPlanning {
        GroupPlanning {
            min_messages: self
                .min_messages
                .or(self.max_messages)
                .unwrap_or(base.min_messages),
            max_messages: self
                .max_messages
                .or(self.min_messages)
                .unwrap_or(base.max_messages),
            min_probability: self
                .min_probability
                .or(self.max_probability)
                .unwrap_or(base.min_probability),
            max_probability: self
                .max_probability
                .or(self.min_probability)
                .unwrap_or(base.max_probability),
            wait_ms: self.wait_ms.unwrap_or(base.wait_ms),
            recent_messages: self.recent_messages.unwrap_or(base.recent_messages),
            preview_chars: self.preview_chars.unwrap_or(base.preview_chars),
        }
    }
}

/// An unset override tracks the current Life-wide policy.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub alias: String,
    pub pinned: bool,
    pub prompt: String,
    pub history_limit: Option<u8>,
    #[serde(skip_serializing_if = "PlanningOverrides::is_empty")]
    pub group_planning: PlanningOverrides,
    pub mode: Option<GroupMode>,
    pub interval_seconds: Option<u32>,
    pub burst_wait_ms: Option<u32>,
    pub group_daily_limit: Option<u32>,
    pub quiet_mode: QuietMode,
    pub quiet: Option<Quiet>,
    /// Pause automatic catalog acquisition in this source only.
    pub pause_learning: bool,
}

impl Options {
    fn valid(&self, scope: &Scope) -> bool {
        self.alias.chars().count() <= 64
            && !self.alias.chars().any(char::is_control)
            && self.prompt.len() <= 8192
            && self.prompt.chars().count() <= 2000
            && !self
                .prompt
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
            && self
                .history_limit
                .is_none_or(|n| n <= MemoryPreferences::MAX_HISTORY)
            && self.group_planning.apply(GroupPlanning::default()).valid()
            && (scope.audience == Audience::Group || self.group_planning.is_empty())
            && (self.quiet_mode == QuietMode::Custom) == self.quiet.is_some()
            && (scope.audience == Audience::Group
                || (!self
                    .mode
                    .is_some_and(|mode| mode.only_when_addressed() || mode.requires_reply())
                    && self.group_daily_limit.is_none()
                    && !self.quiet.is_some_and(|q| q.groups_only)))
            && Policy {
                burst_wait_ms: self.burst_wait_ms.unwrap_or_default(),
                group_interval_seconds: self.interval_seconds.unwrap_or_default(),
                group_daily_limit: self.group_daily_limit.unwrap_or_default(),
                quiet: self.quiet,
                ..Policy::default()
            }
            .valid()
    }

    fn same_behavior(&self, other: &Self) -> bool {
        self.prompt == other.prompt
            && self.history_limit == other.history_limit
            && self.group_planning == other.group_planning
            && self.mode == other.mode
            && self.interval_seconds == other.interval_seconds
            && self.burst_wait_ms == other.burst_wait_ms
            && self.group_daily_limit == other.group_daily_limit
            && self.quiet_mode == other.quiet_mode
            && self.quiet == other.quiet
            && self.pause_learning == other.pause_learning
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    scope: Scope,
    version: i64,
    changed: i64,
    operator: String,
    updated_at: i64,
    options: Options,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub life: LifeId,
    pub version: i64,
    pub source_version: i64,
    pub options: Options,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Effective {
    pub history_limit: usize,
    pub group_planning: GroupPlanning,
    pub mode: GroupMode,
    pub interval_seconds: u32,
    pub burst_wait_ms: u32,
    pub group_daily_limit: u32,
    pub quiet: Option<Quiet>,
}

impl Effective {
    fn defaults(policy: Policy, scope: &Scope, settings: learning::LearningSettings) -> Self {
        let group = scope.audience == Audience::Group;
        Self {
            history_limit: usize::from(settings.preferences.history_limit),
            group_planning: settings.group_planning,
            mode: if group {
                policy.group_mode
            } else {
                GroupMode::Open
            },
            interval_seconds: if group {
                policy.group_interval_seconds
            } else {
                policy.direct_interval_seconds
            },
            burst_wait_ms: policy.burst_wait_ms,
            group_daily_limit: if group { policy.group_daily_limit } else { 0 },
            quiet: policy.quiet.filter(|q| group || !q.groups_only),
        }
    }

    fn with(self, options: &Options) -> Self {
        Self {
            history_limit: options
                .history_limit
                .map_or(self.history_limit, usize::from),
            group_planning: options.group_planning.apply(self.group_planning),
            mode: options.mode.unwrap_or(self.mode),
            interval_seconds: options.interval_seconds.unwrap_or(self.interval_seconds),
            burst_wait_ms: options.burst_wait_ms.unwrap_or(self.burst_wait_ms),
            group_daily_limit: options.group_daily_limit.unwrap_or(self.group_daily_limit),
            quiet: match options.quiet_mode {
                QuietMode::Inherit => self.quiet,
                QuietMode::Off => None,
                QuietMode::Custom => options.quiet,
            },
        }
    }
}

#[derive(Debug, Serialize)]
pub struct View {
    pub life: LifeId,
    pub room: String,
    pub version: i64,
    /// Current source permission, independent of the participation override.
    pub source_mode: access::Mode,
    pub source_version: i64,
    pub operator: Option<String>,
    pub updated_at: Option<i64>,
    pub options: Options,
    pub defaults: Effective,
    pub effective: Effective,
}

impl Subject {
    fn room_entry(&self, scope: &Scope) -> Option<&Entry> {
        self.room_options.iter().find(|row| row.scope == *scope)
    }
    pub(crate) fn room_generation(&self, scope: &Scope) -> i64 {
        self.room_entry(scope).map_or(0, |row| row.changed)
    }
    pub(crate) fn history_limit(&self, scope: &Scope) -> usize {
        self.room_entry(scope)
            .and_then(|row| row.options.history_limit)
            .map_or_else(
                || usize::from(self.library.settings().preferences.history_limit),
                usize::from,
            )
    }
    pub(crate) fn room_prompt(&self, question: &Event) -> String {
        if !personality::model_turn(question) {
            return String::new();
        }
        self.room_entry(&question.scope)
            .map(|row| row.options.prompt.clone())
            .unwrap_or_default()
    }
    pub(crate) fn learning_paused(&self, scope: &Scope) -> bool {
        self.room_entry(scope)
            .is_some_and(|row| row.options.pause_learning)
    }
}

impl Snapshot {
    pub(super) fn room_settings(&self, scope: &Scope) -> Option<&Entry> {
        self.subject.room_entry(scope)
    }
    pub fn room_label(&self, scope: &Scope) -> (&str, bool) {
        self.subject
            .room_entry(scope)
            .map_or(("", false), |row| (&row.options.alias, row.options.pinned))
    }
    pub fn room_policy(&self, scope: &Scope) -> Effective {
        let defaults = Effective::defaults(
            self.participation.policy(),
            scope,
            self.subject.library.settings(),
        );
        self.subject
            .room_entry(scope)
            .map_or(defaults, |row| defaults.with(&row.options))
    }
    pub(super) fn timer_revision(&self, scope: &Scope) -> i64 {
        self.participation
            .initiative_revision(scope)
            .max(self.subject.room_generation(scope))
    }
    pub(super) fn validate_room_options(&self) -> Result<()> {
        let mut scopes = std::collections::HashSet::new();
        for row in &self.subject.room_options {
            if self.shadow
                || self.lifecycle == Lifecycle::Terminated
                || self.source_access(&row.scope)?.mode == access::Mode::Disabled
                || !scopes.insert(&row.scope)
                || !row.options.valid(&row.scope)
                || !(1..self.revision).contains(&row.version)
                || !(0..=self.revision).contains(&row.changed)
                || row.operator.trim().is_empty()
                || !(self.birth().at..=self.committed_at).contains(&row.updated_at)
            {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }
    pub(super) fn forget_room_options(&mut self, scope: &Scope) {
        self.subject.room_options.retain(|row| row.scope != *scope);
    }
    fn options_view(&self, scope: &Scope) -> Result<View> {
        let access = self.source_access(scope)?;
        if access.mode == access::Mode::Disabled {
            return Err(Error::Scope.into());
        }
        let entry = self.subject.room_entry(scope);
        let options = entry.map(|row| row.options.clone()).unwrap_or_default();
        let defaults = Effective::defaults(
            self.participation.policy(),
            scope,
            self.subject.library.settings(),
        );
        Ok(View {
            life: self.birth().life_id,
            room: crate::social::room_key(scope),
            version: entry.map_or(0, |row| row.version),
            source_mode: access.mode,
            source_version: access.version,
            operator: entry.map(|row| row.operator.clone()),
            updated_at: entry.map(|row| row.updated_at),
            effective: defaults.with(&options),
            defaults,
            options,
        })
    }

    // Only retire ordinary drafts for the exact destination. Explicit plugin
    // commands and conversations sharing a platform identifier stay independent.
    fn retire_room_drafts(&mut self, scope: &Scope, at: i64) {
        self.clear_commitment_menus(Some(scope));
        let ids = self
            .subject
            .outbox
            .iter()
            .filter(|(id, q)| {
                q.action.scope == *scope && self.event(id).is_some_and(personality::model_turn)
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in ids {
            if let Some(q) = self.subject.outbox.remove(&id) {
                self.subject
                    .log(at, &id, crate::Stage::Cancelled, q.evidence);
                if let Some(a) = &mut self.attention {
                    a.claimed_for_delivery(&id);
                }
            }
        }
    }
}

impl Ledger {
    pub fn room_options(
        &self,
        who: &editor::EditorIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<View> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        state.active()?;
        let now = clock.now();
        state.check_time(now)?;
        editor::daily_operator(&tx, &state, who, scope, now)?;
        state.options_view(scope)
    }

    pub fn set_room_options(
        &mut self,
        who: &editor::EditorIdentity,
        scope: &Scope,
        change: Update,
        clock: &impl Clock,
    ) -> Result<View> {
        self.change_in_room(clock, OPERATION, scope, |tx, state, at| {
            state.active()?;
            if state.birth().life_id != change.life {
                return Err(Error::Scope.into());
            }
            editor::daily_operator(tx, state, who, scope, at)?;
            let previous = state.options_view(scope)?;
            if previous.version != change.version
                || previous.source_version != change.source_version
            {
                return Err(StoreError::Stale);
            }
            let mut options = change.options;
            if !options.valid(scope) {
                return Err(StoreError::Research("invalid conversation options"));
            }
            options.alias = options.alias.trim().into();
            options.prompt = options.prompt.trim().into();
            if options == previous.options {
                return Ok((previous, false));
            }
            let changed = if options.same_behavior(&previous.options) {
                state.subject.room_generation(scope)
            } else {
                state.retire_room_drafts(scope, at);
                state.revision + 1
            };
            state.forget_room_options(scope);
            state.subject.room_options.push(Entry {
                scope: scope.clone(),
                version: previous.version.checked_add(1).ok_or(StoreError::Stale)?,
                operator: who.operator.clone(),
                changed,
                updated_at: at,
                options,
            });
            Ok((state.options_view(scope)?, true))
        })
    }
}
