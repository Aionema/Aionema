//! One self-initiated wake, evaluated on a private copy between two short
//! transactions. No caller-supplied evidence, neural inputs or target values.
use super::*;
use crate::ethos::daily::identity as neural;
use aionema_life::ethos::e5::Bundle;
use personality::PersonalityEvent;
use personality_cache::{load_checkpoint, save_checkpoint};
use std::time::Instant;

const MAX_PREPARATION_MS: i64 = 900_000;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Maintenance {
    Idle,
    Skipped { reason: Reason },
    Committed { revision: i64, cap_ppm: u32 },
}

pub(super) enum Work {
    Stop(Maintenance),
    Run(Box<Proposal>),
}

impl Proposal {
    fn frame(&self, revision: i64) -> Result<neural::Reflection> {
        if self.feature != neural::FEATURE_SCHEMA || self.policy != policy::POLICY_VERSION {
            return Err(StoreError::Format);
        }
        let choice = match self.assessment.proposition.ok_or(StoreError::Format)? {
            Choice::Reply => "作出回应",
            Choice::Silence => "保持沉默",
            Choice::Decline => "婉拒",
            Choice::Rest => "选择休息",
        };
        // This is a bounded first-person observation about the subject's own
        // conduct. Never copy utterances or count the summary as a new root.
        let text = format!(
            "回看这段时间在同一对话中的 {} 次独立经历，我倾向于{}。有后续互动可以核对，其他情境下我仍可能作出不同的选择。",
            self.assessment.support.len(),
            choice
        );
        Ok(neural::Reflection {
            id: self.id.clone(),
            anchor: self.anchor.clone(),
            at: self.at,
            scope: self.permit.scope.clone(),
            text,
            evidence_sha256: archive::digest(&("native", self))?,
            policy_version: self.policy.clone(),
            revision,
            authority_revision: self.permit.revision,
            cap: self.cap(),
        })
    }
}

impl Snapshot {
    pub(in crate::store) fn identity_frames(
        &self,
        events: &[PersonalityEvent],
    ) -> Result<Vec<neural::Reflection>> {
        let j = &self.identity;
        if j.history.is_empty() {
            return Ok(vec![]);
        }
        let ids: BTreeSet<_> = events.iter().map(|e| &e.id).collect();
        j.history
            .iter()
            .filter_map(|e| e.applied.as_ref().map(|a| (&a.proposal, e.revision)))
            .take_while(|(p, _)| ids.contains(&p.anchor))
            .map(|(p, revision)| p.frame(revision))
            .collect()
    }

    // A provider or adapter can own an in-flight turn after its queue
    // entry was claimed. A crashed worker must not block maintenance forever.
    pub(super) fn busy(&self, at: i64) -> bool {
        use crate::Stage;
        let mut settled = BTreeSet::new();
        for row in self
            .trace()
            .iter()
            .rev()
            .take_while(|r| at.saturating_sub(r.at) < MAX_PREPARATION_MS)
        {
            match row.stage {
                Stage::Decision { .. }
                | Stage::GroupReview(_)
                | Stage::Receipt(_)
                | Stage::Cancelled
                | Stage::DecisionUnavailable
                | Stage::DiscardedModelCall(_)
                | Stage::SendDenied
                | Stage::ParticipationHeld(_)
                | Stage::EvidenceChanged
                | Stage::Expired
                | Stage::Budget(_)
                | Stage::ToolStopped(_)
                | Stage::ReplyStopped(_) => {
                    settled.insert(&row.event);
                }
                Stage::ModelRequested | Stage::PluginRequested | Stage::Dispatching
                    if !settled.contains(&row.event) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn awake(&self, at: i64) -> bool {
        self.identity.controlled
            && !self.identity.sources.is_empty()
            && self.lifecycle() == Lifecycle::Active
            && !self.is_shadow()
            && self.subject.outbox.is_empty()
            && self.subject.pending.is_empty()
            && self.outstanding_topics() == 0
            && !self.busy(at)
    }

    fn admitted(
        &self,
        tx: &Transaction<'_>,
        permit: &Permit,
        binding: &str,
        at: i64,
    ) -> Result<bool> {
        let scope = &permit.scope;
        let access = self.source_access(scope)?;
        Ok(self.awake(at)
            && self.identity.sources.contains(permit)
            && access.mode == access::Mode::Active
            && access.version == permit.source_version
            && self.subject.external_profile(scope).is_some()
            && self.personality(scope)?.binding_sha256.as_deref() == Some(binding)
            && !editor::locked(tx, scope, at)?)
    }

    fn propose(
        &self,
        permit: &Permit,
        binding: &str,
        at: i64,
    ) -> Result<(Attempt, Option<Proposal>)> {
        let rows = self.subject.life_rows(None);
        let ids = cohort(rows.iter().copied(), permit, at);
        let roots = if ids.len() > LIMIT {
            vec![]
        } else {
            sources::resolve(&self.subject, &permit.scope, &ids, at)?
        };
        let life = self.birth().life_id;
        let mut a = assess(life, &roots, at, &self.identity.history)?;
        if ids.len() > LIMIT {
            a.reason = Reason::InvalidEvidence;
        }
        let attempt = Attempt {
            scope: permit.scope.clone(),
            at,
            key: archive::digest(&(permit.revision, &roots))?,
            support: a.support.len(),
            counter: a.counter.len(),
            novel: a.novel.len(),
            reason: a.reason,
        };
        if a.reason != Reason::Eligible {
            return Ok((attempt, None));
        }
        let mut p = Proposal {
            life,
            anchor: rows.last().ok_or(StoreError::Stale)?.0.id.clone(),
            policy: policy::POLICY_VERSION.into(),
            feature: neural::FEATURE_SCHEMA.into(),
            id: String::new(),
            at,
            watermark: self.revision,
            permit: permit.clone(),
            binding: binding.to_owned(),
            assessment: a,
            roots,
        };
        p.id = p.key()?;
        Ok((attempt, Some(p)))
    }

    fn valid_candidate(
        &self,
        tx: &Transaction<'_>,
        p: &Proposal,
        binding: &str,
        now: i64,
    ) -> Result<bool> {
        Ok(self.identity.pending.as_ref() == Some(p)
            && self.birth().life_id == p.life
            && p.watermark.checked_add(1) == Some(self.revision)
            && (0..=MAX_PREPARATION_MS).contains(&now.saturating_sub(p.at))
            && self.admitted(tx, &p.permit, binding, now)?
            && p.verified(
                self,
                &self.subject.life_rows(None),
                &self.identity.history,
                binding,
            )?)
    }
}

impl Ledger {
    pub(super) fn begin_reflection(
        &mut self,
        bundle: &Bundle,
        start: usize,
        clock: &impl Clock,
    ) -> Result<Work> {
        let binding = &bundle.descriptor.binding_sha256;
        self.change(clock, PREPARE, |tx, s, at| {
            if !s.awake(at) {
                return Ok((Work::Stop(Maintenance::Idle), false));
            }
            if let Some(p) = &s.identity.pending {
                if s.valid_candidate(tx, p, binding, at)? {
                    // Resume precisely the same unpublished frame after a crash.
                    return Ok((Work::Run(Box::new(p.clone())), false));
                }
            }
            let changed = s.identity.pending.take().is_some();
            for offset in 0..s.identity.sources.len() {
                let i = start.wrapping_add(offset) % s.identity.sources.len();
                let permit = &s.identity.sources[i];
                if !s.admitted(tx, permit, binding, at)? {
                    continue;
                }
                let (check, candidate) = s.propose(permit, binding, at)?;
                if s.identity
                    .decisions
                    .iter()
                    .any(|a| a.scope == check.scope && a.key == check.key)
                {
                    continue;
                }
                if let Some(p) = candidate {
                    if p.cap() > bundle.core.model().config().caps_max.identity {
                        return Err(StoreError::Budget("identity cap"));
                    }
                    if let Some(b) = &mut s.attention {
                        b.start_background(at)?;
                    }
                    s.identity.pending = Some(p.clone());
                    return Ok((Work::Run(Box::new(p)), true));
                }
                let reason = check.reason;
                s.identity.decisions.retain(|a| a.scope != check.scope);
                s.identity.decisions.push(check);
                return Ok((Work::Stop(Maintenance::Skipped { reason }), true));
            }
            Ok((Work::Stop(Maintenance::Idle), changed))
        })
    }

    /// The caller chooses only the rotation offset for this background wake.
    /// No ordinary observation, consolidation, model tool or editor calls it.
    pub fn maintain_identity(
        &mut self,
        bundle: &Bundle,
        start: usize,
        clock: &impl Clock,
    ) -> Result<Maintenance> {
        if !self.snapshot()?.awake(clock.now()) {
            return Ok(Maintenance::Idle);
        }
        let p = match self.begin_reflection(bundle, start, clock)? {
            Work::Stop(outcome) => return Ok(outcome),
            Work::Run(p) => *p,
        };
        let computed = self.compute_transition(bundle, &p);
        match computed {
            Ok((out, elapsed)) => self.publish_transition(&p, out, elapsed, clock),
            Err(err) => {
                // Release only our reservation. A concurrent change already
                // cancels it. Never charge the identity budget on failure.
                self.change(clock, "identity_discard", |_, s, _| {
                    let ours = s.identity.pending.as_ref() == Some(&p);
                    if ours {
                        s.identity.pending = None;
                    }
                    Ok(((), ours))
                })?;
                Err(err)
            }
        }
    }

    pub(super) fn compute_transition(
        &self,
        bundle: &Bundle,
        p: &Proposal,
    ) -> Result<(neural::Outcome, u64)> {
        let started = Instant::now();
        let state = self.snapshot()?;
        if state.identity.pending.as_ref() != Some(p)
            || p.binding != bundle.descriptor.binding_sha256
        {
            return Err(StoreError::Stale);
        }
        let scope = &p.permit.scope;
        let events = observations(&state);
        let mut frames = state.identity_frames(&events)?;
        frames.push(p.frame(state.revision + 1)?);
        let settings = state.personality(scope)?;
        let prior = load_checkpoint(&self.connection, &settings, &events)?;
        let initial = state.initial_persona(&bundle.descriptor.binding_sha256)?;
        let outcome = neural::advance(bundle, scope, &events, &frames, prior.as_deref(), &initial)
            .map_err(|_| Error::Model("independent personality reflection failed".into()))?;
        if outcome.checkpoint.is_empty() {
            return Err(StoreError::Budget("identity checkpoint"));
        }
        Ok((outcome, started.elapsed().as_millis() as u64))
    }

    pub(super) fn publish_transition(
        &mut self,
        p: &Proposal,
        out: neural::Outcome,
        elapsed: u64,
        clock: &impl Clock,
    ) -> Result<Maintenance> {
        let receipt = out
            .transitions
            .last()
            .filter(|r| r.id == p.id && r.caps[1] == p.cap() && r.identity_delta_l2.is_finite())
            .ok_or(StoreError::Stale)?;
        self.change(clock, COMMIT, |tx, s, now| {
            if !s.valid_candidate(tx, p, &p.binding, now)? {
                return Err(StoreError::Stale);
            }
            let revision = s.revision + 1;
            let cap_ppm = p.assessment.cap_ppm;
            let applied = Applied {
                proposal: p.clone(),
                before: receipt.before_sha256.clone(),
                after: receipt.after_sha256.clone(),
                caps_bits: receipt.caps.map(f32::to_bits),
                dt_bits: receipt.dt_seconds.to_bits(),
                delta_bits: receipt.identity_delta_l2.to_bits(),
            };
            let entry = Entry {
                revision,
                charge: Charge {
                    at_ms: p.at,
                    cap_ppm,
                },
                spent: p.spent()?,
                applied: Some(applied),
            };
            let settings = s.personality(&p.permit.scope)?;
            if out.readout.observations != settings.observations {
                return Err(StoreError::Stale);
            }
            save_checkpoint(
                tx,
                &settings,
                &p.anchor,
                settings.observations,
                &out.checkpoint,
            )?;
            if let Some(b) = &mut s.attention {
                b.finish_background(p.at, elapsed);
            }
            s.identity.pending = None;
            s.identity.decisions.retain(|c| c.scope != p.permit.scope);
            s.identity.history.push(entry);
            s.identity.version = revision;
            Ok((Maintenance::Committed { revision, cap_ppm }, true))
        })
    }
}

fn observations(s: &Snapshot) -> Vec<PersonalityEvent> {
    s.subject
        .life_rows(None)
        .into_iter()
        .map(PersonalityEvent::from_observation)
        .collect()
}

/// Inspection is metadata-only. The six tensors live solely for the duration
/// of the internal callback and are never serialized by the operator API.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SignalInfo {
    pub schema: &'static str,
    pub status: &'static str,
    pub watermark: i64,
    pub identity_version: i64,
    pub policy: String,
    pub mask: [bool; 6],
    pub widths: [usize; 6],
    pub last_reflection: Option<i64>,
    pub dependencies: Option<String>,
}

impl Ledger {
    pub fn identity_signals(&self, bundle: &Bundle, scope: &Scope) -> Result<SignalInfo> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let events = observations(&state);
        state.with_identity_signals(&tx, bundle, scope, &events, |signals| SignalInfo {
            schema: signals.schema,
            status: match signals.access.status {
                neural::Status::Newborn => "newborn",
                neural::Status::Controlled => "controlled",
                neural::Status::Frozen => "frozen",
                neural::Status::Rebuilding => "rebuilding",
                neural::Status::Unavailable => "unavailable",
            },
            watermark: signals.access.watermark,
            identity_version: signals.access.identity_version,
            policy: signals.access.policy_version.to_owned(),
            mask: signals.mask,
            widths: signals.tokens.map(|t| t.map_or(0, <[f32]>::len)),
            last_reflection: signals.last_reflection_revision,
            dependencies: signals.dependencies_sha256.map(str::to_owned),
        })
    }
}

impl Snapshot {
    /// Both local inspection and ranking require the exact committed Life
    /// prefix. A partial conversation view is never a personality lease.
    pub(in crate::store) fn signal_access(
        &self,
        settings: &personality::PersonalitySettings,
        bundle: &Bundle,
        scope: &Scope,
        events: &[PersonalityEvent],
        frames: &[neural::Reflection],
        planning: Option<&str>,
    ) -> Result<neural::Access<'static>> {
        use neural::Status;
        // An admitted request may read its own tentative last frame only.
        // Operator inspection must use the exact committed prefix.
        let current = planning.is_some_and(|id| {
            self.needs_plan(id)
                && events.last().is_some_and(|last| last.id == id)
                && self.trace().iter().any(|row| {
                    row.event == id
                        && row.stage == crate::Stage::Observed
                        && !row.reviewed
                        && !row.receive_only
                })
        });
        let authorized = self.active().is_ok()
            && self.source_access(scope)?.mode == access::Mode::Active
            && self.subject.external_profile(scope).is_some()
            && settings.life == self.birth().life_id
            && settings.binding_sha256.as_ref() == Some(&bundle.descriptor.binding_sha256)
            && events.len() == settings.observations + usize::from(current);
        let status = if !authorized {
            Status::Unavailable
        } else if events.is_empty()
            && !self
                .initial_persona(&bundle.descriptor.binding_sha256)?
                .present()
        {
            Status::Newborn
        } else if !frames.is_empty() && self.identity.controlled {
            Status::Controlled
        } else {
            Status::Frozen
        };
        Ok(neural::Access {
            watermark: self.revision,
            identity_version: self.identity.version,
            policy_version: policy::POLICY_VERSION,
            status,
        })
    }

    pub(in crate::store) fn with_identity_signals<T>(
        &self,
        db: &Connection,
        bundle: &Bundle,
        scope: &Scope,
        events: &[PersonalityEvent],
        read: impl FnOnce(neural::Signals<'_>) -> T,
    ) -> Result<T> {
        use neural::Status;
        let settings = self.personality(scope)?;
        let frames = self.identity_frames(events)?;
        let mut access = self.signal_access(&settings, bundle, scope, events, &frames, None)?;
        let initial = self.initial_persona(&bundle.descriptor.binding_sha256)?;
        let bytes = if matches!(access.status, Status::Controlled | Status::Frozen) {
            let cache = load_checkpoint(db, &settings, events)?;
            if cache.is_none() {
                access.status = Status::Rebuilding;
            }
            cache
        } else {
            None
        };
        neural::with_signals(
            (bundle, &initial),
            scope,
            events,
            &frames,
            bytes.as_deref(),
            access,
            read,
        )
        .map_err(|_| StoreError::Format)
    }
}
