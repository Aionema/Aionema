use super::*;
use fusion::Records;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Duplicate {
    Verified(String),
    Literal(
        MemoryKind,
        Option<String>,
        Option<String>,
        BTreeSet<String>,
        String,
    ),
}

struct Group {
    keys: Vec<RecordRef>,
    contested: bool,
    protected: bool,
}

fn exclude(out: &mut Decision, keys: &[RecordRef], reason: Exclusion) {
    for k in keys {
        if let Some(s) = out.scores.get_mut(k) {
            s.excluded.get_or_insert(reason);
        }
    }
}

// Conflict links form indivisible connected components. Never allocate a
// ticket to one side if another required version is unavailable or ineligible.
fn groups(visible: &Records<'_>, policy: &Policy, out: &mut Decision) -> Vec<Group> {
    let mut peers: BTreeMap<&RecordRef, BTreeSet<&RecordRef>> = BTreeMap::new();
    for (key, signal) in &policy.signals {
        if !visible.contains_key(key) {
            continue;
        }
        for other in &signal.conflicts {
            peers.entry(key).or_default().insert(other);
            peers.entry(other).or_default().insert(key);
        }
    }
    let mut groups = vec![];
    let mut seen = BTreeSet::new();
    for row in &out.trace.candidates {
        if !seen.insert(row.key.clone()) {
            continue;
        }
        let mut keys = vec![row.key.clone()];
        let mut i = 0;
        while i < keys.len() {
            if let Some(adjacent) = peers.get(&keys[i]) {
                let more: Vec<_> = adjacent
                    .iter()
                    .filter(|&&key| seen.insert(key.clone()))
                    .map(|&key| key.clone())
                    .collect();
                keys.extend(more);
            }
            i += 1;
        }
        let contested = keys.len() > 1;
        let protected = keys
            .iter()
            .any(|k| out.scores.get(k).is_some_and(|s| s.protected));
        groups.push(Group {
            keys,
            contested,
            protected,
        });
    }
    groups.retain(|group| {
        let eligible = group
            .keys
            .iter()
            .all(|key| out.scores.get(key).is_some_and(|s| s.excluded.is_none()));
        let incomplete = !group.contested
            && group.keys.iter().any(|key| {
                visible[key].status == Status::Disputed
                    || policy.signals[key].disputed
                    || peers.contains_key(key)
            });
        if !eligible || incomplete {
            exclude(out, &group.keys, Exclusion::Conflict);
            false
        } else {
            true
        }
    });
    groups
}

fn canonical(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn material(
    row: &MemoryRecord,
    signal: &Signal,
    contested: bool,
    ticket: u16,
) -> Result<(RecallResult, Duplicate), Exclusion> {
    let (text, mention) = match &signal.disclosure {
        Disclosure::Withhold => return Err(Exclusion::Withheld),
        Disclosure::Approved(summary) => (summary.trim(), true),
        Disclosure::Hint(hint) => (hint.trim(), false),
    };
    if text.is_empty() || text.chars().any(|c| c.is_control() && !c.is_whitespace()) {
        return Err(Exclusion::Withheld);
    }
    if text.len() > 4096 {
        return Err(Exclusion::Budget);
    }
    let normalized = canonical(text);
    if !mention {
        let source = canonical(&row.body);
        if normalized.contains(&source)
            || source.contains(&normalized)
            || normalized == canonical(&row.title)
        {
            return Err(Exclusion::Withheld);
        }
    }
    let duplicate = match signal.equivalent.as_ref().filter(|id| identifier(id)) {
        Some(id) => Duplicate::Verified(id.clone()),
        None => Duplicate::Literal(
            row.kind,
            row.subject.clone(),
            row.claimant.clone(),
            row.participants.iter().cloned().collect(),
            normalized,
        ),
    };
    let participation = if row.provenance == Provenance::ConfirmedDelivery {
        Direction::Delivery
    } else {
        row.evidence[0].direction
    };
    let item = Recollection {
        ticket,
        kind: row.kind,
        summary: text.to_owned(),
        provenance: row.provenance,
        when: row.valid,
        participation,
        disputed: contested,
        certainty: if contested {
            row.confidence.min(5000)
        } else {
            row.confidence
        },
        mention,
    };
    Ok((
        RecallResult {
            key: row.key.clone(),
            evidence: row.evidence.clone(),
            parents: row.parents.clone(),
            item,
        },
        duplicate,
    ))
}

pub(super) fn pack(
    visible: &Records<'_>,
    request: &RecallRequest,
    policy: &Policy,
    out: &mut Decision,
) -> Result<(), MemoryError> {
    if out.trace.empty.is_some() {
        return Ok(());
    }
    let automatic = request.trigger != Trigger::Explicit;
    let limit = request.budget.limit.min(if automatic {
        4
    } else if request.budget.hops <= 2 {
        8
    } else {
        16
    });
    let tokens = request
        .budget
        .tokens
        .min(if automatic { 1200 } else { 4096 });
    let mut used = BTreeSet::new();
    let mut events = BTreeSet::new();
    let mut pending = groups(visible, policy, out);
    for pass in 0..2 {
        for group in std::mem::take(&mut pending) {
            let keys = &group.keys;
            if keys.len() + out.results.len() > limit {
                exclude(out, keys, Exclusion::Budget);
                continue;
            }
            let sources: BTreeSet<_> = keys
                .iter()
                .flat_map(|k| visible[k].evidence.iter().map(|e| &e.event))
                .collect();
            if pass == 0 && !group.protected && !events.is_disjoint(&sources) {
                pending.push(group);
                continue;
            }
            let mut rows = vec![];
            let mut new = BTreeSet::new();
            // Count the complete serialized, identifier-free items and their
            // array delimiters. UTF-8 bytes conservatively bound ordinary byte
            // tokenizers. The host still checks its actual prompt and budget.
            let mut cost = u32::from(out.results.is_empty());
            let mut failure = None;
            for key in keys {
                let ticket = (1 + out.results.len() + rows.len()) as u16;
                match material(visible[key], &policy.signals[key], group.contested, ticket) {
                    Err(reason) => {
                        failure = Some(reason);
                        break;
                    }
                    Ok((result, duplicate)) => {
                        if used.contains(&duplicate) {
                            failure = Some(Exclusion::Duplicate);
                            break;
                        }
                        let bytes = serde_json::to_vec(&result.item)
                            .map_err(|_| MemoryError::Invalid)?
                            .len();
                        cost = cost.saturating_add(1 + bytes as u32);
                        if out.trace.tokens.saturating_add(cost) > tokens {
                            failure = Some(Exclusion::Budget);
                            break;
                        }
                        new.insert(duplicate);
                        rows.push(result);
                    }
                }
            }
            if let Some(reason) = failure {
                exclude(out, keys, reason);
            } else {
                used.append(&mut new);
                events.extend(sources);
                out.trace.tokens += cost;
                out.results.extend(rows);
            }
        }
    }
    if out.results.is_empty() {
        let any = |reason| out.scores.values().any(|s| s.excluded == Some(reason));
        out.trace.empty = Some(if any(Exclusion::Budget) {
            EmptyReason::Budget
        } else if any(Exclusion::Cooling) {
            EmptyReason::AlreadyMentioned
        } else if any(Exclusion::Withheld)
            || any(Exclusion::Conflict)
            || any(Exclusion::Unavailable)
        {
            EmptyReason::Unavailable
        } else {
            EmptyReason::Unrelated
        });
    }
    Ok(())
}
