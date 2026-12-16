//! Operators control consent. All proposals originate in a maintenance wake.
use super::*;

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Mode { controlled: bool },
    Source { scope: Scope, enabled: bool },
    Revoke { revision: i64 },
}

#[derive(Serialize)]
pub struct IdentityView {
    life: LifeId,
    token: String,
    policy: &'static str,
    version: i64,
    controlled: bool,
    ready: bool,
    preparing: bool,
    sources: Vec<SourceView>,
    history: Vec<Record>,
    #[serde(rename = "last_checks")]
    checks: Vec<Attempt>,
    applied: usize,
    day_ppm: u32,
    month_ppm: u32,
}

#[derive(Serialize)]
struct SourceView {
    scope: Scope,
    available: bool,
    enabled: bool,
    after_ms: Option<i64>,
    prior: usize,
}

#[derive(Serialize)]
struct Record {
    revision: i64,
    at: i64,
    cap_ppm: u32,
    effect: Option<Effect>,
}

#[derive(Serialize)]
struct Effect {
    id: String,
    scope: Scope,
    proposition: Option<Choice>,
    evidence: Vec<String>,
    counter: Vec<String>,
    novel: usize,
    actual_delta: f64,
    binding: String,
    feature: String,
    previous: String,
    result: String,
    authority_revision: i64,
    watermark: i64,
}

impl From<&Entry> for Record {
    fn from(entry: &Entry) -> Self {
        Self {
            revision: entry.revision,
            at: entry.charge.at_ms,
            cap_ppm: entry.charge.cap_ppm,
            effect: entry.applied.as_ref().map(|a| {
                let p = &a.proposal;
                Effect {
                    id: p.id.clone(),
                    scope: p.permit.scope.clone(),
                    proposition: p.assessment.proposition,
                    evidence: p.assessment.support.clone(),
                    counter: p.assessment.counter.clone(),
                    novel: p.assessment.novel.len(),
                    actual_delta: f64::from_bits(a.delta_bits),
                    binding: p.binding.clone(),
                    feature: p.feature.clone(),
                    previous: a.before.clone(),
                    result: a.after.clone(),
                    authority_revision: p.permit.revision,
                    watermark: p.watermark,
                }
            }),
        }
    }
}

impl Snapshot {
    /// Once the identity journal is in use, its persistent transition path
    /// keeps a deterministic CPU reduction order across hosts.
    pub fn identity_replay_required(&self) -> bool {
        self.identity.controlled || !self.identity.history.is_empty()
    }

    pub(super) fn identity_token(&self) -> Result<String> {
        archive::digest(&(
            self.birth().life_id,
            &self.subject.personality,
            self.identity.version,
            self.grants(),
            &self.access,
            self.global_model_binding(),
        ))
    }

    /// The caller authenticates a life operator. No observation text, private
    /// model output, fingerprinted source text or state vector is returned.
    pub fn identity_view(&self, clock: &impl Clock) -> Result<IdentityView> {
        if self.is_shadow() || self.lifecycle() == Lifecycle::Terminated {
            return Err(Error::Scope.into());
        }
        let now = clock.now().max(self.committed_at);
        let j = &self.identity;
        let mut sources = Vec::new();
        for g in self.grants() {
            let permit = j.sources.iter().find(|p| p.scope == g.scope);
            sources.push(SourceView {
                scope: g.scope.clone(),
                available: self.source_access(&g.scope)?.mode == access::Mode::Active,
                enabled: permit.is_some(),
                after_ms: permit.map(|p| p.after_ms),
                prior: j
                    .history
                    .iter()
                    .filter_map(|e| e.applied.as_ref())
                    .filter(|a| a.proposal.permit.scope == g.scope)
                    .count(),
            });
        }
        let usage = |window| {
            j.charges()
                .filter(|c| now.saturating_sub(c.at_ms) < window)
                .fold(0_u32, |used, c| used.saturating_add(c.cap_ppm))
        };
        Ok(IdentityView {
            life: self.birth().life_id,
            token: self.identity_token()?,
            policy: policy::POLICY_VERSION,
            version: j.version,
            controlled: j.controlled,
            ready: cfg!(feature = "ethos5m")
                && self.lifecycle == Lifecycle::Active
                && self.grants().iter().any(|g| {
                    self.subject.personality_enabled(&g.scope)
                        && self.subject.external_profile(&g.scope).is_some()
                }),
            preparing: j.pending.is_some(),
            sources,
            history: j.history.iter().rev().take(100).map(Record::from).collect(),
            checks: j.decisions.clone(),
            applied: j.active(),
            day_ppm: usage(DAY),
            month_ppm: usage(30 * DAY),
        })
    }
}

impl Ledger {
    pub fn set_identity(
        &mut self,
        who: &editor::EditorIdentity,
        token: &str,
        action: Action,
        clock: &impl Clock,
    ) -> Result<()> {
        self.change(clock, SETTINGS, |tx, s, at| {
            s.active()?;
            editor::life_operator(tx, s, who, at)?;
            if token != s.identity_token()? {
                return Err(StoreError::Stale);
            }
            let revision = s.revision.checked_add(1).ok_or(StoreError::Stale)?;
            match action {
                Action::Mode { controlled } => {
                    if controlled == s.identity.controlled {
                        return Ok(((), false));
                    }
                    if controlled && !s.identity_view(clock)?.ready {
                        return Err(Error::Scope.into());
                    }
                    // Activity during a freeze cannot be backfilled on resume.
                    if controlled {
                        // Canonical identity replay always uses CPU projections.
                        // A pre-enrollment accelerator checkpoint may have a
                        // different floating-point reduction order.
                        if s.identity.history.is_empty() {
                            tx.execute("DELETE FROM personality_cache", [])?;
                        }
                        for permit in &mut s.identity.sources {
                            permit.after_ms = at;
                            permit.revision = revision;
                        }
                    }
                    s.identity.controlled = controlled;
                }
                Action::Source { scope, enabled } => {
                    let grant = s.source_access(&scope)?;
                    if enabled {
                        if !s.identity.controlled
                            || grant.mode != access::Mode::Active
                            || !s.subject.personality_enabled(&scope)
                            || s.subject.external_profile(&scope).is_none()
                        {
                            return Err(Error::Scope.into());
                        }
                        if s.identity.sources.iter().any(|p| p.scope == scope) {
                            return Ok(((), false));
                        }
                        s.identity.sources.push(Permit {
                            scope,
                            revision,
                            source_version: grant.version,
                            after_ms: at,
                        });
                    } else {
                        s.identity.sources.retain(|p| p.scope != scope);
                        s.identity.invalidate(|p| p.permit.scope == scope);
                    }
                }
                Action::Revoke { revision: target } => {
                    let entry = s
                        .identity
                        .history
                        .iter_mut()
                        .find(|e| e.revision == target)
                        .ok_or(StoreError::Stale)?;
                    if entry.applied.take().is_none() {
                        return Ok(((), false));
                    }
                }
            }
            s.identity.version = revision;
            s.identity.pending = None;
            s.identity.decisions.clear();
            Ok(((), true))
        })
    }
}
