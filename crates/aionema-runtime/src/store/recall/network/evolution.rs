//! Local reinforcement is evidence for accessibility only. A second native
//! observation is required even for an authenticated choice or delivery.
//! No retrieval, model self-assessment or reaction can change fact confidence.
use super::*;
use crate::meaning::{Feedback, Link as RelationToPrior, Meaning};
use policy::{Lifecycle as Curve, Reason};

mod replies;
#[cfg(test)]
mod tests;

type Curves = BTreeMap<RecordRef, Curve>;

fn enabled(state: &Snapshot, p: &Partition) -> bool {
    let category = state
        .subject
        .library
        .settings()
        .category(LearnedKind::Memory);
    !state.is_shadow()
        && state.lifecycle() != Lifecycle::Terminated
        && p == &partition(state, &p.scope)
        && category.learn
        && category.use_catalog
        && state
            .source_access(&p.scope)
            .is_ok_and(|v| v.mode == access::Mode::Active)
}

fn eligible(doc: &Document, state: &Snapshot) -> bool {
    doc.recommendable(state)
        && matches!(
            doc.origin,
            Origin::Message | Origin::Fact | Origin::Catalog(LearnedKind::Memory)
        )
        && matches!(
            doc.record.provenance,
            Provenance::Observation | Provenance::SelfReport
        )
        && doc.record.parents.is_empty()
        && doc.imported.is_none()
        && doc.record.evidence.first().is_some_and(|e| {
            e.direction == Direction::Incoming
                && e.amendment.is_none()
                && e.media_sha256.is_none()
                && e.span.is_none()
        })
}

type Reviews<'a> = BTreeMap<&'a str, &'a Meaning>;

fn independent(m: &Meaning) -> bool {
    m.link == RelationToPrior::Independent && m.feedback == Feedback::None
}

fn continuation(m: &Meaning) -> bool {
    m.link == RelationToPrior::Continuation
        && !matches!(m.feedback, Feedback::Counter | Feedback::BrokenPromise)
}

fn confirmations(state: &Snapshot, docs: &Records, meanings: &Reviews<'_>) -> Curves {
    let mut groups: BTreeMap<_, Vec<&MemoryRecord>> = BTreeMap::new();
    for doc in docs.values().filter(|d| eligible(d, state)) {
        let r = &doc.record;
        let [evidence] = r.evidence.as_slice() else {
            continue;
        };
        let Some(m) = meanings
            .get(evidence.event.as_str())
            .filter(|m| independent(m))
        else {
            continue;
        };
        let Some(confirmed) = m.confirmed.as_deref() else {
            continue;
        };
        let Some(event) = state.event(&evidence.event) else {
            continue;
        };
        // Equal user-authored text is not an assertion of corroboration.
        // Match only the planner's independently verified source excerpts.
        if matches!(event.kind, crate::EventKind::Message { reply_to: None, .. })
            && !confirmed.is_empty()
            && event.text.contains(confirmed)
            && r.body.contains(confirmed)
        {
            groups.entry((r.kind, confirmed)).or_default().push(r);
        }
    }
    let mut result = Curves::new();
    for members in groups.values_mut().filter(|v| v.len() > 1) {
        members.sort_by_key(|r| r.sequence);
        for (i, &r) in members.iter().enumerate() {
            let mut life = Curve::new(r);
            let mut actors = BTreeSet::new();
            actors.extend(r.claimant.iter());
            for &next in members.iter().skip(i + 1).take(64) {
                if next
                    .claimant
                    .as_ref()
                    .is_some_and(|person| actors.insert(person))
                {
                    let _ =
                        life.reinforce(r, next, Reason::IndependentConfirmation, next.known.from);
                }
            }
            if life.supporting_records().next().is_some() {
                result.insert(r.key.clone(), life);
            }
        }
    }
    result
}

fn apply(curves: &mut Curves, owner: &MemoryRecord, event: &MemoryRecord, reason: Reason) {
    let curve = curves
        .entry(owner.key.clone())
        .or_insert_with(|| Curve::new(owner));
    let _ = curve.reinforce_reply(owner, event, reason, event.known.from);
    if curve.supporting_records().next().is_none() {
        curves.remove(&owner.key);
    }
}

/// Rebuild from current primary sources so erased or superseded witnesses
/// cannot survive in the persistent projection.
pub(super) fn write(
    tx: &Transaction<'_>,
    state: &Snapshot,
    key: &str,
    docs: &Records,
) -> Result<()> {
    let p: Partition = serde_json::from_str(key)?;
    let mut curves = Curves::new();
    if enabled(state, &p) {
        let meanings = state.subject.meanings();
        curves = confirmations(state, docs, &meanings);
        let mut milestones = BTreeMap::new();
        for link in replies::verified(state, docs, &meanings) {
            let reason = if let Some(step) = link.progress() {
                let previous = milestones.entry(&link.owner.key).or_insert(0);
                if step <= *previous {
                    continue;
                }
                *previous = step;
                Reason::GoalProgress
            } else if link.follow_up() {
                Reason::Participation
            } else {
                continue;
            };
            apply(&mut curves, link.owner, link.event, reason);
        }
    }
    let mut old = {
        let mut stmt =
            tx.prepare("SELECT id,version,state FROM lm_lifecycle WHERE partition=?1")?;
        stmt.query_map([key], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?
    };
    let mut update = tx.prepare(
        "INSERT INTO lm_lifecycle VALUES(?1,?2,?3,?4)
        ON CONFLICT(partition,id,version) DO UPDATE SET state=excluded.state",
    )?;
    for (record, life) in curves {
        let version = record.version.to_string();
        let data = serde_json::to_string(&life)?;
        if old.remove(&(record.id.clone(), version.clone())).as_ref() != Some(&data) {
            update.execute(params![key, record.id, version, data])?;
        }
    }
    for (id, version) in old.into_keys() {
        tx.execute(
            "DELETE FROM lm_lifecycle WHERE partition=?1 AND id=?2 AND version=?3",
            params![key, id, version],
        )?;
    }
    Ok(())
}

/// Affect and citation proofs have independent lifetimes. Join them from
/// their original stores at read time. Never duplicate a measured change
/// or turn a detached observation-mode report into a source of influence.
pub(in crate::store::recall) fn active_lifecycles(
    db: &Connection,
    p: &Partition,
    state: &Snapshot,
    docs: &Records,
) -> Result<Curves> {
    if !enabled(state, p)
        || capacity::blocked(db, p, "records")
        || capacity::blocked(db, p, "graph")
    {
        return Ok(Curves::new());
    }
    let meanings = state.subject.meanings();
    let mut curves = lifecycles(db, p)?;
    curves.retain(|key, curve| {
        let Some(primary) = docs
            .get(key)
            .filter(|d| eligible(d, state))
            .and_then(|d| d.record.evidence.first())
            .and_then(|e| meanings.get(e.event.as_str()))
            .filter(|m| independent(m))
        else {
            return false;
        };
        curve.retain(|k, e| {
            docs.get(k).is_some_and(|d| {
                eligible(d, state)
                    && d.record.evidence.contains(e)
                    && meanings
                        .get(d.record.evidence[0].event.as_str())
                        .is_some_and(|m| {
                            if d.record.evidence.len() == 1 {
                                independent(m)
                                    && m.confirmed.is_some()
                                    && m.confirmed == primary.confirmed
                            } else {
                                continuation(m)
                            }
                        })
            })
        });
        docs.get(key).is_some_and(|d| eligible(d, state))
            && curve.supporting_records().next().is_some()
    });
    let authorized = rank_policy::read(db, p.life_id).ok().filter(|saved| {
        saved.mode == rank_policy::Setting::Apply
            && saved.matches(state)
            && state.subject.personality_enabled(&p.scope)
    });
    let outcome_reported = docs.values().any(|d| {
        d.origin == Origin::Message
            && d.record.evidence.len() == 2
            && meanings
                .get(d.record.evidence[0].event.as_str())
                .is_some_and(|m| {
                    continuation(m) && m.feedback == Feedback::Helpful && m.benefit.is_some()
                })
    });
    if authorized.is_none() && !outcome_reported {
        return Ok(curves);
    }
    let links = replies::verified(state, docs, &meanings);
    let mut credited = BTreeSet::new();
    for link in links {
        if let Some(record) = link.benefit(db, state, docs).ok().flatten() {
            // Several reports about the same actual use are one outcome.
            if credited.insert((&record.key, &link.owner.key)) {
                apply(&mut curves, record, link.event, Reason::ConfirmedBenefit);
            }
        }
        #[cfg(feature = "ethos5m")]
        if let Some(saved) = &authorized {
            let id = &link.event.evidence[0].event;
            if state.trace()[(link.event.sequence - 1) as usize].personality_version
                == Some(saved.personality_version)
                && rank_policy::past(db, state, saved, id)
                    .is_some_and(|v| v.iter().any(|d| d.abs() > f32::EPSILON))
            {
                apply(&mut curves, link.owner, link.event, Reason::AffectChange);
            }
        }
    }
    Ok(curves)
}
