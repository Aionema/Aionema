//! A diagnostic body has no independent authority. Recheck the committed
//! admission, room, model generation and exact remaining sources on each read.
use super::*;
use crate::{LineRef, dialogue::Transcript};
use group_planning::Outcome;
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Permit {
    scope: Scope,
    ids: Vec<String>,
    review: bool,
    #[serde(default)]
    learning: bool,
    digest: String,
}

pub(super) fn issue(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    ids: &[String],
    calls: &[Call],
    policy: &Policy,
) -> Option<Permit> {
    let pin = s.subject.external_profile(scope)?;
    let writer = s.replyer();
    let learning = calls.iter().any(|c| c.role == "learner");
    let learner = s.learner();
    if learning
        && (ids.len() != 1
            || !s.learner_log_current(&ids[0])
            || learner.invalidated
            || learner.target.is_none())
    {
        return None;
    }
    let matches = |c: &Call, p: &binding::ModelRef| c.provider == p.provider && c.model == p.model;
    if !calls.iter().all(|c| match c.role.as_str() {
        "learner" | "token_count" if learning => {
            learner.target.as_ref().is_some_and(|p| matches(c, p))
        }
        _ if learning => false,
        "group_review" | "planner" => matches(c, pin),
        "token_count" | "replyer" => {
            matches(c, pin)
                || !writer.invalidated && writer.target.as_ref().is_some_and(|p| matches(c, p))
        }
        "tool" | "vision" | "embedding" | "other" => true,
        _ => false,
    }) {
        return None;
    }
    let review = calls.iter().any(|c| c.role == "group_review");
    if !review && ids.len() != 1 {
        return None;
    }
    if review
        && calls
            .iter()
            .any(|c| !matches!(c.role.as_str(), "token_count" | "group_review"))
    {
        return None;
    }
    let digest = stamp(db, s, scope, ids, review, policy)?;
    Some(Permit {
        scope: scope.clone(),
        ids: ids.to_vec(),
        review,
        learning,
        digest,
    })
}

pub(super) fn current(db: &Connection, s: &Snapshot, policy: &Policy, text: &str) -> bool {
    let Ok(p) = serde_json::from_str::<Permit>(text) else {
        return false;
    };
    if p.learning && (p.ids.len() != 1 || !s.learner_log_current(&p.ids[0])) {
        return false;
    }
    stamp(db, s, &p.scope, &p.ids, p.review, policy).is_some_and(|digest| digest == p.digest)
}

fn stamp(
    db: &Connection,
    s: &Snapshot,
    scope: &Scope,
    ids: &[String],
    review: bool,
    policy: &Policy,
) -> Option<String> {
    if policy.level != Level::Developer
        || s.birth().life_id != policy.life
        || s.is_shadow()
        || !matches!(
            s.lifecycle(),
            Lifecycle::Active | Lifecycle::Resting | Lifecycle::Sleeping
        )
        || ids.is_empty()
        || ids.len() > 16
        || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
    {
        return None;
    }
    let access = s.source_access(scope).ok()?;
    if access.mode != access::Mode::Active {
        return None;
    }
    let pin = s.subject.external_profile(scope)?;
    let view = Transcript::new(&s.subject, scope, None);
    let valid = |id: &str| {
        s.event(id).is_some_and(|e| e.scope == *scope)
            && view.has_source(id)
            && !s.subject.used_elsewhere(id)
    };
    if !ids.iter().all(|id| valid(id)) {
        return None;
    }
    let mut proofs = Vec::new();
    if review {
        if scope.audience != aionema_life::Audience::Group || ids.len() < 2 {
            return None;
        }
        // Receipt order is authoritative. Never reconstruct a batch from
        // text, a common timestamp or a caller-provided subset.
        let first = s.trace().iter().position(|row| {
            row.event == ids[0] && matches!(&row.stage,Stage::GroupReview(read) if read.position==1)
        })?;
        let rows = s.trace().get(first..first.checked_add(ids.len())?)?;
        let mut start = None;
        for (i, (row, id)) in rows.iter().zip(ids).enumerate() {
            let Stage::GroupReview(read) = &row.stage else {
                return None;
            };
            if &row.event != id
                || usize::from(read.position) != i + 1
                || usize::from(read.size) != ids.len()
                || !matches!(read.result, Outcome::Focus | Outcome::Listen)
                || start
                    .replace(read.started_at)
                    .is_some_and(|old| old != read.started_at)
                || !row.evidence.iter().all(|e| valid(e))
                || !personality::ordinary_message(s.event(id)?)
            {
                return None;
            }
            if i == 0 {
                let meter = read.model_call.as_ref()?;
                if meter.template != "conversation-review-v1"
                    || meter.provider != pin.provider
                    || meter.profile != pin.name
                    || meter.requested_model != pin.model
                {
                    return None;
                }
            } else if read.model_call.is_some() {
                return None;
            }
            proofs.push(archive::digest(&(s.event(id)?, row)).ok()?);
        }
        let limit = usize::from(s.room_policy(scope).group_planning.recent_messages)
            .min(s.subject.history_limit(scope));
        if limit > 0 {
            let recent = Transcript::new(&s.subject, scope, Some(&ids[0]))
                .context(None)
                .0;
            // Hosts may exclude earlier replies. Cover either allowed view.
            for replies in [true, false] {
                for line in recent
                    .iter()
                    .rev()
                    .filter(|r| replies || !r.from_subject)
                    .take(limit)
                {
                    if !valid(&line.event) {
                        return None;
                    }
                    proofs.push(archive::digest(line).ok()?);
                }
            }
        }
    } else {
        for id in ids {
            let event = s.event(id)?;
            let observed = s
                .trace()
                .iter()
                .find(|row| row.event == *id && row.stage == Stage::Observed)?;
            if observed.receive_only
                || !(observed.reviewed && personality::ordinary_message(event)
                    || matches!(event.kind, EventKind::Initiative { .. }))
            {
                return None;
            }
            let row = s.trace().iter().rev().find(|row| {
                row.event == *id
                    && matches!(
                        row.stage,
                        Stage::Decision {
                            model_call: Some(_),
                            ..
                        }
                    )
            })?;
            // Only the context prefix carried raw material. A neural state
            // suffix is a Life dependency and grants no cross-room text.
            let prefix = row.context_evidence_count.unwrap_or(row.evidence.len());
            if row.outdated()
                || !s.subject.preference_dependencies_current(row)
                || !row
                    .evidence
                    .get(..prefix)?
                    .iter()
                    .all(|source| valid(source))
                || !row.picture_evidence.iter().all(|p| valid(&p.event))
                || !row.reply_evidence.iter().all(|source| {
                    view.contains(&LineRef {
                        event: source.clone(),
                        from_subject: true,
                    })
                })
            {
                return None;
            }
            let reads = db
                .prepare("SELECT mode,digest FROM lm_reads WHERE event=?1 ORDER BY mode")
                .ok()?
                .query_map([id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .ok()?
                .collect::<rusqlite::Result<Vec<_>>>()
                .ok()?;
            if !reads.iter().any(|(mode, _)| mode == "tool")
                && s.trace().iter().any(|entry| {
                    entry.event == *id
                        && matches!(&entry.stage,Stage::ToolCall{
                    plugin:None,name:Some(name),status:crate::ToolStatus::Requested,..
                } if name.starts_with("memory."))
                })
            {
                return None;
            }
            if !reads.is_empty()
                && recall::report(db, s, scope, id).ok()?.as_array()?.len() != reads.len()
            {
                return None;
            }
            // The background learner settles after the planner log. Its
            // mutable status and usage never change the planner's input.
            let mut decision = row.clone();
            decision.learner = None;
            proofs.push(archive::digest(&(event, observed, decision, reads)).ok()?);
        }
    }
    archive::digest(&(
        policy.life,
        &policy.generation,
        scope,
        access,
        pin,
        s.global_model_binding().version,
        s.replyer(),
        s.subject.guidance_revision(),
        s.subject.learning_version(),
        s.subject.room_generation(scope),
        s.subject.personality_version(scope),
        s.identity.serial(),
        review,
        proofs,
    ))
    .ok()
}
