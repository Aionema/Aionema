use super::super::{
    editor::EditorIdentity,
    study::{self, Branch, Object, ResearchSpec, StudyInput, StudyModel, Trial},
};
use super::*;
use crate::SimulatedSender;
use sha2::{Digest, Sha256};

pub const PROBE_COUNT: usize = 4;
pub const PROBE_OUTPUT_LIMIT: u32 = 256;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    pub object: Object,
    pub version: u64,
}
#[derive(Serialize)]
pub struct EvidenceOption {
    pub pick: Pick,
    pub kind: String,
    pub label: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewRequest {
    pub id: Uuid,
    pub expected_version: i64,
    pub candidate: ModelRef,
    pub objects: Vec<Pick>,
    pub prompts: [String; PROBE_COUNT],
}
#[derive(Serialize, Deserialize)]
struct Record {
    request: ReviewRequest,
    source: Option<ModelRef>,
    life: LifeId,
    checkpoint: i64,
    until: i64,
    hashes: Vec<String>,
    basis_sha256: String,
}
struct Review {
    spec: ResearchSpec,
    record: Record,
    branches: [Branch; 2],
}
#[derive(Serialize)]
pub struct ProbePair {
    pub input: StudyInput,
    pub input_sha256: String,
    pub reference: Option<Trial>,
    pub candidate: Option<Trial>,
    pub uncertain: bool,
}
#[derive(Serialize)]
pub struct SwitchPreview {
    pub id: Uuid,
    pub life_id: LifeId,
    pub checkpoint: i64,
    pub binding_version: i64,
    pub source: Option<ModelRef>,
    pub candidate: ModelRef,
    pub expires_at: i64,
    pub output_limit: u32,
    pub remote_calls: usize,
    pub probes: Vec<ProbePair>,
    pub ready: bool,
}

fn denied(s: &'static str) -> StoreError {
    StoreError::Research(s)
}
impl Snapshot {
    pub fn binding_evidence(&self, scope: &Scope) -> Result<Vec<EvidenceOption>> {
        self.model_binding(scope)?;
        let mut options: Vec<_> = self
            .catalog(scope)
            .into_iter()
            .map(|v| EvidenceOption {
                pick: Pick {
                    object: Object::Catalog(v.id),
                    version: v.version,
                },
                kind: format!("{:?}", v.kind).to_lowercase(),
                label: v.label,
            })
            .collect();
        options.extend(
            self.character()
                .in_scope(scope)
                .into_iter()
                .map(|v| EvidenceOption {
                    label: v.key.target.clone(),
                    pick: Pick {
                        object: Object::Disposition(v.key),
                        version: v.revision,
                    },
                    kind: "disposition".into(),
                }),
        );
        Ok(options)
    }
}
fn check_objects(s: &Snapshot, scope: &Scope, picks: &[Pick]) -> Result<()> {
    let available = s.binding_evidence(scope)?;
    if picks.len() > 32
        || picks.iter().enumerate().any(|(i, p)| {
            picks[..i].iter().any(|other| other.object == p.object)
                || !available.iter().any(|opt| opt.pick == *p)
        })
    {
        return Err(denied("所选资料版本已改变或超出会话范围。"));
    }
    Ok(())
}
fn digest(input: &StudyInput) -> Result<(String, usize)> {
    let bytes = serde_json::to_vec(input)?;
    Ok((format!("{:x}", Sha256::digest(&bytes)), bytes.len()))
}
fn check_current_material(s: &Snapshot, spec: &ResearchSpec, record: &Record) -> Result<()> {
    check_objects(s, &spec.scope, &record.request.objects)?;
    let (input, trace) =
        study::assemble(s, spec, &[], &record.request.prompts[0], &BTreeMap::new())?;
    if record.hashes.first() != Some(&digest(&input)?.0)
        || record.basis_sha256 != format!("{:x}", Sha256::digest(serde_json::to_vec(&trace)?))
    {
        return Err(StoreError::Stale);
    }
    Ok(())
}
pub(in crate::store) fn validate_branch(
    tx: &Transaction<'_>,
    state: &Snapshot,
    branch: &Branch,
    spec: &ResearchSpec,
    at: i64,
) -> Result<()> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT login,request FROM model_reviews WHERE source_branch=?1 OR candidate_branch=?1",
            [branch.id()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((login, encoded)) = row {
        let r: Record = serde_json::from_str(&encoded)?;
        let who = EditorIdentity {
            operator: spec.operator.clone(),
            login,
            expected_branch: None,
        };
        editor::life_operator(tx, state, &who, at)?;
        let b = state.model_binding(&spec.scope)?;
        if r.until <= at
            || r.life != state.birth().life_id
            || r.checkpoint != spec.checkpoint
            || r.request.expected_version != b.version
            || b.target != r.source
        {
            return Err(StoreError::Stale);
        }
        check_current_material(state, spec, &r)?;
    }
    Ok(())
}
fn fetch(
    tx: &Transaction<'_>,
    s: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    id: Uuid,
    at: i64,
) -> Result<Review> {
    editor::life_operator(tx, s, who, at)?;
    let row:Option<(String,String,String)>=tx.query_row("SELECT request,source_branch,candidate_branch FROM model_reviews WHERE id=?1 AND login=?2 AND scope=?3",
        params![id.to_string(),who.login,serde_json::to_string(scope)?],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let (json, a, b) = row.ok_or_else(|| denied("找不到本次登录在当前会话创建的比较。"))?;
    let record: Record = serde_json::from_str(&json)?;
    let branches = [Branch(a), Branch(b)];
    let (spec, _) = study::branch_spec(tx, &branches[0], s, at)?;
    if spec.operator != who.operator || spec.scope != *scope {
        return Err(StoreError::Stale);
    }
    Ok(Review {
        spec,
        record,
        branches,
    })
}
fn saved(tx: &Transaction<'_>, branch: &Branch, index: usize) -> Result<(Option<Trial>, bool)> {
    let row: Option<Option<String>> = tx
        .query_row(
            "SELECT result FROM research_trials WHERE branch=?1 AND sample=?2",
            params![branch.id(), index.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    match row {
        Some(Some(json)) => Ok((Some(serde_json::from_str(&json)?), false)),
        Some(None) => Ok((None, true)),
        None => Ok((None, false)),
    }
}
fn matches_model(trial: &Trial, pin: Option<&ModelRef>) -> bool {
    let m = &trial.model;
    let correct = match pin {
        Some(p) => {
            m.profile == p.name
                && m.provider == p.provider
                && m.requested_model == p.model
                && m.template == "checkpoint-continuity-v1"
        }
        None => m.provider == "local" && m.template == "local-checkpoint-v1",
    };
    correct
        && m.max_output_tokens <= PROBE_OUTPUT_LIMIT
        && m.usage
            .output
            .is_none_or(|n| n <= u64::from(PROBE_OUTPUT_LIMIT))
}
fn view(tx: &Transaction<'_>, review: Review) -> Result<SwitchPreview> {
    let Review {
        spec,
        record,
        branches,
    } = review;
    let frozen = study::load_checkpoint(tx, record.checkpoint)?;
    let mut probes = Vec::new();
    let mut ready = true;
    for (i, prompt) in record.request.prompts.iter().enumerate() {
        let (input, _) = study::assemble(&frozen, &spec, &[], prompt, &BTreeMap::new())?;
        let (hash, _) = digest(&input)?;
        if record.hashes.get(i) != Some(&hash) {
            return Err(StoreError::Stale);
        }
        let (a, pending_a) = saved(tx, &branches[0], i)?;
        let (b, pending_b) = saved(tx, &branches[1], i)?;
        ready &= a
            .as_ref()
            .is_some_and(|t| matches_model(t, record.source.as_ref()))
            && b.as_ref()
                .is_some_and(|t| matches_model(t, Some(&record.request.candidate)));
        probes.push(ProbePair {
            input,
            input_sha256: hash,
            reference: a,
            candidate: b,
            uncertain: pending_a || pending_b,
        });
    }
    Ok(SwitchPreview {
        id: record.request.id,
        life_id: record.life,
        checkpoint: record.checkpoint,
        binding_version: record.request.expected_version,
        remote_calls: if record.source.is_some() {
            2 * PROBE_COUNT
        } else {
            PROBE_COUNT
        },
        source: record.source,
        candidate: record.request.candidate,
        expires_at: record.until,
        output_limit: PROBE_OUTPUT_LIMIT,
        probes,
        ready,
    })
}
pub(super) fn invalidate_profiles(
    tx: &Transaction<'_>,
    registry: &Registry,
    at: i64,
) -> Result<()> {
    tx.execute("UPDATE research_sessions SET active=0 WHERE active=1 AND json_extract(spec,'$.expires_at')<=?1
        AND id IN (SELECT session FROM model_reviews WHERE applied=0)",[at])?;
    let mut q=tx.prepare("SELECT v.session,v.request FROM model_reviews v JOIN research_sessions s ON s.id=v.session WHERE s.active=1")?;
    let mut stale = vec![];
    for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, encoded) = row?;
        let r: Record = serde_json::from_str(&encoded)?;
        if registry.get(&r.request.candidate.name) != Some(&r.request.candidate)
            || r.source
                .as_ref()
                .is_some_and(|p| registry.get(&p.name) != Some(p))
        {
            stale.push(id);
        }
    }
    drop(q);
    for id in stale {
        tx.execute("UPDATE research_sessions SET active=0 WHERE id=?1", [id])?;
    }
    Ok(())
}
fn open_review(
    tx: &Transaction<'_>,
    state: &Snapshot,
    who: &EditorIdentity,
    scope: &Scope,
    request: ReviewRequest,
    until: i64,
    at: i64,
) -> Result<SwitchPreview> {
    state.active()?;
    editor::life_operator(tx, state, who, at)?;
    if state.source_access(scope)?.mode != access::Mode::Active {
        return Err(Error::Scope.into());
    }
    let id = request.id;
    let scoped = serde_json::to_string(scope)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_reviews WHERE id=?1)",
        [id.to_string()],
        |r| r.get(0),
    )?;
    if exists {
        let review = fetch(tx, state, who, scope, id, at)?;
        if review.record.request != request {
            return Err(StoreError::Stale);
        }
        return view(tx, review);
    }
    if until <= at || until > at.saturating_add(900_000) {
        return Err(denied("模型比较授权已过期。"));
    }
    if request
        .prompts
        .iter()
        .any(|q| q.trim().is_empty() || q.chars().count() > 512)
    {
        return Err(denied("四项比较问题均需填写，每项最多 512 字。"));
    }
    let current = state.model_binding(scope)?;
    if current.version != request.expected_version
        || current.target.as_ref() == Some(&request.candidate)
    {
        return Err(StoreError::Stale);
    }
    check_objects(state, scope, &request.objects)?;
    let frozen = Ledger::checkpoint_tx(tx)?;
    let spec = ResearchSpec {
        operator: who.operator.clone(),
        experiment: "model-binding-v1".into(),
        checkpoint: frozen.revision,
        scope: scope.clone(),
        objects: request.objects.iter().map(|p| p.object.clone()).collect(),
        expires_at: until,
    };
    let (mut hashes, mut basis) = (Vec::new(), Vec::new());
    let mut basis_sha256 = String::new();
    for (index, prompt) in request.prompts.iter().enumerate() {
        let (input, trace) = study::assemble(&frozen, &spec, &[], prompt, &BTreeMap::new())?;
        let (hash, bytes) = digest(&input)?;
        if bytes > 32_768 {
            return Err(denied("所选资料超过每次比较 32 KiB 的输入上限。"));
        }
        if index == 0 {
            basis_sha256 = format!("{:x}", Sha256::digest(serde_json::to_vec(&trace)?));
            basis = trace.into_iter().flat_map(|t| t.evidence).collect();
        }
        hashes.push(hash);
    }
    tx.execute("DELETE FROM research_sessions WHERE id IN (SELECT session FROM model_reviews WHERE login=?1 AND scope=?2 AND applied=0)",params![who.login,scoped])?;
    let session = Uuid::new_v4().to_string();
    let branches = [Uuid::new_v4().to_string(), Uuid::new_v4().to_string()];
    tx.execute(
        "INSERT INTO research_sessions VALUES(?1,?2,?3,1)",
        params![
            session,
            serde_json::to_string(&spec)?,
            serde_json::to_string(&basis)?
        ],
    )?;
    for branch in &branches {
        tx.execute(
            "INSERT INTO research_branches VALUES(?1,?2,'[]')",
            params![branch, session],
        )?;
    }
    let record = Record {
        request,
        source: current.target,
        life: state.birth().life_id,
        checkpoint: frozen.revision,
        until,
        hashes,
        basis_sha256,
    };
    tx.execute(
        "INSERT INTO model_reviews(id,login,scope,request,session,source_branch,candidate_branch)
        VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            id.to_string(),
            who.login,
            scoped,
            serde_json::to_string(&record)?,
            session,
            branches[0],
            branches[1]
        ],
    )?;
    view(
        tx,
        Review {
            spec,
            record,
            branches: branches.map(Branch),
        },
    )
}

impl Ledger {
    /// Close only comparisons whose live or candidate model was retuned.
    /// The host orders this operation with new review and activation requests.
    pub fn retire_tuned_comparisons(&mut self, life: LifeId, names: &[&str]) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if Self::read(&tx)?.birth().life_id != life {
            return Err(StoreError::Stale);
        }
        tx.execute(
            "UPDATE research_sessions SET active=0 WHERE active=1 AND id IN (
             SELECT session FROM model_reviews WHERE applied=0 AND
             (json_extract(request,'$.source.name') IN (SELECT value FROM json_each(?1)) OR
              json_extract(request,'$.request.candidate.name') IN (SELECT value FROM json_each(?1))))",
            [serde_json::to_string(names)?])?;
        tx.commit()?;
        Ok(())
    }

    pub fn prepare_model_review(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        request: ReviewRequest,
        until: i64,
        clock: &impl Clock,
    ) -> Result<SwitchPreview> {
        self.change(clock, "model_review_open", |tx, state, at| {
            let preview = open_review(tx, state, who, scope, request, until, at)?;
            Ok((preview, false))
        })
    }
    pub fn pending_model_review(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Option<Uuid>> {
        self.change(clock,"model_review_pending",|tx,state,at|{
            let value:Option<String>=tx.query_row("SELECT m.id FROM model_reviews m JOIN research_sessions s ON s.id=m.session
                WHERE m.login=?1 AND m.scope=?2 AND m.applied=0 AND s.active=1 AND json_extract(s.spec,'$.expires_at')>?3 ORDER BY m.rowid DESC LIMIT 1",
                params![who.login,serde_json::to_string(scope)?,at],|r|r.get(0)).optional()?;
            let Some(value)=value else{return Ok((None,false));};
            let id=Uuid::parse_str(&value).map_err(|_|StoreError::Format)?;
            match fetch(tx,state,who,scope,id,at){
                Ok(_)=>Ok((Some(id),false)),
                Err(StoreError::Stale|StoreError::Research(_)|StoreError::Inactive)=>{
                    tx.execute("UPDATE research_sessions SET active=0 WHERE id=(SELECT session FROM model_reviews WHERE id=?1)",[value])?;
                    Ok((None,false))
                }
                Err(e)=>Err(e)
            }
        })
    }
    pub fn model_review(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: Uuid,
        clock: &impl Clock,
    ) -> Result<SwitchPreview> {
        self.change(clock, "model_review", |tx, s, at| {
            let row = fetch(tx, s, who, scope, id, at)?;
            Ok((view(tx, row)?, false))
        })
    }
    pub fn run_model_review(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: Uuid,
        models: (&mut impl StudyModel, &mut impl StudyModel),
        clock: &impl Clock,
        sender: &mut impl SimulatedSender,
    ) -> Result<SwitchPreview> {
        // Reserve each sample durably. A failed or interrupted call cannot be billed again on retry.
        for index in 0..PROBE_COUNT {
            for side in [index % 2, 1 - index % 2] {
                let (branch, prompt, pin) =
                    self.change(clock, "model_review_admit", |tx, s, at| {
                        let r = fetch(tx, s, who, scope, id, at)?;
                        let pin = if side == 0 {
                            r.record.source.clone()
                        } else {
                            Some(r.record.request.candidate.clone())
                        };
                        Ok((
                            (
                                r.branches[side].clone(),
                                r.record.request.prompts[index].clone(),
                                pin,
                            ),
                            false,
                        ))
                    })?;
                let sample = index.to_string();
                let t = if side == 0 {
                    self.trial(&branch, &sample, &prompt, clock, models.0, sender)?
                } else {
                    self.trial(&branch, &sample, &prompt, clock, models.1, sender)?
                };
                if !matches_model(&t, pin.as_ref()) {
                    return Err(denied("比较服务的版本或输出用量与授权不符。"));
                }
            }
        }
        self.model_review(who, scope, id, clock)
    }
    pub fn activate_model_review(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: Uuid,
        clock: &impl Clock,
    ) -> Result<RoomBinding> {
        self.change(clock, "model_switch", |tx, s, at| {
            editor::life_operator(tx, s, who, at)?;
            let old = s.model_binding(scope)?;
            let key = id.to_string();
            if history(tx, s.birth().life_id, scope, 1)?.last().is_some_and(|last| {
                last.review.as_deref() == Some(key.as_str()) && last.operator == who.operator
            }) {
                let owned:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM model_reviews WHERE id=?1 AND login=?2 AND scope=?3 AND applied=1 AND json_extract(request,'$.until')>?4)",
                    params![key,who.login,serde_json::to_string(scope)?,at],|r|r.get(0))?;
                if !owned{return Err(StoreError::Stale);}
                return Ok((old, false));
            }
            let r = fetch(tx, s, who, scope, id, at)?;
            let v = view(tx, r)?;
            if !v.ready {
                return Err(denied("请先完成并查看四组模拟结果。"));
            }
            tx.execute("UPDATE model_reviews SET applied=1 WHERE id=?1", [&key])?;
            write(
                    tx,
                    s,
                    Some(v.candidate),
                    at,
                    Update {
                        operation: "switch",
                        operator: &who.operator,
                        checkpoint: Some(v.checkpoint),
                        review: Some(&key),
                    },
                )?;
            Ok((s.model_binding(scope)?, true))
        })
    }
    pub fn applied_model_review(
        &mut self,
        scope: &Scope,
        id: Uuid,
        clock: &impl Clock,
    ) -> Result<SwitchPreview> {
        self.change(clock,"model_review_history",|tx,s,_|{
            s.model_binding(scope)?;
            let row:Option<(String,String,String,String)>=tx.query_row(
                "SELECT m.request,m.source_branch,m.candidate_branch,r.spec FROM model_reviews m JOIN research_sessions r ON r.id=m.session
                 WHERE m.id=?1 AND m.scope=?2 AND m.applied=1",params![id.to_string(),serde_json::to_string(scope)?],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            let (encoded,a,b,spec)=row.ok_or_else(||denied("比较记录已清理或不属于此会话。"))?;
            let record:Record=serde_json::from_str(&encoded)?;let spec:ResearchSpec=serde_json::from_str(&spec)?;
            if record.life!=s.birth().life_id || spec.scope!=*scope || spec.checkpoint!=record.checkpoint{return Err(StoreError::Stale);}
            check_objects(s,scope,&record.request.objects)?;
            Ok((view(tx,Review{spec,record,branches:[Branch(a),Branch(b)]})?,false))
        })
    }

    pub fn cancel_model_review(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        id: Uuid,
    ) -> Result<()> {
        self.connection.execute("DELETE FROM research_sessions WHERE id IN (SELECT session FROM model_reviews WHERE login=?1 AND scope=?2 AND id=?3 AND applied=0)",
            params![who.login,serde_json::to_string(scope)?,id.to_string()])?;
        Ok(())
    }
}
