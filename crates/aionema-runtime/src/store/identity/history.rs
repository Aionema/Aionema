//! Validate the proof against the exact, still eligible observation prefix.
//! Rebuilding never invokes a provider, tool, timer or delivery adapter.
use super::*;

fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

impl Proposal {
    pub(super) fn verified(
        &self,
        s: &Snapshot,
        rows: &[(&Event, i64)],
        prior: &[Entry],
        binding: &str,
    ) -> Result<bool> {
        if self.life != s.birth().life_id
            || !self.permit.scope.is_complete()
            || self.permit.revision <= 0
            || self.permit.revision > self.watermark
            || self.permit.source_version < 0
            || self.permit.after_ms < s.birth().at
            || self.permit.after_ms >= self.at
            || self.policy != policy::POLICY_VERSION
            || self.feature != FEATURE
            || self.binding != binding
            || self.id != self.key()?
            || !hash(binding)
            || self.roots.is_empty()
            || self.roots.len() > LIMIT
            || self.assessment.reason != Reason::Eligible
            || self.assessment.cap_ppm == 0
        {
            return Ok(false);
        }
        let Some(k) = rows.iter().position(|(e, _)| e.id == self.anchor) else {
            return Ok(false);
        };
        if rows[k].1 > self.at || rows.get(k + 1).is_some_and(|(_, at)| *at < self.at) {
            return Ok(false);
        }
        let ids = cohort(rows[..=k].iter().copied(), &self.permit, self.at);
        if ids.len() > LIMIT {
            return Ok(false);
        }
        let roots = sources::resolve(&s.subject, &self.permit.scope, &ids, self.at)?;
        Ok(self.roots == roots && self.assessment == assess(self.life, &roots, self.at, prior)?)
    }
}

impl Entry {
    fn valid(
        &self,
        s: &Snapshot,
        rows: &[(&Event, i64)],
        prior: &[Entry],
        binding: &str,
    ) -> Result<bool> {
        let Some(a) = &self.applied else {
            return Ok(true);
        };
        let p = &a.proposal;
        let delta = f64::from_bits(a.delta_bits);
        let caps = a.caps_bits.map(f32::from_bits);
        Ok(self.revision == p.watermark.checked_add(2).unwrap_or(-1)
            && p.at == self.charge.at_ms
            && p.assessment.cap_ppm == self.charge.cap_ppm
            && caps[1] == p.cap()
            && caps.iter().all(|v| v.is_finite() && *v >= 0.)
            && hash(&a.before)
            && hash(&a.after)
            && delta.is_finite()
            && delta >= 0.
            && delta <= (2. * f64::from(p.cap()) + f64::from(f32::EPSILON)) * 192_f64.sqrt()
            && f32::from_bits(a.dt_bits).is_finite()
            && f32::from_bits(a.dt_bits) >= 0.
            && self.spent == p.spent()?
            && p.verified(s, rows, prior, binding)?)
    }
}

fn trajectory(s: &Snapshot) -> (Vec<(&Event, i64)>, Option<&str>) {
    if let Some(pending) = s.subject.continuation.as_ref() {
        return pending.inputs(&s.subject);
    }
    let binding = s
        .subject
        .personality
        .as_ref()
        .and_then(|p| p.binding_sha256.as_deref());
    (s.subject.life_rows(None), binding)
}

impl Snapshot {
    fn invalid_effects(&self) -> Result<Vec<usize>> {
        let mut invalid = vec![];
        if self.identity.active() == 0 {
            return Ok(invalid);
        }
        let (rows, binding) = trajectory(self);
        for (i, e) in self.identity.history.iter().enumerate() {
            if e.applied.is_some()
                && !e.valid(
                    self,
                    &rows,
                    &self.identity.history[..i],
                    binding.unwrap_or(""),
                )?
            {
                invalid.push(i);
            }
        }
        Ok(invalid)
    }

    /// The archive contains replay authority for no future action. Accepted
    /// reflections are inert until the owner resumes the reviewed trajectory.
    pub(in crate::store) fn portable_identity(&mut self) -> Result<()> {
        self.identity.isolate();
        if self.subject.continuation.is_none() {
            self.identity.invalidate(|_| true);
        } else {
            for i in self.invalid_effects()? {
                self.identity.history[i].applied = None
            }
        }
        Ok(())
    }

    pub(in crate::store) fn verify_portable_identity(&self, db: &Connection) -> Result<()> {
        let j = &self.identity;
        if j.controlled
            || j.pending.is_some()
            || !j.sources.is_empty()
            || !j.decisions.is_empty()
            || j.epoch < 0
            || j.epoch > j.version
            || j.version < 0
            || j.version > self.revision
            || self.shadow && !j.empty()
            || !self.invalid_effects()?.is_empty()
        {
            return Err(StoreError::Format);
        }
        let mut previous = 0;
        let mut spent = BTreeSet::new();
        for (i, e) in j.history.iter().enumerate() {
            let at = e.charge.at_ms;
            let quota = |window: i64| {
                j.history[..=i]
                    .iter()
                    .rev()
                    .take_while(|d| at.saturating_sub(d.charge.at_ms) < window)
                    .map(|d| u64::from(d.charge.cap_ppm))
                    .sum::<u64>()
            };
            if e.revision.saturating_sub(previous) <= 1
                || e.revision > j.version
                || at > self.committed_at
                || e.spent.is_empty()
                || e.spent.len() > LIMIT
                || !e.spent.iter().all(|k| hash(k) && spent.insert(k))
                || !(1..=500).contains(&e.charge.cap_ppm)
                || quota(DAY) > 1000
                || quota(30 * DAY) > 5000
                || !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM journal a JOIN journal b
                    ON a.revision=b.revision-1 WHERE b.revision=?1 AND a.operation=?2
                    AND b.operation=?3 AND a.at=?4 AND b.at>=a.at)",
                    params![e.revision, PREPARE, COMMIT, at],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(StoreError::Format);
            }
            if let Some(effect) = &e.applied {
                let p = &effect.proposal.permit;
                if !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM journal WHERE revision=?1
                    AND operation=?2 AND at=?3)",
                    params![p.revision, SETTINGS, p.after_ms],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(StoreError::Format);
                }
            }
            previous = e.revision;
        }
        let count: i64 = db.query_row(
            "SELECT count(*) FROM journal WHERE operation=?1 AND revision<=?2",
            params![COMMIT, self.revision],
            |r| r.get(0),
        )?;
        if count != j.history.len() as i64 {
            return Err(StoreError::Format);
        }
        Ok(())
    }

    pub(in crate::store) fn revoke_room_identity(&mut self, scope: &Scope) {
        if self.identity.empty() {
            return;
        }
        self.identity.sources.retain(|p| p.scope != *scope);
        self.identity.invalidate(|p| p.permit.scope == *scope);
        self.identity.version = self.revision + 1;
    }

    pub(in crate::store) fn reconcile_identity(
        &mut self,
        tx: &Transaction<'_>,
        operation: &str,
        room: Option<&Scope>,
        old_count: usize,
        at: i64,
    ) -> Result<()> {
        if self.identity.empty() {
            return Ok(());
        }
        // Any intervening life edit supersedes an uncommitted proposal.
        if operation != PREPARE {
            self.identity.pending = None;
        }
        if self.lifecycle == Lifecycle::Terminated {
            self.identity.invalidate(|_| true);
            self.identity.sources.clear();
            self.identity.controlled = false;
        } else if operation == access::OPERATION {
            if let Some(scope) = room.filter(|scope| {
                !self
                    .source_access(scope)
                    .is_ok_and(|a| a.mode == access::Mode::Active)
            }) {
                self.revoke_room_identity(scope);
            }
        }
        if matches!(
            operation,
            "observe"
                | "chat_observe"
                | "chat_recall"
                | "erase_evidence"
                | "catalog_repair"
                | "review_archive_entry"
                | "import_archive"
                | "knowledge_revocation"
                | "picture_edit"
                | "picture_repair"
                | personality::OPERATION
        ) {
            let append_only = matches!(operation, "observe" | "chat_observe")
                && self
                    .trace()
                    .iter()
                    .rev()
                    .find(|r| r.stage == crate::Stage::Observed)
                    .and_then(|r| self.event(&r.event))
                    .is_some_and(|e| {
                        matches!(e.kind, crate::EventKind::Message { .. })
                            && !self.subject.social.holds.values().any(|id| id == &e.id)
                            && !self
                                .subject
                                .social
                                .superseded
                                .values()
                                .any(|id| id == &e.id)
                    });
            if !append_only {
                self.identity
                    .decisions
                    .retain(|d| room.is_some_and(|scope| *scope != d.scope));
                for i in self.invalid_effects()? {
                    self.identity.history[i].applied = None;
                }
            }
        }
        if self.identity.active() != old_count {
            self.identity.epoch = self.revision + 1;
        }
        if self.identity.active() < old_count {
            self.identity.version = self.revision + 1;
            self.identity.pending = None;
            self.identity.decisions.clear();
            self.invalidate_initiatives(None);
            // Preserve delivered actions as facts. All still-pending drafts,
            // diagnostics and mixed checkpoints lose their authority now.
            let scopes: Vec<_> = self
                .subject
                .outbox
                .values()
                .map(|q| q.action.scope.clone())
                .collect();
            for scope in scopes {
                self.cancel_room_outbox(&scope, at);
            }
            tx.execute_batch(
                "DELETE FROM personality_cache;
                DELETE FROM personality_trials;
                DELETE FROM operator_turns;
                DELETE FROM lm_reads;",
            )?;
            self.retire_identity_checkpoints(tx)?;
        }
        Ok(())
    }

    fn retire_identity_checkpoints(&self, tx: &Transaction<'_>) -> Result<()> {
        let mut stmt=tx.prepare("SELECT revision,snapshot FROM checkpoints WHERE json_type(snapshot,'$.identity') IS NOT NULL")?;
        let mut delete = Vec::new();
        let live: BTreeSet<_> = self
            .identity
            .history
            .iter()
            .filter(|e| e.applied.is_some())
            .map(|e| e.revision)
            .collect();
        for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (rev, json) = row?;
            let old = Ledger::decode(&json)?;
            if old.identity.pending.is_some()
                || old
                    .identity
                    .history
                    .iter()
                    .any(|e| e.applied.is_some() && !live.contains(&e.revision))
            {
                delete.push(rev);
            }
        }
        drop(stmt);
        for revision in delete {
            tx.execute(
                "DELETE FROM research_sessions WHERE json_extract(spec,'$.checkpoint')=?1",
                [revision],
            )?;
            tx.execute("DELETE FROM checkpoints WHERE revision=?1", [revision])?;
        }
        Ok(())
    }
}
