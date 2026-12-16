//! Time-only retrieval over a host-authorized prefix. The planner supplies
//! structured UTC bounds. Text never determines the clock or time axis.
use super::{MemoryKind, MemoryRecord, Period, Status, policy::Hit};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Intent {
    pub known_at: i64,
    pub valid: Option<Period>,
    pub historical: bool,
}

impl Intent {
    pub fn current(now: i64) -> Self {
        Self {
            known_at: now,
            valid: None,
            historical: false,
        }
    }

    /// The caller has checked this instant against the authorized watermark.
    pub fn as_of(&mut self, known_at: i64) {
        self.known_at = known_at;
        self.historical = true;
    }

    pub fn constrain(&mut self, period: Period) {
        self.valid = Some(period);
        self.historical = true;
    }

    /// Check knowledge and effective time before ranking in any channel.
    /// A one-time event with no end must not become an everlasting fact.
    pub fn accepts(&self, row: &MemoryRecord) -> bool {
        row.known.contains(self.known_at)
            && self.valid.is_none_or(|window| {
                window.valid()
                    && row.valid.is_some_and(|v| {
                        v.valid()
                            && window.intersects(v)
                            && (v.until.is_some()
                                || !matches!(
                                    row.kind,
                                    MemoryKind::Episodic
                                        | MemoryKind::Autobiographical
                                        | MemoryKind::Prospective
                                )
                                || window.contains(v.from))
                    })
            })
    }

    pub fn has_time(&self) -> bool {
        self.historical || self.valid.is_some()
    }
}

pub fn hits(intent: &Intent, records: &[MemoryRecord], limit: usize) -> Vec<Hit> {
    if !intent.has_time() || limit == 0 {
        return vec![];
    }
    let mut ranked = Vec::new();
    for row in records {
        if !intent.accepts(row)
            || !(matches!(row.status, Status::Current | Status::Disputed)
                || row.status == Status::Superseded && intent.historical)
        {
            continue;
        }
        let (strength, at) = match (intent.valid, row.valid) {
            (Some(window), Some(valid)) => (
                if window.contains(valid.from) {
                    9000
                } else {
                    4600
                },
                valid.from,
            ),
            (None, _) => (7500, row.known.from),
            _ => continue,
        };
        ranked.push((std::cmp::Reverse(strength), std::cmp::Reverse(at), &row.key));
    }
    ranked.sort_unstable();
    let mut seen = BTreeSet::new();
    ranked
        .into_iter()
        .filter(|(_, _, key)| seen.insert(*key))
        .take(limit.min(64))
        .map(|(strength, _, key)| Hit {
            key: key.clone(),
            strength: Some(strength.0),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::long_term::{CONTRACT, Direction, EvidenceRef, Partition, Provenance, RecordRef};
    use aionema_life::{Audience, Scope};

    const MINUTE: i64 = 60_000;
    const DAY: i64 = 1440 * MINUTE;
    const MARCH: i64 = 1_709_251_200_000; // 2024-03-01T00:00:00Z, Friday
    const NOW: i64 = MARCH + 23 * 60 * MINUTE;
    fn period(from: i64, until: i64) -> Period {
        Period {
            from,
            until: Some(until),
        }
    }

    fn row(version: u64) -> MemoryRecord {
        MemoryRecord {
            schema: CONTRACT,
            partition: Partition {
                life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#).unwrap(),
                branch: "native".into(),
                scope: Scope {
                    platform: "console".into(),
                    account: "lab".into(),
                    audience: Audience::Group,
                    conversation: "synthetic".into(),
                    topic: None,
                },
            },
            key: RecordRef {
                id: "arch".into(),
                version,
            },
            kind: MemoryKind::Semantic,
            title: String::new(),
            body: "source".into(),
            participants: vec![],
            claimant: None,
            subject: None,
            evidence: vec![EvidenceRef::new("e", Direction::Incoming, 1)],
            parents: vec![],
            provenance: Provenance::SelfReport,
            confidence: 10000,
            importance: 5000,
            valid: Some(period(MARCH - 9 * DAY, MARCH - 8 * DAY)),
            known: Period {
                from: MARCH - 8 * DAY,
                until: None,
            },
            sequence: version,
            status: Status::Current,
        }
    }

    #[test]
    fn known_time_checks_retirements_independently_of_valid_time() {
        let mut old = row(1);
        old.status = Status::Superseded;
        old.known.until = Some(MARCH);
        let mut current = row(2);
        current.known.from = MARCH;
        let mut revoked = row(3);
        revoked.status = Status::Revoked;
        let docs = [old, current, revoked];
        let mut chosen = Intent::current(NOW);
        assert!(hits(&chosen, &docs, 3).is_empty());
        chosen.as_of(MARCH - 1);
        let result = hits(&chosen, &docs, 3);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].key.version, 1);
        chosen.as_of(MARCH);
        assert_eq!(hits(&chosen, &docs, 3)[0].key.version, 2);
        chosen.constrain(period(MARCH - 8 * DAY, MARCH));
        assert!(hits(&chosen, &docs, 3).is_empty());
    }

    #[test]
    fn event_instants_do_not_extend_into_later_windows() {
        let mut event = row(1);
        event.kind = MemoryKind::Episodic;
        event.valid = Some(Period {
            from: MARCH,
            until: None,
        });
        let mut intent = Intent::current(NOW);
        intent.constrain(period(MARCH + 1, NOW));
        assert!(!intent.accepts(&event));
        intent.constrain(period(MARCH, MARCH + 1));
        assert!(intent.accepts(&event));
        intent.constrain(period(NOW, MARCH));
        assert!(!intent.accepts(&event));
        event.valid = None;
        assert!(!intent.accepts(&event));
    }
}
