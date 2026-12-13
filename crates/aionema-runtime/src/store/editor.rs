//! Operator-bound catalog edits. Daily reads, branch revisions and explicit
//! mainline repairs have distinct entry points and transaction boundaries.

use super::study::{AssemblyEntry, Branch, Object, ResearchSpec, StudyInput};
use super::*;
use crate::{EventKind, Learned, LearnedKind, MediaRef, Stage};
use aionema_life::Scope;
use aionema_memory::{Fact, SourceKind, learning::Basis};
use std::collections::BTreeMap;

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("
      CREATE TABLE revoked_editor_logins(login TEXT PRIMARY KEY, until INTEGER NOT NULL);
      CREATE TABLE research_edits(branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,
        item TEXT NOT NULL,version INTEGER NOT NULL,record TEXT NOT NULL,PRIMARY KEY(branch,item,version));
      CREATE TABLE research_media(branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,
        digest TEXT NOT NULL,mime TEXT NOT NULL,data BLOB NOT NULL,PRIMARY KEY(branch,digest));
      CREATE TABLE catalog_bindings(login TEXT NOT NULL,scope TEXT NOT NULL,operator TEXT NOT NULL,
        branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,PRIMARY KEY(login,scope));
      CREATE TABLE scope_repairs(scope TEXT PRIMARY KEY,branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,
        item TEXT NOT NULL,token TEXT NOT NULL,main_revision INTEGER NOT NULL,edit_version INTEGER NOT NULL,expires INTEGER NOT NULL);
      PRAGMA user_version=4;")?;
    Ok(())
}

fn denied(s: &'static str) -> StoreError {
    StoreError::Research(s)
}
pub(super) fn locked(db: &Connection, scope: &Scope, at: i64) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM scope_repairs p JOIN research_branches b ON b.id=p.branch
        JOIN research_sessions s ON s.id=b.session WHERE p.scope=?1 AND p.expires>?2 AND s.active=1 AND json_extract(s.spec,'$.expires_at')>?2)",
        params![serde_json::to_string(scope)?,at],|r|r.get(0))?)
}
pub(super) fn writable(db: &Connection, scope: &Scope, at: i64) -> Result<()> {
    if locked(db, scope, at)? {
        return Err(denied("scope temporarily paused for a mainline repair"));
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct EditorIdentity {
    pub operator: String,
    pub login: String,
    pub expected_branch: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct EditorStatus {
    pub experiment: String,
    pub branch: String,
    pub checkpoint: i64,
    pub expires_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Revision {
    pub item: Learned,
    pub operator: String,
    pub reason: String,
    pub base_version: u64,
}
#[derive(Clone, Debug)]
pub struct Probe<'a> {
    pub sample: &'a str,
    pub invitation: &'a str,
}
#[derive(Clone, Debug)]
pub struct Edit {
    pub expected_version: u64,
    pub label: String,
    pub detail: String,
    pub reason: String,
    pub image: Option<Vec<u8>>,
}
#[derive(Clone, Debug, Serialize)]
pub struct RepairPreview {
    pub life_id: LifeId,
    pub main_revision: i64,
    pub before: Learned,
    pub after: Learned,
    pub token: String,
    pub expires_at: i64,
}

fn binding(db: &Connection, who: &EditorIdentity, scope: &Scope) -> Result<Option<Branch>> {
    let key = serde_json::to_string(scope)?;
    Ok(db
        .query_row(
            "SELECT branch FROM catalog_bindings WHERE login=?1 AND scope=?2 AND operator=?3 AND (?4 IS NULL OR branch=?4)",
            params![who.login, key, who.operator,who.expected_branch],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(Branch))
}
pub(super) fn editor(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<(Branch, ResearchSpec)> {
    let b = binding(tx, who, scope)?.ok_or(denied("open an authorized research session first"))?;
    let (spec, _) = study::branch_spec(tx, &b, state, at)?;
    if spec.operator != who.operator || spec.scope != *scope {
        return Err(denied("operator or scope mismatch"));
    }
    Ok((b, spec))
}
fn status(branch: &Branch, spec: &ResearchSpec) -> EditorStatus {
    EditorStatus {
        branch: branch.0.clone(),
        experiment: spec.experiment.clone(),
        checkpoint: spec.checkpoint,
        expires_at: spec.expires_at,
    }
}
fn require_item(spec: &ResearchSpec, id: &str) -> Result<()> {
    if !spec.objects.contains(&Object::Catalog(id.into())) {
        return Err(denied("item is outside the authorized research object set"));
    }
    Ok(())
}
fn revisions(db: &Connection, b: &Branch, id: &str) -> Result<Vec<Revision>> {
    let mut stmt = db.prepare(
        "SELECT record FROM research_edits WHERE branch=?1 AND item=?2 ORDER BY version",
    )?;
    let rows = stmt.query_map(params![b.0, id], |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
pub(super) fn overlays(db: &Connection, b: &Branch) -> Result<BTreeMap<String, Learned>> {
    let mut stmt =
        db.prepare("SELECT record FROM research_edits WHERE branch=?1 ORDER BY version")?;
    let mut items = BTreeMap::new();
    for row in stmt.query_map([&b.0], |r| r.get::<_, String>(0))? {
        let r: Revision = serde_json::from_str(&row?)?;
        items.insert(r.item.id.clone(), r.item);
    }
    Ok(items)
}
fn branch_item(
    tx: &Transaction<'_>,
    b: &Branch,
    spec: &ResearchSpec,
    id: &str,
) -> Result<(Learned, u64)> {
    require_item(spec, id)?;
    if let Some(rev) = revisions(tx, b, id)?.pop() {
        return Ok((rev.item, rev.base_version));
    }
    let item = study::load_checkpoint(tx, spec.checkpoint)?
        .item_history(&spec.scope, id)
        .pop()
        .ok_or(denied("unknown checkpoint item"))?;
    let version = item.version;
    Ok((item, version))
}

/// A global write cannot bypass a research or repair boundary by switching rooms.
pub(super) fn life_operator(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    at: i64,
) -> Result<()> {
    if state.grants().is_empty() {
        return Err(denied("a native life is required"));
    }
    for grant in state.grants() {
        daily_operator(tx, state, who, &grant.scope, at)?;
    }
    Ok(())
}

pub(super) fn daily_operator(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<()> {
    if who.operator.trim().is_empty() || who.login.is_empty() || who.expected_branch.is_some() {
        return Err(denied("a daily operator login is required"));
    }
    let revoked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM revoked_editor_logins WHERE login=?1 AND until>unixepoch())",
        [&who.login],
        |r| r.get(0),
    )?;
    if revoked {
        return Err(denied("the operator login is revoked"));
    }
    writable(tx, scope, at)?;
    importable(tx, state, who, scope, at)
}

pub(super) fn importable(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    at: i64,
) -> Result<()> {
    if let Some(branch) = binding(tx, who, scope)? {
        match study::branch_spec(tx, &branch, state, at) {
            Ok(_) => {
                return Err(denied(
                    "close this room's research session before modifying mainline state",
                ));
            }
            Err(StoreError::Research(_) | StoreError::Inactive) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl Ledger {
    pub fn enable_editor(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        experiment: &str,
        until: i64,
        clock: &impl Clock,
    ) -> Result<EditorStatus> {
        self.change(clock, "editor_open", |tx, state, at| {
            state.active()?;
            if who.operator.trim().is_empty()
                || who.login.is_empty()
                || experiment.trim().is_empty()
                || experiment.len() > 120
                || until <= at
                || state.subject.grant(scope).is_none()
            {
                return Err(denied("invalid research authorization"));
            }
            if let Some(b) = binding(tx, who, scope)? {
                match study::branch_spec(tx, &b, state, at) {
                    Ok((spec, _)) if spec.experiment == experiment => {
                        return Ok((status(&b, &spec), false));
                    }
                    Ok(_) => return Err(denied("close the open experiment before switching")),
                    Err(StoreError::Research(_)) => {
                        tx.execute("DELETE FROM catalog_bindings WHERE branch=?1", [b.id()])?;
                    }
                    Err(e) => return Err(e),
                }
            }
            let revoked:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM revoked_editor_logins WHERE login=?1 AND until>unixepoch())",[&who.login],|r|r.get(0))?;
            if revoked{return Err(denied("the operator login is revoked"));}
            let items = state.catalog(scope);
            if items.is_empty() {
                return Err(denied("the conversation has no catalog items to edit"));
            }
            let frozen = Self::checkpoint_tx(tx)?;
            let spec = ResearchSpec {
                operator: who.operator.clone(),
                experiment: experiment.into(),
                checkpoint: frozen.revision,
                scope: scope.clone(),
                objects: items
                    .iter()
                    .map(|v| Object::Catalog(v.id.clone()))
                    .collect(),
                expires_at: until,
            };
            let session = Uuid::new_v4().to_string();
            let branch = Branch(Uuid::new_v4().to_string());
            let basis: Vec<_> = items.iter().flat_map(|x| &x.evidence).collect();
            tx.execute(
                "INSERT INTO research_sessions VALUES(?1,?2,?3,1)",
                params![
                    session,
                    serde_json::to_string(&spec)?,
                    serde_json::to_string(&basis)?
                ],
            )?;
            tx.execute(
                "INSERT INTO research_branches VALUES(?1,?2,'[]')",
                params![branch.0, session],
            )?;
            tx.execute(
                "INSERT INTO catalog_bindings VALUES(?1,?2,?3,?4)",
                params![
                    who.login,
                    serde_json::to_string(scope)?,
                    who.operator,
                    branch.0
                ],
            )?;
            Ok((status(&branch, &spec), false))
        })
    }

    pub fn editor_status(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Option<EditorStatus>> {
        self.change(clock, "editor_status", |tx, state, at| {
            let Some(b) = binding(tx, who, scope)? else {
                return Ok((None, false));
            };
            match study::branch_spec(tx, &b, state, at) {
                Ok((s, _)) => Ok((Some(status(&b, &s)), false)),
                Err(StoreError::Research(_) | StoreError::Inactive) => Ok((None, false)),
                Err(e) => Err(e),
            }
        })
    }

    pub fn disable_editor(&mut self, who: &EditorIdentity, scope: Option<&Scope>) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if scope.is_none() {
            tx.execute("DELETE FROM research_sessions WHERE id IN (SELECT session FROM model_reviews WHERE login=?1 AND applied=0)",[&who.login])?;
            tx.execute(
                "DELETE FROM revoked_editor_logins WHERE until<=unixepoch()",
                [],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO revoked_editor_logins VALUES(?1,unixepoch()+86400)",
                [&who.login],
            )?;
        } else if let Some(expected) = &who.expected_branch {
            if binding(&tx, who, scope.unwrap())?.is_none_or(|b| b.id() != expected) {
                return Err(denied("research branch changed"));
            }
        }
        let key = scope.map(serde_json::to_string).transpose()?;
        tx.execute("UPDATE research_sessions SET active=0 WHERE id IN (SELECT b.session FROM research_branches b
            JOIN catalog_bindings c ON c.branch=b.id WHERE c.login=?1 AND c.operator=?2 AND (?3 IS NULL OR c.scope=?3))",params![who.login,who.operator,key])?;
        tx.execute(
            "DELETE FROM scope_repairs WHERE branch IN (SELECT branch FROM catalog_bindings
            WHERE login=?1 AND operator=?2 AND (?3 IS NULL OR scope=?3))",
            params![who.login, who.operator, key],
        )?;
        tx.execute("DELETE FROM catalog_bindings WHERE login=?1 AND operator=?2 AND (?3 IS NULL OR scope=?3)",params![who.login,who.operator,key])?;
        tx.commit()?;
        Ok(())
    }

    pub fn revoke_research_operator(&mut self, name: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE research_sessions SET active=0 WHERE json_extract(spec,'$.operator')=?1",
            [name],
        )?;
        Ok(())
    }

    pub fn editor_catalog(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Vec<Learned>> {
        self.change(clock, "editor_catalog", |tx, s, at| {
            let (b, spec) = editor(tx, s, who, scope, at)?;
            let mut rows = study::load_checkpoint(tx, spec.checkpoint)?.catalog(scope);
            let mut changes = overlays(tx, &b)?;
            for item in &mut rows {
                if let Some(latest) = changes.remove(&item.id) {
                    *item = latest;
                }
            }
            rows.sort_by(|a, b| b.at.cmp(&a.at).then(a.id.cmp(&b.id)));
            Ok((rows, false))
        })
    }

    pub fn editor_detail(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<serde_json::Value> {
        self.change(clock,"editor_detail",|tx,s,at|{
            let (b,spec)=editor(tx,s,who,scope,at)?;require_item(&spec,id)?;
            let frozen=study::load_checkpoint(tx,spec.checkpoint)?;
            let mut history=frozen.item_history(scope,id);let changes=revisions(tx,&b,id)?;
            history.extend(changes.iter().map(|r|r.item.clone()));
            let current=history.last().ok_or(denied("item unavailable"))?;
            let evidence:Vec<_>=current.evidence.iter().filter_map(|id|frozen.event(id).filter(|e|e.scope==*scope)).collect();
            Ok((serde_json::json!({"current":current,"versions":history,"evidence":evidence,"edits":changes}),false))
        })
    }

    pub fn edit_catalog(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: &str,
        edit: Edit,
        clock: &impl Clock,
    ) -> Result<Revision> {
        let media = edit.image.as_deref().map(chat::inspect).transpose()?;
        if edit.label.trim().is_empty()
            || edit.label.chars().count() > 128
            || edit.detail.trim().is_empty()
            || edit.detail.chars().count() > 512
            || edit.reason.trim().is_empty()
            || edit.reason.chars().count() > 512
        {
            return Err(denied(
                "a bounded label, value and edit reason are required",
            ));
        }
        self.change(clock, "editor_edit", |tx, s, at| {
            let (b, spec) = editor(tx, s, who, scope, at)?;
            let (mut item, base_version) = branch_item(tx, &b, &spec, id)?;
            if item.version != edit.expected_version {
                return Err(StoreError::Stale);
            }
            if id.starts_with("fact:") && item.label != edit.label {
                return Err(denied("native fact keys are stable"));
            }
            if let (Some(m), Some(bytes)) = (media.as_ref(), edit.image.as_ref()) {
                if item.kind != LearnedKind::Sticker {
                    return Err(denied("only stickers accept image replacements"));
                }
                tx.execute(
                    "INSERT OR IGNORE INTO research_media VALUES(?1,?2,?3,?4)",
                    params![b.id(), m.digest, m.mime, bytes],
                )?;
                item.media = Some(m.clone());
            }
            item.label = edit.label.trim().into();
            item.detail = edit.detail.trim().into();
            item.basis = Basis::ResearchEdit;
            item.at = at;
            item.version += 1;
            let rev = Revision {
                item,
                base_version,
                operator: spec.operator,
                reason: edit.reason,
            };
            tx.execute(
                "INSERT INTO research_edits VALUES(?1,?2,?3,?4)",
                params![
                    b.id(),
                    id,
                    rev.item.version as i64,
                    serde_json::to_string(&rev)?
                ],
            )?;
            tx.execute(
                "DELETE FROM scope_repairs WHERE branch=?1 AND item=?2",
                params![b.id(), id],
            )?;
            Ok((rev, false))
        })
    }

    pub fn edit_media(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        digest: &str,
        clock: &impl Clock,
    ) -> Result<Option<(String, Vec<u8>)>> {
        self.change(clock, "editor_media", |tx, s, at| {
            let (b, spec) = editor(tx, s, who, scope, at)?;
            let overlay = overlays(tx, &b)?;
            let original = study::load_checkpoint(tx, spec.checkpoint)?.catalog(scope);
            let visible = original
                .iter()
                .map(|v| overlay.get(&v.id).unwrap_or(v))
                .any(|v| v.media.as_ref().is_some_and(|m| m.digest == digest));
            if !visible {
                return Ok((None, false));
            }
            let row = tx
                .query_row(
                    "SELECT mime,data FROM research_media WHERE branch=?1 AND digest=?2",
                    params![b.id(), digest],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if row.is_some() {
                return Ok((row, false));
            }
            Ok((
                tx.query_row(
                    "SELECT mime,data FROM chat_media WHERE scope=?1 AND digest=?2",
                    params![serde_json::to_string(scope)?, digest],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
                false,
            ))
        })
    }

    pub fn preview_editor_input(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        invitation: &str,
        clock: &impl Clock,
    ) -> Result<(StudyInput, Vec<AssemblyEntry>)> {
        let b = binding(&self.connection, who, scope)?.ok_or(denied("research mode required"))?;
        self.preview_trial(&b, invitation, clock)
    }

    pub fn editor_trial(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        probe: Probe<'_>,
        clock: &impl Clock,
        model: &mut impl study::StudyModel,
        sender: &mut impl crate::SimulatedSender,
    ) -> Result<study::Trial> {
        let b = binding(&self.connection, who, scope)?.ok_or(denied("research mode required"))?;
        self.trial(&b, probe.sample, probe.invitation, clock, model, sender)
    }

    pub fn prepare_repair(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
    ) -> Result<RepairPreview> {
        self.change(clock, "repair_preview", |tx, s, at| {
            let (b, spec) = editor(tx, s, who, scope, at)?;
            let rev = revisions(tx, &b, id)?
                .pop()
                .ok_or(denied("save a branch edit before preparing a repair"))?;
            let before = s.item_history(scope, id).pop().ok_or(StoreError::Stale)?;
            if before.version != rev.base_version {
                return Err(StoreError::Stale);
            }
            let scoped = serde_json::to_string(scope)?;
            if locked(tx, scope, at)? {
                let owner: String = tx.query_row(
                    "SELECT branch FROM scope_repairs WHERE scope=?1",
                    [&scoped],
                    |r| r.get(0),
                )?;
                if owner != b.0 {
                    return Err(denied("another editor has paused this scope"));
                }
            }
            let token = Uuid::new_v4().to_string();
            let expiry = at.saturating_add(60_000).min(spec.expires_at);
            tx.execute(
                "INSERT OR REPLACE INTO scope_repairs VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    scoped,
                    b.0,
                    id,
                    token,
                    s.revision,
                    rev.item.version as i64,
                    expiry
                ],
            )?;
            Ok((
                RepairPreview {
                    life_id: s.birth().life_id,
                    main_revision: s.revision,
                    before,
                    after: rev.item,
                    token,
                    expires_at: expiry,
                },
                false,
            ))
        })
    }

    pub fn cancel_repair(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        token: &str,
    ) -> Result<()> {
        if let Some(b) = binding(&self.connection, who, scope)? {
            self.connection.execute(
                "DELETE FROM scope_repairs WHERE branch=?1 AND token=?2",
                params![b.id(), token],
            )?;
        }
        Ok(())
    }

    pub fn apply_repair(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: &str,
        token: &str,
        confirm_life: LifeId,
        clock: &impl Clock,
    ) -> Result<Learned> {
        self.change_in_room(clock,"catalog_repair",scope,|tx,s,at|{
            let (b,spec)=editor(tx,s,who,scope,at)?;
            let scoped=serde_json::to_string(scope)?;
            let version:Option<i64>=tx.query_row("SELECT edit_version FROM scope_repairs WHERE scope=?1 AND branch=?2 AND item=?3 AND token=?4 AND main_revision=?5 AND expires>?6",
                params![scoped,b.0,id,token,s.revision,at],|r|r.get(0)).optional()?;
            let rev=revisions(tx,&b,id)?.pop().ok_or(StoreError::Stale)?;
            let before=s.item_history(scope,id).pop().ok_or(StoreError::Stale)?;
            if s.birth().life_id!=confirm_life || version!=Some(rev.item.version as i64) || before.version!=rev.base_version {return Err(StoreError::Stale);}
            let eid=format!("research/{}",Uuid::new_v4());
            let record=crate::Event{version:crate::EVENT_VERSION,id:eid.clone(),scope:scope.clone(),speaker:who.operator.clone(),platform_time:Some(at),text:rev.reason,
                kind:EventKind::ResearchRevision{item:id.into(),experiment:spec.experiment,previous_version:before.version}};
            if let Some(key)=id.strip_prefix("fact:"){
                let old=s.memory().current(scope,key).cloned().ok_or(StoreError::Stale)?;
                s.subject.memory.record(Fact{event:eid.clone(),value:rev.item.detail.clone(),recorded_at:at,source:SourceKind::ResearchEdit,..old.clone()},
                    Some(&old.event)).map_err(Error::Memory)?;
                s.subject.character.withdraw(scope,&old.event);s.subject.motivation.withdraw(scope,&old.event);
                study::invalidate(tx,&old.event)?;
            }else{
                if let Some(MediaRef{digest,mime,bytes})=&rev.item.media {
                    let inserted=tx.execute("INSERT OR IGNORE INTO chat_media SELECT ?1,digest,mime,data FROM research_media WHERE branch=?2 AND digest=?3 AND mime=?4",
                        params![scoped,b.0,digest,mime])?;
                    if inserted>0 {if let Some(a)=&mut s.attention{a.charge_bytes(scope,*bytes)?;}}
                }
                s.subject.library.repair(rev.item.clone(),rev.base_version,&eid,at).map_err(denied)?;
            }
            s.subject.events.insert(eid.clone(),record);s.subject.log(at,&eid,Stage::Observed,vec![eid.clone()]);
            s.subject.extracts.retain(|entry| entry.scope != *scope || !entry.sources.iter().any(|v| v.item == id));
            reflection::invalidate_item(tx,scope,id)?;
            // Drop views derived from the replaced object, including previews and queued edits.
            tx.execute("DELETE FROM research_sessions WHERE json_extract(spec,'$.scope')=json(?1) AND EXISTS
                (SELECT 1 FROM json_each(research_sessions.spec,'$.objects') x WHERE json_extract(x.value,'$.catalog')=?2)",params![scoped,id])?;
            let item=s.item_history(scope,id).pop().ok_or(StoreError::Stale)?;
            Ok((item,true))
        })
    }
}
