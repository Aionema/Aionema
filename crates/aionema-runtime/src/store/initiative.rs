//! Life-wide timers and explicit per-source permission to initiate a turn.
//! Only a new observation can arm a timer. The actual choice stays with the
//! external planner, including waiting, declining, or staying silent.
use super::*;
use crate::{Choice, EventKind, InitiativeKind, LineRef, Receipt, Stage};
use aionema_life::Scope;

mod commitments;
mod selection;
mod when;
use commitments::Entry;
pub(crate) use commitments::Pointer;
pub use commitments::{CommitmentStatus, ScheduledItem};
#[cfg(test)]
mod tests;

pub(super) const SETTINGS: &str = "initiative_settings";
pub(super) const AUTHORIZE: &str = "initiative_authorization";
pub(super) const DISMISS: &str = "dismiss_commitment";
const CLAIM: &str = "claim_initiative";
const DAY: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[serde(default)]
    pub commitments: bool,
    #[serde(default)]
    pub offset_minutes: i16,
    pub follow_up_seconds: u32,
    pub opening_seconds: u32,
    pub window_seconds: u32,
    pub daily_limit: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            commitments: false,
            offset_minutes: 0,
            follow_up_seconds: 0,
            opening_seconds: 0,
            window_seconds: 300,
            daily_limit: 3,
        }
    }
}

impl Policy {
    fn valid(self) -> bool {
        (-720..=840).contains(&self.offset_minutes)
            && self.follow_up_seconds <= 604_800
            && self.opening_seconds <= 604_800
            && (1..=3600).contains(&self.window_seconds)
            && (1..=100).contains(&self.daily_limit)
    }
    fn enabled(self) -> bool {
        self.commitments || self.follow_up_seconds != 0 || self.opening_seconds != 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub anchor: String,
    pub reason: InitiativeKind,
    pub due_at: i64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct View {
    pub life: LifeId,
    pub version: i64,
    pub policy: Policy,
    pub authorized: bool,
    pub used_today: u32,
    pub candidate: Option<Candidate>,
    pub commitments: Vec<ScheduledItem>,
    pub blocked: Option<String>,
}

// Revisions disambiguate messages observed in the same millisecond. The
// control contains neither source text nor event ids. Erasure of the most
// recent message cannot make an earlier one the current candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    revision: i64,
    participation: i64,
    model: i64,
    personality: i64,
    learning: i64,
    claimed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Permission {
    scope: Scope,
    input: Option<Input>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    items: Vec<Entry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Control {
    version: i64,
    policy: Policy,
    permissions: Vec<Permission>,
    day: Option<i64>,
    used: u32,
}

impl Control {
    pub(super) fn empty(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn portable(&mut self) {
        self.permissions.clear();
    }

    fn permission(&self, scope: &Scope) -> Option<&Permission> {
        self.permissions.iter().find(|p| p.scope == *scope)
    }

    pub(super) fn offset_minutes(&self) -> i16 {
        self.policy.offset_minutes
    }

    pub(super) fn follow_up_seconds(&self, scope: &Scope) -> Option<u32> {
        self.permission(scope)?;
        (self.policy.follow_up_seconds != 0).then_some(self.policy.follow_up_seconds)
    }

    fn used_today(&self, at: i64) -> u32 {
        if self.day == Some(at.div_euclid(DAY)) {
            self.used
        } else {
            0
        }
    }
}

impl Snapshot {
    pub fn initiative_authorized(&self, scope: &Scope) -> bool {
        self.subject.grant(scope).is_some_and(|g| g.can_send)
            && self.initiative.permission(scope).is_some()
    }

    /// UTC usage, daily allowance and the life-wide timer setting.
    pub fn initiative_usage(&self, at: i64) -> (u32, u32, bool) {
        let control = &self.initiative;
        (
            control.used_today(at.max(self.committed_at)),
            control.policy.daily_limit,
            control.policy.enabled(),
        )
    }

    pub(super) fn revoke_source_initiative(&mut self, scope: &Scope) -> Result<bool> {
        // A new grant must never reactivate a dormant timer permission.
        if self.initiative.permission(scope).is_none() {
            return Ok(false);
        }
        self.invalidate_initiatives(Some(scope));
        let c = &mut self.initiative;
        c.permissions.retain(|p| p.scope != *scope);
        c.version = c.version.checked_add(1).ok_or(StoreError::Stale)?;
        Ok(true)
    }

    pub fn initiative_enabled(&self) -> bool {
        self.lifecycle == Lifecycle::Active
            && !self.shadow
            && self.initiative.policy.enabled()
            && !self.initiative.permissions.is_empty()
    }

    pub(super) fn invalidate_initiatives(&mut self, scope: Option<&Scope>) {
        self.clear_commitment_menus(scope);
        for p in &mut self.initiative.permissions {
            if scope.is_none_or(|s| p.scope == *s) {
                p.input = None;
                p.items.clear();
            }
        }
    }

    pub(super) fn validate_initiative(&self) -> Result<()> {
        let c = &self.initiative;
        if c.empty() {
            return Ok(());
        }
        let mut scopes = std::collections::HashSet::new();
        if self.shadow
            || !(1..self.revision).contains(&c.version)
            || !c.policy.valid()
            || c.used > 100
            || c.day.is_some() != (c.used != 0)
            || c.day.is_some_and(|d| d > self.committed_at.div_euclid(DAY))
            || c.permissions.iter().any(|p| {
                !self
                    .source_access(&p.scope)
                    .is_ok_and(|a| a.mode == access::Mode::Active || a.version == 0)
                    || !scopes.insert(&p.scope)
                    || !p.valid_items(self.revision, c.policy)
                    || p.input
                        .is_some_and(|i| !(2..=self.revision).contains(&i.revision) || i.model < 1)
            })
        {
            return Err(StoreError::Format);
        }
        Ok(())
    }

    pub(super) fn verify_initiative(&self, db: &Connection, head: &Snapshot) -> Result<()> {
        self.validate_initiative()?;
        let c = &self.initiative;
        let version: i64 = db.query_row(
            "SELECT count(*) FROM journal WHERE operation IN (?1,?2,?3,?4) AND revision<=?5",
            params![
                SETTINGS,
                AUTHORIZE,
                access::REVOKE,
                room_cleanup::REVOKE,
                self.revision
            ],
            |r| r.get(0),
        )?;
        let last: Option<i64> = db.query_row(
            "SELECT max(at) FROM journal WHERE operation=?1 AND revision<=?2",
            params![CLAIM, self.revision],
            |r| r.get(0),
        )?;
        if !c.permissions.is_empty()
            || c.version != version
            || version > head.initiative.version
            || (version == head.initiative.version && c.policy != head.initiative.policy)
            || last.map(|at| at.div_euclid(DAY)) != c.day
        {
            return Err(StoreError::Format);
        }
        if let Some(day) = c.day {
            let count: u32 = db.query_row(
                "SELECT count(*) FROM journal WHERE operation=?1 AND revision<=?2 AND at>=?3",
                params![CLAIM, self.revision, day.saturating_mul(DAY)],
                |r| r.get(0),
            )?;
            if count != c.used {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }

    /// A settings-only write may still have withdrawn this exact timer
    /// grant while a model was acquiring its slot or preparing hooks.
    pub(super) fn same_initiative_input(&self, base: &Snapshot, id: &str, at: i64) -> bool {
        if base.event(id).is_some_and(|event| {
            self.subject.room_generation(&event.scope) != base.subject.room_generation(&event.scope)
        }) {
            return false;
        }
        if matches!(
            base.event(id).map(|e| &e.kind),
            Some(EventKind::Initiative { .. })
        ) {
            return self.initiative_valid(id, at);
        }
        let menu = |s: &Snapshot| {
            s.trace()
                .iter()
                .rev()
                .find(|row| row.event == id && row.stage == Stage::Observed)
                .is_some_and(|row| row.commitments.is_some())
        };
        !menu(base) || menu(self)
    }

    fn check_initiative_edit(&self, life: LifeId, version: i64) -> Result<()> {
        self.active()?;
        if self.birth().life_id != life {
            return Err(Error::Scope.into());
        }
        if self.initiative.version != version {
            return Err(StoreError::Stale);
        }
        Ok(())
    }
}

impl Ledger {
    pub fn set_initiative(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        version: i64,
        policy: Policy,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, SETTINGS, |tx, state, at| {
            state.check_initiative_edit(life, version)?;
            editor::life_operator(tx, state, who, at)?;
            if !policy.valid() {
                return Err(StoreError::Research("invalid initiative policy"));
            }
            if state.initiative.policy == policy {
                return Ok(((), false));
            }
            state.invalidate_initiatives(None);
            state.initiative.version = version.checked_add(1).ok_or(StoreError::Stale)?;
            state.initiative.policy = policy;
            Ok(((), true))
        })
    }

    pub fn authorize_initiative(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        version: i64,
        scope: &Scope,
        enabled: bool,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change_in_room(clock, AUTHORIZE, scope, |tx, state, at| {
            state.check_initiative_edit(life, version)?;
            if !state
                .subject
                .grant(scope)
                .is_some_and(|g| !enabled || g.can_send)
            {
                return Err(Error::Scope.into());
            }
            editor::daily_operator(tx, state, who, scope, at)?;
            if state.initiative.permission(scope).is_some() == enabled {
                return Ok(((), false));
            }
            if !enabled {
                state.invalidate_initiatives(Some(scope));
            }
            let c = &mut state.initiative;
            c.version = version.checked_add(1).ok_or(StoreError::Stale)?;
            if enabled {
                c.permissions.push(Permission {
                    scope: scope.clone(),
                    input: None,
                    items: vec![],
                });
            } else {
                c.permissions.retain(|p| p.scope != *scope);
            }
            Ok(((), true))
        })
    }

    pub fn initiative_view(&self, scope: &Scope, clock: &impl Clock) -> Result<View> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |row| row.get(0))?;
        state.initiative_status(&tx, scope, clock.now().max(floor).max(state.committed_at))
    }

    /// Advisory views from one consistent read. A claim rechecks every
    /// boundary in its own writer transaction.
    pub fn initiative_candidates(&self, clock: &impl Clock) -> Result<Vec<(Scope, View)>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if !state.initiative_enabled() {
            return Ok(Vec::new());
        }
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |row| row.get(0))?;
        let at = clock.now().max(floor).max(state.committed_at);
        let mut candidates = Vec::new();
        for p in state
            .initiative
            .permissions
            .iter()
            .filter(|p| !p.items.is_empty() || p.input.is_some_and(|i| !i.claimed))
        {
            let view = state.initiative_status(&tx, &p.scope, at)?;
            if view.candidate.is_some() {
                candidates.push((p.scope.clone(), view));
            }
        }
        Ok(candidates)
    }

    /// The UTC allowance and the opportunity are consumed in the same write.
    /// No later failure or restart authorizes a second call for this input.
    pub fn claim_initiative(
        &mut self,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Option<String>> {
        let result = self.change_in_room(clock, CLAIM, scope, |tx, state, at| {
            if !state.initiative_enabled() || state.subject.grant(scope).is_none() {
                return Ok((None, false));
            }
            let view = state.initiative_status(tx, scope, at)?;
            let Some(candidate) = view.candidate.filter(|_| view.blocked.is_none()) else {
                return Ok((None, false));
            };
            let c = &mut state.initiative;
            let source = c
                .permissions
                .iter_mut()
                .find(|p| p.scope == *scope)
                .ok_or(StoreError::Stale)?;
            let (revision, pointer) = if let Some(key) = &candidate.key {
                let item = source
                    .items
                    .iter_mut()
                    .find(|i| i.pointer.key() == *key)
                    .ok_or(StoreError::Stale)?;
                item.input.claimed = true;
                (item.input.revision, Some(item.pointer.clone()))
            } else {
                let input = source.input.as_mut().ok_or(StoreError::Stale)?;
                input.claimed = true;
                (input.revision, None)
            };
            c.day = Some(at.div_euclid(DAY));
            c.used = view.used_today + 1;
            let id = format!("initiative/{}", Uuid::new_v4());
            let event = Event {
                version: crate::EVENT_VERSION,
                id: id.clone(),
                scope: scope.clone(),
                speaker: state.birth().life_id.to_string(),
                platform_time: None,
                text: String::new(),
                kind: EventKind::Initiative {
                    anchor: candidate.anchor.clone(),
                    reason: candidate.reason,
                    deadline: candidate.expires_at,
                },
            };
            let participation = state.participation.observation_revision(&event);
            let evidence = vec![id.clone(), candidate.anchor];
            if state.subject.events.insert(id.clone(), event).is_some() {
                return Err(Error::Conflict.into());
            }
            state
                .subject
                .log(at, &id, Stage::Observed, evidence.clone());
            let row = state.subject.trace.last_mut().ok_or(StoreError::Format)?;
            row.initiative_revision = revision;
            if let Some(pointer) = pointer {
                row.commitment_slot = Some(pointer.slot);
                row.commitments = Some(vec![pointer]);
            }
            row.participation_revision = participation;
            state.subject.log(at, &id, Stage::Nominated, evidence);
            state.schedule_initiative(&id, at)?;
            Ok((Some(id), true))
        });
        match result {
            Err(StoreError::Shadow) => Ok(None),
            other => other,
        }
    }
}
