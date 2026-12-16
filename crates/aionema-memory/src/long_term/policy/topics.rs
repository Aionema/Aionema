use super::*;

/// A host-assessed topic cue, potentially from an earlier approved message,
/// a quotation, an open goal or a scheduled anniversary. The key is opaque.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Topic {
    pub key: String,
    pub specificity: u16,
    pub continuity: u16,
    pub salience: u16,
    pub quoted: bool,
    /// New entity, topic switch, correction or permission change.
    pub changed: bool,
    pub last_mentioned: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Gate {
    pub recall: u16,
    pub topics: Vec<String>,
    pub empty: Option<EmptyReason>,
}

pub(super) fn cooling(last: Option<i64>, now: i64, policy: &Policy) -> bool {
    let cooldown = policy
        .cooldown_ms
        .filter(|n| *n >= 0)
        .unwrap_or_else(|| policy.preferences.cooldown_ms());
    last.is_some_and(|t| t > now || now.saturating_sub(t) < cooldown)
}

/// A cheap pre-search gate. It cannot confer permission or create a wake-up.
pub fn trigger(request: &RecallRequest, policy: &Policy, now_ms: i64) -> Gate {
    let stop = |reason| Gate {
        recall: 0,
        topics: vec![],
        empty: Some(reason),
    };
    if let Err(error) = request.check(&request.authority, now_ms) {
        return stop(if error == MemoryError::Budget {
            EmptyReason::Budget
        } else {
            EmptyReason::Unavailable
        });
    }
    if !policy.preferences.valid() {
        return stop(EmptyReason::Unavailable);
    }
    if policy.declined {
        return stop(EmptyReason::Declined);
    }
    if policy.identity_ambiguous
        || (request.operation == Operation::Person && request.target.is_none())
    {
        return stop(EmptyReason::UncertainIdentity);
    }
    // A user-configured zero association budget leaves the read-only menu
    // available. A real refusal still suppresses the tool itself.
    if request.trigger != Trigger::Explicit && policy.preferences.recall_limit == 0 {
        return stop(EmptyReason::Budget);
    }
    if request.trigger == Trigger::Spontaneous && !policy.spontaneous_allowed {
        return stop(EmptyReason::Unavailable);
    }
    let explicit = request.trigger == Trigger::Explicit;
    // Explicit references retain planner order. No lexical, recency or
    // inferred speaker heuristic decides which subject the requester means.
    let mut topics = Vec::new();
    let mut recall = 0;
    let mut cooled = false;
    for cue in &policy.topics {
        if !identifier(&cue.key)
            || [cue.specificity, cue.continuity, cue.salience]
                .iter()
                .any(|&v| v > 10000)
        {
            continue;
        }
        if !explicit && !cue.quoted && !cue.changed && cooling(cue.last_mentioned, now_ms, policy) {
            cooled = true;
            continue;
        }
        let score = ((u32::from(cue.specificity) * 5
            + u32::from(cue.continuity) * 3
            + u32::from(cue.salience) * 2)
            / 10) as u16;
        if !explicit && score < 3500 {
            continue;
        }
        if !topics.contains(&cue.key) {
            topics.push(cue.key.clone());
        }
        recall = recall.max(score);
        if topics.len() == 3 {
            break;
        }
    }
    if explicit {
        recall = 10000;
    } else if request.trigger == Trigger::Implicit && policy.topics.is_empty() {
        // Admit the local retrieval pass, including the empty alternative.
        // Its measured relevance is supplied by the actual channels.
        return Gate {
            recall: 0,
            topics,
            empty: None,
        };
    } else if recall
        < if request.trigger == Trigger::Spontaneous {
            7000
        } else {
            4000
        }
    {
        return Gate {
            recall,
            ..stop(if cooled {
                EmptyReason::AlreadyMentioned
            } else {
                EmptyReason::Unrelated
            })
        };
    }
    Gate {
        recall,
        topics,
        empty: None,
    }
}
