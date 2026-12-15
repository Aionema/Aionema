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
    let cooldown = policy.cooldown_ms.filter(|n| *n >= 0).unwrap_or(600_000);
    last.is_some_and(|t| t > now || now.saturating_sub(t) < cooldown)
}

pub(in crate::long_term) fn declined(query: &str) -> bool {
    let q = query
        .to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let compact = q.replace(' ', "");
    [
        "别提",
        "不想再听",
        "别再聊",
        "不想再聊",
        "不想再谈",
        "别再问",
        "别再提",
        "不要再提",
        "不要提",
        "不想再提",
        "不想提",
        "不想再说",
        "不聊这个",
        "别聊这个",
        "不想聊",
        "不要再聊",
        "不愿提",
        "别再说",
        "别告诉别人",
    ]
    .iter()
    .any(|s| compact.contains(s))
        || [
            "don't mention",
            "do not discuss",
            "don't discuss",
            "never mention",
            "stop bringing",
            "not bring this up",
            "do not mention",
            "don't bring",
            "do not bring",
            "stop mentioning",
            "stop talking about",
            "don't want to talk",
            "do not want to talk",
            "never bring",
            "keep this private",
            "drop the subject",
            "forget about it",
        ]
        .iter()
        .any(|s| q.contains(s))
}

fn query_cue(query: &str) -> u16 {
    let compact: String = query
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if matches!(
        compact.as_str(),
        "" | "ok"
            | "yes"
            | "no"
            | "hello"
            | "hi"
            | "thanks"
            | "thankyou"
            | "好的"
            | "行"
            | "你好"
            | "谢谢"
            | "嗯嗯"
            | "哈哈"
    ) {
        return 0;
    }
    match compact.chars().count() {
        0..=1 => 0,
        2..=4 => 4500,
        5..=12 => 5800,
        _ => 6500,
    }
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
    if policy.declined || declined(&request.query) {
        return stop(EmptyReason::Declined);
    }
    if policy.identity_ambiguous
        || (request.operation == Operation::Person && request.target.is_none())
    {
        return stop(EmptyReason::UncertainIdentity);
    }
    if request.trigger == Trigger::Spontaneous && !policy.spontaneous_allowed {
        return stop(EmptyReason::Unavailable);
    }
    let explicit = request.trigger == Trigger::Explicit;
    let mut ranked = BTreeMap::new();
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
        let score = (u32::from(cue.specificity) * 5
            + u32::from(cue.continuity) * 3
            + u32::from(cue.salience) * 2)
            / 10
            + u32::from(cue.quoted) * 1800
            + u32::from(cue.changed) * 1000;
        let old = ranked.entry(cue.key.clone()).or_insert(0_u16);
        *old = (*old).max(score.min(10000) as u16);
    }
    let mut ranked: Vec<_> = ranked
        .into_iter()
        .filter(|(_, score)| *score >= 3500)
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    ranked.truncate(3);
    let recall = if explicit {
        10000
    } else if let Some((_, score)) = ranked.first() {
        *score
    } else if policy.topics.is_empty() && request.trigger == Trigger::Implicit {
        query_cue(&request.query)
    } else {
        0
    };
    let threshold = if request.trigger == Trigger::Spontaneous {
        7000
    } else {
        4000
    };
    if recall < threshold {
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
        topics: ranked.into_iter().map(|(key, _)| key).collect(),
        empty: None,
    }
}
