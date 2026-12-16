//! Checkpoint research capabilities, branch overlays and simulated trial records.

use super::*;
use crate::{Action, ModelCall, Receipt, SimulatedSender};
use aionema_life::Scope;
use aionema_life::character::TraitKey;

pub(super) fn migrate(connection: &mut Connection) -> Result<()> {
    if connection.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?
        == SCHEMA_VERSION
    {
        return Ok(());
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    migrate_tx(&tx)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_legacy(tx: &Transaction<'_>) -> Result<()> {
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 1 {
        tx.execute_batch("
            CREATE TABLE research_sessions (
                id TEXT PRIMARY KEY, spec TEXT NOT NULL, basis TEXT NOT NULL,
                active INTEGER NOT NULL CHECK(active IN (0,1))
            );
            CREATE TABLE research_branches (
                id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES research_sessions(id) ON DELETE CASCADE,
                mask TEXT NOT NULL
            );
            CREATE INDEX branches_by_session ON research_branches(session);
            CREATE TABLE research_trials (
                branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,
                sample TEXT NOT NULL, invitation TEXT NOT NULL, result TEXT, PRIMARY KEY(branch,sample)
            );
            PRAGMA user_version=2;
        ")?;
    }
    if version <= 2 {
        tx.execute_batch("CREATE TABLE IF NOT EXISTS chat_media(scope TEXT NOT NULL,digest TEXT NOT NULL,mime TEXT NOT NULL,data BLOB NOT NULL,
            PRIMARY KEY(scope,digest)); PRAGMA user_version=3;")?;
    }
    if version <= 3 {
        super::editor::migrate(tx)?;
    }
    if version <= 4 {
        tx.execute_batch("CREATE TABLE platform_ingress(event TEXT PRIMARY KEY,scope TEXT NOT NULL,fingerprint TEXT NOT NULL); CREATE TABLE platform_media(scope TEXT NOT NULL,digest TEXT NOT NULL,kind TEXT NOT NULL,handle TEXT NOT NULL,
            PRIMARY KEY(scope,digest),FOREIGN KEY(scope,digest) REFERENCES chat_media(scope,digest) ON DELETE CASCADE); PRAGMA user_version=5;")?;
    }
    if version <= 5 {
        super::reflection::migrate(tx)?;
    } else if version > SCHEMA_VERSION {
        return Err(StoreError::Format);
    }
    if version <= 7 {
        super::binding::migrate(tx)?;
    }
    if version <= 8 {
        super::archive::migrate(tx)?;
    }
    if version <= 9 {
        super::archive::migrate_reviews(tx)?;
    }
    if version <= 10 {
        super::continuity::migrate(tx)?;
    }
    if version <= 11 {
        super::life_archive::migrate(tx)?;
    }
    if version <= 12 {
        super::branches::migrate(tx)?;
    }
    if version <= 13 {
        super::personality_cache::migrate(tx)?;
    }
    if version <= 14 {
        super::personality_study::migrate(tx)?;
    }
    if version <= 17 {
        super::plugins::migrate(tx)?;
    }
    if version <= 18 {
        super::visual::migrate(tx)?;
    }
    if version <= 19 {
        super::visual::migrate_image_index(tx)?;
    }
    if version <= 20 {
        super::visual::rebuild::migrate(tx)?;
    }
    if version <= 21 {
        tx.execute_batch("ALTER TABLE visual_sources ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK(version>0);")?;
        super::visual::edits::migrate(tx)?;
    }
    if version <= 23 {
        super::editor::maintenance::migrate(tx)?;
    }
    if version <= 24 {
        super::turn_trace::migrate(tx)?;
    }
    tx.pragma_update(None, "user_version", ledger_rows::LEGACY)?;
    Ok(())
}

pub(super) fn migrate_tx(tx: &Transaction<'_>) -> Result<()> {
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if !(ledger_rows::LEGACY..=SCHEMA_VERSION).contains(&version) {
        return Err(StoreError::Format);
    }
    if version <= 25 {
        ledger_rows::migrate(tx)?;
        tx.pragma_update(None, "user_version", ledger_rows::SPLIT)?;
    }
    if version <= 31 {
        super::recall::migrate(tx, version)?;
    }
    if version <= 33 {
        super::personality_cache::migrate_pages(tx)?;
    }
    if version <= 34 {
        super::recall::rank_policy::prepare(tx)?;
    }
    if version <= 35 {
        super::recall::renew_planner_projections(tx)?;
    }
    if version <= 36 {
        super::diagnostics::migrate(tx)?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

pub(super) fn invalidate(tx: &Transaction<'_>, evidence: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM research_sessions WHERE EXISTS
        (SELECT 1 FROM json_each(research_sessions.basis) WHERE value=?1)",
        [evidence],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Object {
    Memory(String),
    Disposition(TraitKey),
    Catalog(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResearchSpec {
    pub operator: String,
    pub experiment: String,
    pub checkpoint: i64,
    pub scope: Scope,
    pub objects: Vec<Object>,
    pub expires_at: i64,
}

#[derive(Clone)]
pub struct ResearchSession(pub(super) String);
#[derive(Clone)]
pub struct Branch(pub(super) String);
impl Branch {
    pub fn id(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyEntry {
    pub object: Object,
    pub revision: u64,
    pub evidence: Vec<String>,
    pub included: bool,
}

#[derive(Debug, Serialize)]
pub struct Rating {
    pub key: TraitKey,
    pub score: i16,
}

/// The inference payload contains visible values. Mask names, provenance,
/// operator identity and branch identity stay in the local assembly trace.
#[derive(Debug, Serialize)]
pub struct StudyInput {
    #[serde(skip_serializing)]
    scope: Scope,
    pub invitation: String,
    pub memories: Vec<String>,
    pub dispositions: Vec<Rating>,
}
impl StudyInput {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "snake_case",
    tag = "choice",
    content = "text",
    deny_unknown_fields
)]
pub enum StudyChoice {
    Accept(String),
    Decline,
    Silence,
    Alternative(String),
}

pub trait StudyModel {
    /// Only a trusted, entirely offline simulator may opt into local-only research.
    fn local_only(&self) -> bool {
        false
    }
    fn choose(
        &mut self,
        input: &StudyInput,
    ) -> std::result::Result<(StudyChoice, ModelCall), String>;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trial {
    pub branch: String,
    pub sample: String,
    pub invitation: String,
    pub checkpoint: i64,
    pub life_id: LifeId,
    pub assembly: Vec<AssemblyEntry>,
    pub input_bytes: usize,
    pub choice: StudyChoice,
    pub model: ModelCall,
    pub simulated_receipt: Option<Receipt>,
}

fn fail(msg: &'static str) -> StoreError {
    StoreError::Research(msg)
}

pub(super) fn load_checkpoint(tx: &Transaction<'_>, revision: i64) -> Result<Snapshot> {
    let encoded: Option<String> = tx
        .query_row(
            "SELECT snapshot FROM checkpoints WHERE revision=?1",
            [revision],
            |r| r.get(0),
        )
        .optional()?;
    Ledger::decode(&encoded.ok_or_else(|| fail("checkpoint does not exist"))?)
}

pub(super) fn assemble(
    frozen: &Snapshot,
    spec: &ResearchSpec,
    mask: &[Object],
    invitation: &str,
    overlays: &std::collections::BTreeMap<String, crate::Learned>,
) -> Result<(StudyInput, Vec<AssemblyEntry>)> {
    let mut input = StudyInput {
        scope: spec.scope.clone(),
        invitation: invitation.to_owned(),
        memories: vec![],
        dispositions: vec![],
    };
    let mut trace = Vec::new();
    for object in &spec.objects {
        let included = !mask.contains(object);
        let (revision, evidence) = match object {
            Object::Catalog(id) => {
                let item = overlays
                    .get(id)
                    .cloned()
                    .or_else(|| frozen.item_history(&spec.scope, id).pop())
                    .ok_or_else(|| fail("catalog object is unavailable"))?;
                if included {
                    input
                        .memories
                        .push(format!("{} · {}", item.label, item.detail));
                }
                (item.version, item.evidence)
            }
            Object::Memory(key) => {
                let fact = frozen
                    .memory()
                    .as_of(&spec.scope, key, frozen.committed_at, frozen.committed_at)
                    .ok_or_else(|| fail("memory is unavailable in the checkpoint scope"))?;
                if included {
                    input.memories.push(fact.value.clone());
                }
                (fact.version, vec![fact.event.clone()])
            }
            Object::Disposition(key) => {
                let item = frozen
                    .character()
                    .get(&spec.scope, key)
                    .filter(|t| !t.evidence.is_empty())
                    .ok_or_else(|| fail("disposition is unavailable in the checkpoint scope"))?;
                if included {
                    input.dispositions.push(Rating {
                        key: key.clone(),
                        score: item.score,
                    });
                }
                (item.revision, item.evidence)
            }
        };
        trace.push(AssemblyEntry {
            object: object.clone(),
            revision,
            evidence,
            included,
        });
    }
    Ok((input, trace))
}

fn authorize(state: &Snapshot, spec: &ResearchSpec, at: i64) -> Result<()> {
    state.active()?;
    if at >= spec.expires_at || state.subject.grant(&spec.scope).is_none() {
        return Err(fail("permission expired or scope grant is missing"));
    }
    Ok(())
}

fn session_spec(tx: &Transaction<'_>, id: &str, state: &Snapshot, at: i64) -> Result<ResearchSpec> {
    let encoded: Option<String> = tx
        .query_row(
            "SELECT spec FROM research_sessions WHERE id=?1 AND active=1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let spec = serde_json::from_str(
        &encoded.ok_or_else(|| fail("research session is closed or unknown"))?,
    )?;
    authorize(state, &spec, at)?;
    Ok(spec)
}

pub(super) fn branch_spec(
    tx: &Transaction<'_>,
    branch: &Branch,
    state: &Snapshot,
    at: i64,
) -> Result<(ResearchSpec, Vec<Object>)> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT session,mask FROM research_branches WHERE id=?1",
            [&branch.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (session, mask) = row.ok_or_else(|| fail("branch is no longer authorized"))?;
    let spec = session_spec(tx, &session, state, at)?;
    super::binding::validate_branch(tx, state, branch, &spec, at)?;
    Ok((spec, serde_json::from_str(&mask)?))
}

impl Ledger {
    pub fn begin_research(
        &mut self,
        spec: ResearchSpec,
        clock: &impl Clock,
    ) -> Result<ResearchSession> {
        self.change(clock, "research_open", |tx, state, at| {
            authorize(state, &spec, at)?;
            if spec.operator.trim().is_empty()
                || spec.experiment.trim().is_empty()
                || spec.objects.is_empty()
                || spec
                    .objects
                    .iter()
                    .enumerate()
                    .any(|(i, k)| spec.objects[..i].contains(k))
            {
                return Err(fail(
                    "operator, experiment and distinct objects are required",
                ));
            }
            let frozen = load_checkpoint(tx, spec.checkpoint)?;
            frozen.active()?;
            let (_, entries) = assemble(&frozen, &spec, &[], "", &Default::default())?;
            for object in &spec.objects {
                if let Object::Catalog(id) = object {
                    if frozen.item_history(&spec.scope, id).last()
                        != state.item_history(&spec.scope, id).last()
                    {
                        return Err(fail("checkpoint catalog version has been superseded"));
                    }
                }
            }
            let basis: Vec<_> = entries.iter().flat_map(|e| &e.evidence).collect();
            for id in &basis {
                let current = state.event(id).is_some_and(|e| {
                    e.scope == spec.scope
                        && match &e.kind {
                            crate::EventKind::Statement { key, .. } => state
                                .memory()
                                .current(&e.scope, key)
                                .is_some_and(|f| f.event == e.id),
                            crate::EventKind::Message { .. } => !state.subject.withdrawn(id),
                            crate::EventKind::ResearchRevision { .. }
                            | crate::EventKind::Inherited { .. }
                            | crate::EventKind::Continued { .. } => true,
                            _ => false,
                        }
                });
                if !current {
                    return Err(fail("checkpoint evidence has been superseded"));
                }
            }
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO research_sessions VALUES (?1,?2,?3,1)",
                params![
                    id,
                    serde_json::to_string(&spec)?,
                    serde_json::to_string(&basis)?
                ],
            )?;
            Ok((ResearchSession(id), false))
        })
    }

    /// Revoke authority even if the host clock has been adjusted since the last write.
    pub fn close_research(&mut self, session: &ResearchSession) -> Result<()> {
        self.connection.execute(
            "UPDATE research_sessions SET active=0 WHERE id=?1",
            [&session.0],
        )?;
        Ok(())
    }

    pub fn research_branch(
        &mut self,
        session: &ResearchSession,
        mask: Vec<Object>,
        clock: &impl Clock,
    ) -> Result<Branch> {
        self.change(clock, "research_branch", |tx, state, at| {
            let spec = session_spec(tx, &session.0, state, at)?;
            if mask
                .iter()
                .enumerate()
                .any(|(i, o)| !spec.objects.contains(o) || mask[..i].contains(o))
            {
                return Err(fail(
                    "mask is outside the authorized object set or repeated",
                ));
            }
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO research_branches VALUES (?1,?2,?3)",
                params![id, session.0, serde_json::to_string(&mask)?],
            )?;
            Ok((Branch(id), false))
        })
    }

    pub fn preview_trial(
        &mut self,
        branch: &Branch,
        invitation: &str,
        clock: &impl Clock,
    ) -> Result<(StudyInput, Vec<AssemblyEntry>)> {
        self.change(clock, "research_preview", |tx, state, at| {
            let (spec, mask) = branch_spec(tx, branch, state, at)?;
            let frozen = load_checkpoint(tx, spec.checkpoint)?;
            Ok((
                assemble(
                    &frozen,
                    &spec,
                    &mask,
                    invitation,
                    &super::editor::overlays(tx, branch)?,
                )?,
                false,
            ))
        })
    }

    /// Reserve a branch-local sample before inference. A retry of a completed
    /// sample returns its original record. An uncertain attempt cannot bill twice.
    pub fn trial(
        &mut self,
        branch: &Branch,
        sample: &str,
        invitation: &str,
        clock: &impl Clock,
        model: &mut impl StudyModel,
        sender: &mut impl SimulatedSender,
    ) -> Result<Trial> {
        if sample.trim().is_empty() || invitation.trim().is_empty() {
            return Err(fail("sample and invitation are required"));
        }
        enum Prepared {
            New(StudyInput, Vec<AssemblyEntry>, Access),
            Existing(Box<Trial>),
        }
        use access::{Access, Mode};
        let local = model.local_only();
        let prepared =
            self.change(clock, "research_reserve", |tx, state, at| {
                let (spec, mask) = branch_spec(tx, branch, state, at)?;
                let existing:Option<(String,Option<String>)>=tx.query_row(
                "SELECT invitation,result FROM research_trials WHERE branch=?1 AND sample=?2",
                params![branch.0,sample],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                if let Some((original, json)) = existing {
                    if original != invitation {
                        return Err(fail("sample ID already bound to another invitation"));
                    }
                    let saved = json.ok_or_else(|| {
                        fail("sample already attempted and awaiting reconciliation")
                    })?;
                    return Ok((Prepared::Existing(serde_json::from_str(&saved)?), false));
                }
                let access = state.source_access(&spec.scope)?;
                if !local && access.mode != Mode::Active {
                    return Err(Error::Scope.into());
                }
                let frozen = load_checkpoint(tx, spec.checkpoint)?;
                let (input, trace) = assemble(
                    &frozen,
                    &spec,
                    &mask,
                    invitation,
                    &super::editor::overlays(tx, branch)?,
                )?;
                tx.execute(
                    "INSERT INTO research_trials (branch,sample,invitation) VALUES (?1,?2,?3)",
                    params![branch.0, sample, invitation],
                )?;
                Ok((Prepared::New(input, trace, access), false))
            })?;
        let (input, assembly, access) = match prepared {
            Prepared::Existing(t) => return Ok(*t),
            Prepared::New(i, t, a) => (i, t, a),
        };
        let bytes = serde_json::to_vec(&input)?.len();
        let (choice, model_call) = model.choose(&input).map_err(Error::Model)?;
        self.change(clock, "research_result", |tx, state, at| {
            let (spec, mask) = branch_spec(tx, branch, state, at)?;
            if state.source_access(&spec.scope)? != access {
                return Err(StoreError::Stale);
            }
            let frozen = load_checkpoint(tx, spec.checkpoint)?;
            let (_, current) = assemble(
                &frozen,
                &spec,
                &mask,
                invitation,
                &super::editor::overlays(tx, branch)?,
            )?;
            if current != assembly {
                return Err(StoreError::Stale);
            }
            let message = match &choice {
                StudyChoice::Accept(text) | StudyChoice::Alternative(text) => Some(text),
                _ => None,
            };
            if message.is_some_and(|m| m.trim().is_empty()) {
                return Err(fail("empty simulated reply"));
            }
            let receipt = message
                .filter(|_| state.subject.grant(&spec.scope).is_some_and(|g| g.can_send))
                .map(|text| {
                    sender.send(&Action {
                        reply_to: Default::default(),
                        media: None,
                        life_id: state.birth().life_id,
                        question: format!("study/{}/{sample}", branch.id()),
                        scope: spec.scope.clone(),
                        text: text.clone(),
                    })
                });
            let result = Trial {
                branch: branch.0.clone(),
                sample: sample.into(),
                invitation: invitation.into(),
                checkpoint: spec.checkpoint,
                life_id: state.birth().life_id,
                assembly,
                input_bytes: bytes,
                choice,
                model: model_call,
                simulated_receipt: receipt,
            };
            tx.execute(
                "UPDATE research_trials SET result=?1 WHERE branch=?2 AND sample=?3",
                params![serde_json::to_string(&result)?, branch.id(), sample],
            )?;
            Ok((result, false))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_reopened_life_keeps_its_identity_and_snapshot_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("life.db");
        let profile = BirthProfile {
            name: "test life".into(),
            source: "synthetic".into(),
            grants: vec![],
        };
        let mut ledger = Ledger::create(&path, profile, &Timestamp(0), Gate::Relevant).unwrap();
        let checkpoint = ledger.checkpoint().unwrap();
        drop(ledger);
        let reopened = Ledger::open(&path).unwrap();
        assert_eq!(reopened.snapshot().unwrap(), checkpoint);
        assert_eq!(
            reopened.load_checkpoint(checkpoint.revision()).unwrap(),
            Some(checkpoint)
        );
    }
}
