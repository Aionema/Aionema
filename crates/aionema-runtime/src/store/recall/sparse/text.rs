//! Both indexing and lookup use this tokenizer. FTS5 receives only quoted
//! alphanumeric terms. Operators, prefixes and column selectors are unavailable.
use crate::store::{Result, StoreError};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')
}

#[derive(Default)]
struct Tokens {
    entries: Vec<String>,
}

impl Tokens {
    fn word(&mut self, word: &str) {
        // A bounded lexical token. No stemming or interpretation.
        let key = if word.len() > 128 {
            format!("h{:x}", Sha256::digest(word))
        } else {
            format!("w{word}")
        };
        self.entries.push(key);
    }

    fn latin(&mut self, part: &str) {
        let cleaned = part.trim_end_matches('.');
        if cleaned.contains('.')
            && cleaned
                .split('.')
                .all(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic())
        {
            self.word(&cleaned.replace('.', ""));
            return;
        }
        for word in part.split('.') {
            let bare = word.replace('\'', "");
            if !bare.is_empty() {
                self.word(&bare);
            }
        }
    }

    fn parse(text: &str) -> Self {
        let mut tokens = Self::default();
        let mut chars = text.chars().peekable();
        let mut previous = None;
        while let Some(c) = chars.next() {
            if han(c) {
                if let Some(last) = previous {
                    tokens.entries.push(format!("b{last}{c}"));
                }
                tokens.word(&c.to_string());
                previous = Some(c);
                continue;
            }
            previous = None;
            if c.is_alphanumeric() {
                let mut part = c.to_lowercase().collect::<String>();
                while let Some(next) = chars
                    .next_if(|&v| !han(v) && (v.is_alphanumeric() || matches!(v, '.' | '\'' | '’')))
                {
                    if next == '’' {
                        part.push('\'');
                    } else {
                        part.extend(next.to_lowercase());
                    }
                }
                tokens.latin(&part);
            }
        }
        tokens
    }

    fn words(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter(|word| !word.starts_with('b'))
            .map(String::as_str)
    }
}

/// Keep lexical positions together for phrase checks. A separator prevents
/// matches spanning title/body or two different account keys.
pub(in crate::store::recall) fn document<'a>(
    fields: impl Iterator<Item = &'a String>,
) -> (String, usize) {
    let mut stream = String::from(" ");
    let mut length = 0;
    for field in fields {
        let tokens = Tokens::parse(field);
        length += tokens.entries.len();
        for word in tokens.words() {
            stream.push_str(word);
            stream.push(' ');
        }
        stream.push_str("| ");
        for word in tokens.entries {
            if word.starts_with('b') {
                stream.push_str(&word);
                stream.push(' ');
            }
        }
        stream.push_str("| ");
    }
    (stream, length.max(1))
}

#[derive(Default)]
pub(in crate::store::recall) struct Query {
    pub terms: Vec<String>,
    phrases: Vec<(String, bool)>,
}

fn closing(c: char) -> Option<char> {
    match c {
        '"' => Some('"'),
        '“' => Some('”'),
        '「' => Some('」'),
        '『' => Some('』'),
        _ => None,
    }
}

impl Query {
    pub(in crate::store::recall) fn parse(text: &str) -> Result<Self> {
        if text.len() > 65536 {
            return Err(StoreError::Budget("lexical query is too long"));
        }
        let mut query = Self::default();
        query.tokenize(text);
        Ok(query)
    }

    // Only the explicit operator search API interprets query syntax. Text
    // from a chat or a planner request goes through parse() above.
    pub(super) fn operator(text: &str) -> Result<Self> {
        if text.len() > 65536 {
            return Err(StoreError::Budget("lexical query is too long"));
        }
        let mut query = Self::default();
        let mut positive = String::new();
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let excluded = rest.starts_with('-');
            if excluded {
                rest = &rest[1..];
            }
            let quote = rest.chars().next().and_then(closing);
            let part;
            if let Some(end) = quote {
                let contents = &rest[rest.chars().next().unwrap().len_utf8()..];
                (part, rest) = contents.split_once(end).unwrap_or((contents, ""));
            } else {
                let n = rest
                    .find(|c: char| c.is_whitespace() || closing(c).is_some())
                    .unwrap_or(rest.len());
                (part, rest) = rest.split_at(n);
            }
            rest = rest.trim_start();
            if excluded || quote.is_some() {
                let tokens = Tokens::parse(part);
                let words = tokens.words().collect::<Vec<_>>().join(" ");
                if !words.is_empty() {
                    if query.phrases.len() >= 32 {
                        return Err(StoreError::Budget("too many lexical constraints"));
                    }
                    query.phrases.push((format!(" {words} "), excluded));
                }
            }
            if !excluded {
                positive.push_str(part);
                positive.push(' ');
            }
        }
        query.tokenize(&positive);
        Ok(query)
    }

    fn tokenize(&mut self, text: &str) {
        let tokens = Tokens::parse(text);
        let mut seen = BTreeSet::new();
        // A lone character is a valid query. Inside a longer Chinese word it
        // is not an independent alternative: 乌 in 乌得勒支 cannot match 乌龙.
        let mut previous_pair = false;
        let mut terms = tokens.entries.into_iter().peekable();
        while let Some(word) = terms.next() {
            let pair = word.starts_with('b');
            let component =
                !pair && (previous_pair || terms.peek().is_some_and(|next| next.starts_with('b')));
            previous_pair = pair;
            if component {
                continue;
            }
            if seen.insert(word.clone()) {
                self.terms.push(word);
                if self.terms.len() == 128 {
                    break;
                }
            }
        }
    }

    pub(super) fn expression(&self) -> String {
        self.terms
            .iter()
            .map(|word| format!("\"{word}\""))
            .collect::<Vec<_>>()
            .join(" OR ")
    }

    pub(in crate::store::recall) fn admits(&self, stream: &str) -> bool {
        self.phrases
            .iter()
            .all(|(phrase, exclude)| stream.contains(phrase) != *exclude)
    }
}
