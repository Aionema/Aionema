//! Explicit requests for a participant's own statements, restricted to one room.
use super::{
    Basis, Kind, Learned,
    claims::{Claim, Predicate, claims},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecallTarget {
    SelfSpeaker,
    Named { speaker: String, display: String },
    Ambiguous,
    Unknown,
}

impl RecallTarget {
    pub fn speaker<'a>(&'a self, author: &'a str) -> Option<&'a str> {
        match self {
            Self::SelfSpeaker => Some(author),
            Self::Named { speaker, .. } => Some(speaker),
            Self::Ambiguous | Self::Unknown => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalQuery {
    name: Option<String>,
    pub kind: Kind,
    predicate: Option<Predicate>,
    negative: bool,
    focus: Option<String>,
}

fn preference_focus(question: &str, cue: &str) -> Option<String> {
    let noun = if let Some(q) = question.strip_prefix("what ") {
        let (noun, _) = q.split_once(" do ").or_else(|| q.split_once(" does "))?;
        noun.strip_prefix("kind of ").unwrap_or(noun)
    } else {
        let (_, tail) = question.split_once(cue)?;
        let tail = tail.trim_start_matches(['喝', '吃', '看', '听']);
        if let Some(s) = tail.strip_prefix('的') {
            s.split_once('是')?.0
        } else {
            ["什么", "哪种", "哪些", "哪一款", "啥"]
                .iter()
                .find_map(|prefix| tail.strip_prefix(prefix))?
        }
    };
    let noun = noun.trim_end_matches(['呢', '啊', '吗']).trim();
    (!matches!(noun, "" | "东西" | "事物" | "things")).then(|| noun.to_owned())
}

// Prefer a miss over returning a different category of preference. A small
// bilingual lexicon covers class names omitted from common instance names.
fn matches_focus(value: &str, focus: &str) -> bool {
    let text = value.to_lowercase();
    let aliases: &[&str] = match focus {
        "茶" | "tea" => &[
            "茶",
            "乌龙",
            "龙井",
            "普洱",
            "铁观音",
            "tea",
            "oolong",
            "matcha",
        ],
        "咖啡" | "coffee" => &["咖啡", "拿铁", "美式", "coffee", "latte", "espresso"],
        "颜色" | "color" | "colour" => &[
            "色", "red", "orange", "yellow", "green", "blue", "purple", "black", "white",
        ],
        _ => &[focus],
    };
    aliases.iter().any(|key| {
        if key.is_ascii() {
            text.split(|c: char| !c.is_alphabetic())
                .any(|term| term == *key)
        } else {
            text.contains(key)
        }
    })
}

impl PersonalQuery {
    fn target(value: &str, kind: Kind, cue: &str, question: &str) -> Option<Self> {
        let name = value.trim().trim_start_matches('@').trim();
        if name.is_empty()
            || name.chars().count() > 128
            || [
                "谁", "你", "你们", "我们", "大家", "有人", "谁的", "you", "we", "who", "anyone",
                "someone", "they",
            ]
            .contains(&name)
            || name.ends_with("谁")
            || name.contains(['，', '。', '？', '?'])
        {
            return None;
        }
        let predicate = (kind == Kind::Person).then(|| match cue.trim() {
            "叫什" | "叫啥" | "的名字" | "name" => Predicate::Name,
            "住在" | "住哪" | "live" => Predicate::Residence,
            "擅长" | "good at" => Predicate::Skill,
            "的职业" | "work as" => Predicate::Occupation,
            "觉得" | "认为" | "think" => Predicate::Opinion,
            _ => Predicate::Preference,
        });
        Some(Self {
            name: (!matches!(name, "我" | "i" | "my" | "me")).then(|| name.to_owned()),
            kind,
            predicate,
            negative: matches!(cue.trim(), "不喜欢" | "不再喜欢" | "dislike"),
            focus: if predicate == Some(Predicate::Preference) {
                preference_focus(question, cue)
            } else {
                None
            },
        })
    }

    /// Only resolve direct, recognizable questions. Group questions use ordinary recall.
    pub fn parse(text: &str) -> Option<Self> {
        Self::recognize(text, false)
    }

    /// The original archive format predates predicate-specific questions.
    /// Preserve its admission checks when validating previously offered topics.
    pub fn permits_archived_topic(text: &str) -> bool {
        Self::recognize(text, true).is_none()
    }

    fn recognize(text: &str, legacy: bool) -> Option<Self> {
        let text = text.trim();
        // A platform may keep a leading bot mention in the original message.
        // Keep the full form as a fallback for a participant addressed by name.
        if let Some((mention, rest)) = text.split_once(char::is_whitespace) {
            if mention.starts_with('@') {
                if let Some(query) = Self::parse_question(rest.trim_start(), legacy) {
                    return Some(query);
                }
            }
        }
        Self::parse_question(text, legacy)
    }

    fn parse_question(text: &str, legacy: bool) -> Option<Self> {
        let q = text
            .trim()
            .trim_end_matches(['?', '？', '!', '！', '。', '.'])
            .trim()
            .to_lowercase();
        let q = [
            "请问，",
            "请问",
            "你还记得",
            "你记得",
            "还记得",
            "do you remember ",
            "can you tell me ",
        ]
        .iter()
        .fold(q.as_str(), |s, p| {
            s.strip_prefix(p).unwrap_or(s).trim_start()
        });
        if text.trim().ends_with(['?', '？'])
            || ["什么", "哪", "吗", "啥", "谁", "多少"]
                .iter()
                .any(|w| q.contains(w))
        {
            for (cue, kind) in [
                ("的口头禅", Kind::Expression),
                ("答应", Kind::Memory),
                ("承诺", Kind::Memory),
                ("说过", Kind::Memory),
                ("约好", Kind::Memory),
                ("要带", Kind::Memory),
                ("不再喜欢", Kind::Person),
                ("不喜欢", Kind::Person),
                ("喜欢", Kind::Person),
                ("的名字", Kind::Person),
                ("的职业", Kind::Person),
                ("觉得", Kind::Person),
                ("认为", Kind::Person),
                ("住哪", Kind::Person),
                ("叫什", Kind::Person),
                ("叫啥", Kind::Person),
                ("擅长", Kind::Person),
                ("住在", Kind::Person),
                ("的爱好", Kind::Person),
            ] {
                if legacy
                    && kind == Kind::Person
                    && !matches!(cue, "喜欢" | "叫什" | "叫啥" | "擅长" | "住在" | "的爱好")
                {
                    continue;
                }
                if let Some((name, _)) = q.split_once(cue) {
                    let name = match name {
                        "我最" | "我平时" | "我现在" if kind == Kind::Person => "我",
                        _ => name,
                    };
                    return Self::target(name, kind, cue, q);
                }
            }
        }
        let q = q.replace('’', "'");
        for (prefix, verbs, kind) in [
            (
                "what did ",
                &[" promise", " say", " agree", " commit"][..],
                Kind::Memory,
            ),
            ("what have ", &[" promised", " said"][..], Kind::Memory),
            ("what has ", &[" promised", " said"][..], Kind::Memory),
            ("what ", &[" promised", " said"][..], Kind::Memory),
            (
                "what do ",
                &[" like", " enjoy", " dislike", " think", " work as"][..],
                Kind::Person,
            ),
            (
                "what does ",
                &[" like", " enjoy", " dislike", " think", " work as"][..],
                Kind::Person,
            ),
            ("what am ", &[" good at"][..], Kind::Person),
            ("what is ", &[" good at"][..], Kind::Person),
            ("where do ", &[" live"][..], Kind::Person),
            ("where does ", &[" live"][..], Kind::Person),
        ] {
            if let Some(rest) = q.strip_prefix(prefix) {
                for verb in verbs {
                    if legacy
                        && kind == Kind::Person
                        && !matches!(*verb, " like" | " enjoy" | " live")
                    {
                        continue;
                    }
                    if let Some((name, tail)) = rest.split_once(verb) {
                        if tail.is_empty() || tail.starts_with(' ') {
                            return Self::target(name, kind, verb, &q);
                        }
                    }
                }
            }
        }
        if let Some(request) = q.strip_prefix("what ").filter(|_| !legacy) {
            if let Some((_, rest)) = request
                .split_once(" do ")
                .or_else(|| request.split_once(" does "))
            {
                for cue in [" like", " enjoy", " dislike"] {
                    if let Some(name) = rest.strip_suffix(cue) {
                        return Self::target(name, Kind::Person, cue, &q);
                    }
                }
            }
        }
        if let Some(rest) = q
            .strip_prefix("what is ")
            .or_else(|| q.strip_prefix("what's "))
        {
            for (suffix, kind) in [
                (" catchphrase", Kind::Expression),
                (" name", Kind::Person),
                (" promise", Kind::Memory),
            ] {
                if let Some(name) = rest.strip_suffix(suffix) {
                    return Self::target(name.strip_suffix("'s").unwrap_or(name), kind, suffix, &q);
                }
            }
        }
        None
    }

    /// Resolve authorized observations before trimming the short chat window.
    pub fn resolve<'a>(
        &self,
        speakers: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> RecallTarget {
        let Some(name) = self.name.as_deref() else {
            return RecallTarget::SelfSpeaker;
        };
        let mut found = None;
        for (id, display) in speakers {
            if id.is_empty() || display.trim().to_lowercase() != name {
                continue;
            }
            if found.is_some_and(|(known, _)| known != id) {
                return RecallTarget::Ambiguous;
            }
            found = Some((id, display));
        }
        match found {
            Some((speaker, display)) => RecallTarget::Named {
                speaker: speaker.to_owned(),
                display: display.to_owned(),
            },
            None => RecallTarget::Unknown,
        }
    }

    pub fn matches(&self, item: &Learned, speaker: &str) -> bool {
        item.speaker == speaker
            && item.kind == self.kind
            && (self.kind != Kind::Person
                || claims([item])
                    .iter()
                    .any(|claim| self.accepts(claim, speaker)))
    }

    /// Test a single field of a versioned profile. A matching parent version
    /// does not authorize unrelated clauses that happen to share its ID.
    pub fn accepts(&self, claim: &Claim, speaker: &str) -> bool {
        claim.subject.as_deref() == Some(speaker)
            && matches!(
                claim.basis,
                Basis::SelfReport | Basis::Observation | Basis::ResearchEdit | Basis::Continued
            )
            && claim.is_current()
            && !claim.disputed()
            && self.predicate == Some(claim.predicate)
            && claim.positive != self.negative
            && self
                .focus
                .as_deref()
                .is_none_or(|focus| matches_focus(&claim.value, focus))
    }

    /// Rebuild older mixed profiles before applying the six-entry prompt budget.
    pub(super) fn people(&self, visible: Vec<&Learned>, speaker: &str) -> Vec<Learned> {
        let sources: HashMap<_, _> = visible
            .iter()
            .map(|&item| ((item.id.as_str(), item.version), item))
            .collect();
        claims(visible)
            .iter()
            .rev()
            .filter(|claim| self.accepts(claim, speaker))
            .filter_map(|claim| {
                let item = sources.get(&(claim.source.id.as_str(), claim.source.version))?;
                claim.quotation(item)
            })
            .take(6)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_admission_precedes_the_extended_personal_grammar() {
        for text in [
            "What am I good at?",
            "What kind of tea does Sam like?",
            "我住哪儿？",
        ] {
            assert!(PersonalQuery::parse(text).is_some());
            assert!(PersonalQuery::permits_archived_topic(text));
        }
        for text in ["What do I like?", "What did Sam promise?", "我住在哪里？"] {
            assert!(!PersonalQuery::permits_archived_topic(text));
        }
    }

    #[test]
    fn only_a_specific_referent_switches_to_personal_recall() {
        for text in [
            "群里谁答应过什么？",
            "Who promised to bring the map?",
            "我喜欢读书",
            "潮灯是什么意思？",
            "What does moonstep mean?",
            "我答应带上望远镜",
            "我的口头禅是到点收星",
        ] {
            assert_eq!(PersonalQuery::parse(text), None, "{text}");
        }
        let query = PersonalQuery::parse("What is Sam’s catchphrase?").unwrap();
        assert_eq!(query.kind, Kind::Expression);
        assert_eq!(query.resolve([("a", "Samuel")]), RecallTarget::Unknown);
        let same = query.resolve([("a", "Sam"), ("a", "SAM")]);
        assert_eq!(same.speaker("other"), Some("a"));
        assert_eq!(
            query.resolve([("a", "Sam"), ("b", "SAM")]),
            RecallTarget::Ambiguous
        );
        for text in [
            "你还记得我答应过什么？",
            "我说过什么？",
            "What did I promise?",
            "What have I promised?",
            "Do you remember what I promised?",
            "@asterbot 你还记得我答应过什么？",
            "@asterbot What did I promise?",
        ] {
            assert_eq!(
                PersonalQuery::parse(text).unwrap().resolve([]),
                RecallTarget::SelfSpeaker,
                "{text}"
            );
        }
    }
}
