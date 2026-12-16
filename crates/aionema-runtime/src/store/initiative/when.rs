//! The planner interprets time. The host checks a literal source span and
//! one future timestamp against the observation and decision clocks.

pub(super) const MAX_TIMESTAMP: i64 = 253_402_300_799_999; // End of year 9999 UTC.
pub(super) const MAX_QUOTE: usize = 128;

pub(super) fn valid_quote(quote: &str) -> bool {
    quote.len() <= MAX_QUOTE && !quote.trim().is_empty() && !quote.chars().any(char::is_control)
}

pub(super) fn schedule(
    text: &str,
    when: Option<&str>,
    after_seconds: Option<u32>,
    due_at_ms: Option<i64>,
    observed: i64,
    now: i64,
) -> Option<([usize; 2], i64)> {
    let quote = when.filter(|s| valid_quote(s))?;
    let start = text.find(quote)?;
    let due = match (after_seconds, due_at_ms) {
        (Some(seconds), None) if seconds > 0 => observed.checked_add(i64::from(seconds) * 1000)?,
        (None, Some(at)) => at,
        _ => return None,
    };
    (observed >= 0 && observed <= now && now < due && due <= MAX_TIMESTAMP)
        .then_some(([start, start + quote.len()], due))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_verbatim_quote_and_one_explicit_time_can_arm_a_timer() {
        let text = "🍃 ★";
        let check = |quote, relative, absolute| schedule(text, quote, relative, absolute, 50, 100);
        assert_eq!(check(Some("★"), Some(1), None), Some(([5, 8], 1050)));
        assert_eq!(check(Some("★"), None, Some(101)), Some(([5, 8], 101)));
        for quote in [None, Some(""), Some(" "), Some("☆"), Some("★ ")] {
            assert_eq!(check(quote, Some(1), None), None);
        }
        for (relative, absolute) in [
            (None, None),
            (Some(0), None),
            (Some(1), Some(1050)),
            (None, Some(50)),
            (None, Some(100)),
            (None, Some(MAX_TIMESTAMP + 1)),
        ] {
            assert_eq!(check(Some("★"), relative, absolute), None);
        }
        for quote in ["a\nb", &"x".repeat(MAX_QUOTE + 1)] {
            assert_eq!(schedule(quote, Some(quote), Some(1), None, 1, 1), None);
        }
        for (observed, now) in [(i64::MAX, i64::MAX), (MAX_TIMESTAMP, MAX_TIMESTAMP), (2, 1)] {
            assert_eq!(
                schedule(text, Some("★"), Some(1), None, observed, now),
                None
            );
        }
    }
}
