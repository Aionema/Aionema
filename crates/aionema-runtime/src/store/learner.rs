//! A learning assignment is local to one Life. It creates no action and
//! cannot widen the set of sources admitted by the original planning turn.
use super::*;
use crate::{
    Context, EventKind, Hint, LearnedKind as Kind, LearningBasis, ModelCall, Receipt, Stage,
    TokenQuote,
};
use aionema_life::Scope;
use binding::{ModelRef, Registry};
use chat_roles::Replyer as Assignment;
use plugins::Candidate;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Pending,
    Running,
    Complete,
    Invalid,
    Failed,
    Stale,
}

/// Source references and metering only. The prompt and answer stay ephemeral.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Audit {
    phase: Phase,
    role: i64,
    planner: i64,
    settings: i64,
    options: i64,
    access: i64,
    admitted: i64,
    prior: Vec<String>,
    hooks: Option<String>,
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<i64>,
    pub call: Option<ModelCall>,
    pub saved: u8,
}

impl Audit {
    pub(super) fn status(&self) -> &'static str {
        match self.phase {
            Phase::Complete => "completed",
            Phase::Invalid => "invalid",
            Phase::Failed => "failed",
            Phase::Stale => "stale",
            Phase::Pending | Phase::Running => "requested",
        }
    }
}

#[derive(Default, Serialize)]
pub struct Totals {
    calls: u64,
    failed: u64,
    saved: u64,
    tokens: u64,
    unreported: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
struct Line {
    #[serde(skip)]
    id: String,
    position: usize,
    text: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
struct Sticker {
    digest: String,
    description: String,
    tags: Vec<String>,
}

/// Nothing outside these serialized fields crosses the model boundary.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Input {
    #[serde(skip)]
    pub(crate) instructions: String,
    #[serde(skip)]
    pub(crate) scope: Scope,
    #[serde(skip)]
    life: LifeId,
    #[serde(skip)]
    id: String,
    #[serde(skip)]
    pin: ModelRef,
    #[serde(skip)]
    visual: Option<crate::VisualBasis>,
    #[serde(skip)]
    role: i64,
    #[serde(skip)]
    admitted: i64,
    #[serde(skip)]
    hooks: Option<String>,
    allowed: Vec<Kind>,
    current: String,
    history: Vec<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sticker: Option<Sticker>,
}

pub struct Reservation {
    pub(crate) ticket: Uuid,
    input: Input,
    started: i64,
    budget: Option<(TokenQuote, u64)>,
}

pub struct Proposal {
    pub(crate) hint: Hint,
    pub(crate) anchor: Option<usize>,
}

pub struct Report {
    pub(crate) ticket: Uuid,
    pub(crate) call: ModelCall,
    pub(crate) proposals: Option<Vec<Proposal>>,
}

impl Input {
    pub fn target(&self) -> &ModelRef {
        &self.pin
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn hooks(&self) -> Option<&str> {
        self.hooks.as_deref()
    }
    pub fn life(&self) -> LifeId {
        self.life
    }
    pub fn admitted(&self) -> i64 {
        self.admitted
    }
    pub fn event(&self) -> &str {
        &self.id
    }
}

impl Reservation {
    pub fn input(&self) -> &Input {
        &self.input
    }
}

impl Subject {
    pub(crate) fn prepare_learning(&self, context: &Context) -> Option<Audit> {
        let role = self
            .learner
            .as_ref()
            .filter(|r| r.target.is_some() && !r.invalidated)?;
        let c = context.chat.as_ref()?;
        let e = &context.question;
        if c.recall_target.is_some()
            || c.tool_result.is_some()
            || c.required_retry
            || self
                .trace
                .iter()
                .rev()
                .filter(|row| row.event == e.id)
                .any(|row| {
                    matches!(row.stage, Stage::ToolCall { .. } | Stage::RequiredRetry(_))
                        || (row.stage == Stage::Observed
                            && row.observed_learner != Some(role.version))
                })
        {
            return None;
        }
        let mut prior = Vec::new();
        // Keep only already reviewed, same-author incoming lines. The host
        // intersects this list with the filtered planner view at settlement.
        for line in c.history.iter().rev() {
            if !line.from_subject
                && line.scope == e.scope
                && line.speaker == e.speaker
                && line.event != e.id
                && !line.text.trim().is_empty()
                && self
                    .event(&line.event)
                    .is_some_and(|source| source.text == line.text)
                && !prior.contains(&line.event)
            {
                prior.push(line.event.clone());
                if prior.len() == 6 {
                    break;
                }
            }
        }
        prior.reverse();
        Some(Audit {
            phase: Phase::Pending,
            role: role.version,
            planner: self.model_version(&e.scope),
            settings: self.learning_version(),
            options: self.room_generation(&e.scope),
            access: -1,
            admitted: -1,
            prior,
            hooks: None,
            started: None,
            finished: None,
            call: None,
            saved: 0,
        })
    }
}

impl Snapshot {
    pub fn learner(&self) -> Assignment {
        self.subject.learner.clone().unwrap_or_default()
    }

    pub fn learner_totals(&self, now: i64) -> Totals {
        let mut t = Totals::default();
        for row in self
            .trace()
            .iter()
            .filter_map(|r| r.learner.as_ref())
            .filter(|a| {
                a.started
                    .is_some_and(|at| at.div_euclid(86_400_000) == now.div_euclid(86_400_000))
            })
        {
            t.calls += 1;
            t.saved += u64::from(row.saved);
            if matches!(row.phase, Phase::Failed | Phase::Invalid | Phase::Stale) {
                t.failed += 1;
            }
            let n = row.call.as_ref().and_then(|call| {
                let u = &call.usage;
                u.total.or_else(|| u.input?.checked_add(u.output?))
            });
            if let Some(tokens) = n {
                t.tokens = t.tokens.saturating_add(tokens);
            } else {
                t.unreported += 1;
            }
        }
        t
    }

    pub(super) fn retire_changed_learner(&mut self, registry: &Registry) -> Result<bool> {
        let Some(role) = self.subject.learner.as_mut().filter(|r| {
            !r.invalidated
                && r.target
                    .as_ref()
                    .is_some_and(|p| registry.get(&p.name) != Some(p))
        }) else {
            return Ok(false);
        };
        role.invalidated = true;
        role.version = role.version.checked_add(1).ok_or(StoreError::Stale)?;
        Ok(true)
    }

    pub(super) fn pin_learning_sources(&mut self, id: &str, model: &impl Model) {
        if self.subject.learner.is_none() {
            return;
        }
        let Some(access) = self
            .event(id)
            .and_then(|e| self.source_access(&e.scope).ok())
        else {
            return;
        };
        let Some(a) = self
            .subject
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.event == id && r.learner.is_some())
            .and_then(|r| r.learner.as_mut())
        else {
            return;
        };
        a.access = access.version;
        a.admitted = self.revision + 1;
        a.hooks = model.hook_generation().map(str::to_owned);
        if a.hooks.is_some() {
            a.prior.retain(|id| {
                model.learning_history().is_some_and(|lines| {
                    lines
                        .iter()
                        .any(|line| !line.from_subject && line.event == *id)
                })
            });
        }
    }

    fn audit(&self, id: &str) -> Option<&Audit> {
        self.trace()
            .iter()
            .rev()
            .find(|r| r.event == id && r.learner.is_some())?
            .learner
            .as_ref()
    }

    fn audit_mut(&mut self, id: &str) -> Option<&mut Audit> {
        self.subject
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.event == id && r.learner.is_some())?
            .learner
            .as_mut()
    }

    pub(super) fn learner_log_current(&self, id: &str) -> bool {
        self.eligible_learner(id).is_some_and(|audit| {
            audit.phase == Phase::Complete
                && audit.call.is_some()
                && audit.prior.iter().all(|prior| {
                    self.event(prior).is_some_and(|e| {
                        self.event(id).is_some_and(|current| {
                            current.scope == e.scope && current.speaker == e.speaker
                        }) && self.subject.hint_permitted(e)
                    })
                })
        })
    }

    pub fn learner_pending(&self, id: &str) -> bool {
        self.subject.learner.is_some()
            && self
                .eligible_learner(id)
                .is_some_and(|a| a.phase == Phase::Pending)
    }

    /// Reconstruct one FIFO snapshot from committed decisions. A pending
    /// outbound reply must wait for a successful receipt, even after restart.
    pub fn pending_learning(&self, clock: &impl Clock) -> Vec<(String, Scope, i64)> {
        if !self
            .subject
            .learner
            .as_ref()
            .is_some_and(|r| !r.invalidated && r.target.is_some())
        {
            return Vec::new();
        }
        let now = clock.now();
        self.trace()
            .iter()
            .filter_map(|row| {
                let audit = row.learner.as_ref()?;
                if audit.phase != Phase::Pending || audit.started.is_some() || row.outdated() {
                    return None;
                }
                let event = self.event(&row.event)?;
                if !matches!(event.kind,EventKind::Message{deadline,..} if deadline>now)
                    || !self.learner_pending(&row.event)
                {
                    return None;
                }
                Some((row.event.clone(), event.scope.clone(), audit.admitted))
            })
            .collect()
    }

    fn eligible_learner(&self, id: &str) -> Option<&Audit> {
        let event = self.event(id)?;
        let a = self.audit(id)?;
        let binding = self.subject.learner.as_ref()?;
        if binding.invalidated
            || binding.target.is_none()
            || a.role != binding.version
            || a.settings != self.subject.learning_version()
            || a.options != self.subject.room_generation(&event.scope)
            || a.planner != self.subject.model_version(&event.scope)
            || !self
                .source_access(&event.scope)
                .is_ok_and(|v| v.mode == access::Mode::Active && v.version == a.access)
            || !self.allows_subscription(id)
            || !self.subject.hint_permitted(event)
        {
            return None;
        }
        let mut delivered = false;
        for row in self.trace().iter().rev().filter(|r| r.event == id) {
            match &row.stage {
                Stage::Receipt(Receipt::Delivered(_)) => delivered = true,
                Stage::ReviewedInput(call) => {
                    return (!row.outdated() && call.provider != "local").then_some(a);
                }
                Stage::Decision {
                    choice,
                    model_call: Some(call),
                    ..
                } => {
                    return (!row.outdated()
                        && call.provider != "local"
                        && (choice.message().is_none() || delivered))
                        .then_some(a);
                }
                _ => {}
            }
        }
        None
    }
    fn permitted_kinds(&self, id: &str) -> Vec<Kind> {
        let Some(row) = self
            .trace()
            .iter()
            .rev()
            .find(|r| r.event == id && r.stage == Stage::Observed)
        else {
            return vec![];
        };
        let settings = self.subject.library.settings();
        [
            Kind::Expression,
            Kind::Jargon,
            Kind::Person,
            Kind::Memory,
            Kind::Sticker,
        ]
        .into_iter()
        .filter(|k| !row.disabled_learning.contains(k) && settings.category(*k).learn)
        .collect()
    }
}

impl Ledger {
    pub fn set_learner(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        version: i64,
        planner_version: i64,
        target: Option<ModelRef>,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, "chat_learner", |tx, s, at| {
            s.active()?;
            editor::life_operator(tx, s, who, at)?;
            let previous = s.learner();
            let planner = s.global_model_binding();
            if s.birth().life_id != life
                || previous.version != version
                || planner.version != planner_version
            {
                return Err(StoreError::Stale);
            }
            if target.as_ref().is_some_and(|p| {
                p.provider == "local"
                    || p.generation.is_empty()
                    || p.model.is_empty()
                    || planner
                        .target
                        .as_ref()
                        .is_none_or(|q| q.provider == "local")
            }) {
                return Err(Error::Scope.into());
            }
            if !previous.invalidated && previous.target == target {
                return Ok(((), false));
            }
            s.subject.learner = Some(Assignment {
                version: version.checked_add(1).ok_or(StoreError::Stale)?,
                target,
                invalidated: false,
            });
            Ok(((), true))
        })
    }

    pub fn learner_input(
        &self,
        id: &str,
        generation: Option<&str>,
        clock: &impl Clock,
    ) -> Result<Option<Input>> {
        let state = self.snapshot()?;
        let Some(a) = state
            .eligible_learner(id)
            .filter(|a| a.phase == Phase::Pending)
        else {
            return Ok(None);
        };
        let event = state.event(id).ok_or(StoreError::Stale)?;
        if !Self::learning_authorized(&self.connection, &state, id, clock.now())? {
            return Ok(None);
        }
        let view = crate::dialogue::Transcript::new(&state.subject, &event.scope, None);
        if !view.has_source(id) {
            return Ok(None);
        }
        let mut allowed = state.permitted_kinds(id);
        let mut sticker = None;
        let mut visual = None;
        if let (
            Some(key),
            EventKind::Message {
                media: Some(media), ..
            },
        ) = (generation, &event.kind)
        {
            if allowed.contains(&Kind::Sticker) {
                if let Some(source) = self.lookup_picture(key, &event.scope, id)?.filter(|item| {
                    item.digest == media.digest
                        && state.trace().iter().any(|row| {
                            row.event == id && row.picture_evidence.contains(&item.evidence())
                        })
                        && (item.picture.category == "sticker"
                            || (media.presentation == Some(crate::MediaPresentation::Sticker)
                                && matches!(
                                    item.picture.category.as_str(),
                                    "illustration" | "other" | "unknown"
                                )))
                }) {
                    visual = Some(crate::VisualBasis {
                        generation: key.into(),
                        image_generation: None,
                        sources: vec![source.evidence()],
                    });
                    sticker = Some(Sticker {
                        digest: media.digest.clone(),
                        description: source.picture.description,
                        tags: source.picture.tags,
                    });
                }
            }
        }
        // A recognized image supplies evidence for a sticker only. Never use
        // an inferred picture description to produce a claim about its sender.
        allowed.retain(|k| {
            if sticker.is_some() {
                *k == Kind::Sticker
            } else {
                *k != Kind::Sticker && !event.text.trim().is_empty()
            }
        });
        if allowed.is_empty() {
            return Ok(None);
        }
        let mut history = Vec::new();
        let language = [Kind::Jargon, Kind::Expression];
        if language.iter().any(|kind| allowed.contains(kind)) {
            for source in &a.prior {
                let Some(prior) = state
                    .event(source)
                    .filter(|e| e.scope == event.scope && e.speaker == event.speaker)
                else {
                    continue;
                };
                if view.has_source(source)
                    && state.eligible_learner(source).is_some_and(|v| {
                        v.phase == Phase::Complete && v.role == a.role && v.hooks == a.hooks
                    })
                    && language
                        .iter()
                        .filter(|kind| allowed.contains(kind))
                        .all(|kind| state.permitted_kinds(source).contains(kind))
                {
                    history.push(Line {
                        id: source.clone(),
                        position: history.len() + 1,
                        text: prior.text.chars().take(384).collect(),
                    });
                }
            }
        }
        Ok(Some(Input {
            instructions: state
                .model_prompts()
                .text(crate::provider::catalog::Prompt::Learner)
                .to_owned(),
            life: state.birth().life_id,
            scope: event.scope.clone(),
            id: id.into(),
            pin: state.learner().target.ok_or(StoreError::Stale)?,
            role: a.role,
            admitted: a.admitted,
            hooks: a.hooks.clone(),
            allowed,
            history,
            current: event.text.clone(),
            sticker,
            visual,
        }))
    }
}

impl Input {
    fn current(&self, db: &Connection, state: &Snapshot, at: i64, phase: Phase) -> Result<bool> {
        let Some(a) = state.eligible_learner(&self.id) else {
            return Ok(false);
        };
        if state.birth().life_id != self.life
            || state
                .model_prompts()
                .text(crate::provider::catalog::Prompt::Learner)
                != self.instructions
            || a.admitted != self.admitted
            || a.phase != phase
            || a.role != self.role
            || a.hooks != self.hooks
            || state.learner().target.as_ref() != Some(&self.pin)
            || !Ledger::learning_authorized(db, state, &self.id, at)?
        {
            return Ok(false);
        }
        let Some(current) = state.event(&self.id) else {
            return Ok(false);
        };
        if current.scope != self.scope || current.text != self.current {
            return Ok(false);
        }
        let view = crate::dialogue::Transcript::new(&state.subject, &self.scope, None);
        if !view.has_source(&self.id) {
            return Ok(false);
        }
        for line in &self.history {
            if !view.has_source(&line.id) {
                return Ok(false);
            }
            if !a.prior.contains(&line.id)
                || !state.eligible_learner(&line.id).is_some_and(|v| {
                    v.phase == Phase::Complete && v.role == a.role && v.hooks == a.hooks
                })
                || !state.event(&line.id).is_some_and(|e| {
                    e.scope == self.scope
                        && e.speaker == current.speaker
                        && e.text.starts_with(&line.text)
                })
            {
                return Ok(false);
            }
        }
        if let Some(basis) = &self.visual {
            return visual::basis_valid(db, state, &self.scope, basis);
        }
        Ok(true)
    }

    fn anchor<'a>(
        &self,
        events: &'a std::collections::BTreeMap<String, Event>,
        proposal: &Proposal,
        at: i64,
    ) -> Option<Option<aionema_memory::learning::Observation<'a>>> {
        let Some(position) = proposal.anchor else {
            return Some(None);
        };
        let earlier = self
            .history
            .iter()
            .find(|l| l.position == position && l.text.contains(proposal.hint.label.trim()))?;
        Some(Some(Subject::hint_observation(
            events.get(&earlier.id)?,
            at,
        )?))
    }
}

impl Ledger {
    fn learning_authorized(db: &Connection, state: &Snapshot, id: &str, at: i64) -> Result<bool> {
        let a = state.audit(id).ok_or(StoreError::Stale)?;
        let event = state.event(id).ok_or(StoreError::Stale)?;
        if !matches!(event.kind,EventKind::Message{deadline,..} if deadline>at)
            || editor::locked(db, &event.scope, at)?
        {
            return Ok(false);
        }
        Ok(!db.query_row(
            "SELECT EXISTS(SELECT 1 FROM journal WHERE revision>?1 AND operation='activate')
                OR EXISTS(SELECT 1 FROM plugin_source_revocations WHERE room=?2 AND revision>?1)",
            params![a.admitted, crate::social::room_key(&event.scope)],
            |r| r.get::<_, bool>(0),
        )?)
    }

    /// The host checks the effective parameters of the selected profile.
    /// In-flight work also has a host-side tuning check at settlement.
    pub fn learner_parameters_changed(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, "learner_skip", |tx, state, at| {
            editor::life_operator(tx, state, who, at)?;
            if state.birth().life_id != life {
                return Err(StoreError::Stale);
            }
            let mut changed = false;
            for audit in state
                .subject
                .trace
                .iter_mut()
                .filter_map(|row| row.learner.as_mut())
            {
                if audit.phase == Phase::Pending {
                    audit.phase = Phase::Stale;
                    changed = true;
                }
            }
            Ok(((), changed))
        })
    }

    /// An unavailable grant, failed token quote or exhausted quota ends this
    /// opportunity. A later wake must not recreate it under changed settings.
    pub fn skip_pending_learning(
        &mut self,
        life: LifeId,
        id: &str,
        admitted: i64,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, "learner_skip", |_, state, _| {
            if state.birth().life_id != life {
                return Ok(((), false));
            }
            let Some(audit) = state
                .audit_mut(id)
                .filter(|a| a.phase == Phase::Pending && a.admitted == admitted)
            else {
                return Ok(((), false));
            };
            audit.phase = Phase::Stale;
            Ok(((), true))
        })
    }

    /// Claim at most one background generation per decision. Reserve before
    /// making the provider call, then release the transaction for all I/O.
    pub fn reserve_learning(
        &mut self,
        input: Input,
        quote: Option<TokenQuote>,
        clock: &impl Clock,
    ) -> Result<Reservation> {
        let scope = input.scope.clone();
        self.change_in_room(clock, "learner_start", &scope, |tx, state, at| {
            if !input.current(tx, state, at, Phase::Pending)? {
                return Err(StoreError::Stale);
            }
            let budget = if let Some(attention) = &mut state.attention {
                let q = quote.ok_or(StoreError::Stale)?;
                attention.start_background(at)?;
                Some((q, attention.reserve_background(at, q)?))
            } else {
                None
            };
            let audit = state.audit_mut(&input.id).ok_or(StoreError::Stale)?;
            audit.phase = Phase::Running;
            audit.started = Some(at);
            Ok((
                Reservation {
                    ticket: Uuid::new_v4(),
                    input,
                    started: at,
                    budget,
                },
                true,
            ))
        })
    }

    pub fn learning_current(&self, reservation: &Reservation, clock: &impl Clock) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        reservation
            .input
            .current(&tx, &Self::read(&tx)?, clock.now(), Phase::Running)
    }

    /// Materialize only admissible text proposals for the optional omission
    /// filter. Positions belong to the host, never to a plugin response.
    pub fn learner_candidates(
        &self,
        reservation: &Reservation,
        report: &Report,
        clock: &impl Clock,
    ) -> Result<Vec<(usize, Candidate)>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let input = reservation.input();
        if report.ticket != reservation.ticket {
            return Err(StoreError::Stale);
        }
        let now = clock.now();
        if !input.current(&tx, &state, now, Phase::Running)? {
            return Err(StoreError::Stale);
        }
        let e = state.event(&input.id).ok_or(StoreError::Stale)?;
        let obs = Subject::hint_observation(e, now).ok_or(StoreError::Stale)?;
        let corrected = state.subject.hint_reference(e);
        Ok(report
            .proposals
            .iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, p)| {
                let hint = &p.hint;
                if !input.allowed.contains(&hint.kind) || hint.kind == Kind::Sticker {
                    return None;
                }
                let anchor = input.anchor(&state.subject.events, p, now)?;
                let (label, detail) =
                    state
                        .subject
                        .library
                        .context_fields(&obs, hint, corrected, anchor.as_ref())?;
                Some((
                    index,
                    Candidate {
                        kind: hint.kind,
                        basis: LearningBasis::Inference,
                        label: label.into(),
                        detail: detail.into(),
                    },
                ))
            })
            .collect())
    }

    /// An absent selection invalidates all candidates. A failed provider or
    /// stale grant never blocks delivery, and its call is still accounted for.
    pub fn finish_learning(
        &mut self,
        reservation: Reservation,
        report: Option<Report>,
        kept: Option<&[usize]>,
        clock: &impl Clock,
    ) -> Result<()> {
        let Reservation {
            ticket,
            input,
            started,
            budget,
        } = reservation;
        if report.as_ref().is_some_and(|r| {
            r.ticket != ticket
                || r.call.profile != input.pin.name
                || r.call.provider != input.pin.provider
                || r.call.requested_model != input.pin.model
        }) {
            return Err(StoreError::Stale);
        }
        self.change_in_room(clock, "learner_finish", &input.scope, |tx, state, at| {
            if state.birth().life_id != input.life
                || !state.audit(&input.id).is_some_and(|a| {
                    a.phase == Phase::Running
                        && a.admitted == input.admitted
                        && a.started == Some(started)
                })
            {
                return Err(StoreError::Stale);
            }
            let mut mismatch = false;
            if let Some((quote, reserved)) = budget {
                let usage = report.as_ref().map(|r| &r.call.usage);
                let (invalid, measured) = attention::settle_quote(quote, reserved, usage);
                mismatch = invalid;
                if let Some(attention) = &mut state.attention {
                    attention.finish_background(started, at.saturating_sub(started) as u64);
                    attention.settle_background(started, reserved, Some(measured));
                }
            }
            let mut saved = 0;
            let phase = if !input.current(tx, state, at, Phase::Running)? || kept.is_none() {
                Phase::Stale
            } else if report.is_none() {
                Phase::Failed
            } else if mismatch {
                Phase::Invalid
            } else if let Some(proposals) = report.as_ref().and_then(|r| r.proposals.as_ref()) {
                let event = state
                    .subject
                    .events
                    .get(&input.id)
                    .ok_or(StoreError::Stale)?;
                let observation = Subject::hint_observation(event, at).ok_or(StoreError::Stale)?;
                let corrected = state.subject.hint_reference(event);
                let before = state.subject.library.versions().count();
                for (i, p) in proposals.iter().enumerate() {
                    if !input.allowed.contains(&p.hint.kind)
                        || (p.hint.kind != Kind::Sticker
                            && !kept.is_some_and(|indices| indices.contains(&i)))
                    {
                        continue;
                    }
                    let Some(prior) = input.anchor(&state.subject.events, p, at) else {
                        continue;
                    };
                    state.subject.library.propose_context(
                        &observation,
                        &p.hint,
                        corrected,
                        prior.as_ref(),
                    );
                }
                saved = (state.subject.library.versions().count() - before) as u8;
                Phase::Complete
            } else {
                Phase::Invalid
            };
            let audit = state.audit_mut(&input.id).ok_or(StoreError::Stale)?;
            audit.phase = phase;
            audit.finished = Some(at);
            audit.call = report.map(|r| r.call);
            audit.saved = saved;
            Ok(((), true))
        })
    }
}
