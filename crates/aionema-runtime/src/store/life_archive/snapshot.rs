//! Check the same ownership and history invariants for the head and every checkpoint.
use super::*;
use crate::{EVENT_VERSION, EventKind, SourceKind, Stage};
mod cancellations;

pub(super) fn verify(db: &Connection, s: &Snapshot, head: &Snapshot) -> Result<()> {
    require(
        s.format == FORMAT
            && s.birth().version == 1
            && s.birth() == head.birth()
            && s.birth().at <= s.committed_at
            && s.revision > 0
            && s.revision <= head.revision
            && !s.birth().profile.name.trim().is_empty()
            && !s.birth().profile.source.trim().is_empty()
            && s.shadow == head.shadow
            && (!s.shadow || s.lifecycle == Lifecycle::Staged)
            && s.subject.gate == head.subject.gate
            && s.subject.grants.is_some()
            && s.subject.pending.is_empty()
            && s.subject.outbox.is_empty()
            && s.replyer.is_none()
            && s.subject.learner.is_none()
            && s.trace()
                .iter()
                .all(|row| row.learner.is_none() && row.observed_learner.is_none())
            && s.subject.personality.is_none()
            && s.subject.room_options.is_empty()
            && s.outstanding_topics() == 0
            && s.activity.lease_elapsed_ms == 0
            && s.activity.active_ms <= head.activity.active_ms
            && s.activity.active_ms < u64::MAX
            && !s.subject.social.legacy
            && s.subject
                .model_binding
                .as_ref()
                .is_none_or(|b| b.target.is_none() && b.version > 0)
            && s.subject.social.permissions.iter().all(|p| !p.allowed),
    )?;
    if s.shadow {
        require(
            s.subject.persona.is_none()
                && s.subject.model_binding.is_none()
                && s.attention.is_none()
                && s.trace().iter().all(|t| t.stage == Stage::Imported),
        )?;
    }
    if let Some(b) = s.budget()? {
        let known = |scope: &Scope| {
            s.grants().iter().any(|g| {
                let mut room = g.scope.clone();
                room.topic = None;
                room == *scope
            })
        };
        require(
            b.limits.batch_ms >= 0
                && b.limits.window_ms > 0
                && b.retained_bytes <= b.limits.retained_bytes
                && b.by_conversation
                    .iter()
                    .all(|r| known(&r.scope) && r.bytes <= b.limits.conversation_bytes)
                && b.by_conversation
                    .iter()
                    .try_fold(0_u64, |n, r| n.checked_add(r.bytes))
                    == Some(b.retained_bytes)
                && b.days.values().all(|d| {
                    d.calls < u64::MAX
                        && d.background_ms < u64::MAX
                        && d.groups.iter().all(|g| known(&g.scope))
                }),
        )?;
    }
    for grants in [s.grants(), s.birth().profile.grants.as_slice()] {
        let mut granted = BTreeSet::new();
        for grant in grants {
            require(
                grant.scope.is_complete()
                    && granted.insert(serde_json::to_string(&grant.scope)?)
                    && (!grant.can_send
                        || (!s.shadow
                            && grant.scope.platform == "console"
                            && head.subject.grant(&grant.scope).is_some_and(|g| g.can_send)))
                    && head.subject.grant(&grant.scope).is_some(),
            )?;
        }
    }
    validation::scopes(&serde_json::to_value(&s.subject)?, s.grants())?;
    s.verify_access(db, head)?;
    s.verify_participation(db, head)?;
    s.verify_initiative(db, head)?;
    s.verify_portable_identity(db)?;
    let (at, retired): (i64, bool) = db.query_row(
        "SELECT j.at,EXISTS(SELECT 1 FROM journal WHERE operation='terminate' AND revision<=?1)
        FROM journal j JOIN native_history h ON j.revision=h.revision WHERE j.revision=?1",
        [s.revision],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    require(at == s.committed_at && retired == (s.lifecycle == Lifecycle::Terminated))?;
    let explicit:String=db.query_row("SELECT operation FROM journal WHERE revision<=?1
        AND operation IN ('birth','register_continuation','activate','suspend','archive','terminate','sleep','rest')
        ORDER BY revision DESC LIMIT 1",[s.revision],|r|r.get(0))?;
    require(match explicit.as_str() {
        "birth" | "register_continuation" => s.lifecycle == Lifecycle::Staged,
        "activate" => matches!(
            s.lifecycle,
            Lifecycle::Active | Lifecycle::Resting | Lifecycle::Sleeping
        ),
        _ => s.lifecycle.operation() == explicit,
    })?;
    s.validate_persona()?;
    s.validate_prompts()?;
    events(db, s, head)?;
    memory(db, s, head)?;
    social(s)
}

fn events(db: &Connection, s: &Snapshot, head: &Snapshot) -> Result<()> {
    cancellations::verify(s)?;
    let plans: BTreeMap<_, _> = s
        .trace()
        .iter()
        .enumerate()
        .filter(|(_, r)| r.metered_review())
        .map(|(i, r)| (r.event.as_str(), i))
        .collect();
    let mut observed = BTreeSet::new();
    let mut attempts = BTreeSet::new();
    let mut positions: BTreeMap<(&str, bool), usize> = BTreeMap::new();
    let mut awakened = BTreeSet::new();
    let mut inputs = BTreeMap::new();
    let mut last = s.birth().at;
    for (index, row) in s.trace().iter().enumerate() {
        let e = s.event(&row.event).ok_or(StoreError::Format)?;
        let ordinary = personality::ordinary_message(e);
        let initiative = matches!(e.kind, EventKind::Initiative { .. });
        require(row.topic.is_some() == row.offered_topics.is_some())?;
        if let Some(zone) = row.observation_offset_minutes {
            require(ordinary && row.stage == Stage::Observed && (-720..=840).contains(&zone))?;
        }
        if row.reviewed {
            require(
                ordinary
                    && row.stage == Stage::Observed
                    && !row.receive_only
                    && plans.get(e.id.as_str()).is_some_and(|i| *i > index),
            )?;
        }
        if let Some(meaning) = &row.meaning {
            require(
                row.reviewed
                    && meaning.clone().checked(e).as_ref() == Some(meaning)
                    && (!meaning.privacy.private() || s.subject.social.holds.contains_key(&e.id)),
            )?;
        }
        if let Some(media) = &row.plugin_image {
            require(
                matches!(
                    row.stage,
                    Stage::Decision {
                        choice: crate::Choice::Reply(_),
                        model_call: None,
                        ..
                    }
                ) && matches!(e.kind, EventKind::Message { .. })
                    && crate::store::plugins::command(&e.text).is_some(),
            )?;
            require(media.bytes <= chat::MAX_MEDIA as u64)?;
            validation::media_ref(db, &e.scope, media)?;
        }
        if !row.target.is_default() {
            require(
                ordinary
                    && matches!(&row.stage,
                        Stage::Decision { choice, model_call: Some(_), .. } if choice.message().is_some()
                    ),
            )?;
            if let crate::ReplyTarget::Line(line) = &row.target {
                let target = s.event(&line.event).ok_or(StoreError::Format)?;
                let position = |event: &str, side| positions.get(&(event, side)).copied();
                let input = position(&e.id, false).ok_or(StoreError::Format)?;
                let prior = position(&line.event, line.from_subject).ok_or(StoreError::Format)?;
                let visible = row.context_evidence_count.unwrap_or(row.evidence.len());
                require(
                    target.scope == e.scope
                        && prior <= input
                        && row
                            .evidence
                            .iter()
                            .take(visible)
                            .any(|id| id == &line.event)
                        && if line.from_subject {
                            row.reply_evidence.contains(&line.event)
                        } else {
                            !s.trace()[prior].receive_only
                                && matches!(&target.kind,
                                EventKind::Message {interaction, ..} if !interaction.as_ref().is_some_and(|a| a.notice()))
                        },
                )?;
            }
        }
        if let (Some(topic), Some(offered)) = (&row.topic, &row.offered_topics) {
            // Only observations and confirmed deliveries preceding the input
            // can be offered as topic candidates, even at identical times.
            let Some(turn) = positions.get(&(e.id.as_str(), false)) else {
                return Err(StoreError::Format);
            };
            let count = row.context_evidence_count.unwrap_or(row.evidence.len());
            let selected = topic.resolution == crate::TopicResolution::Selected;
            require(
                ordinary
                    && matches!(e.kind, EventKind::Message { reply_to: None, .. })
                    && e.scope.audience == aionema_life::Audience::Group
                    && matches!(&row.stage, Stage::Decision {model_call,..} if !selected || model_call.is_some())
                    && offered.resolution != crate::TopicResolution::Selected
                    && offered.well_formed()
                    && topic.permitted_by(offered)
                    && offered.candidates.iter().all(|candidate| {
                        let a = &candidate.anchor;
                        positions
                            .get(&(a.event.as_str(), a.from_subject))
                            .is_some_and(|position| position < turn)
                            && s.event(&a.event)
                                .is_some_and(|prior| prior.scope == e.scope)
                            && row.evidence.iter().take(count).any(|id| id == &a.event)
                            && (!a.from_subject || row.reply_evidence.contains(&a.event))
                    }),
            )?;
        }
        if ordinary && row.stage == Stage::Observed {
            positions.insert((e.id.as_str(), false), index);
        }
        if (ordinary || initiative)
            && matches!(row.stage, Stage::Receipt(crate::Receipt::Delivered(_)))
        {
            positions.insert((e.id.as_str(), true), index);
        }
        require(
            row.personality_version.is_none()
                && row.filters.is_none_or(|stats| {
                    ordinary
                        && stats.valid()
                        && matches!(row.stage, Stage::Decision { .. } | Stage::Cancelled)
                })
                && row.commitments.is_none()
                && (row.commitment_slot.is_some()
                    == (row.stage == Stage::Observed
                        && matches!(
                            e.kind,
                            EventKind::Initiative {
                                reason: crate::InitiativeKind::Commitment,
                                ..
                            }
                        )))
                && row.commitment_slot.is_none_or(|slot| slot < 4)
                && row.follow_up_seconds.is_none_or(|seconds| {
                    ordinary && row.stage == Stage::Observed && (1..=604_800).contains(&seconds)
                })
                && (row.initiative_revision == 0
                    || (row.stage == Stage::Observed
                        && (ordinary || initiative)
                        && (2..=s.revision).contains(&row.initiative_revision)))
                && (row.participation_revision == 0
                    || (row.stage == Stage::Observed
                        && (ordinary || initiative)
                        && (2..=s.participation.observation_revision(e))
                            .contains(&row.participation_revision)))
                && (!row.reconciled
                    || matches!(row.stage, Stage::Receipt(crate::Receipt::Delivered(_))))
                && (!matches!(row.stage, Stage::ParticipationHeld(_)) || ordinary || initiative)
                && row.at >= last
                && row.at <= s.committed_at
                && row.context_evidence_count.is_none_or(|n| {
                    (1..=row.evidence.len()).contains(&n)
                        && matches!(row.stage, Stage::Decision { .. } | Stage::Cancelled)
                })
                && row.picture_evidence.len() <= 3
                && row.picture_evidence.iter().all(|p| {
                    p.version > 0
                        && (1..=s.revision()).contains(&p.source_revision)
                        && row.evidence.contains(&p.event)
                        && s.event(&p.event).is_some_and(|source| {
                            source.scope == e.scope
                                && matches!(source.kind, EventKind::Message { media: Some(_), .. })
                        })
                })
                && row.evidence.iter().all(|id| s.event(id).is_some()),
        )?;
        last = row.at;
        if matches!(row.stage, Stage::Imported | Stage::Observed) {
            if ordinary && row.initiative_revision != 0 {
                require(inputs.insert(row.initiative_revision, &e.id).is_none())?;
            }
            if let EventKind::Initiative {
                anchor, deadline, ..
            } = &e.kind
            {
                require(
                    awakened.insert((anchor, row.commitment_slot))
                        && inputs.get(&row.initiative_revision) == Some(&anchor)
                        && row.evidence == [e.id.clone(), anchor.clone()]
                        && s.event(anchor)
                            .is_some_and(|source| source.scope == e.scope)
                        && e.id
                            .strip_prefix("initiative/")
                            .is_some_and(|id| Uuid::parse_str(id).is_ok())
                        && e.text.is_empty()
                        && e.platform_time.is_none()
                        && e.speaker == s.birth().life_id.to_string()
                        && row.at < *deadline,
                )?;
            }
            require(
                observed.insert(&e.id)
                    && row.evidence.first() == Some(&e.id)
                    && (row.stage == Stage::Imported)
                        == matches!(
                            e.kind,
                            EventKind::Inherited { .. } | EventKind::Continued { .. }
                        ),
            )?;
        } else {
            require(observed.contains(&e.id))?;
            if row.stage == Stage::Dispatching {
                attempts.insert(&e.id);
            }
            if matches!(row.stage, Stage::Receipt(_)) {
                require(attempts.contains(&e.id))?;
            }
        }
    }
    require(observed.len() == s.subject.events.len())?;
    for (id, event) in &s.subject.events {
        require(
            !id.trim().is_empty()
                && event.id == *id
                && event.version == EVENT_VERSION
                && !event.speaker.trim().is_empty()
                && s.subject.grant(&event.scope).is_some()
                && head.event(id) == Some(event)
                && !governance::erased(db, &event.scope, id)?,
        )?;
        match &event.kind {
            EventKind::Withdraw { .. } => return Err(StoreError::Format),
            EventKind::Message {
                display,
                reply_to,
                interaction,
                media,
                ..
            } => {
                require(
                    !display.trim().is_empty()
                        && interaction.as_ref().is_none_or(|v| v.valid())
                        && (!event.text.trim().is_empty()
                            || media.is_some()
                            || interaction.is_some()),
                )?;
                if let Some(target) = reply_to.as_ref().and_then(|v| v.event.as_ref()) {
                    require(
                        target != id && s.event(target).is_some_and(|e| e.scope == event.scope),
                    )?;
                }
                if let Some(m) = media {
                    require(m.bytes <= chat::MAX_MEDIA as u64)?;
                    validation::media_ref(db, &event.scope, m)?;
                }
            }
            EventKind::Continued { .. } => require(s.shadow)?,
            EventKind::Statement { key, .. } => {
                require(!key.trim().is_empty() && !event.text.trim().is_empty())?
            }
            EventKind::Answer { question } | EventKind::FollowUp { question } => {
                require(
                    !question.trim().is_empty()
                        && s.event(question).is_none_or(|e| e.scope == event.scope),
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn memory(db: &Connection, s: &Snapshot, head: &Snapshot) -> Result<()> {
    s.validate_learning_settings()?;
    if let Some(policy) = s.subject.library.life_settings() {
        let current = head
            .subject
            .library
            .life_settings()
            .ok_or(StoreError::Format)?;
        require(policy.version < current.version || policy == current)?;
    }
    let same = |scope: &Scope, id: &str| s.event(id).is_some_and(|e| e.scope == *scope);
    require(s.character().valid_history(same))?;
    if let Some((id, _)) = &s.subject.persona {
        require(s.event(id).is_some() && s.subject.persona == head.subject.persona)?;
    }
    for g in s.grants() {
        let scope = &g.scope;
        for goal in s.goals(scope) {
            require(
                goal.id > 0
                    && !goal.evidence.is_empty()
                    && goal.evidence.iter().all(|id| same(scope, id)),
            )?;
        }
        let mut current = BTreeMap::new();
        for fact in s.memory().catalog(scope) {
            let e = s.event(&fact.event).ok_or(StoreError::Format)?;
            let previous: Option<(&str, u64)> =
                current.insert(&fact.key, (&fact.event, fact.version));
            require(
                e.scope == *scope
                    && fact.version == previous.map_or(1, |(_, n)| n + 1)
                    && fact.recorded_at <= s.committed_at,
            )?;
            match &e.kind {
                EventKind::Statement {
                    key,
                    source,
                    replaces,
                } => require(
                    fact.key == *key
                        && fact.value == e.text
                        && fact.source == *source
                        && fact.speaker == e.speaker
                        && fact.valid_from == e.platform_time
                        && replaces.as_deref() == previous.map(|(id, _)| id),
                )?,
                EventKind::ResearchRevision {
                    item,
                    previous_version,
                    ..
                } => require(
                    fact.source == SourceKind::ResearchEdit
                        && item == &format!("fact:{}", fact.key)
                        && *previous_version == fact.version - 1,
                )?,
                _ => return Err(StoreError::Format),
            }
        }
    }
    let mut versions = BTreeMap::new();
    for item in s.subject.library.versions() {
        let old = versions.insert(&item.id, item.version);
        require(
            item.version == old.map_or(1, |n| n + 1)
                && !item.id.is_empty()
                && !item.evidence.is_empty()
                && item.evidence.iter().all(|id| same(&item.scope, id)),
        )?;
        require(item.valid_claims())?;
        if let Some(usage) = item.language {
            let archived = item.id.starts_with("archive-");
            require(
                usage.count > 0
                    && (archived
                        || (matches!(
                            item.kind,
                            crate::LearnedKind::Jargon | crate::LearnedKind::Expression
                        ) && usage.count <= item.evidence.len() as u64))
                    && usage.interpreted_at.is_none_or(|n| {
                        (1..=usage.count).contains(&n)
                            && item.basis == crate::LearningBasis::Inference
                            && item.version > 1
                    }),
            )?;
        }
        if !item.claims.is_empty()
            && matches!(
                item.basis,
                crate::LearningBasis::SelfReport | crate::LearningBasis::ThirdPartyClaim
            )
        {
            let [source] = item.evidence.as_slice() else {
                return Err(StoreError::Format);
            };
            let event = s.event(source).ok_or(StoreError::Format)?;
            let EventKind::Message {
                display, reply_to, ..
            } = &event.kind
            else {
                return Err(StoreError::Format);
            };
            require(
                item.claims.len() == 1
                    && item.label == display.trim()
                    && event.speaker == item.speaker
                    && event.text.contains(&item.detail)
                    && s.trace().iter().any(|row| {
                        row.event == *source
                            && row.stage == Stage::Observed
                            && !row.receive_only
                            && !row.disabled_learning.contains(&item.kind)
                    }),
            )?;
            if item.claims[0].correction {
                let prior = reply_to
                    .as_ref()
                    .filter(|link| !link.to_subject)
                    .and_then(|link| link.event.as_ref())
                    .ok_or(StoreError::Format)?;
                require(s.subject.library.history(&item.scope, &item.id).any(|old| {
                    old.version.checked_add(1) == Some(item.version)
                        && old.speaker == item.speaker
                        && old.basis == crate::LearningBasis::SelfReport
                        && old.evidence.contains(prior)
                        && old
                            .claims
                            .first()
                            .is_some_and(|c| c.predicate == item.claims[0].predicate)
                }))?;
            }
        }
        if let Some(m) = &item.media {
            require(m.bytes <= chat::MAX_MEDIA as u64 || item.id.starts_with("archive-"))?;
            validation::media_ref(db, &item.scope, m)?;
        }
    }
    reflections::index(db, s)
}

fn social(s: &Snapshot) -> Result<()> {
    require(s.subject.valid_archived_sources())?;
    let social = &s.subject.social;
    for (source, reason) in &social.holds {
        let e = s.event(source).ok_or(StoreError::Format)?;
        require(reason.is_empty() || s.event(reason).is_some_and(|r| r.scope == e.scope))?;
    }
    for p in &social.permissions {
        require(
            p.version > 0
                && s.event(&p.source).is_some_and(|e| e.scope != p.target)
                && (p.issued_by == "administrator" || s.event(&p.issued_by).is_some()),
        )?;
    }
    for u in &social.uses {
        require(
            s.event(&u.request).is_some_and(|e| e.scope == u.target)
                && s.event(&u.source).is_some_and(|e| e.scope != u.target)
                && u.member_anchor.as_ref().is_none_or(|id| {
                    u.evidence.contains(id)
                        && s.event(id).is_some_and(|anchor| {
                            anchor.scope == u.target
                                && s.event(&u.source).is_some_and(|source| {
                                    source.scope.platform == anchor.scope.platform
                                        && source.scope.account == anchor.scope.account
                                        && source.speaker == anchor.speaker
                                })
                        })
                })
                && u.evidence.iter().all(|id| s.event(id).is_some()),
        )?;
    }
    // Cycles in correction chains would make source lookup unbounded.
    let mut checked = BTreeSet::new();
    for start in social.superseded.keys() {
        let mut path = BTreeSet::new();
        let mut cursor = start;
        while let Some(next) = social.superseded.get(cursor) {
            if checked.contains(cursor) {
                break;
            }
            let e = s.event(cursor).ok_or(StoreError::Format)?;
            require(path.insert(cursor) && s.event(next).is_some_and(|n| n.scope == e.scope))?;
            cursor = next;
        }
        checked.extend(path);
    }
    for grant in s.grants() {
        let same = |id: &str| s.event(id).is_some_and(|e| e.scope == grant.scope);
        for p in social.predictions.scoped(&grant.scope) {
            require(same(&p.basis) && p.outcome.as_ref().is_none_or(|o| same(&o.evidence)))?;
        }
        for relation in social.relations.scoped(&grant.scope) {
            require(relation.evidence.iter().all(|id| same(id)))?;
        }
    }
    Ok(())
}
