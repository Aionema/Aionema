//! Resolve a whole quoted time phrase against the observation clock.
//! Unclear or elapsed times never roll forward to a convenient future date.

const MINUTE: i64 = 60_000;
const DAY: i64 = 1440 * MINUTE;

/// A quoted substring can still omit the date, a digit, or a qualification.
/// Check the local boundaries without treating unrelated items as alternatives.
pub(super) fn quoted_due_at(
    text: &str,
    phrase: &str,
    observed_ms: i64,
    offset_minutes: i16,
) -> Option<i64> {
    let due = due_at(phrase, observed_ms, offset_minutes)?;
    text.match_indices(phrase)
        .any(|(i, _)| complete(&text[..i], phrase, &text[i + phrase.len()..]))
        .then_some(due)
}

fn complete(left: &str, phrase: &str, right: &str) -> bool {
    let joined = |c: char| c.is_ascii_alphanumeric() || c.is_numeric();
    if left.ends_with(joined) || right.starts_with(joined) {
        return false;
    }
    let boundary = |c: char| !c.is_ascii_alphabetic();
    let mut before = left.trim_end();
    if before
        .rsplit(boundary)
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("at"))
    {
        before = before[..before.len() - 2].trim_end();
    }
    let after = right.trim_start();
    let digit = |c: char| c.is_numeric() || "零〇一二两三四五六七八九十百千万".contains(c);
    if before
        .trim_end_matches(['.', '．', ':', '：', '/', '-'])
        .ends_with(digit)
        || before.ends_with(['+', '-', '−', '~', '～'])
        || after
            .strip_prefix(['+', '-', '−', '.', '．', ':', '：', '/', '~', '～'])
            .is_some_and(|s| s.trim_start().starts_with(digit))
        || (phrase.ends_with('点') && (after.starts_with(digit) || after.starts_with(['半', '多'])))
        || (phrase.starts_with(digit) && (before.ends_with("小时") || before.ends_with("分钟")))
        || after.starts_with(|c: char| c.is_numeric())
    {
        return false;
    }
    let prefix = "约 大概 大致 差不多 可能 估计 或 或者 还是 今天 明天 后天 昨天 今晚 明晚 明早
                  早上 上午 中午 下午 晚上 凌晨 周日 周天 星期天 星期日 日 号";
    let suffix = "左右 前后 附近 大概 或 还是 之前 之后 以前 以后 -ish";
    if prefix.split_whitespace().any(|w| before.ends_with(w))
        || suffix.split_whitespace().any(|w| after.starts_with(w))
        || ((phrase.starts_with('周') || phrase.starts_with("星期"))
            && before.ends_with(['下', '本', '这']))
        || (phrase.starts_with(['早', '晚']) && before.ends_with(['今', '明']))
    {
        return false;
    }
    let prev = before.rsplit(boundary).next().unwrap_or_default();
    let next = after
        .trim_start_matches([',', '，'])
        .trim_start()
        .split(boundary)
        .next()
        .unwrap_or_default();
    let days = "today tomorrow yesterday monday tuesday wednesday thursday friday saturday sunday";
    let listed = |word: &str, list: &str| {
        list.split_whitespace()
            .any(|w| word.eq_ignore_ascii_case(w))
    };
    let fuzzy = "about around roughly approximately maybe before after between within by either or";
    let start = phrase.split_whitespace().next().unwrap_or_default();
    !(listed(prev, fuzzy)
        || listed(prev, days)
        || listed(next, days)
        || listed(next, "am pm z utc gmt or ish")
        || (listed(prev, "this next") && listed(start, days)))
}

pub(super) fn due_at(fragment: &str, observed_ms: i64, offset_minutes: i16) -> Option<i64> {
    if fragment.len() > 128
        || fragment.chars().any(char::is_control)
        || !(-720..=840).contains(&offset_minutes)
    {
        return None;
    }
    let text = fragment.trim().to_ascii_lowercase().replace('：', ":");
    let s = text.as_str();
    let offset = i64::from(offset_minutes) * MINUTE;
    let due = if let Some(delay) = delay_ms(s) {
        observed_ms.checked_add(delay)?
    } else if s.as_bytes().get(4) == Some(&b'-') {
        let (date, time) = s.split_once(['t', ' '])?;
        let (year, rest) = date.split_once('-')?;
        let (month, day) = rest.split_once('-')?;
        let (time, zone) = zone(time.trim_start(), offset)?;
        if s.as_bytes()[date.len()] == b't'
            && (date.len() != 10
                || time.as_bytes().get(2) != Some(&b':')
                || !time
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b':' | b'.')))
        {
            return None;
        }
        calendar_day(year, month, day)? * DAY + clock(time)? - zone
    } else {
        let today = observed_ms.checked_add(offset)?.div_euclid(DAY);
        let (day, time) = local_day(s, today)?;
        day.checked_mul(DAY)?
            .checked_add(clock(time.trim_start())?)?
            .checked_sub(offset)?
    };
    (due > observed_ms).then_some(due)
}

fn decimal(s: &str) -> Option<i64> {
    s.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| s.parse().ok())?
}

fn number(s: &str) -> Option<i64> {
    let digit = |n: &str| {
        ["一", "二", "三", "四", "五", "六", "七", "八", "九"]
            .iter()
            .position(|&d| d == n)
            .map(|d| d as i64 + 1)
    };
    if let Some((tens, ones)) = s.split_once('十') {
        let tens = if tens.is_empty() { 1 } else { digit(tens)? };
        let ones = if ones.is_empty() { 0 } else { digit(ones)? };
        return Some(tens * 10 + ones);
    }
    match s {
        "两" => Some(2),
        "零" => Some(0),
        _ => decimal(s).or_else(|| digit(s)),
    }
}

fn delay_ms(s: &str) -> Option<i64> {
    let (n, unit) = if let Some(d) = s.strip_suffix('后') {
        let d = d.strip_suffix('之').unwrap_or(d);
        d.split_at(d.find(['秒', '分', '个', '小', '天', '周'])?)
    } else {
        let d = s
            .strip_prefix("in ")
            .or_else(|| s.strip_suffix(" later"))
            .or_else(|| s.strip_suffix(" from now"))?
            .trim();
        if d == "half an hour" {
            return Some(30 * MINUTE);
        }
        d.split_once(' ')
            .unwrap_or_else(|| d.split_at(d.find(|c: char| !c.is_ascii_digit()).unwrap_or(d.len())))
    };
    let seconds = match unit.trim() {
        "秒" | "秒钟" | "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "分" | "分钟" | "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "小时" | "个小时" | "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
        "天" | "day" | "days" => 86_400,
        "周" | "week" | "weeks" => 604_800,
        _ => return None,
    };
    let count = match n.trim() {
        "半" if seconds == 3600 => return Some(30 * MINUTE),
        "a" | "an" => 1,
        n => number(n).or_else(|| {
            "one two three four five six seven eight nine ten eleven twelve"
                .split_whitespace()
                .position(|w| w == n)
                .map(|i| i as i64 + 1)
        })?,
    };
    count.checked_mul(seconds * 1000)
}

// Days before this year in the Gregorian calendar, relative to 1970-01-01.
fn calendar_day(year: &str, month: &str, day: &str) -> Option<i64> {
    if year.len() != 4 || month.len() > 2 || day.len() > 2 {
        return None;
    }
    let (y, m, d) = (decimal(year)?, decimal(month)?, decimal(day)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let feb = 28 + i64::from(leap);
    let lengths = [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let before = (m - 1) as usize;
    if y == 0 || !(1..=*lengths.get(before)?).contains(&d) {
        return None;
    }
    let prev = y - 1;
    let jan = 365 * prev + prev / 4 - prev / 100 + prev / 400 - 719_162;
    Some(jan + lengths[..before].iter().sum::<i64>() + d - 1)
}

fn zone(time: &str, default: i64) -> Option<(&str, i64)> {
    if let Some(time) = time.strip_suffix('z') {
        return Some((time, 0));
    }
    let Some(i) = time.find(['+', '-']) else {
        return Some((time, default));
    };
    let (hour, minute) = time[i + 1..].split_once(':')?;
    let (h, m) = (pair(hour)?, pair(minute)?);
    let sign = if time.as_bytes()[i] == b'-' { -1 } else { 1 };
    let offset = sign * (60 * h + m);
    (m < 60 && (-720..=840).contains(&offset)).then_some((&time[..i], offset * MINUTE))
}

fn local_day(s: &str, today: i64) -> Option<(i64, &str)> {
    if let Some((year, rest)) = s.split_once('年') {
        let (month, rest) = rest.split_once('月')?;
        let (day, time) = rest.split_once(['日', '号'])?;
        return Some((calendar_day(year, month, day)?, time));
    }
    for (prefix, days) in [
        ("今天", 0),
        ("明天", 1),
        ("后天", 2),
        ("today ", 0),
        ("tomorrow ", 1),
        ("the day after tomorrow ", 2),
        ("day after tomorrow ", 2),
    ] {
        if let Some(time) = s.strip_prefix(prefix) {
            return Some((today + days, time));
        }
    }
    for (prefix, days) in [('今', 0), ('明', 1)] {
        if let Some(time) = s
            .strip_prefix(prefix)
            .filter(|t| t.starts_with(['早', '晚']))
        {
            return Some((today + days, time));
        }
    }

    Some(weekday(s, today).unwrap_or((today, s)))
}

// Monday starts the week. An unqualified weekday includes today.
fn weekday(s: &str, today: i64) -> Option<(i64, &str)> {
    let (week, rest) = ["下", "本", "这", "next ", "this "]
        .into_iter()
        .find_map(|p| s.strip_prefix(p).map(|t| (p, t)))
        .unwrap_or(("", s));
    let (index, time) = if let Some(cn) = rest
        .strip_prefix('周')
        .or_else(|| rest.strip_prefix("星期"))
    {
        let day = cn.chars().next()?;
        let index = "一二三四五六日天".chars().position(|d| d == day)?.min(6);
        (index, cn.strip_prefix(day)?)
    } else {
        let (name, time) = rest.split_once(' ')?;
        let index = "monday tuesday wednesday thursday friday saturday sunday"
            .split_whitespace()
            .position(|d| d == name)?;
        (index, time)
    };
    let delta = index as i64 - (today + 3).rem_euclid(7);
    let days = match week {
        "" => delta.rem_euclid(7),
        "下" | "next " => delta + 7,
        _ => delta,
    };
    Some((today + days, time))
}

fn pair(s: &str) -> Option<i64> {
    (s.len() == 2).then(|| decimal(s))?
}

fn clock(s: &str) -> Option<i64> {
    let s = s.strip_prefix("at ").unwrap_or(s).trim_start();
    if s == "noon" {
        return Some(720 * MINUTE);
    }
    let (period, time) = ["上午", "下午", "中午", "凌晨", "早上", "晚上", "早", "晚"]
        .into_iter()
        .find_map(|p| s.strip_prefix(p).map(|t| (p, t.trim_start())))
        .or_else(|| {
            ["am", "pm"]
                .into_iter()
                .find_map(|p| s.strip_suffix(p).map(|t| (p, t.trim_end())))
        })
        .unwrap_or(("", s));
    let (hour, minute, ms) = if let Some((h, rest)) = time.split_once(':') {
        let (m, sec) = rest.split_once(':').unwrap_or((rest, "00"));
        let (sec, frac) = sec.split_once('.').unwrap_or((sec, "0"));
        if h.len() > 2 || frac.len() > 3 {
            return None;
        }
        let ms = pair(sec)? * 1000 + decimal(frac)? * 10_i64.pow(3 - frac.len() as u32);
        (decimal(h)?, pair(m)?, ms)
    } else if let Some((h, rest)) = time.split_once('点') {
        let h = number(h)?;
        if period.is_empty() && (1..=12).contains(&h) {
            return None;
        }
        let m = match rest {
            "" | "整" => 0,
            "半" => 30,
            _ => number(
                rest.strip_suffix('分')
                    .unwrap_or(rest)
                    .trim_start_matches('零'),
            )?,
        };
        (h, m, 0)
    } else if matches!(period, "am" | "pm") && time.len() <= 2 {
        (decimal(time)?, 0, 0)
    } else {
        return None;
    };
    let hour = match (period, hour) {
        ("", 0..=23) | ("凌晨", 0..=5) | ("早" | "早上" | "上午", 1..=11) => hour,
        ("am", 1..=12) => hour % 12,
        ("pm", 1..=12) => hour % 12 + 12,
        ("中午", 11..=13) | ("下午", 12..=18) | ("晚" | "晚上", 18..=23) => hour,
        ("中午", 1) | ("下午", 1..=6) | ("晚" | "晚上", 6..=11) => hour + 12,
        _ => return None,
    };
    if minute >= 60 || ms >= MINUTE {
        return None;
    }
    Some((hour * 60 + minute) * MINUTE + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONDAY: i64 = 1_797_206_400_000; // 2026-12-14 00:00 UTC
    const HOUR: i64 = 60 * MINUTE;

    #[test]
    fn quoted_time_must_be_complete_and_verbatim() {
        let plan = "我会2秒后寄星图，60秒后借望远镜。";
        assert_eq!(quoted_due_at(plan, "2秒后", 0, 0), Some(2000));
        assert_eq!(quoted_due_at(plan, "60秒后", 0, 0), Some(60_000));
        assert_eq!(
            quoted_due_at("I'll do this in 2 minutes.", "in 2 minutes", 0, 0),
            Some(2 * MINUTE)
        );
        assert_eq!(
            quoted_due_at("I'll call at 3 pm today.", "3 pm", 0, 0),
            None
        );
        assert_eq!(
            quoted_due_at("I'll call at 3 pm.", "3 pm", 0, 0),
            Some(15 * HOUR)
        );
        for (text, phrase) in [
            ("我会2.5秒后发", "5秒后"),
            ("12秒后", "2秒后"),
            ("十二秒后", "二秒后"),
            ("1小时10分钟后", "10分钟后"),
            ("2026-12-16T08:30+08:00", "2026-12-16T08:30"),
            ("2026-12-16T08:30Z", "08:30"),
            ("明天 12:00", "12:00"),
            ("明天下午三点左右", "明天下午三点"),
            ("明天下午三点半", "明天下午三点"),
            ("明早8点", "早8点"),
            ("About 3 pm", "3 pm"),
            ("tomorrow at 3 pm", "3 pm"),
            ("in 2 minutes or in 3 minutes", "in 2 minutes"),
            ("in 2 minutes or in 3 minutes", "in 3 minutes"),
            ("in 2 minutes", "in 3 minutes"),
        ] {
            assert_eq!(quoted_due_at(text, phrase, 0, 0), None, "{text}: {phrase}");
        }
    }

    #[test]
    fn delays_preserve_observation_milliseconds() {
        for (text, delay) in [
            ("3秒后", 3000),
            ("5分后", 5 * MINUTE),
            ("十分钟后", 10 * MINUTE),
            ("两个小时之后", 2 * HOUR),
            ("半小时后", HOUR / 2),
            ("in 15 seconds", 15_000),
            ("in 5m", 5 * MINUTE),
            ("in 5 mins", 5 * MINUTE),
            ("five minutes later", 5 * MINUTE),
            ("an hour from now", HOUR),
            ("in 2 days", 2 * DAY),
        ] {
            assert_eq!(due_at(text, 123, 480), Some(123 + delay), "{text}");
        }
    }

    #[test]
    fn local_times_use_the_observed_local_date() {
        for (text, delta) in [
            ("今天18：00", 18 * HOUR),
            ("今晚七点半", 19 * HOUR + 30 * MINUTE),
            ("明早8点", DAY + 8 * HOUR),
            ("明天下午三点", DAY + 15 * HOUR),
            ("后天上午十一点零五分", 2 * DAY + 11 * HOUR + 5 * MINUTE),
            ("tomorrow at 12 AM", DAY),
            ("today at 12 pm", 12 * HOUR),
            ("Tomorrow 3:15 PM", DAY + 15 * HOUR + 15 * MINUTE),
            ("周六 19:00", 5 * DAY + 19 * HOUR),
            ("星期天上午八点", 6 * DAY + 8 * HOUR),
            ("下周一09:00", 7 * DAY + 9 * HOUR),
            ("next Monday at 9am", 7 * DAY + 9 * HOUR),
        ] {
            assert_eq!(
                due_at(text, MONDAY, 480),
                Some(MONDAY + delta - 8 * HOUR),
                "{text}"
            );
        }
        assert_eq!(
            due_at("00:10", MONDAY - HOUR, 60),
            Some(MONDAY - 50 * MINUTE)
        );
        assert_eq!(due_at("明天00:00", MONDAY, -300), Some(MONDAY + 5 * HOUR));
    }

    #[test]
    fn calendar_dates_and_explicit_zone_overrides() {
        let leap = 1_835_395_200_000;
        for text in [
            "2028-02-29T00:00:00Z",
            "2028-02-29T08:00+08:00",
            "2028-02-28T20:30-03:30",
            "2028-02-29 01:00",
            "2028年2月29日凌晨一点",
        ] {
            assert_eq!(due_at(text, MONDAY, 60), Some(leap), "{text}");
        }
        assert_eq!(
            due_at("2028-02-29T00:00:01.125Z", MONDAY, 0),
            Some(leap + 1125)
        );
    }

    #[test]
    fn decline_uncertain_malformed_or_elapsed_phrases() {
        for text in [
            "",
            "一会儿",
            "明早",
            "明天三点",
            "明天下午三点左右",
            "tomorrow",
            "in a few minutes",
            "about 3 pm",
            "12:00 or 13:00",
            "12:00\n",
            "13pm",
            "24:00",
            "12:61",
            "12:00:60",
            "0分钟后",
            "in -1 hour",
            "in 2 hours 10 minutes",
            "10 minutes",
            "周一 07:59",
            "08:00",
            "today 7am",
            "2026-12-14T08:00Z",
            "2027-02-29 09:00",
            "2100-02-29T09:00Z",
            "2028年4月31日上午九点",
            "2027-00-01 10:00",
            "2027-13-01 10:00",
            "2027-01-01T10:00+14:01",
            "2027-01-01T10:00+01:60",
            "2027-01-01T10:00Z now",
            "下午三点9223372036854775807分",
            "in 9223372036854775807 weeks",
        ] {
            assert_eq!(due_at(text, MONDAY + 8 * HOUR, 0), None, "{text}");
        }
        assert_eq!(due_at(&format!("{:>129}", "17:00"), MONDAY, 0), None);
        assert_eq!(due_at("09:00", MONDAY, i16::MIN), None);
        assert_eq!(due_at("in 1 second", i64::MAX - 10, 0), None);
        assert_eq!(due_at("明早8点", i64::MAX, 0), None);
    }
}
