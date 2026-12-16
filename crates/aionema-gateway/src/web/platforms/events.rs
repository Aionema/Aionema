//! Local QQ forwarding controls. They are scoped to this installation,
//! Life and authenticated account. No message content is saved here.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::InteractionKind;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

#[derive(Default, Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Switches {
    poke: bool,
    recall: bool,
    face: bool,
    reaction: bool,
    mute: bool,
}

impl Switches {
    fn allows(self, kind: InteractionKind) -> bool {
        match kind {
            InteractionKind::Poke => self.poke,
            InteractionKind::Recall => self.recall,
            InteractionKind::Face => self.face,
            InteractionKind::Reaction => self.reaction,
            InteractionKind::Mute | InteractionKind::Unmute => self.mute,
        }
    }
}

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub revision: i64,
    pub events: Switches,
}

#[derive(Clone, Copy)]
pub(in crate::web) struct Permit {
    revision: i64,
    kind: InteractionKind,
}

impl Policy {
    pub fn permit(self, kind: InteractionKind) -> Option<Permit> {
        self.events.allows(kind).then_some(Permit {
            revision: self.revision,
            kind,
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Silence {
    at: i64,
    until: i64,
    receipt: String,
}

struct Active {
    scope: Scope,
    connection: Uuid,
    permit: Permit,
}

#[derive(Default)]
pub(super) struct State {
    controls: BTreeMap<String, Policy>,
    silences: BTreeMap<(String, String), Silence>,
    pending: BTreeMap<String, Active>,
}

impl State {
    fn prepare(c: &Connection) -> Result<(), HostError> {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS qq_forwarding(
          life TEXT NOT NULL,account TEXT NOT NULL,policy TEXT NOT NULL,PRIMARY KEY(life,account));
          CREATE TABLE IF NOT EXISTS qq_silence(
          life TEXT NOT NULL,account TEXT NOT NULL,room TEXT NOT NULL,entry TEXT NOT NULL,
          PRIMARY KEY(life,account,room));",
        )?;
        Ok(())
    }

    pub(super) fn load(c: &Connection, life: LifeId) -> Result<Self, HostError> {
        Self::prepare(c)?;
        let mut state = Self::default();
        let mut stmt = c.prepare("SELECT account,policy FROM qq_forwarding WHERE life=?1")?;
        let mut rows = stmt.query([life.to_string()])?;
        while let Some(row) = rows.next()? {
            state.controls.insert(
                row.get(0)?,
                serde_json::from_str(&row.get::<_, String>(1)?)?,
            );
        }
        let mut stmt = c.prepare("SELECT account,room,entry FROM qq_silence WHERE life=?1")?;
        let mut rows = stmt.query([life.to_string()])?;
        while let Some(row) = rows.next()? {
            state.silences.insert(
                (row.get(0)?, row.get(1)?),
                serde_json::from_str(&row.get::<_, String>(2)?)?,
            );
        }
        Ok(state)
    }

    fn current(&self, account: &str, permit: Permit) -> bool {
        self.controls.get(account).is_some_and(|policy| {
            policy.revision == permit.revision && policy.events.allows(permit.kind)
        })
    }
}

pub(super) fn update(
    c: &Connection,
    life: LifeId,
    account: &str,
    revision: i64,
    events: Switches,
) -> Result<Policy, HostError> {
    State::prepare(c)?;
    let saved: Option<String> = c
        .query_row(
            "SELECT policy FROM qq_forwarding WHERE life=?1 AND account=?2",
            params![life.to_string(), account],
            |row| row.get(0),
        )
        .optional()?;
    let old: Policy = saved
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    if old.revision != revision {
        return Err(StoreError::Stale.into());
    }
    if events == old.events {
        return Ok(old);
    }
    let next = Policy {
        revision: revision.checked_add(1).ok_or(StoreError::Stale)?,
        events,
    };
    c.execute(
        "INSERT OR REPLACE INTO qq_forwarding VALUES(?1,?2,?3)",
        params![life.to_string(), account, serde_json::to_string(&next)?],
    )?;
    Ok(next)
}

impl Platforms {
    fn events(&self) -> std::sync::MutexGuard<'_, State> {
        self.qq_events.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn policy(&self, account: &str) -> Policy {
        self.events()
            .controls
            .get(account)
            .copied()
            .unwrap_or_default()
    }
    pub(super) fn publish(&self, account: String, policy: Policy) {
        let mut state = self.events();
        let current = state.controls.entry(account).or_default();
        if policy.revision >= current.revision {
            *current = policy;
        }
    }
    pub(in crate::web) fn permits(&self, scope: &Scope, permit: Option<Permit>) -> bool {
        permit.is_none_or(|v| self.events().current(&scope.account, v))
    }
    pub(in crate::web) fn review_current(&self, scope: &Scope) -> bool {
        if scope.platform != "onebot" {
            return true;
        }
        let state = self.events();
        state
            .pending
            .values()
            .filter(|v| v.scope == *scope)
            .all(|v| state.current(&scope.account, v.permit) && self.current(scope, v.connection))
    }

    pub(super) fn may_speak(&self, action: &Action) -> bool {
        let scope = &action.scope;
        if scope.platform != "onebot" {
            return true;
        }
        let state = self.events();
        if state
            .pending
            .get(&action.question)
            .is_some_and(|v| v.scope != *scope || !state.current(&scope.account, v.permit))
        {
            return false;
        }
        scope.audience != Audience::Group
            || state
                .silences
                .get(&(scope.account.clone(), scope.conversation.clone()))
                .is_none_or(|limit| limit.until <= config::now())
    }

    // One scoped pin per turn, held for real planner calls and again at
    // final handoff. No user text or platform payload is cached here.
    pub(in crate::web) fn pin(
        self: &Arc<Self>,
        scope: &Scope,
        id: &str,
        connection: Uuid,
        permit: Option<Permit>,
    ) -> Option<Pin> {
        let active = Active {
            scope: scope.clone(),
            connection,
            permit: permit?,
        };
        self.events().pending.insert(id.to_owned(), active);
        Some(Pin {
            platforms: self.clone(),
            id: id.to_owned(),
        })
    }
}

pub(in crate::web) struct Pin {
    platforms: Arc<Platforms>,
    id: String,
}
impl Drop for Pin {
    fn drop(&mut self) {
        self.platforms.events().pending.remove(&self.id);
    }
}

/// A verified ban on our own account is effective independently of whether
/// the planner may receive a notification. A retry never extends its expiry.
pub(super) fn silence(
    app: &App,
    connection: Uuid,
    scope: &Scope,
    stamp: Option<i64>,
    seconds: u64,
    id: &str,
) -> Result<bool, HostError> {
    let state = app.ledger()?.snapshot()?;
    if scope.audience != Audience::Group || !state.grants().iter().any(|g| g.scope == *scope) {
        return Ok(false);
    }
    let life = state.birth().life_id;
    let key = (scope.account.clone(), scope.conversation.clone());
    let now = config::now();
    let at = stamp.unwrap_or(now).min(now);
    let elapsed = i64::try_from(seconds)
        .unwrap_or(i64::MAX)
        .saturating_mul(1000);
    let next = Silence {
        at,
        until: if seconds == 0 {
            0
        } else {
            at.saturating_add(elapsed)
        },
        receipt: id.into(),
    };
    let saved = app.settings()?.with_plugin_host(|c| {
        if !app.platforms.current(scope, connection) {
            return Err(StoreError::Stale.into());
        }
        State::prepare(c)?;
        let old: Option<String> = c
            .query_row(
                "SELECT entry FROM qq_silence WHERE life=?1 AND account=?2 AND room=?3",
                params![life.to_string(), key.0, key.1],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(text) = old {
            let previous: Silence = serde_json::from_str(&text)?;
            if previous.receipt == id
                || previous.at > at
                || (previous.at == at && previous.until == 0)
            {
                return Ok(false);
            }
        }
        c.execute(
            "INSERT OR REPLACE INTO qq_silence VALUES(?1,?2,?3,?4)",
            params![
                life.to_string(),
                key.0,
                key.1,
                serde_json::to_string(&next)?
            ],
        )?;
        Ok(true)
    })?;
    if saved {
        let mut events = app.platforms.events();
        if events
            .silences
            .get(&key)
            .is_none_or(|prior| prior.at < next.at || (prior.at == next.at && prior.until != 0))
        {
            events.silences.insert(key, next);
        }
    }
    Ok(saved)
}
