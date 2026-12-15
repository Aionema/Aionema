//! Native acceptance of explicit commands and authorization of ordinary hooks.
//! Plugins cannot acquire a delivery lease or write the subject directly.
use super::*;
use crate::{Choice, Context, EventKind, Stage};
use aionema_life::Scope;
use std::collections::BTreeMap;

mod filters;
mod generation;
mod history;
mod images;
use crate::LineRef;
pub use filters::{Candidate, FilterCount, FilterReport};
use history::Sources;
pub(crate) use history::append_answers;
pub use history::{Message, Recent};
pub(super) use history::{append_sources, history_valid};
pub use images::Image;

pub type Storage = BTreeMap<String, String>;

/// Minimal projection for a read-only subscriber. Receipts never include
/// message content, account identifiers or adapter references.
pub struct Observation {
    pub platform: String,
    pub audience: aionema_life::Audience,
    pub text: String,
}

impl Ledger {
    // A grant can change twice while the provider runs. Match the exact
    // observed sources, including authorized cross-chat evidence, against
    // the durable per-source revocation watermark.
    pub(super) fn plugin_revision_current(
        db: &Connection,
        revision: i64,
        scope: &Scope,
    ) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM journal WHERE revision=?1)
             AND NOT EXISTS(SELECT 1 FROM journal WHERE revision>?1 AND operation NOT IN (?2,?3,?4,?5,?6,?7,?8))
             AND NOT EXISTS(SELECT 1 FROM plugin_source_revocations WHERE room=?9 AND revision>?1)",
            params![revision,participation::OPERATION,participation::PAUSE,initiative::SETTINGS,
                initiative::AUTHORIZE,initiative::DISMISS,access::JOURNAL,access::REVOKE,crate::social::room_key(scope)],
            |r|r.get(0),
        )?)
    }

    /// Validate a reserved chat hook against a single read snapshot. Pacing
    /// controls only constrain handoff and do not change the hook's inputs.
    pub fn chat_hook_current(
        &self,
        life: LifeId,
        id: &str,
        revision: i64,
        shared: &[String],
        clock: &impl Clock,
    ) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if state.birth().life_id != life
            || !state.allows_planning_hooks(id)
            || state.subject.closed(id, clock.now()).is_some()
            || !state.initiative_valid(id, clock.now())
        {
            return Ok(false);
        }
        let event = state.event(id).ok_or(StoreError::Stale)?;
        if state.revision() != revision {
            if !Self::plugin_revision_current(&tx, revision, &event.scope)? {
                return Ok(false);
            }
            for source in shared {
                let Some(prior) = state.event(source) else {
                    return Ok(false);
                };
                if !Self::plugin_revision_current(&tx, revision, &prior.scope)? {
                    return Ok(false);
                }
            }
        }
        Ok(!editor::locked(&tx, &event.scope, clock.now())?)
    }

    /// Resolve a queued reference only while the original observation is
    /// still usable. Re-enabling a source cannot revive an earlier grant.
    pub fn plugin_observation(
        &self,
        life: LifeId,
        id: &str,
        admitted: i64,
        with_text: bool,
        clock: &impl Clock,
    ) -> Result<Option<Observation>> {
        let tx = self.connection.unchecked_transaction()?;
        let s = Self::read(&tx)?;
        let at = clock.now();
        if s.birth().life_id != life || s.revision() < admitted || !s.allows_chat_hooks(id) {
            return Ok(None);
        }
        let event = s.event(id).ok_or(StoreError::Stale)?;
        if editor::locked(&tx, &event.scope, at)?
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM journal WHERE revision>?1 AND operation='activate')
                    OR EXISTS(SELECT 1 FROM plugin_source_revocations WHERE room=?2 AND revision>?1)",
                params![admitted,crate::social::room_key(&event.scope)],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(None);
        }
        Ok(Some(Observation {
            platform: event.scope.platform.clone(),
            audience: event.scope.audience.clone(),
            text: if with_text {
                event.text.clone()
            } else {
                String::new()
            },
        }))
    }
}

impl Snapshot {
    /// Apply installed history and output filters on authorized timer turns
    /// without presenting a timer as an incoming message to subscribers.
    pub fn allows_planning_hooks(&self, id: &str) -> bool {
        self.allows_chat_hooks(id) || self.event(id).is_some_and(|event| {
            matches!(&event.kind, EventKind::Initiative { anchor, .. } if self.allows_chat_hooks(anchor))
        })
    }

    /// Never expose control messages, withdrawn evidence or confidential turns
    /// to an installed handler, even when the owner has enabled it globally.
    pub fn allows_chat_hooks(&self, id: &str) -> bool {
        let s = &self.subject;
        !self.shadow
            && self.lifecycle == Lifecycle::Active
            && s.event(id).is_some_and(|e| {
                personality::ordinary_message(e) && s.grant(&e.scope).is_some_and(|g| g.can_send)
            })
            && !s.withdrawn(id)
            && !s.social.holds.contains_key(id)
            && !s.social.superseded.contains_key(id)
    }
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS plugin_command_state(
        room TEXT NOT NULL,plugin TEXT NOT NULL,generation TEXT NOT NULL,
        storage TEXT NOT NULL,basis TEXT NOT NULL,PRIMARY KEY(room,plugin));
        CREATE TABLE IF NOT EXISTS plugin_command_calls(
        event TEXT PRIMARY KEY,room TEXT NOT NULL,plugin TEXT NOT NULL,generation TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS plugin_source_revocations(
        room TEXT PRIMARY KEY,revision INTEGER NOT NULL);",
    )?;
    Ok(())
}

/// An empty plugin id asks the host to resolve a unique enabled command.
pub fn command(text: &str) -> Option<(&str, &str, &str)> {
    let line = text.trim().strip_prefix('/')?;
    let (head, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let (id, name) = match head.split_once(':') {
        Some(("", _)) => return None,
        Some(pair) => pair,
        None if matches!(head, "source" | "knowledge") => return None,
        None => ("", head),
    };
    if (!id.is_empty() && !(3..=80).contains(&id.len()))
        || !(1..=48).contains(&name.len())
        || !name.as_bytes()[0].is_ascii_lowercase()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        return None;
    }
    Some((id, name, args.trim()))
}

pub struct CommandClaim {
    pub storage: Storage,
    pub name: String,
    pub text: String,
    scope: Scope,
    event: String,
    plugin: String,
    revision: i64,
    life: LifeId,
    generation: String,
    basis: Vec<String>,
    history: Vec<LineRef>,
    read: bool,
}

struct Answer(String, bool);
impl Model for Answer {
    fn decide(&mut self, _: &Context) -> std::result::Result<Choice, String> {
        Ok(if self.0.trim().is_empty() && !self.1 {
            Choice::Silence
        } else {
            Choice::Reply(std::mem::take(&mut self.0))
        })
    }
}

fn allowed(s: &Subject, scope: &Scope, id: &str, plugin: &str) -> bool {
    s.event(id).is_some_and(|e| {
        e.scope == *scope
            && matches!(e.kind, EventKind::Message { .. })
            && command(&e.text).is_some_and(|(target, _, _)| target.is_empty() || target == plugin)
    }) && s.grant(scope).is_some_and(|g| g.can_send)
        && !s.withdrawn(id)
        && !s.social.holds.contains_key(id)
        && !s.social.superseded.contains_key(id)
}

pub(crate) fn tool_source(s: &Subject, scope: &Scope, id: &str, plugin: &str) -> bool {
    allowed(s, scope, id, plugin)
        && s.event(id)
            .is_some_and(|e| !aionema_memory::knowledge::confidential(&e.text))
}

/// A storage-derived reply must keep its own inputs even when the plugin
/// clears its keys. Both delivery transactions recheck this exact dependency set.
pub(crate) fn sources_valid(subject: &Subject, queued: &crate::Queued) -> bool {
    if !history_valid(subject, &queued.action.scope, &queued.plugin_history) {
        return false;
    }
    let id = &queued.action.question;
    let Some((target, _, _)) = subject
        .event(id)
        .filter(|e| matches!(e.kind, EventKind::Message { .. }))
        .and_then(|event| command(&event.text))
    else {
        return match queued.plugin_id.as_deref() {
            None => queued.plugin_sources.is_empty(),
            Some(plugin) => {
                queued.hook_generation.is_some()
                    && queued
                        .plugin_sources
                        .iter()
                        .all(|source| tool_source(subject, &queued.action.scope, source, plugin))
            }
        };
    };
    let Some(plugin) = queued.plugin_id.as_deref() else {
        return false;
    };
    (target.is_empty() || target == plugin)
        && queued.plugin_sources.last() == Some(id)
        && queued
            .plugin_sources
            .iter()
            .all(|source| allowed(subject, &queued.action.scope, source, plugin))
}

fn memory(
    tx: &Transaction<'_>,
    state: &Snapshot,
    scope: &Scope,
    plugin: &str,
    generation: &str,
) -> Result<(Storage, Sources)> {
    let row: Option<(String, String)> = tx.query_row(
        "SELECT storage,basis FROM plugin_command_state WHERE room=?1 AND plugin=?2 AND generation=?3",
        params![serde_json::to_string(scope)?, plugin, generation],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    let Some((encoded, basis)) = row else {
        return Ok((Storage::new(), Sources::default()));
    };
    let basis: Sources = serde_json::from_str(&basis)?;
    if !basis.valid(&state.subject, scope, plugin) {
        return Err(StoreError::Stale);
    }
    Ok((serde_json::from_str(&encoded)?, basis))
}

impl Ledger {
    pub fn check_life_operator(
        &self,
        who: &editor::EditorIdentity,
        clock: &impl Clock,
    ) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        state.check_time(at)?;
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
        if state.is_shadow() || state.lifecycle == Lifecycle::Terminated || at < floor {
            return Err(Error::Scope.into());
        }
        editor::life_operator(&tx, &state, who, at)
    }

    /// Rotate a same-version grant without changing its values or evidence.
    /// Removal and incompatible replacements pass None to retire the storage.
    pub fn set_plugin_storage_generation(
        &self,
        plugin: &str,
        generation: Option<&str>,
    ) -> Result<()> {
        if let Some(generation) = generation {
            if generation.trim().is_empty() {
                return Err(Error::InvalidEvent.into());
            }
            self.connection.execute(
                "UPDATE plugin_command_state SET generation=?2 WHERE plugin=?1",
                params![plugin, generation],
            )?;
        } else {
            self.connection
                .execute("DELETE FROM plugin_command_state WHERE plugin=?1", [plugin])?;
        }
        Ok(())
    }

    /// Read an enabled tool owner's command state for this question only.
    /// The caller must carry the returned sources through final handoff.
    pub fn planner_tool_storage(
        &self,
        life: LifeId,
        id: &str,
        revision: i64,
        plugin: &str,
        generation: &str,
        clock: &impl Clock,
    ) -> Result<(Storage, Vec<String>, Vec<LineRef>)> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        let event = state.event(id).ok_or(StoreError::Stale)?;
        if state.birth().life_id != life
            || !state.allows_chat_hooks(id)
            || (state.revision() != revision
                && !Self::plugin_revision_current(&tx, revision, &event.scope)?)
            || state.subject.closed(id, at).is_some()
            || editor::locked(&tx, &event.scope, at)?
            || aionema_memory::knowledge::confidential(&event.text)
        {
            return Err(StoreError::Stale);
        }
        let (storage, sources) = memory(&tx, &state, &event.scope, plugin, generation)?;
        if sources
            .commands
            .iter()
            .any(|id| !tool_source(&state.subject, &event.scope, id, plugin))
        {
            return Err(StoreError::Stale);
        }
        Ok((storage, sources.commands, sources.history))
    }

    pub fn plugin_storage(&self, scope: &Scope, plugin: &str, generation: &str) -> Result<Storage> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        state.active()?;
        if !state.subject.grant(scope).is_some_and(|g| g.can_send) {
            return Err(Error::Scope.into());
        }
        Ok(memory(&tx, &state, scope, plugin, generation)?.0)
    }

    /// Reserve before starting the process. Losing the response never retries a side effect.
    pub fn claim_plugin_command(
        &mut self,
        scope: &Scope,
        id: &str,
        plugin: &str,
        generation: &str,
        clock: &impl Clock,
    ) -> Result<Option<CommandClaim>> {
        self.change_in_room(clock, "claim_plugin", scope, |tx, state, at| {
            if !state.needs_plan(id) {
                return Ok((None, false));
            }
            state.active()?;
            editor::writable(tx, scope, at)?;
            if generation.is_empty()
                || !allowed(&state.subject, scope, id, plugin)
                || state.subject.closed(id, at).is_some()
            {
                return Err(Error::Scope.into());
            }
            let event = state.event(id).ok_or(StoreError::Stale)?;
            let (target, name, text) = command(&event.text).ok_or(Error::InvalidEvent)?;
            if plugin.is_empty() || (!target.is_empty() && target != plugin) || text.len() > 4096 {
                return Err(Error::InvalidEvent.into());
            }
            let (storage, basis) = memory(tx, state, scope, plugin, generation)?;
            let claim = CommandClaim {
                scope: scope.clone(),
                event: id.into(),
                plugin: plugin.into(),
                revision: state.revision + 1,
                life: state.birth().life_id,
                generation: generation.into(),
                name: name.into(),
                text: text.into(),
                storage,
                basis: basis.commands,
                history: basis.history,
                read: false,
            };
            tx.execute(
                "INSERT INTO plugin_command_calls VALUES(?1,?2,?3,?4)",
                params![id, serde_json::to_string(scope)?, plugin, generation],
            )?;
            state.subject.pending.remove(id);
            if let Some(attention) = &mut state.attention {
                attention.claimed_for_delivery(id);
            }
            state
                .subject
                .log(at, id, Stage::PluginRequested, vec![id.into()]);
            Ok((Some(claim), true))
        })
    }

    pub fn commit_plugin_command(
        &mut self,
        claim: CommandClaim,
        reply: String,
        storage: Storage,
        clock: &impl Clock,
    ) -> Result<()> {
        self.commit_plugin_output(claim, reply, storage, None, clock)
    }

    /// Accept at most one validated attachment alongside a text candidate.
    pub fn commit_plugin_output(
        &mut self,
        claim: CommandClaim,
        reply: String,
        storage: Storage,
        image: Option<Image>,
        clock: &impl Clock,
    ) -> Result<()> {
        let scope = claim.scope.clone();
        let id = &claim.event;
        self.change_in_room(clock, "plugin_result", &scope, |tx, state, at| {
            state.active()?;
            editor::writable(tx, &scope, at)?;
            if (state.revision != claim.revision
                && !Self::plugin_revision_current(tx, claim.revision, &scope)?)
                || state.birth().life_id != claim.life
                || !history_valid(&state.subject, &scope, &claim.history)
                || !allowed(&state.subject, &scope, id, &claim.plugin)
                || claim
                    .basis
                    .iter()
                    .any(|source| !allowed(&state.subject, &scope, source, &claim.plugin))
                || state.subject.closed(id, at).is_some()
            {
                return Err(StoreError::Stale);
            }
            let encoded = serde_json::to_string(&storage)?;
            if reply.len() > 4096
                || encoded.len() > 16384
                || storage.len() > 32
                || storage.iter().any(|(k, v)| k.len() > 48 || v.len() > 1024)
            {
                return Err(Error::InvalidEvent.into());
            }
            let turn = state
                .subject
                .prepare_turn(id, at, &mut Answer(reply, image.is_some()))?;
            state.subject.finish_turn(id, at, turn)?;
            if let Some(image) = image {
                image.attach(tx, state, &scope, id)?;
            }
            let mut basis = claim.basis;
            if let Some(queued) = state.subject.outbox.get_mut(id) {
                queued.plugin_sources.clone_from(&basis);
                queued.plugin_sources.push(id.clone());
                queued.plugin_id = Some(claim.plugin.clone());
                queued.plugin_history.clone_from(&claim.history);
                append_sources(&mut queued.evidence, &basis, &claim.history);
            }
            if let Some(row) = state.subject.trace.last_mut().filter(|r| r.event == *id) {
                append_sources(&mut row.evidence, &basis, &claim.history);
                append_answers(&mut row.reply_evidence, &claim.history);
            }
            if !storage.is_empty() {
                basis.push(id.clone());
                if basis.len() + claim.history.len() > 1024 {
                    return Err(StoreError::Budget("plugin state history limit reached"));
                }
                tx.execute(
                    "INSERT OR REPLACE INTO plugin_command_state VALUES(?1,?2,?3,?4,?5)",
                    params![
                        serde_json::to_string(&scope)?,
                        claim.plugin,
                        claim.generation,
                        encoded,
                        serde_json::to_string(&Sources {
                            commands: basis,
                            history: claim.history
                        })?
                    ],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM plugin_command_state WHERE room=?1 AND plugin=?2",
                    params![serde_json::to_string(&scope)?, claim.plugin],
                )?;
            }
            Ok(((), true))
        })
    }

    /// Fail closed at handoff if an operator has changed the grant since planning.
    pub fn guard_plugin_handoff(
        &mut self,
        id: &str,
        generation: Option<&str>,
        clock: &impl Clock,
    ) -> Result<bool> {
        self.change(clock, "plugin_guard", |tx, state, at| {
            let Some(event) = state.event(id) else {
                return Ok((false, false));
            };
            let Some(queued) = state.subject.outbox.get(id) else {
                return Ok((false, false));
            };
            let current: bool = if command(&event.text).is_none() {
                queued.hook_generation.as_deref() == generation
            } else {
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM plugin_command_calls
                 WHERE event=?1 AND generation=?2 AND room=?3 AND plugin=?4)",
                    params![
                        id,
                        generation,
                        serde_json::to_string(&event.scope)?,
                        queued.plugin_id
                    ],
                    |r| r.get(0),
                )?
            };
            if current && sources_valid(&state.subject, queued) {
                return Ok((false, false));
            }
            let queued = state.subject.outbox.remove(id).ok_or(StoreError::Stale)?;
            if let Some(attention) = &mut state.attention {
                attention.claimed_for_delivery(id);
            }
            state
                .subject
                .log(at, id, Stage::SendDenied, queued.evidence);
            Self::record_delivery(tx, id, &DeliveryStatus::Suppressed)?;
            Ok((true, true))
        })
    }
}

/// A retained key can depend on any previous command. Invalidate the whole
/// affected storage record atomically instead of guessing at individual fields.
pub(super) fn retire(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    operation: &str,
    scope: Option<&Scope>,
) -> Result<()> {
    images::retire(tx, state)?;
    if !matches!(
        operation,
        "observe"
            | "chat_observe"
            | "chat_recall"
            | "erase_evidence"
            | "grant_chat_scope"
            | "terminate"
            | "knowledge_revocation"
            | "catalog_repair"
            | "picture_edit"
    ) {
        return Ok(());
    }
    if state.lifecycle == Lifecycle::Terminated {
        tx.execute_batch("DELETE FROM plugin_command_state; DELETE FROM plugin_command_calls; DELETE FROM plugin_source_revocations;")?;
        return Ok(());
    }
    if operation == "grant_chat_scope" {
        // Both directions fence queued callbacks. Receive-only events must
        // never turn into subscriber work after a later grant.
        if let Some(scope) = scope {
            tx.execute(
                "INSERT OR REPLACE INTO plugin_source_revocations VALUES(?1,?2)",
                params![crate::social::room_key(scope), state.revision + 1],
            )?;
        }
    }
    let room = scope.map(serde_json::to_string).transpose()?;
    let mut q = tx.prepare(
        "SELECT room,plugin,basis FROM plugin_command_state WHERE ?1 IS NULL OR room=?1",
    )?;
    let records = q
        .query_map([&room], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    for (key, plugin, basis) in records {
        let scope: Scope = serde_json::from_str(&key)?;
        if !serde_json::from_str::<Sources>(&basis)?.valid(&state.subject, &scope, &plugin) {
            tx.execute(
                "DELETE FROM plugin_command_state WHERE room=?1 AND plugin=?2",
                params![key, plugin],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aionema_life::{Audience, Grant};

    const PLUGIN: &str = "knowledge.demo";
    const AT: Timestamp = Timestamp(10);
    fn sample_scope() -> Scope {
        Scope {
            platform: "console".into(),
            account: "local".into(),
            audience: Audience::Group,
            conversation: "test".into(),
            topic: None,
        }
    }
    fn message(id: &str, speaker: &str, text: &str) -> Event {
        Event {
            version: crate::EVENT_VERSION,
            id: id.into(),
            scope: sample_scope(),
            speaker: speaker.into(),
            text: text.into(),
            platform_time: None,
            kind: EventKind::Message {
                reply_to: None,
                display: "Participant".into(),
                addressed: false,
                deadline: 100,
                media: None,
            },
        }
    }

    #[test]
    fn history_excludes_receive_only_and_recall_retires_dependent_storage_and_handoff() {
        let scope = sample_scope();
        let tmp = tempfile::tempdir().unwrap();
        let profile = BirthProfile {
            name: "Synthetic".into(),
            source: "native/test".into(),
            grants: vec![Grant {
                scope: scope.clone(),
                can_send: false,
            }],
        };
        let mut db =
            Ledger::create(tmp.path().join("life"), profile, &AT, Gate::MentionsOnly).unwrap();
        db.transition(Lifecycle::Active, &AT).unwrap();
        db.observe(message("before", "a", "unavailable"), &AT)
            .unwrap();
        db.grant_chat_scope(
            Grant {
                scope: scope.clone(),
                can_send: true,
            },
            &AT,
        )
        .unwrap();
        db.observe(message("history", "a", "visible"), &AT).unwrap();
        db.observe(message("first", "a", "/knowledge.demo:remember"), &AT)
            .unwrap();
        let mut claim = db
            .claim_plugin_command(&scope, "first", PLUGIN, "one", &AT)
            .unwrap()
            .unwrap();
        let window = || Recent {
            limit: 20,
            include_replies: true,
            hours: 24.0,
        };
        let rows = db.recent_for_plugin(&mut claim, window(), &AT).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "visible");
        assert!(db.recent_for_plugin(&mut claim, window(), &AT).is_err());
        let storage = Storage::from([("word".into(), "visible".into())]);
        db.commit_plugin_command(claim, "one".into(), storage.clone(), &AT)
            .unwrap();
        assert_eq!(db.plugin_storage(&scope, PLUGIN, "one").unwrap(), storage);
        db.observe(message("again", "a", "/knowledge.demo:remember"), &AT)
            .unwrap();
        let second = db
            .claim_plugin_command(&scope, "again", PLUGIN, "one", &AT)
            .unwrap()
            .unwrap();
        db.commit_plugin_command(second, "two".into(), storage, &AT)
            .unwrap();
        assert!(!db.guard_plugin_handoff("again", Some("one"), &AT).unwrap());
        db.recall_chat(
            Event {
                kind: EventKind::Withdraw {
                    question: "history".into(),
                },
                ..message("withdraw", "a", "recalled")
            },
            &AT,
        )
        .unwrap();
        assert!(db.plugin_storage(&scope, PLUGIN, "one").unwrap().is_empty());
        assert!(
            !db.snapshot().unwrap().queued_reply("again")
                || db.guard_plugin_handoff("again", Some("one"), &AT).unwrap()
        );
    }

    #[test]
    fn a_plugin_command_keeps_its_own_route_and_requires_every_prior_storage_source() {
        let scope = sample_scope();
        for hold in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let profile = BirthProfile {
                name: "Synthetic".into(),
                source: "native/test".into(),
                grants: vec![Grant {
                    scope: scope.clone(),
                    can_send: true,
                }],
            };
            let mut db =
                Ledger::create(tmp.path().join("life"), profile, &AT, Gate::MentionsOnly).unwrap();
            db.transition(Lifecycle::Active, &AT).unwrap();
            db.observe(message("first", "a", "/knowledge.demo:remember comet"), &AT)
                .unwrap();
            assert!(
                db.snapshot()
                    .unwrap()
                    .subject
                    .control_feedback("first")
                    .is_none()
            );
            let first = db
                .claim_plugin_command(&scope, "first", PLUGIN, "one", &AT)
                .unwrap()
                .unwrap();
            assert_eq!(first.text, "comet");
            let values = Storage::from([("word".into(), "comet".into())]);
            db.commit_plugin_command(first, String::new(), values.clone(), &AT)
                .unwrap();
            db.set_plugin_storage_generation(PLUGIN, Some("two"))
                .unwrap();
            assert!(db.plugin_storage(&scope, PLUGIN, "one").unwrap().is_empty());
            db.observe(message("foreign", "b", "/knowledge hold first"), &AT)
                .unwrap();
            assert_eq!(db.plugin_storage(&scope, PLUGIN, "two").unwrap(), values);

            db.observe(message("second", "a", "/knowledge.demo:recall"), &AT)
                .unwrap();
            let second = db
                .claim_plugin_command(&scope, "second", PLUGIN, "two", &AT)
                .unwrap()
                .unwrap();
            assert_eq!(second.storage, values);
            // Even a read-and-delete command has a reply derived from the old value.
            let next = if hold { Storage::new() } else { values };
            db.commit_plugin_command(second, "comet".into(), next, &AT)
                .unwrap();
            assert!(!db.guard_plugin_handoff("second", Some("two"), &AT).unwrap());
            let claimed = db.snapshot().unwrap().subject.outbox["second"].clone();
            if hold {
                db.observe(message("hold", "a", "/knowledge hold first"), &AT)
                    .unwrap();
            } else {
                db.recall_chat(
                    Event {
                        kind: EventKind::Withdraw {
                            question: "first".into(),
                        },
                        ..message("withdraw", "a", "recalled")
                    },
                    &AT,
                )
                .unwrap();
            }
            assert!(db.plugin_storage(&scope, PLUGIN, "two").unwrap().is_empty());
            assert!(
                db.snapshot()
                    .unwrap()
                    .subject
                    .block_delivery(&claimed, AT.0)
                    .is_some()
            );
            assert!(db.guard_plugin_handoff("second", Some("two"), &AT).unwrap());
            assert_eq!(
                db.delivery_status("second").unwrap(),
                Some(DeliveryStatus::Suppressed)
            );
            assert!(!db.snapshot().unwrap().queued_reply("second"));
        }
    }
}
