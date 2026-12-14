use super::*;
use participation::Reason;

impl Snapshot {
    /// Record the revision of the latest inbound turn, never a copy of it.
    /// A command or another question also ends an earlier idle opportunity.
    pub(in crate::store) fn observe_initiative_input(&mut self, cursor: usize) {
        if self.initiative.permissions.is_empty() {
            return;
        }
        let row = &self.subject.trace[cursor];
        let Some(event) = self.event(&row.event) else {
            return;
        };
        if !matches!(
            event.kind,
            EventKind::Message { .. }
                | EventKind::Chat
                | EventKind::Question { .. }
                | EventKind::FollowUp { .. }
                | EventKind::Answer { .. }
        ) {
            return;
        }
        let scope = &event.scope;
        let Some(index) = self
            .initiative
            .permissions
            .iter()
            .position(|p| p.scope == *scope)
        else {
            return;
        };
        let input = (self.initiative.policy.enabled()
            && personality::ordinary_message(event)
            && self.subject.grant(scope).is_some_and(|g| g.can_send)
            && self.subject.external_profile(scope).is_some()
            && self.participation.timers_allowed(scope, row.at)
            && !self.subject.social.holds.contains_key(&row.event)
            && !self.subject.social.superseded.contains_key(&row.event))
        .then(|| Input {
            revision: self.revision + 1,
            participation: self.participation.initiative_revision(scope),
            model: self.subject.model_version(scope),
            personality: self.subject.personality_version(scope),
            learning: self.subject.learning_version(),
            claimed: false,
        });
        let menu = self.offered_commitments(event, row.at, input.is_some());
        self.initiative.permissions[index].input = input;
        self.subject.trace[cursor].commitments = menu;
        if let Some(input) = input {
            self.subject.trace[cursor].initiative_revision = input.revision;
        } else {
            self.subject.trace[cursor].follow_up_seconds = None;
        }
    }

    pub(super) fn source_current(&self, scope: &Scope, input: Input) -> bool {
        input.participation == self.participation.initiative_revision(scope)
            && input.model == self.subject.model_version(scope)
            && input.personality == self.subject.personality_version(scope)
            && input.learning == self.subject.learning_version()
    }

    fn candidate(&self, scope: &Scope, input: Input) -> Option<Candidate> {
        let trace = self.trace();
        let profile = self.subject.external_profile(scope)?;
        let index = trace.iter().rposition(|r| {
            r.stage == Stage::Observed
                && r.initiative_revision == input.revision
                && self
                    .event(&r.event)
                    .is_some_and(|e| e.scope == *scope && personality::ordinary_message(e))
        })?;
        let anchor = &trace[index].event;
        let transcript = crate::dialogue::Transcript::new(&self.subject, scope, None);
        if !transcript.has_source(anchor)
            || self.subject.events.values().any(|e| {
                e.scope == *scope
                    && matches!(&e.kind,EventKind::Answer{question} if question == anchor)
            })
        {
            return None;
        }
        let mut rows = trace[index + 1..].iter().filter(|r| r.event == *anchor);
        let decision = rows.find(|row| matches!(row.stage, Stage::Decision { .. }))?;
        let Stage::Decision {
            choice,
            model_call: Some(call),
            ..
        } = &decision.stage
        else {
            return None;
        };
        if decision.outdated_picture
            || (decision.topic.is_some() && !transcript.has_topic(anchor))
            || call.profile != profile.name
            || call.provider != profile.provider
            || call.requested_model != profile.model
        {
            return None;
        }
        let policy = self.initiative.policy;
        let (reason, base, seconds) = match choice {
            Choice::Wait => (
                InitiativeKind::FollowUp,
                decision.at,
                policy.follow_up_seconds,
            ),
            Choice::Silence => (InitiativeKind::Opening, decision.at, policy.opening_seconds),
            Choice::Reply(_)
                if transcript.contains(&LineRef {
                    event: anchor.clone(),
                    from_subject: true,
                }) =>
            {
                let receipt =
                    rows.find(|r| matches!(r.stage, Stage::Receipt(Receipt::Delivered(_))))?;
                (InitiativeKind::Opening, receipt.at, policy.opening_seconds)
            }
            _ => return None,
        };
        if seconds == 0 {
            return None;
        }
        let due_at = base.checked_add(i64::from(seconds) * 1000)?;
        let expires_at = due_at.checked_add(i64::from(policy.window_seconds) * 1000)?;
        Some(Candidate {
            key: None,
            anchor: anchor.clone(),
            reason,
            due_at,
            expires_at,
        })
    }

    fn pace_block(
        &self,
        scope: &Scope,
        at: i64,
        current: Option<&str>,
    ) -> Result<Option<&'static str>> {
        let status = self.unsolicited_status(scope, at, current)?;
        Ok(status.reason.map(|reason| match reason {
            Reason::Paused => "paused",
            Reason::GroupSilent => "group_silent",
            Reason::MentionsOnly => "mentions_only",
            Reason::QuietHours => "quiet_hours",
            Reason::Cooldown => "cooldown",
            Reason::DailyLimit => "group_daily_limit",
            Reason::SendDenied => "send_denied",
            Reason::SettingsChanged | Reason::Continued => "settings_changed",
        }))
    }

    pub(super) fn initiative_status(
        &self,
        db: &Connection,
        scope: &Scope,
        at: i64,
    ) -> Result<View> {
        let grant = self.subject.grant(scope).ok_or(Error::Scope)?;
        let control = &self.initiative;
        let permission = control.permission(scope);
        let mut view = View {
            life: self.birth().life_id,
            version: control.version,
            policy: control.policy,
            authorized: self.initiative_authorized(scope),
            used_today: control.used_today(at),
            candidate: None,
            commitments: Vec::new(),
            blocked: None,
        };
        let unavailable = if self.shadow || self.lifecycle != Lifecycle::Active {
            Some("inactive")
        } else if !grant.can_send {
            Some("send_denied")
        } else if !control.policy.enabled() {
            Some("disabled")
        } else if permission.is_none() {
            Some("unauthorized")
        } else if self.subject.external_profile(scope).is_none() {
            Some("no_model")
        } else {
            None
        };
        if let Some(code) = unavailable {
            view.blocked = Some(code.into());
            return Ok(view);
        }
        let input = permission.and_then(|p| p.input);
        let candidate = input
            .filter(|i| !i.claimed && self.source_current(scope, *i))
            .and_then(|i| self.candidate(scope, i));
        let expired = candidate.as_ref().is_some_and(|c| at >= c.expires_at);
        view.commitments = self.scheduled_items(scope, at);
        view.candidate = view
            .commitments
            .iter()
            .filter_map(ScheduledItem::candidate)
            .chain(candidate.filter(|_| !expired))
            .min_by_key(|c| c.due_at);
        let blocked = if editor::locked(db, scope, at)? {
            Some("research_locked")
        } else if let Some(reason) = self.pace_block(scope, at, None)? {
            Some(reason)
        } else if view.used_today >= control.policy.daily_limit {
            Some("daily_limit")
        } else if let Some(c) = &view.candidate {
            (at < c.due_at).then_some("not_due")
        } else if input.is_some_and(|i| i.claimed) {
            Some("claimed")
        } else if input.is_some_and(|i| !self.source_current(scope, i)) {
            Some("settings_changed")
        } else if expired {
            Some("expired")
        } else {
            Some("no_candidate")
        };
        view.blocked = blocked.map(str::to_owned);
        Ok(view)
    }

    /// Check the claimed opportunity against the current life and the
    /// exact originally authorized source. The store also checks its SQL
    /// repair lock when reserving a model call and delivering the reply.
    pub fn initiative_valid(&self, id: &str, at: i64) -> bool {
        let Some(event) = self.event(id) else {
            return false;
        };
        let EventKind::Initiative {
            anchor,
            reason,
            deadline,
        } = &event.kind
        else {
            return true;
        };
        let scope = &event.scope;
        if !self.initiative_enabled()
            || at >= *deadline
            || !self.subject.grant(scope).is_some_and(|g| g.can_send)
        {
            return false;
        }
        if *reason == InitiativeKind::Commitment {
            return self.commitment_valid(event, anchor, *deadline, at)
                && matches!(self.pace_block(scope, at, Some(id)), Ok(None));
        }
        let Some(input) = self.initiative.permission(scope).and_then(|p| p.input) else {
            return false;
        };
        input.claimed
            && self.source_current(scope, input)
            // UTC accounting is fixed at claim. A day boundary does not
            // shorten the original deadline of an in-flight turn.
            && self.trace().iter().rev().any(|row| {
                row.event == id
                    && row.stage == Stage::Observed
                    && row.initiative_revision == input.revision
                    && row.at <= at
            })
            && self.candidate(scope, input).is_some_and(|c| {
                c.anchor == *anchor
                    && c.reason == *reason
                    && c.due_at <= at
                    && c.expires_at == *deadline
            })
            && matches!(self.pace_block(scope, at, Some(id)), Ok(None))
    }
}
