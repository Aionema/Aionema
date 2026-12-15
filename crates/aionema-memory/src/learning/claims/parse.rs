//! Conservative, verbatim extractions shared between live learning and archive replay.
use super::Predicate;

#[derive(Clone, Copy)]
pub(super) struct Part<'a> {
    pub quote: &'a str,
    pub predicate: Predicate,
    pub value: &'a str,
    pub positive: bool,
    pub correction: bool,
}

impl<'a> Part<'a> {
    pub fn statement(quote: &'a str) -> Self {
        Self {
            quote,
            predicate: Predicate::Statement,
            value: quote,
            positive: true,
            correction: false,
        }
    }
}

fn strip<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| {
        s.get(..p.len())
            .filter(|s| s.eq_ignore_ascii_case(p))
            .map(|_| s[p.len()..].trim_start())
    })
}

pub(super) fn parse(text: &str, elided: bool) -> Option<Part<'_>> {
    use Predicate::*;
    let quote = text.trim();
    let correction = strip(quote, &["更正：", "更正:", "Correction:"]);
    let text = correction.unwrap_or(quote);
    let mut clause = text;
    if let Some(first) = strip(text, &["我", "I "]) {
        clause = strip(first, &["现在", "也", "now ", "also "]).unwrap_or(first);
    } else if !elided && strip(text, &["my name is "]).is_none() {
        return None;
    }
    let rules: &[(Predicate, bool, &[&str])] = &[
        (Name, true, &["叫", "的名字是", "my name is "]),
        (
            Residence,
            true,
            &["住在", "搬到了", "搬到", "live in ", "moved to "],
        ),
        (Preference, true, &["喜欢", "like ", "enjoy ", "love "]),
        (
            Preference,
            false,
            &[
                "不喜欢",
                "不再喜欢",
                "don't like ",
                "do not like ",
                "no longer like ",
                "dislike ",
            ],
        ),
        (Skill, true, &["擅长", "am good at "]),
        (Occupation, true, &["的职业是", "从事", "work as "]),
        (Opinion, true, &["觉得", "认为", "think ", "believe "]),
    ];
    for &(predicate, positive, prefixes) in rules {
        if let Some(rest) = strip(clause, prefixes) {
            let value = rest.trim_end_matches(['。', '.', '!', '！']).trim();
            if value.is_empty() || value.contains(['?', '？']) {
                return None;
            }
            return Some(Part {
                quote,
                predicate,
                positive,
                value,
                correction: correction.is_some(),
            });
        }
    }
    None
}

/// Only split at a recognized next clause. A comma inside a place name or
/// a value stays part of that value. Every returned quote is a source span.
pub(super) fn parts(text: &str) -> Vec<Part<'_>> {
    let mut spans = Vec::new();
    let mut remaining = text.trim();
    while let Some(mut part) = parse(remaining, !spans.is_empty()) {
        let boundary = remaining
            .char_indices()
            .filter(|(_, ch)| "，,；;。".contains(*ch))
            .find_map(|(i, ch)| {
                let tail = remaining[i + ch.len_utf8()..].trim_start();
                let next = strip(tail, &["and ", "还", "也"]).unwrap_or(tail);
                parse(next, true)?;
                let head = parse(&remaining[..i], !spans.is_empty())?;
                Some((head, next))
            });
        if let Some((head, next)) = boundary {
            part = head;
            remaining = next;
        }
        spans.push(part);
        if boundary.is_none() {
            break;
        }
    }
    spans
}

/// Only the claimant is authenticated here. Never infer the referent from
/// the display label or join two uses of a pronoun.
pub(super) fn hearsay(text: &str) -> Option<Part<'_>> {
    let quote = text.trim();
    let clause = strip(
        quote,
        &["他说他", "她说她", "他", "她", "they said they ", "they "],
    )?;
    let part = parse(clause, true)?;
    Some(Part { quote, ..part })
}
