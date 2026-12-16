//! Local calendar and conversation cues for already authorized records.
//! All intervals are half-open UTC milliseconds. A missing effective date
//! stays unknown, independently of when the host learned about a record.
use super::{
    MemoryKind, MemoryRecord, Period, Status, Trigger,
    policy::{Hit, Topic},
};
use std::collections::{BTreeMap, BTreeSet};

const MINUTE: i64 = 60_000;
const DAY: i64 = 1440 * MINUTE;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Axis {
    None,
    Effective,
    Known,
    Undated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Intent {
    pub trigger: Trigger,
    pub declined: bool,
    pub switched: bool,
    /// Only unambiguous effective-time restrictions belong in RecallRequest.valid.
    pub valid: Option<Period>,
    /// Soft preference. Never use as an admission filter.
    pub approximate: Option<Period>,
    pub known_at: i64,
    pub historical: bool,
    pub offset_minutes: i16,
    /// An as-of question has no safe knowledge cutoff. Abstain or clarify.
    pub unresolved: bool,
    axis: Axis,
}

impl Intent {
    /// A structured time filter is a hard interval even if the free text
    /// does not contain a date expression.
    pub fn constrain(&mut self, window: Period) {
        self.valid = Some(window);
        self.approximate = None;
        self.axis = Axis::Effective;
        self.historical = true;
    }

    /// Apply hard date constraints before any lexical, graph or vector rank.
    /// An instant with no end is not a permanent state of the world.
    pub fn accepts(&self, row: &MemoryRecord) -> bool {
        if self.unresolved || !row.known.contains(self.known_at) {
            return false;
        }
        if self.axis == Axis::Undated {
            return row.valid.is_none();
        }
        self.valid.is_none_or(|window| {
            row.valid.is_some_and(|v| {
                window.intersects(v)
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

    /// Distinguish an unavailable temporal lane from a search with no hits.
    pub fn has_time(&self) -> bool {
        self.axis != Axis::None && !self.declined && !self.unresolved
    }
}

fn contains(q: &str, terms: &str) -> bool {
    terms.split('|').any(|needle| {
        q.match_indices(needle).any(|(i, _)| {
            !needle.is_ascii()
                || (!q[..i].ends_with(|c: char| c.is_ascii_alphanumeric())
                    && !q[i + needle.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
        })
    })
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .replace(['’', '‘'], "'")
        .replace('：', ":")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decline(q: &str) -> bool {
    contains(
        q,
        "别提|别再提|不要提|不要再提|不想提|不想再提|不想再听|不聊这个|别再聊|不想聊|不想再聊|不想再谈|别再问|别再说|不想再说|\
        不愿提|别告诉别人|don't mention|do not mention|don't bring|do not bring|\
        stop bringing|stop mentioning|never mention|\
        drop the subject|forget about it|don't want to talk|\
        stop talking about|don't discuss|do not discuss|keep this private|\
        leave it alone",
    )
}

fn switched(q: &str) -> bool {
    contains(
        q,
        "换个话题|换话题|说回|另一个话题|回到刚才|题外话|顺便问|change the subject|switch topics|\
        change topics|new topic|back to|by the way",
    )
}

fn explicit(q: &str) -> bool {
    q.starts_with("remember ")
        || contains(
            q,
            "记得吗|还记得|你记得|记不记得|回忆一下|回顾一下|帮我查|帮我找|查一下|翻一下|想得起来|提醒我|上次说|之前说|什么时候|\
        do you remember|can you remember|do you recall|what did|when did|\
        who said|where did|what happened|remind me|can you recall|look up|\
        recap|tell me about|do you still remember",
        ) && (!q.starts_with("我还记得") || q.contains(['?', '？']))
}

fn number(s: &str) -> Option<i64> {
    if s.bytes().all(|c| c.is_ascii_digit()) {
        return s.parse().ok();
    }
    if let Some(i) = "one two three four five six seven eight nine ten eleven twelve"
        .split_whitespace()
        .position(|word| word == s)
    {
        return Some(i as i64 + 1);
    }
    let digit = |c| match c {
        '〇' | '零' => Some(0),
        '两' => Some(2),
        c => "一二三四五六七八九"
            .chars()
            .position(|v| v == c)
            .map(|i| i as i64 + 1),
    };
    if let Some((a, b)) = s.split_once('十') {
        let d = |v: &str, default| {
            if v.is_empty() {
                Some(default)
            } else if v.chars().count() == 1 {
                digit(v.chars().next()?)
            } else {
                None
            }
        };
        return Some(10 * d(a, 1)? + d(b, 0)?);
    }
    s.chars()
        .try_fold(0i64, |n, c| n.checked_mul(10)?.checked_add(digit(c)?))
}

fn tokens(q: &str) -> Vec<&str> {
    let class = |c: char| {
        if c.is_ascii_alphabetic() {
            1
        } else if c.is_ascii_digit() {
            2
        } else if "零〇一二两三四五六七八九十".contains(c) {
            3
        } else {
            0
        }
    };
    let mut parts = Vec::new();
    let mut iter = q.char_indices().peekable();
    while let Some((at, c)) = iter.next() {
        if c.is_whitespace() {
            continue;
        }
        let kind = class(c);
        if kind != 0 {
            while iter.next_if(|&(_, v)| class(v) == kind).is_some() {}
        }
        parts.push(&q[at..iter.peek().map_or(q.len(), |p| p.0)]);
    }
    parts
}

fn zone(tokens: &[&str], default: i16) -> (i16, bool) {
    let mut chosen = None;
    let mut uncertain = false;
    for (i, &term) in tokens.iter().enumerate() {
        let rest = &tokens[i..];
        let offset = if rest.starts_with(&["北", "京", "时", "间"])
            || rest.starts_with(&["东", "八", "区"])
        {
            Some(480)
        } else if matches!(term, "utc" | "gmt")
            || (matches!(term, "+" | "-" | "z")
                && ((i >= 3 && tokens[i - 2] == ":" && number(tokens[i - 1]).is_some())
                    || (i >= 5 && tokens[i - 2] == "." && tokens[i - 4] == ":")
                    || (matches!(term, "+" | "-")
                        && rest.get(2) == Some(&":")
                        && rest.get(1).is_some_and(|s| s.len() == 2))))
        {
            let tail = if matches!(term, "utc" | "gmt") {
                &rest[1..]
            } else {
                rest
            };
            if matches!(tail.first(), Some(&"+") | Some(&"-")) {
                let parsed = (|| {
                    let n = *tail.get(1)?;
                    if !n.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    let (h, m) = match n.len() {
                        4 => (number(&n[..2])?, number(&n[2..])?),
                        1 | 2 => (
                            number(n)?,
                            if tail.get(2) == Some(&":") {
                                let m = *tail.get(3)?;
                                if m.len() != 2 {
                                    return None;
                                }
                                number(m)?
                            } else {
                                0
                            },
                        ),
                        _ => return None,
                    };
                    let minutes = (h * 60 + m) * if tail[0] == "-" { -1 } else { 1 };
                    (m < 60 && (-720..=840).contains(&minutes)).then_some(minutes as i16)
                })();
                uncertain |= parsed.is_none();
                parsed
            } else {
                Some(0)
            }
        } else {
            uncertain |= matches!(term, "cst" | "ist" | "pst" | "est");
            None
        };
        if let Some(offset) = offset {
            uncertain |= chosen.is_some_and(|prior| prior != offset);
            chosen = Some(offset);
        }
    }
    let base = if (-720..=840).contains(&default) {
        default
    } else {
        0
    };
    (chosen.unwrap_or(base), uncertain)
}

fn january(year: i64) -> i64 {
    let y = year - 1;
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) - 719162
}

fn lengths(year: i64) -> [i64; 12] {
    [
        31,
        28 + i64::from(january(year + 1) - january(year) == 366),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ]
}

fn local_month(day: i64) -> (i64, i64) {
    let mut year = 1970 + day * 400 / 146097;
    while january(year) > day {
        year -= 1
    }
    while january(year + 1) <= day {
        year += 1
    }
    let mut remaining = day - january(year);
    for (i, length) in lengths(year).into_iter().enumerate() {
        if remaining < length {
            return (year, i as i64 + 1);
        }
        remaining -= length;
    }
    unreachable!("a day in the Gregorian year")
}

#[derive(Clone, Copy)]
struct Calendar {
    today: i64,
    year: i64,
    month: i64,
    zone: i64,
}

impl Calendar {
    fn new(now: i64, minutes: i16) -> Self {
        let zone = i64::from(minutes) * MINUTE;
        let today = now.saturating_add(zone).div_euclid(DAY);
        let (year, month) = local_month(today);
        Self {
            today,
            year,
            month,
            zone,
        }
    }

    fn days(self, start: i64, count: i64) -> Option<Period> {
        let from = start.checked_mul(DAY)?.checked_sub(self.zone)?;
        Some(Period {
            from,
            until: Some(from.checked_add(count.checked_mul(DAY)?)?),
        })
    }

    fn date(self, y: i64, m: i64, d: Option<i64>) -> Option<Period> {
        if !(1..=9999).contains(&y) || !(1..=12).contains(&m) {
            return None;
        }
        let lengths = lengths(y);
        let i = m as usize - 1;
        let start = january(y) + lengths[..i].iter().sum::<i64>();
        match d {
            Some(day) if (1..=lengths[i]).contains(&day) => self.days(start + day - 1, 1),
            None => self.days(start, lengths[i]),
            _ => None,
        }
    }

    fn months_ago(self, n: i64) -> Option<Period> {
        let abs = self.year * 12 + self.month - 1 - n;
        self.date(abs.div_euclid(12), abs.rem_euclid(12) + 1, None)
    }
}

fn month_name(word: &str) -> Option<i64> {
    "january february march april may june july august september october november december"
        .split_whitespace()
        .position(|m| m == word || (word.len() == 3 && m.starts_with(word)))
        .map(|i| i as i64 + 1)
}

#[derive(Clone, Copy)]
struct Anchor {
    interval: Period,
    width: usize,
    soft: bool,
}

fn anchor(t: &[&str], cal: Calendar) -> Option<Anchor> {
    let monday = cal.today - (cal.today + 3).rem_euclid(7);
    let at = |interval: Option<Period>, width, soft| {
        Some(Anchor {
            interval: interval?,
            width,
            soft,
        })
    };
    let day = |n, width| at(cal.days(cal.today + n, 1), width, false);
    match t {
        ["前", "天", ..] => return day(-2, 2),
        ["昨", "天" | "日", ..] => return day(-1, 2),
        ["今", "天" | "日", ..] => return day(0, 2),
        ["明", "天" | "日", ..] => return day(1, 2),
        ["去" | "今" | "明", "年", ..] => {
            let y = cal.year
                + match t[0] {
                    "去" => -1,
                    "明" => 1,
                    _ => 0,
                };
            if t.get(3) == Some(&"月") {
                let m = number(t.get(2)?)?;
                let d = t.get(4).and_then(|v| number(v));
                return at(cal.date(y, m, d), if d.is_some() { 5 } else { 4 }, false);
            }
            return at(cal.days(january(y), january(y + 1) - january(y)), 2, false);
        }
        ["最", "近", n, "天", ..]
        | ["过", "去", n, "天", ..]
        | ["last" | "past", n, "days", ..] => {
            let n = number(n).filter(|n| (1..=3660).contains(n))?;
            return at(
                cal.days(cal.today - n + 1, n),
                if t[0].is_ascii() { 3 } else { 4 },
                false,
            );
        }
        ["day", "before", "yesterday", ..] => return day(-2, 3),
        ["yesterday", ..] => return day(-1, 1),
        ["today", ..] => return day(0, 1),
        ["tomorrow", ..] => return day(1, 1),
        [
            adj @ ("上" | "本" | "这" | "下" | "last" | "this" | "next" | "previous"),
            ..,
        ] => {
            let shift = match *adj {
                "上" | "last" | "previous" => -1,
                "下" | "next" => 1,
                _ => 0,
            };
            let skip = 1 + usize::from(t.get(1) == Some(&"个"));
            let unit = t.get(skip)?;
            match *unit {
                "week" | "周" | "星" => {
                    let n = skip
                        + if *unit == "星" && t.get(skip + 1) == Some(&"期") {
                            2
                        } else if *unit == "星" {
                            return None;
                        } else {
                            1
                        };
                    let dow = t.get(n).and_then(|s| {
                        if matches!(*s, "天" | "日") {
                            Some(7)
                        } else {
                            number(s)
                        }
                    });
                    if let Some(dow @ 1..=7) = dow {
                        return at(cal.days(monday + 7 * shift + dow - 1, 1), n + 1, false);
                    }
                    return at(cal.days(monday + 7 * shift, 7), n, false);
                }
                "month" | "月" => return at(cal.months_ago(-shift), skip + 1, false),
                "year" => {
                    let y = cal.year + shift;
                    return at(
                        cal.days(january(y), january(y + 1) - january(y)),
                        skip + 1,
                        false,
                    );
                }
                _ => {}
            }
        }
        _ => {}
    }
    if let Some(n) = number(t[0]) {
        let unit = 1 + usize::from(t.get(1) == Some(&"个"));
        if matches!(t.get(unit + 1), Some(&"ago") | Some(&"前")) && (1..=1200).contains(&n) {
            let span = match t[unit] {
                "day" | "days" | "天" => cal.days(cal.today - n, 1),
                "week" | "weeks" | "周" => cal.days(monday - 7 * n, 7),
                "month" | "months" | "月" => cal.months_ago(n),
                _ => return None,
            };
            return at(span, unit + 2, !matches!(t[unit], "天" | "day" | "days"));
        }
        if (1000..=9999).contains(&n)
            && t.get(1) == Some(&"年")
            && t.get(2).and_then(|v| number(v)).is_none()
        {
            return at(cal.days(january(n), january(n + 1) - january(n)), 2, false);
        }
        if (1000..=9999).contains(&n) && matches!(t.get(1), Some(&"-") | Some(&"/") | Some(&"年"))
        {
            let m = number(t.get(2)?)?;
            let zh = t[1] == "年";
            let mut width = if zh {
                if t.get(3) != Some(&"月") {
                    return None;
                }
                4
            } else {
                3
            };
            let has_day = if zh {
                t.get(4).is_some_and(|s| number(s).is_some())
            } else {
                t.get(3) == t.get(1)
            };
            let d = if has_day {
                let d = number(t.get(4)?)?;
                width = 5 + usize::from(matches!(t.get(5), Some(&"日") | Some(&"号")));
                Some(d)
            } else {
                None
            };
            return at(cal.date(n, m, d), width, false);
        }
        if (1..=12).contains(&n) && t.get(1) == Some(&"月") {
            let d = t.get(2).and_then(|s| number(s));
            return at(
                cal.date(cal.year - i64::from(n > cal.month), n, d),
                if d.is_some() { 3 } else { 2 },
                true,
            );
        }
        if let Some(m) = t.get(1).and_then(|s| month_name(s)) {
            let y = t
                .get(2)
                .and_then(|s| number(s))
                .filter(|y| (1000..=9999).contains(y));
            return at(
                cal.date(y.unwrap_or(cal.year), m, Some(n)),
                if y.is_some() { 3 } else { 2 },
                y.is_none(),
            );
        }
    }
    let m = month_name(t[0])?;
    let n = t.get(1).and_then(|s| number(s));
    if let Some(y @ 1000..=9999) = n {
        return at(cal.date(y, m, None), 2, false);
    }
    if n.is_none() && t[0] == "may" {
        return None;
    }
    let mut width = 1 + usize::from(n.is_some());
    if t.get(width) == Some(&",") {
        width += 1
    }
    let y = t
        .get(width)
        .and_then(|s| number(s))
        .filter(|y| (1000..=9999).contains(y));
    let year = y.unwrap_or(cal.year - i64::from(m > cal.month));
    at(
        cal.date(year, m, n),
        width + usize::from(y.is_some()),
        y.is_none(),
    )
}
fn clock(t: &[&str], a: &mut Anchor) -> Option<()> {
    let mut i = a.width;
    if matches!(t.get(i), Some(&"t") | Some(&"at")) {
        i += 1
    }
    if t.get(i + 1) != Some(&":") {
        return if t.get(a.width) == Some(&"t") {
            None
        } else {
            Some(())
        };
    }
    let mut hour = number(t.get(i)?)?;
    let minute = number(t.get(i + 2)?)?;
    if hour > 23 || minute > 59 || a.interval.until?.checked_sub(a.interval.from)? != DAY {
        return None;
    }
    i += 3;
    let mut second = 0;
    let mut millis = 0;
    let mut resolution = MINUTE;
    if t.get(i) == Some(&":") {
        second = number(t.get(i + 1)?)?;
        if second > 59 {
            return None;
        }
        resolution = 1000;
        i += 2;
        if t.get(i) == Some(&".")
            && t.get(i + 1)
                .is_some_and(|v| v.bytes().all(|c| c.is_ascii_digit()))
        {
            let digits = t[i + 1];
            if digits.len() > 3 {
                return None;
            }
            millis = number(digits)? * 10i64.pow(3 - digits.len() as u32);
            resolution = 1;
            i += 2;
        }
    }
    if matches!(t.get(i), Some(&"am") | Some(&"pm")) {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + 12 * i64::from(t[i] == "pm");
        i += 1;
    }
    let from = a
        .interval
        .from
        .checked_add((hour * 60 + minute) * MINUTE + second * 1000 + millis)?;
    a.interval = Period {
        from,
        until: Some(from.checked_add(resolution)?),
    };
    a.width = i;
    Some(())
}

fn resolve(tokens: &[&str], cal: Calendar) -> Option<Anchor> {
    let mut ranges = vec![];
    let mut at = 0;
    while at < tokens.len() {
        let year = if at > 0
            && matches!(
                tokens[at - 1],
                "in" | "before" | "after" | "during" | "year" | "of" | "since"
            )
            && !matches!(tokens.get(at + 1), Some(&"-") | Some(&"/") | Some(&"年"))
        {
            number(tokens[at])
                .filter(|n| (1000..=9999).contains(n))
                .and_then(|n| {
                    Some(Anchor {
                        interval: cal.days(january(n), january(n + 1) - january(n))?,
                        width: 1,
                        soft: false,
                    })
                })
        } else {
            None
        };
        if let Some(mut item) = year.or_else(|| anchor(&tokens[at..], cal)) {
            if clock(&tokens[at..], &mut item).is_none() {
                item.soft = true
            }
            let start = at;
            at += item.width;
            ranges.push((start, at, item));
            if ranges.len() > 2 {
                return None;
            }
        } else {
            at += 1
        }
    }
    let (a, b, mut first) = *ranges.first()?;
    if let Some(&(c, _, second)) = ranges.get(1) {
        let middle = &tokens[b..c];
        let joined = matches!(
            middle,
            ["to" | "through" | "到" | "至" | "~" | "～" | "–" | "—"]
        ) || (middle == ["and"] && tokens[..a].contains(&"between"));
        first.soft |= !joined || second.soft || first.interval.from > second.interval.from;
        first.interval.from = first.interval.from.min(second.interval.from);
        first.interval.until = first.interval.until.max(second.interval.until);
    } else if tokens[..a].ends_with(&["before"]) || tokens[b..].starts_with(&["之", "前"]) {
        first.interval = Period {
            from: i64::MIN,
            until: Some(first.interval.from),
        };
    } else if tokens[..a].ends_with(&["after"]) || tokens[b..].starts_with(&["之", "后"]) {
        first.interval = Period {
            from: first.interval.until?,
            until: None,
        };
    } else if tokens[..a].ends_with(&["since"]) || tokens[..a].ends_with(&["自"]) {
        first.interval.until = None;
    }
    Some(first)
}

/// Parse only the request text. Pass zero for UTC. Calendar weeks start on
/// Monday, and an explicit fixed offset overrides the host's default.
pub fn parse(text: &str, now_ms: i64, default_offset_minutes: i16) -> Intent {
    let q = normalize(text);
    let list = tokens(&q);
    let (offset_minutes, uncertain_zone) = zone(&list, default_offset_minutes);
    let cal = Calendar::new(now_ms, offset_minutes);
    let anchor = resolve(&list, cal);
    let declined = decline(&q);
    let latest = contains(
        &q,
        "最新|目前的结论|现在的结论|latest|current conclusion|know now|now know",
    );
    let historical = contains(&q, "截至|截止到|as of")
        || !latest
            && contains(
                &q,
                "当时知道|当时我们知道|当时你知道|那时知道|当时所知|当时的说法|当时的结论|那时我们知道|当时已知|当时掌握|know then|\
        knew then|did we know|what did you know|what was known|did you know back|known at the time|\
        当时认为|当时以为|当时了解|那时候知道",
            );
    let near = contains(
        &q,
        "最近|之前|以前|不久前|上次|前几天|前段时间|recent|recently|earlier|previously|\
        last time|before",
    );
    let unknown = contains(
        &q,
        "时间不详|日期不详|时间未知|未知日期|unknown date|undated|unknown time",
    );
    let fuzzy = uncertain_zone
        || contains(
            &q,
            "大概|大约|左右|前后|可能|好像|差不多|around|roughly|approximately|maybe",
        );
    let asks = q.contains(['?', '？'])
        || q.contains(['吗', '呢'])
        || contains(&q, "what|where|when|which|who|how|什么|哪里|哪天");
    let personal = contains(
        &q,
        "我们|咱们|我叫|我喜欢|我住|约定|承诺|爱好|那次|谁说|还欠|答应|my|our|was|were|promised|discussed|who am i",
    );
    let trigger = if !declined
        && (explicit(&q)
            || historical
            || (asks && (anchor.is_some() || latest || near || unknown || personal)))
    {
        Trigger::Explicit
    } else {
        Trigger::Implicit
    };
    let mut intent = Intent {
        trigger,
        declined,
        switched: switched(&q),
        valid: None,
        approximate: None,
        known_at: now_ms,
        historical,
        offset_minutes,
        unresolved: false,
        axis: Axis::None,
    };
    if historical {
        intent.axis = Axis::Known;
        match anchor
            .filter(|a| !fuzzy && !a.soft && a.interval.from <= now_ms)
            .and_then(|a| a.interval.until)
        {
            Some(end) => intent.known_at = now_ms.min(end.saturating_sub(1)),
            None => intent.unresolved = true,
        }
    } else if unknown {
        intent.axis = Axis::Undated;
    } else if let Some(a) = anchor {
        intent.axis = Axis::Effective;
        if fuzzy || a.soft {
            intent.approximate = Some(a.interval)
        } else {
            intent.valid = Some(a.interval)
        }
    } else if latest {
        intent.axis = Axis::Known;
    } else if near {
        intent.axis = Axis::Effective;
        intent.approximate = cal.days(cal.today - 6, 7);
    }
    intent
}

/// Time-only lane over a caller-authorized prefix. No original text is read.
/// A weak preference by itself stays below the explicit relevance threshold.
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
        let (strength, at) = match intent.axis {
            Axis::Known => (if intent.historical { 7500 } else { 3500 }, row.known.from),
            Axis::Undated if row.valid.is_none() => (7500, row.known.from),
            Axis::Effective => {
                let Some(valid) = row.valid.filter(|v| v.valid()) else {
                    continue;
                };
                if let Some(window) = intent.valid {
                    if !window.intersects(valid)
                        || (valid.until.is_none()
                            && matches!(
                                row.kind,
                                MemoryKind::Episodic
                                    | MemoryKind::Autobiographical
                                    | MemoryKind::Prospective
                            )
                            && !window.contains(valid.from))
                    {
                        continue;
                    }
                    (
                        if window.contains(valid.from) {
                            9000
                        } else {
                            4600
                        },
                        valid.from,
                    )
                } else if let Some(window) = intent.approximate {
                    let gap = if window.contains(valid.from) {
                        0
                    } else if valid.from < window.from {
                        window.from.abs_diff(valid.from)
                    } else {
                        window.until.unwrap_or(valid.from).abs_diff(valid.from)
                    };
                    let days = gap as f64 / DAY as f64;
                    (
                        (3700. / (1. + days / 14.)).round().max(1.) as u16,
                        valid.from,
                    )
                } else {
                    continue;
                }
            }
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
        .map(|(score, _, key)| Hit {
            key: key.clone(),
            strength: Some(score.0),
        })
        .collect()
}
/// One already approved turn. The host supplies opaque keys and resolves
/// explicit references. The timestamp is an observation, not a mention log.
#[derive(Clone, Copy, Debug)]
pub struct Turn<'a> {
    pub key: &'a str,
    pub speaker: &'a str,
    pub text: &'a str,
    pub at: i64,
    pub quoted: bool,
}

fn common(value: &str, choices: &str) -> bool {
    choices.split_whitespace().any(|s| s == value)
}

fn anchors(text: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let mut last = None;
    let mut word = String::new();
    for c in text.chars().take(1024).chain([' ']) {
        let han = matches!(c,'\u{3400}'..='\u{4dbf}'|'\u{4e00}'..='\u{9fff}');
        if !han && c.is_alphanumeric() {
            word.push(c)
        } else if !word.is_empty() {
            if word.len() > 1
                && !common(
                    &word,
                    "the and you what who where when your did was that they this about then but how remember would \
                    have which new topic is it to in at of do we again",
                )
            {
                keys.insert(std::mem::take(&mut word));
            }
            word.clear();
        }
        if han {
            if let Some(first) = last {
                let pair = format!("{first}{c}");
                if !common(
                    &pair,
                    "我们 你们 这个 那个 之前 上次 什么 怎么 还有 记得 后来 然后 现在 话题 换个 个话",
                ) {
                    keys.insert(pair);
                }
            }
            last = Some(c);
        } else {
            last = None
        }
    }
    keys
}

/// Suppress automatic recommendations across old and new retrieval paths.
/// Explicitly authorized recent conversation remains separately available.
pub fn skip_recommendations(text: &str) -> bool {
    let normalized = normalize(text);
    decline(&normalized) || super::policy::declined(&normalized) || greeting(&normalized)
}

fn greeting(q: &str) -> bool {
    let words: String = q.chars().filter(|c| c.is_alphanumeric()).collect();
    words.is_empty()
        || common(
            &words,
            "ok okay thanks thankyou gotit hey hello hi goodmorning bye yes no howareyou \
        你好 你好吗 嗨 谢谢 谢谢你 早安 早上好 好的 收到 嗯 嗯嗯 哈哈 晚安 再见 行 换个话题 换个话题吧 换话题 newtopic changethesubject switchtopics",
        )
}

/// A break in an implicit conversation thread. An explicit search in a new
/// topic can still run against the current question.
pub fn topic_boundary(text: &str) -> bool {
    let q = normalize(text);
    decline(&q) || super::policy::declined(&q) || greeting(&q) || switched(&q)
}

/// A continuation without a new subject. Do not treat a question containing
/// an extra name, date, qualifier or exclusion as an unqualified pointer.
pub fn follow_up(text: &str) -> bool {
    let compact: String = normalize(text)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    common(
        &compact,
        "后来呢 然后呢 还有呢 那件事 那件事呢 那个呢 那后来呢 那然后呢 怎么样了 然后怎样 接着呢 继续 继续说 继续讲 接着说 结果呢 \
        whataboutit andthen whathappenednext whataboutthat whatelse goon thenwhathappened \
        whathappenedthen whathappenedtoit tellmemore continue whatnext howdidthatgo",
    )
}

/// Bounded text-only terms for the host's local, permission-filtered lookup.
/// Do not propagate query operators, dates alone or conversation scaffolding.
pub fn topic_terms(text: &str) -> Vec<String> {
    let q = normalize(text);
    if skip_recommendations(&q) || follow_up(&q) {
        return Vec::new();
    }
    const FILLER: &str = "an for from on and or as with has had are this those these their our my me they he she him her them you your \
        can could would should tell know think now today yesterday tomorrow again more next said says please thanks yes just also still only \
        very much new old got really well thing about there here how question time day week \
        这个 那个 他们 她们 我们 这些 那些 今天 明天 昨天 时间 时候 刚才 之前 这里 那里 可以 这样 关于 一下 提到 再说 真的 还是 已经 一起 以后 因为 知道 觉得 继续 后来 然后";
    anchors(&q)
        .into_iter()
        .filter(|word| {
            word.len() <= 96 && word.chars().any(char::is_alphabetic) && !common(word, FILLER)
        })
        .take(12)
        .collect()
}

/// Rank up to three distinct topic anchors. History is oldest first. A vague
/// follow-up can retain several plausible antecedents instead of assigning
/// the last speaker's message to the requester.
pub fn topics(current: Turn<'_>, history: &[Turn<'_>]) -> Vec<Topic> {
    let q = normalize(current.text);
    if skip_recommendations(&q) {
        return vec![];
    }
    let switched_now = switched(&q);
    let focus = anchors(&q);
    let follow = follow_up(&q);
    let mut best = BTreeMap::new();
    let mut carry = !switched_now;
    for (i, prior) in history.iter().rev().enumerate() {
        if i >= 32 && !prior.quoted {
            continue;
        }
        if prior.at > current.at || prior.key == current.key || !super::identifier(prior.key) {
            continue;
        }
        let text = normalize(prior.text);
        if decline(&text) || super::policy::declined(&text) {
            break;
        }
        if greeting(&text) {
            break;
        }
        if follow_up(&text) && !prior.quoted {
            continue;
        }
        let across = switched(&text);
        let allowed = carry || prior.quoted;
        if across {
            carry = false
        }
        if !allowed {
            continue;
        }
        let other = anchors(&text);
        let shared = focus.intersection(&other).count();
        let age = current.at.saturating_sub(prior.at);
        if switched_now && shared == 0 {
            continue;
        }
        if !prior.quoted && shared == 0 && !(follow && !other.is_empty() && age < DAY) {
            continue;
        }
        let same = prior.speaker == current.speaker;
        let specificity = if prior.quoted {
            9500
        } else if shared > 0 {
            7500
        } else {
            4100
        };
        let continuity = if shared > 0 {
            8400
        } else if same {
            6500
        } else {
            4400
        };
        let salience = if age < 30 * MINUTE {
            6500
        } else if age < DAY {
            4600
        } else {
            3200
        };
        let topic = Topic {
            key: prior.key.to_owned(),
            specificity,
            continuity,
            salience,
            quoted: prior.quoted,
            changed: switched_now,
            last_mentioned: None,
        };
        let rank = (prior.quoted, shared, same, prior.at);
        let slot = best
            .entry(prior.key)
            .or_insert_with(|| (rank, topic.clone()));
        if rank > slot.0 {
            *slot = (rank, topic)
        }
    }
    let mut output: Vec<_> = best.into_values().collect();
    output.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.key.cmp(&b.1.key)));
    if output.is_empty() && !focus.is_empty() && !follow && super::identifier(current.key) {
        return vec![Topic {
            key: current.key.into(),
            specificity: 6000,
            continuity: 2000,
            salience: 5000,
            changed: switched_now || !history.is_empty(),
            ..Topic::default()
        }];
    }
    output.into_iter().take(3).map(|(_, topic)| topic).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::long_term::{CONTRACT, Direction, EvidenceRef, Partition, Provenance, RecordRef};
    use aionema_life::{Audience, Scope};

    const MARCH: i64 = 1_709_251_200_000; // 2024-03-01T00:00:00Z, Friday
    const NOW: i64 = MARCH + 23 * 60 * MINUTE;
    fn period(from: i64, until: i64) -> Period {
        Period {
            from,
            until: Some(until),
        }
    }

    #[test]
    fn local_calendar_days_and_overrides_observe_half_open_boundaries() {
        let leap = period(MARCH - DAY, MARCH);
        for q in [
            "昨天发生什么？",
            "2024-02-29",
            "二〇二四年二月二十九日",
            "February 29, 2024",
            "29 Feb 2024",
        ] {
            assert_eq!(parse(q, NOW, 0).valid, Some(leap), "{q}");
        }
        let offset = 8 * 60 * MINUTE;
        assert_eq!(
            parse("yesterday UTC+08:00", NOW, -300).valid,
            Some(period(MARCH - offset, MARCH + DAY - offset))
        );
        assert_eq!(parse("北京时间昨天", NOW, 0).offset_minutes, 480);
        assert_eq!(parse("today GMT-0530", NOW, 480).offset_minutes, -330);
        let from = MARCH + 90 * MINUTE;
        assert_eq!(
            parse("2024-03-01T03:30+02:00", NOW, -120).valid,
            Some(period(from, from + MINUTE))
        );
        assert_eq!(
            parse("2024-03-01T01:30:00Z", NOW, 60).valid,
            Some(period(from, from + 1000))
        );
        assert_eq!(
            parse("2024-03-01T01:30:00.125Z", NOW, 60).valid,
            Some(period(from + 125, from + 126))
        );
        assert_eq!(
            parse("in 2024", NOW, 0).valid,
            parse("2024年", NOW, 0).valid
        );
        assert!(parse("in 2024", NOW, 0).has_time());
        assert!(!parse("Order 2024", NOW, 0).has_time());
        assert_eq!(parse("yesterday -05:00", NOW, 0).offset_minutes, -300);
        assert_eq!(
            parse("2024-02-27 to 2024-02-29", NOW, 0).valid,
            Some(period(MARCH - 3 * DAY, MARCH))
        );
        assert_eq!(
            parse("上周三", NOW, 0).valid,
            Some(period(MARCH - 9 * DAY, MARCH - 8 * DAY))
        );
        assert_eq!(
            parse("last week", NOW, 0).valid,
            Some(period(MARCH - 11 * DAY, MARCH - 4 * DAY))
        );
        assert_eq!(
            parse("上个月", NOW, 0).valid,
            Some(period(MARCH - 29 * DAY, MARCH))
        );
        assert_eq!(
            parse("过去7天", NOW, 0).valid,
            Some(period(MARCH - 6 * DAY, MARCH + DAY))
        );
    }

    #[test]
    fn ambiguous_hints_do_not_filter_and_unknown_dates_stay_unknown() {
        for q in [
            "最近",
            "之前",
            "三个月前",
            "three months ago",
            "二月",
            "around 2024-02-01",
            "昨天或今天",
            "today UTC+15:30",
        ] {
            let intent = parse(q, NOW, 0);
            assert!(
                intent.valid.is_none() && intent.approximate.is_some(),
                "{q}"
            );
        }
        assert_eq!(
            parse("three months ago", NOW, 0).approximate,
            Some(period(MARCH - 91 * DAY, MARCH - 60 * DAY))
        );
        for q in [
            "2023-02-29",
            "2024-04-31",
            "2024-13-09",
            "2024-03-01T25:99",
            "2024-03-01 or yesterday",
        ] {
            assert!(parse(q, NOW, 0).valid.is_none(), "{q}");
        }
        for now in [i64::MAX, i64::MIN] {
            let _ = parse("three months ago", now, 840);
            let _ = parse("today", now, -720);
        }
        let mut unknown = row(1);
        unknown.valid = None;
        unknown.body = "February 29, 2024".into();
        let docs = [unknown];
        assert!(hits(&parse("yesterday", NOW, 0), &docs, 5).is_empty());
        assert_eq!(hits(&parse("undated", NOW, 0), &docs, 5).len(), 1);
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
    fn past_knowledge_and_latest_revision_use_separate_axes() {
        let mut old = row(1);
        old.status = Status::Superseded;
        old.known.until = Some(MARCH);
        let mut current = row(2);
        current.known.from = MARCH;
        let mut revoked = row(3);
        revoked.status = Status::Revoked;
        let docs = [old, current, revoked];
        let earlier = parse("What did we know as of 2024-02-29?", NOW, 0);
        assert!(earlier.historical && earlier.valid.is_none());
        assert_eq!(
            parse("What did you know yesterday?", NOW, 0).known_at,
            MARCH - 1
        );
        assert!(!parse("What is the latest conclusion?", NOW, 0).historical);
        assert_eq!(earlier.known_at, MARCH - 1);
        assert_eq!(hits(&earlier, &docs, 3)[0].key.version, 1);
        let latest = parse("上周三的最新结论是什么？", NOW, 0);
        assert!(!latest.historical);
        assert_eq!(hits(&latest, &docs, 3)[0].key.version, 2);
        let ambiguous = parse("当时我们知道什么？", NOW, 0);
        assert!(ambiguous.unresolved && hits(&ambiguous, &docs, 3).is_empty());
        assert!(parse("as of tomorrow", NOW, 0).unresolved);
        assert!(hits(&parse("today", NOW, 0), &docs, 3).is_empty());
        assert_eq!(hits(&parse("recently", NOW, 0), &docs, 3).len(), 1);
    }

    fn turn<'a>(key: &'a str, speaker: &'a str, text: &'a str) -> Turn<'a> {
        Turn {
            key,
            speaker,
            text,
            at: NOW,
            quoted: false,
        }
    }

    #[test]
    fn quotes_competing_threads_and_declines_are_distinct() {
        let mut past = [
            turn("old", "a", "The ferry timetable"),
            turn("last", "b", "Guitar lessons"),
        ];
        let ask = |q| turn("q", "a", q);
        assert_eq!(topics(ask("What about the ferry?"), &past)[0].key, "old");
        assert_eq!(topics(ask("然后呢？"), &past).len(), 2);
        past[1].quoted = true;
        assert_eq!(topics(ask("and then?"), &past)[0].key, "last");
        let next = topics(ask("New topic: greenhouse"), &past);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].key, "q");
        assert!(next[0].changed);
        for q in [
            "你好！",
            "hi",
            "thanks",
            "换个话题",
            "别再提渡轮",
            "don't mention that",
        ] {
            assert!(topics(ask(q), &past).is_empty(), "{q}");
        }
        assert!(parse("不要再提这件事", NOW, 0).declined);
        assert_eq!(
            parse("还记得那次渡轮吗？", NOW, 0).trigger,
            Trigger::Explicit
        );
        assert_eq!(
            parse("I remember that ferry", NOW, 0).trigger,
            Trigger::Implicit
        );
        assert_eq!(
            parse("Where was the observatory?", NOW, 0).trigger,
            Trigger::Explicit
        );
        assert_eq!(
            parse("我们的约定是什么？", NOW, 0).trigger,
            Trigger::Explicit
        );
        assert_eq!(parse("How are you?", NOW, 0).trigger, Trigger::Implicit);
    }
}
