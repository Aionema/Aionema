//! Independent children of a native life. Only the local, authenticated console
//! can seed these children. They have separate identities and no live transport.
pub mod personality;
mod retirement;
pub(super) use retirement::reconcile;
mod sources;
mod state;
#[cfg(test)]
mod tests;

use super::*;
use crate::{DialogueLine, EventKind, Learned, LearnedKind, LearningBasis, Stage};
use aionema_life::{Grant, Scope};
use state::Record;
use std::collections::{BTreeMap, BTreeSet};

/// Authenticated by the local host. The principal is a random, installation-local
/// account generation. Neither its value nor a login token enters an archive.
#[derive(Clone)]
pub struct BranchIdentity {
    pub editor: editor::EditorIdentity,
    pub principal: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchSpec {
    pub name: String,
    pub items: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality: Option<personality::Selection>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchTurn {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct BranchPreview {
    pub parent: LifeId,
    pub name: String,
    pub scope: Scope,
    pub operator: String,
    pub checkpoint: i64,
    pub checkpoint_hash: String,
    pub sources_hash: String,
    pub items: Vec<Learned>,
    pub receipt: String,
    pub personality: Option<personality::Summary>,
    #[serde(skip)]
    origin: Option<personality::Origin>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BranchInfo {
    pub life: LifeId,
    pub parent: LifeId,
    pub name: String,
    pub scope: Scope,
    pub operator: String,
    pub checkpoint: i64,
    pub checkpoint_hash: String,
    pub sources_hash: String,
    pub created_at: i64,
    pub revision: i64,
    pub inherited: usize,
    pub removed: usize,
    pub turns: usize,
    #[serde(default)]
    pub personality: Option<personality::Summary>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BranchView {
    pub branch: BranchInfo,
    /// Parent versions still admissible under the current source policy.
    pub inherited: Vec<Learned>,
    /// Only the child's own observations contribute to this collection.
    pub catalog: Vec<Learned>,
    /// Post-fork observations and replies with simulated delivery receipts.
    pub messages: Vec<DialogueLine>,
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS console_source_owners(
            fingerprint TEXT PRIMARY KEY, event_hash TEXT NOT NULL, owner_hash TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS independent_lives(
            life TEXT PRIMARY KEY, name_key TEXT NOT NULL, scope TEXT NOT NULL, owner_hash TEXT NOT NULL,
            receipt TEXT NOT NULL UNIQUE, request_hash TEXT NOT NULL, state TEXT NOT NULL,
            source_count INTEGER NOT NULL CHECK(source_count>=0), UNIQUE(owner_hash, scope, name_key));
        CREATE INDEX IF NOT EXISTS independent_lives_room ON independent_lives(scope);
        CREATE TABLE IF NOT EXISTS independent_history(
            life TEXT NOT NULL REFERENCES independent_lives(life), revision INTEGER NOT NULL, at INTEGER NOT NULL,
            operation TEXT NOT NULL, state_hash TEXT NOT NULL, PRIMARY KEY(life,revision));")?;
    Ok(())
}

fn denied(msg: &'static str) -> StoreError {
    StoreError::Research(msg)
}

impl BranchIdentity {
    fn owner(&self) -> Result<String> {
        if self.principal.len() != 64
            || !self
                .principal
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(Error::Scope.into());
        }
        archive::digest(&(
            "aionema-local-principal-v1",
            &self.editor.operator,
            &self.principal,
        ))
    }
    fn authorize(
        &self,
        tx: &Transaction<'_>,
        parent: &Snapshot,
        scope: &Scope,
        at: i64,
    ) -> Result<()> {
        parent.active()?;
        if scope.platform != "console" || !parent.subject.grant(scope).is_some_and(|g| g.can_send) {
            return Err(Error::Scope.into());
        }
        self.owner()?;
        editor::daily_operator(tx, parent, &self.editor, scope, at)
    }
}

/// Bind the first authenticated, native console observation to an account generation.
/// Redelivery, old ledgers and imported records can never acquire this attribution.
pub(super) fn attribute(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &BranchIdentity,
    event: &Event,
    at: i64,
) -> Result<()> {
    who.authorize(tx, state, &event.scope, at)?;
    if event.speaker != format!("operator/{}", who.editor.operator)
        || !matches!(&event.kind,EventKind::Message{display,..} if display==&who.editor.operator)
    {
        return Err(Error::Scope.into());
    }
    tx.execute(
        "INSERT INTO console_source_owners VALUES(?1,?2,?3)",
        params![
            archive::digest(&(&event.scope, &event.id))?,
            archive::digest(event)?,
            who.owner()?
        ],
    )?;
    Ok(())
}

impl Ledger {
    pub fn receive_owned_chat(
        &mut self,
        who: &BranchIdentity,
        input: chat::ChatInput,
        clock: &impl Clock,
    ) -> Result<bool> {
        self.receive_chat_as(input, Some(who), None, clock)
    }

    /// Atomically reject console drafts opened under an earlier permission.
    pub fn receive_owned_chat_at_version(
        &mut self,
        who: &BranchIdentity,
        input: chat::ChatInput,
        version: i64,
        clock: &impl Clock,
    ) -> Result<bool> {
        self.receive_chat_as(input, Some(who), Some(version), clock)
    }

    fn branch_access(
        &self,
        who: &BranchIdentity,
        scope: &Scope,
        clock: &impl Clock,
        write: bool,
    ) -> Result<(Transaction<'_>, Snapshot, i64)> {
        let mode = if write {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let tx = Transaction::new_unchecked(&self.connection, mode)?;
        let parent = Self::read(&tx)?;
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
        let at = clock.now();
        if at < floor || at < parent.committed_at {
            return Err(Error::Clock.into());
        }
        who.authorize(&tx, &parent, scope, at)?;
        Ok((tx, parent, at))
    }

    pub fn branch_candidates(
        &self,
        who: &BranchIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Vec<Learned>> {
        let (tx, parent, _) = self.branch_access(who, scope, clock, false)?;
        sources::candidates(&tx, &parent, scope, &who.owner()?)
    }

    pub fn preview_branch(
        &self,
        who: &BranchIdentity,
        scope: &Scope,
        spec: &BranchSpec,
        clock: &impl Clock,
    ) -> Result<BranchPreview> {
        let (tx, parent, _) = self.branch_access(who, scope, clock, false)?;
        sources::preview(&tx, &parent, scope, who, spec)
    }

    pub fn create_branch(
        &mut self,
        who: &BranchIdentity,
        scope: &Scope,
        spec: &BranchSpec,
        receipt: &str,
        clock: &impl Clock,
    ) -> Result<BranchView> {
        let (tx, parent, at) = self.branch_access(who, scope, clock, true)?;
        let owner = who.owner()?;
        let request = sources::request(&parent, scope, who, spec)?;
        let prior:Option<(String,String)>=tx.query_row("SELECT request_hash,life FROM independent_lives WHERE receipt=?1 AND owner_hash=?2 AND scope=?3",
            params![receipt,owner,serde_json::to_string(scope)?],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((hash, life)) = prior {
            if hash != request {
                return Err(StoreError::Stale);
            }
            return Record::load(&tx, &parent, scope, who, &life)?.view(&tx, &parent, &owner);
        }
        let preview = sources::preview(&tx, &parent, scope, who, spec)?;
        if receipt != preview.receipt {
            return Err(StoreError::Stale);
        }
        Self::checkpoint_tx(&tx)?;
        let json: String = tx.query_row(
            "SELECT snapshot FROM checkpoints WHERE revision=?1",
            [preview.checkpoint],
            |r| r.get(0),
        )?;
        if Self::decode(&json)? != parent {
            return Err(StoreError::Stale);
        }
        let record = Record::fork(preview, at)?;
        tx.execute(
            "INSERT INTO independent_lives VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                record.info.life.to_string(),
                record.info.name.to_lowercase(),
                serde_json::to_string(scope)?,
                owner,
                receipt,
                request,
                serde_json::to_string(&record)?,
                record.info.inherited as i64
            ],
        )?;
        record.audit(&tx, "fork")?;
        let view = record.view(&tx, &parent, &owner)?;
        tx.commit()?;
        Ok(view)
    }

    pub fn branches(
        &self,
        who: &BranchIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Vec<BranchInfo>> {
        let (tx, parent, _) = self.branch_access(who, scope, clock, false)?;
        let mut stmt = tx.prepare(
            "SELECT life FROM independent_lives WHERE owner_hash=?1 AND scope=?2 ORDER BY rowid",
        )?;
        let mut rows = stmt.query(params![who.owner()?, serde_json::to_string(scope)?])?;
        let mut infos = vec![];
        while let Some(row) = rows.next()? {
            infos.push(Record::load(&tx, &parent, scope, who, &row.get::<_, String>(0)?)?.info);
        }
        Ok(infos)
    }

    pub fn branch(
        &self,
        who: &BranchIdentity,
        scope: &Scope,
        child: LifeId,
        clock: &impl Clock,
    ) -> Result<BranchView> {
        let (tx, parent, _) = self.branch_access(who, scope, clock, false)?;
        let record = Record::load(&tx, &parent, scope, who, &child.to_string())?;
        record.view(&tx, &parent, &who.owner()?)
    }

    pub fn branch_media(
        &self,
        who: &BranchIdentity,
        scope: &Scope,
        child: LifeId,
        digest: &str,
        clock: &impl Clock,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let (tx, parent, _) = self.branch_access(who, scope, clock, false)?;
        let record = Record::load(&tx, &parent, scope, who, &child.to_string())?;
        let view = record.view(&tx, &parent, &who.owner()?)?;
        if !view
            .inherited
            .iter()
            .any(|e| e.media.as_ref().is_some_and(|m| m.digest == digest))
        {
            return Ok(None);
        }
        Ok(tx
            .query_row(
                "SELECT mime,data FROM chat_media WHERE scope=?1 AND digest=?2 AND mime<>?3",
                params![
                    serde_json::to_string(scope)?,
                    digest,
                    archive::ORIGINAL_ONLY
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The host supplies its trusted in-process rule model. Delivery always ends
    /// inside the native simulator, which has no adapter or credentials.
    pub fn branch_turn(
        &mut self,
        who: &BranchIdentity,
        scope: &Scope,
        child: LifeId,
        turn: &BranchTurn,
        clock: &impl Clock,
        model: &mut impl Model,
    ) -> Result<BranchView> {
        let (tx, parent, at) = self.branch_access(who, scope, clock, true)?;
        let mut record = Record::load(&tx, &parent, scope, who, &child.to_string())?;
        let owner = who.owner()?;
        record.validate(&tx, &parent, &owner)?;
        if record.turn(turn, at, model, parent.subject.library.settings())? {
            record.save(&tx, "turn", at)?;
        }
        let view = record.view(&tx, &parent, &owner)?;
        tx.commit()?;
        Ok(view)
    }
}
