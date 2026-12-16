//! The child stores a native subject, immutable provenance and a hash-only audit.
use super::*;
use crate::{Action, Choice, Context, Receipt, Sender, SimulatedSender};

#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    pub info: BranchInfo,
    pub inherited: Vec<Learned>,
    pub subject: Subject,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<personality::Origin>,
}

pub(super) fn projection_id(source: &Learned) -> Result<String> {
    Ok(format!("branch-history/{}", archive::digest(source)?))
}

struct Simulator;
impl Sender for Simulator {
    fn send(&mut self, action: &Action) -> Receipt {
        Receipt::Delivered(format!("simulation/{}", action.idempotency_key()))
    }
}
impl SimulatedSender for Simulator {}

// Restrict inference to a local choice. No model hints, provider bindings,
// tool plans or network delivery candidates cross the branch boundary.
struct Rule<'a, M>(&'a mut M, &'a str);
impl<M: Model> Model for Rule<'_, M> {
    fn decide(&mut self, c: &Context) -> std::result::Result<Choice, String> {
        let mut local = c.clone();
        local.persona = Some(aionema_life::persona::PersonaView {
            name: self.1.into(),
            description: String::new(),
            behavior: String::new(),
            style: String::new(),
            audience_guidance: String::new(),
            alternatives: vec![],
            probability: 1.into(),
            evidence: String::new(),
            preferences: vec![],
            evolve_preferences: false,
            preference_sources: vec![],
        });
        self.0.decide(&local)
    }
}

impl Record {
    pub fn fork(plan: BranchPreview, at: i64) -> Result<Self> {
        let mut subject = Subject::born(
            BirthProfile {
                name: plan.name.clone(),
                source: format!("branch/{}/{}", plan.parent, plan.checkpoint),
                grants: vec![Grant {
                    scope: plan.scope.clone(),
                    can_send: true,
                }],
            },
            &Timestamp(at),
            Gate::Relevant,
        )?;
        for source in &plan.items {
            let id = projection_id(source)?;
            let event = Event {
                version: crate::EVENT_VERSION,
                id: id.clone(),
                scope: plan.scope.clone(),
                speaker: source.speaker.clone(),
                platform_time: Some(source.at),
                text: source.detail.clone(),
                kind: EventKind::Inherited {
                    category: "branch".into(),
                    parents: source.evidence.clone(),
                },
            };
            subject.events.insert(id.clone(), event);
            subject.log(at, &id, Stage::Imported, vec![id.clone()]);
            subject
                .library
                .inherit(Learned {
                    basis: LearningBasis::Inherited,
                    id: format!("archive-{id}"),
                    version: 1,
                    evidence: vec![id],
                    ..source.clone()
                })
                .map_err(denied)?;
        }
        Ok(Self {
            info: BranchInfo {
                life: subject.birth().life_id,
                parent: plan.parent,
                name: plan.name,
                scope: plan.scope,
                operator: plan.operator,
                checkpoint: plan.checkpoint,
                checkpoint_hash: plan.checkpoint_hash,
                sources_hash: plan.sources_hash,
                created_at: at,
                revision: 1,
                inherited: plan.items.len(),
                removed: 0,
                turns: 0,
                personality: plan.personality,
            },
            origin: plan.origin,
            inherited: plan.items,
            subject,
            updated_at: at,
        })
    }

    /// Recompute the digest from persisted bytes, including the owner and
    /// request bindings outside the JSON state. This detects partial corruption.
    fn stored_hash(tx: &Transaction<'_>, life: &str, operation: &str) -> Result<String> {
        let row = tx.query_row(
            "SELECT life,name_key,scope,owner_hash,receipt,request_hash,state,source_count
            FROM independent_lives WHERE life=?1",
            [life],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            },
        )?;
        archive::digest(&("aionema-branch-state-v1", operation, row))
    }

    pub fn verified(tx: &Transaction<'_>, parent: &Snapshot, life: &str) -> Result<Self> {
        let (json, count, revision, at, operation, hash) = tx
            .query_row(
                "SELECT b.state,b.source_count,h.revision,h.at,h.operation,h.state_hash
            FROM independent_lives b JOIN independent_history h ON b.life=h.life
            WHERE b.life=?1 ORDER BY h.revision DESC LIMIT 1",
                [life],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?
            .ok_or(StoreError::Format)?;
        if hash != Self::stored_hash(tx, life, &operation)? {
            return Err(StoreError::Format);
        }
        let record: Self = serde_json::from_str(&json)?;
        if record.info.life.to_string() != life
            || record.info.parent != parent.birth().life_id
            || record.info.life == record.info.parent
            || record.info.revision != revision
            || record.updated_at != at
            || record.subject.birth().life_id != record.info.life
            || record.subject.birth().profile.name != record.info.name
            || record.subject.grants()
                != [Grant {
                    scope: record.info.scope.clone(),
                    can_send: true,
                }]
            || record.inherited.len() != record.info.inherited
            || usize::try_from(count).ok() != Some(record.info.inherited)
            || !record.subject.pending.is_empty()
            || !record.subject.outbox.is_empty()
        {
            return Err(StoreError::Format);
        }
        Ok(record)
    }

    pub fn load(
        tx: &Transaction<'_>,
        parent: &Snapshot,
        scope: &Scope,
        who: &BranchIdentity,
        life: &str,
    ) -> Result<Self> {
        let visible:bool=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM independent_lives WHERE life=?1 AND owner_hash=?2 AND scope=?3)",
            params![life,who.owner()?,serde_json::to_string(scope)?],|r|r.get(0))?;
        if !visible {
            return Err(Error::Scope.into());
        }
        let record = Self::verified(tx, parent, life)?;
        if record.info.scope != *scope || record.info.operator != who.editor.operator {
            return Err(StoreError::Format);
        }
        Ok(record)
    }

    pub fn validate(&self, tx: &Transaction<'_>, parent: &Snapshot, owner: &str) -> Result<()> {
        personality::verify(parent, self)?;
        for item in &self.inherited {
            if !sources::allowed(tx, parent, &self.info.scope, owner, item)? {
                return Err(StoreError::Stale);
            }
        }
        Ok(())
    }

    pub fn view(&self, tx: &Transaction<'_>, parent: &Snapshot, owner: &str) -> Result<BranchView> {
        self.validate(tx, parent, owner)?;
        let scope = &self.info.scope;
        Ok(BranchView {
            branch: self.info.clone(),
            inherited: self.inherited.clone(),
            catalog: self
                .subject
                .learned(scope)
                .into_iter()
                .filter(|v| v.basis != LearningBasis::Inherited)
                .cloned()
                .collect(),
            messages: self.subject.dialogue_history(scope, None),
        })
    }

    pub fn turn(
        &mut self,
        turn: &BranchTurn,
        at: i64,
        model: &mut impl Model,
        settings: learning::LearningSettings,
    ) -> Result<bool> {
        if turn.id.is_empty()
            || turn.id.len() > 128
            || turn.id.trim() != turn.id
            || turn.id.chars().any(char::is_control)
            || turn.text.trim().is_empty()
            || turn.text.len() > 16 * 1024
            || turn.text.trim_start().starts_with("/knowledge")
        {
            return Err(Error::InvalidEvent.into());
        }
        let id = format!("branch/{}/{}", self.info.life, turn.id);
        if let Some(event) = self.subject.event(&id) {
            return if event.text == turn.text {
                Ok(false)
            } else {
                Err(Error::Conflict.into())
            };
        }
        if at < self.updated_at {
            return Err(Error::Clock.into());
        }
        let clock = Timestamp(at);
        self.subject.observe(
            Event {
                version: crate::EVENT_VERSION,
                id: id.clone(),
                scope: self.info.scope.clone(),
                speaker: format!("operator/{}", self.info.operator),
                platform_time: Some(at),
                text: turn.text.clone(),
                kind: EventKind::Message {
                    interaction: None,
                    reply_to: None,
                    display: self.info.operator.clone(),
                    addressed: true,
                    deadline: at.saturating_add(180_000),
                    media: None,
                },
            },
            &clock,
        )?;
        // Recommendation switches pause only inherited retrieval. Preserve
        // earlier history and the child's own newly learned observations.
        let hidden = self
            .inherited
            .iter()
            .filter(|v| !settings.category(v.kind).use_catalog)
            .map(projection_id)
            .collect::<Result<BTreeSet<_>>>()?;
        let original = (!hidden.is_empty()).then(|| self.subject.library.clone());
        if original.is_some() {
            self.subject
                .library
                .erase_derived(&self.info.scope, &hidden);
        }
        self.subject
            .decide(&id, &clock, &mut Rule(model, &self.info.name))?;
        self.subject.dispatch(&id, &clock, &mut Simulator)?;
        if let Some(library) = original {
            self.subject.library = library;
        }
        self.info.turns += 1;
        Ok(true)
    }

    pub fn audit(&self, tx: &Transaction<'_>, operation: &str) -> Result<()> {
        tx.execute(
            "INSERT INTO independent_history VALUES(?1,?2,?3,?4,?5)",
            params![
                self.info.life.to_string(),
                self.info.revision,
                self.updated_at,
                operation,
                Self::stored_hash(tx, &self.info.life.to_string(), operation)?
            ],
        )?;
        Ok(())
    }

    pub fn save(&mut self, tx: &Transaction<'_>, operation: &str, at: i64) -> Result<()> {
        self.info.revision = self
            .info
            .revision
            .checked_add(1)
            .ok_or(StoreError::Format)?;
        self.updated_at = self.updated_at.max(at);
        tx.execute(
            "UPDATE independent_lives SET state=?1,source_count=?3 WHERE life=?2",
            params![
                serde_json::to_string(self)?,
                self.info.life.to_string(),
                self.info.inherited as i64
            ],
        )?;
        self.audit(tx, operation)
    }
}
