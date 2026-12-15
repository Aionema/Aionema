use super::*;

/// UTC day numbers are relative to 1970-01-01. Weeks start on Monday.
/// Life phases are supplied by the host, never inferred from age or content.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "unit", rename_all = "snake_case")]
pub enum ReviewPeriod {
    Day { utc_day: i64 },
    Week { monday: i64 },
    Month { year: i64, month: u8 },
    Phase { label: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub period: ReviewPeriod,
    pub record: MemoryRecord,
    pub members: Vec<Member>,
    /// One member reference for each line in the projected body.
    pub milestones: Vec<RecordRef>,
}

// The Gregorian calendar repeats every 400 years. Euclidean division also
// assigns the final millisecond before the epoch to the preceding day.
fn calendar(day: i64) -> (i64, u8, u8) {
    let absolute = day + 719_162;
    let cycle = absolute.div_euclid(146_097);
    let mut remaining = absolute.rem_euclid(146_097);
    let mut year = cycle * 400 + 1;
    let leap = |y: i64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    loop {
        let days = if leap(year) { 366 } else { 365 };
        if remaining < days {
            break;
        }
        remaining -= days;
        year += 1;
    }
    let february = if leap(year) { 29 } else { 28 };
    let months = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut month = 0;
    while remaining >= months[month] {
        remaining -= months[month];
        month += 1;
    }
    (year, month as u8 + 1, remaining as u8 + 1)
}

fn date(day: i64) -> String {
    let (year, month, day) = calendar(day);
    format!("{year:04}-{month:02}-{day:02}")
}

impl ReviewPeriod {
    fn identity(&self, first: &RecordRef) -> (String, String) {
        match self {
            Self::Day { utc_day } => (format!("day/{utc_day}"), date(*utc_day)),
            Self::Week { monday } => (
                format!("week/{monday}"),
                format!("Week of {}", date(*monday)),
            ),
            Self::Month { year, month } => (
                format!("month/{year}/{month}"),
                format!("{year:04}-{month:02}"),
            ),
            Self::Phase { label } => (format!("phase/{}", first.id), label.clone()),
        }
    }
}

pub(super) fn collect(rows: &[Row<'_>], revision: u64) -> Result<Vec<Review>, MemoryError> {
    let mut buckets: BTreeMap<ReviewPeriod, Vec<usize>> = BTreeMap::new();
    for (index, row) in rows.iter().enumerate() {
        if !row.member.action.personal() {
            continue;
        }
        // A decision or receipt occurred when the host recorded it. A date
        // inside the contemplated action is not the date of the decision.
        let utc_day = row.member.known.from.div_euclid(DAY);
        let monday = utc_day - (utc_day + 3).rem_euclid(7);
        let (year, month, _) = calendar(utc_day);
        for period in [
            ReviewPeriod::Day { utc_day },
            ReviewPeriod::Week { monday },
            ReviewPeriod::Month { year, month },
        ] {
            buckets.entry(period).or_default().push(index);
        }
        if let Some(label) = &row.cues.phase {
            buckets
                .entry(ReviewPeriod::Phase {
                    label: label.clone(),
                })
                .or_default()
                .push(index);
        }
    }
    buckets
        .into_iter()
        .map(|(period, ids)| {
            let (id, title) = period.identity(&rows[ids[0]].member.source);
            let key = RecordRef {
                id: format!("review/{id}"),
                version: revision,
            };
            let (mut record, milestones) =
                project(rows, &ids, key, MemoryKind::Autobiographical, title)?;
            record.valid = Some(Period {
                from: rows[ids[0]].member.known.from,
                until: record.known.from.checked_add(1),
            });
            let members = ids.iter().map(|&i| rows[i].member.clone()).collect();
            Ok(Review {
                period,
                record,
                milestones,
                members,
            })
        })
        .collect()
}
