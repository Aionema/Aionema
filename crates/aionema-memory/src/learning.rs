//! Versioned observations of language, media use and people inside a conversation.

use aionema_life::{LifeId, Scope};
use serde::{Deserialize, Serialize};
pub mod claims;
mod personal;
pub use personal::{PersonalQuery, RecallTarget};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Expression,
    Jargon,
    Sticker,
    Person,
    Memory,
}

/// Independent controls for automatic catalog writing and ordinary reply recommendations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CategorySettings {
    pub learn: bool,
    #[serde(rename = "use")]
    pub use_catalog: bool,
}
impl CategorySettings {
    fn enabled(&self) -> bool {
        self.learn && self.use_catalog
    }
}
impl Default for CategorySettings {
    fn default() -> Self {
        Self {
            learn: true,
            use_catalog: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningSettings {
    pub expression: CategorySettings,
    pub jargon: CategorySettings,
    pub sticker: CategorySettings,
    // Preserve the serialized form (and checkpoint digest) of existing policies.
    #[serde(default, skip_serializing_if = "CategorySettings::enabled")]
    pub person: CategorySettings,
    #[serde(default, skip_serializing_if = "CategorySettings::enabled")]
    pub memory: CategorySettings,
}
impl LearningSettings {
    pub fn category(self, kind: Kind) -> CategorySettings {
        match kind {
            Kind::Expression => self.expression,
            Kind::Jargon => self.jargon,
            Kind::Sticker => self.sticker,
            Kind::Person => self.person,
            Kind::Memory => self.memory,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifeLearningSettings {
    pub life: LifeId,
    pub version: i64,
    pub settings: LearningSettings,
    pub operator: Option<String>,
    pub updated_at: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    pub digest: String,
    pub mime: String,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    #[default]
    Observation,
    SelfReport,
    ThirdPartyClaim,
    Inference,
    ResearchEdit,
    Inherited,
    /// The registered predecessor received this attributed message.
    Continued,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    #[serde(default)]
    pub basis: Basis,
    pub id: String,
    pub kind: Kind,
    pub scope: Scope,
    pub speaker: String,
    pub label: String,
    pub detail: String,
    pub version: u64,
    pub at: i64,
    pub evidence: Vec<String>,
    pub media: Option<MediaRef>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Hint {
    pub kind: Kind,
    pub label: String,
    pub detail: String,
    pub quote: String,
}

pub struct Observation<'a> {
    pub scope: &'a Scope,
    pub event: &'a str,
    pub speaker: &'a str,
    pub display: &'a str,
    pub text: &'a str,
    pub media: Option<&'a MediaRef>,
    pub at: i64,
    pub basis: Basis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    versions: Vec<Learned>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    life_settings: Option<LifeLearningSettings>,
}

impl Library {
    pub fn life_settings(&self) -> Option<&LifeLearningSettings> {
        self.life_settings.as_ref()
    }
    /// One policy applies to all observations of this life, including future rooms.
    /// Catalog entries and their evidence retain their original scope.
    pub fn settings(&self) -> LearningSettings {
        self.life_settings()
            .map(|row| row.settings)
            .unwrap_or_default()
    }
    /// Install a change after the state owner checks authorization and version.
    pub fn set_life_settings(&mut self, row: LifeLearningSettings) {
        self.life_settings = Some(row);
    }

    pub fn inherit(&mut self, item: Learned) -> Result<(), &'static str> {
        if item.basis != Basis::Inherited {
            return Err("invalid inherited projection");
        }
        self.import_attributed(item)
    }

    /// Record the projection of an archive item with its explicitly assigned history basis.
    pub fn import_attributed(&mut self, item: Learned) -> Result<(), &'static str> {
        if item.version != 1
            || !matches!(item.basis, Basis::Inherited | Basis::Continued)
            || item.evidence.is_empty()
            || self.get(&item.scope, &item.id).is_some()
        {
            return Err("invalid or duplicate archive projection");
        }
        self.versions.push(item);
        Ok(())
    }
    pub fn erase_derived(
        &mut self,
        scope: &Scope,
        ids: &std::collections::BTreeSet<String>,
    ) -> Vec<String> {
        let items: std::collections::BTreeSet<_> = self
            .versions
            .iter()
            .filter(|v| v.scope == *scope && v.evidence.iter().any(|id| ids.contains(id)))
            .map(|v| v.id.clone())
            .collect();
        let mut sources = std::collections::BTreeSet::new();
        self.versions.retain(|v| {
            if v.scope == *scope && items.contains(&v.id) {
                sources.extend(v.evidence.iter().cloned());
                false
            } else {
                true
            }
        });
        sources.into_iter().collect()
    }
    pub fn withdraw(&mut self, scope: &Scope, id: &str) {
        // A superseded assertion must not silently become current again.
        // Retire only affected personal lineages. Other attributes are independent.
        let affected: std::collections::HashSet<_> = self
            .versions
            .iter()
            .filter(|v| {
                v.scope == *scope && v.kind == Kind::Person && v.evidence.iter().any(|e| e == id)
            })
            .map(|v| v.id.clone())
            .collect();
        self.versions.retain(|v| {
            v.scope != *scope || (!affected.contains(&v.id) && !v.evidence.iter().any(|e| e == id))
        });
    }
    pub fn repair(
        &mut self,
        mut item: Learned,
        expected: u64,
        evidence: &str,
        at: i64,
    ) -> Result<(), &'static str> {
        let old = self
            .get(&item.scope, &item.id)
            .ok_or("unknown catalog item")?;
        if old.version != expected || old.kind != item.kind || old.speaker != item.speaker {
            return Err("catalog item changed");
        }
        item.version = old.version + 1;
        item.at = at;
        item.basis = Basis::ResearchEdit;
        item.evidence = old.evidence.clone();
        item.evidence.push(evidence.into());
        self.versions.push(item);
        Ok(())
    }

    pub fn media_digests(&self, scope: &Scope) -> std::collections::BTreeSet<String> {
        self.versions
            .iter()
            .filter(|v| v.scope == *scope)
            .filter_map(|v| v.media.as_ref().map(|m| m.digest.clone()))
            .collect()
    }
    /// All retained versions, including superseded evidence used by historical reports.
    pub fn versions(&self) -> impl Iterator<Item = &Learned> {
        self.versions.iter()
    }
    pub fn all(&self, scope: &Scope) -> Vec<&Learned> {
        let mut latest = std::collections::BTreeMap::new();
        for v in self.versions.iter().filter(|v| v.scope == *scope) {
            latest.insert(&v.id, v);
        }
        latest.into_values().collect()
    }
    pub fn get(&self, scope: &Scope, id: &str) -> Option<&Learned> {
        self.versions
            .iter()
            .rev()
            .find(|r| r.scope == *scope && r.id == id)
    }
    pub fn history<'a>(
        &'a self,
        scope: &'a Scope,
        id: &'a str,
    ) -> impl Iterator<Item = &'a Learned> {
        self.versions
            .iter()
            .filter(move |e| e.scope == *scope && e.id == id)
    }

    fn accepts(&self, kind: Kind, label: &str, detail: &str) -> bool {
        self.settings().category(kind).learn
            && !label.is_empty()
            && !detail.is_empty()
            && label.chars().count() <= 128
            && detail.chars().count() <= 512
    }

    fn existing(
        &self,
        obs: &Observation<'_>,
        kind: Kind,
        label: &str,
        detail: &str,
        media: Option<&MediaRef>,
        corrected: Option<&str>,
    ) -> Option<&Learned> {
        let mut visited = std::collections::HashSet::new();
        self.versions.iter().rev().find(|v| {
            !v.id.starts_with("archive-")
                && v.scope == *obs.scope
                && v.kind == kind
                && v.speaker == obs.speaker
                && if kind == Kind::Sticker {
                    v.media.as_ref().map(|m| &m.digest) == media.map(|m| &m.digest)
                } else if kind == Kind::Person {
                    visited.insert(&v.id) && claims::same_slot(v, detail, obs.basis, corrected)
                } else {
                    v.label.to_lowercase() == label.to_lowercase()
                }
        })
    }

    fn keep(
        &mut self,
        obs: &Observation<'_>,
        kind: Kind,
        label: &str,
        detail: &str,
        media: Option<&MediaRef>,
    ) {
        self.keep_with_reference(obs, kind, label, detail, media, None);
    }

    fn keep_with_reference(
        &mut self,
        obs: &Observation<'_>,
        kind: Kind,
        label: &str,
        detail: &str,
        media: Option<&MediaRef>,
        corrected: Option<&str>,
    ) {
        let label = label.trim();
        let detail = detail.trim();
        if !self.accepts(kind, label, detail) {
            return;
        }
        if kind == Kind::Person
            && self.versions.iter().rev().any(|v| {
                v.kind == kind
                    && v.scope == *obs.scope
                    && v.speaker == obs.speaker
                    && v.detail == detail
                    && v.evidence.iter().any(|id| id == obs.event)
            })
        {
            return;
        }
        let existing = self
            .existing(obs, kind, label, detail, media, corrected)
            .filter(|item| kind != Kind::Person || !item.evidence.iter().any(|id| id == obs.event));
        let (id, version, mut evidence) = match existing {
            Some(v) if v.evidence.iter().any(|e| e == obs.event) => return,
            // The replacement stands on its own evidence. A quoted correction
            // would otherwise depend on the very source it superseded.
            Some(v) if kind == Kind::Person => (v.id.clone(), v.version + 1, vec![]),
            Some(v) => (v.id.clone(), v.version + 1, v.evidence.clone()),
            None => (
                format!("learned-{}", uuid::Uuid::new_v4().simple()),
                1,
                vec![],
            ),
        };
        evidence.push(obs.event.into());
        self.versions.push(Learned {
            basis: if obs.basis == Basis::Observation && matches!(kind, Kind::Person | Kind::Memory)
            {
                Basis::SelfReport
            } else {
                obs.basis
            },
            id,
            kind,
            scope: obs.scope.clone(),
            speaker: obs.speaker.into(),
            label: label.into(),
            detail: detail.into(),
            version,
            at: obs.at,
            evidence,
            media: media.cloned(),
        });
    }

    /// Return the exact catalog fields eligible for this proposal. A
    /// downstream filter must never see invented profile details, missing
    /// quotes or an inference already covered by the original observation.
    pub fn proposal_fields<'a>(
        &self,
        obs: &Observation<'a>,
        hint: &'a Hint,
    ) -> Option<(&'a str, &'a str)> {
        let term = hint.label.trim();
        if term.is_empty()
            || hint.quote.trim().is_empty()
            || !obs.text.contains(&hint.quote)
            || !hint.quote.contains(term)
        {
            return None;
        }
        let (label, detail) = match hint.kind {
            Kind::Expression | Kind::Jargon => (term, hint.detail.trim()),
            Kind::Person => (obs.display.trim(), hint.quote.trim()),
            Kind::Memory => (term, hint.quote.trim()),
            Kind::Sticker => return None,
        };
        if hint.kind == Kind::Person
            && self.versions.iter().any(|v| {
                v.kind == Kind::Person
                    && v.scope == *obs.scope
                    && v.speaker == obs.speaker
                    && v.evidence.iter().any(|id| id == obs.event)
                    && (v.detail.contains(detail) || detail.contains(&v.detail))
            })
        {
            return None;
        }
        (self.accepts(hint.kind, label, detail)
            && !self
                .existing(obs, hint.kind, label, detail, None, None)
                .is_some_and(|v| v.evidence.iter().any(|id| id == obs.event)))
        .then_some((label, detail))
    }

    /// The state owner revalidates the original hint when committing it.
    pub fn propose(&mut self, obs: &Observation<'_>, hint: &Hint) {
        if let Some((label, detail)) = self.proposal_fields(obs, hint) {
            let proposal = Observation {
                basis: Basis::Inference,
                ..*obs
            };
            self.keep(&proposal, hint.kind, label, detail, None);
        }
    }

    /// Always learn explicit definitions, first-person claims, repeated phrases
    /// and observed sticker usage, including when a subject elects to stay quiet.
    pub fn observe(&mut self, obs: &Observation<'_>, earlier_occurrence: Option<&str>) {
        self.observe_with_reference(obs, earlier_occurrence, None);
    }

    /// The host may pass a visible quote of the speaker's own earlier message.
    /// Only explicit corrections can use it to replace a multi-valued preference.
    pub fn observe_with_reference(
        &mut self,
        obs: &Observation<'_>,
        earlier_occurrence: Option<&str>,
        corrected: Option<&str>,
    ) {
        let text = obs.text.trim();
        if let Some(media) = obs.media {
            let name: String = if text.is_empty() {
                "表情包".into()
            } else {
                text.chars().take(64).collect()
            };
            self.keep(obs, Kind::Sticker, &name, &name, Some(media));
        }
        if text.ends_with(['?', '？']) || PersonalQuery::parse(text).is_some() {
            return;
        }
        let clean = |s: &str| {
            s.trim_matches(|c: char| c.is_whitespace() || "“”‘’「」『』\"'。.!！".contains(c))
                .to_owned()
        };
        for delimiter in ["就是指", "是指", "就是", " means "] {
            if let Some((term, meaning)) = text.split_once(delimiter) {
                let term = term.rsplit(['，', ',', '。']).next().unwrap_or(term).trim();
                let term = term
                    .strip_prefix("我们群里")
                    .or_else(|| term.strip_prefix("我们群"))
                    .unwrap_or(term);
                let label = clean(term);
                let description = clean(meaning);
                self.keep(obs, Kind::Jargon, &label, &description, None);
                break;
            }
        }
        let lower = text.to_lowercase();
        if self.accepts(Kind::Person, obs.display.trim(), text) {
            if obs.basis == Basis::Observation && claims::is_hearsay(text) {
                let third_party = Observation {
                    basis: Basis::ThirdPartyClaim,
                    ..*obs
                };
                self.keep(&third_party, Kind::Person, obs.display, text, None);
            } else {
                for report in claims::reports(text) {
                    self.keep_with_reference(
                        obs,
                        Kind::Person,
                        obs.display,
                        report,
                        None,
                        corrected,
                    );
                }
            }
        }
        if [
            "我会",
            "我答应",
            "我记得",
            "我约好",
            "i will ",
            "i promised ",
            "i remember ",
        ]
        .iter()
        .any(|q| lower.starts_with(q))
        {
            self.keep(obs, Kind::Memory, text, text, None);
        }
        if let Some(phrase) = text
            .strip_prefix("我的口头禅是")
            .or_else(|| text.strip_prefix("My catchphrase is "))
        {
            let phrase = clean(phrase);
            self.keep(obs, Kind::Expression, &phrase, text, None);
        } else if let Some(previous) = earlier_occurrence {
            if (2..=36).contains(&text.chars().count()) {
                let prior = Observation {
                    event: previous,
                    ..*obs
                };
                self.keep(&prior, Kind::Expression, text, text, None);
                self.keep(obs, Kind::Expression, text, text, None);
            }
        }
    }

    pub fn invitation(&self, scope: &Scope, speaker: &str, text: &str, trigger: &str) -> bool {
        let q = text.to_lowercase();
        let invitation = q.contains(['?', '？'])
            || [
                "谁",
                "哪里",
                "什么时候",
                "请问",
                "发个",
                "招呼",
                "who ",
                "where ",
                "does anyone",
                "could someone",
                "please send",
            ]
            .iter()
            .any(|w| q.contains(w));
        invitation
            && self
                .recall(scope, speaker, text)
                .iter()
                .any(|v| v.kind != Kind::Person && v.evidence.iter().any(|id| id != trigger))
    }

    /// Constrain by identity and category before applying the ordinary six-entry budget.
    pub fn personal_recall(
        &self,
        scope: &Scope,
        speaker: &str,
        query: &PersonalQuery,
    ) -> Vec<Learned> {
        self.personal_recall_where(scope, speaker, query, |_| true)
    }

    /// Apply a source filter before ranking and limiting personal recall.
    pub fn personal_recall_where(
        &self,
        scope: &Scope,
        speaker: &str,
        query: &PersonalQuery,
        allowed: impl Fn(&Learned) -> bool,
    ) -> Vec<Learned> {
        if !self.settings().category(query.kind).use_catalog {
            return vec![];
        }
        if query.kind == Kind::Person {
            let mut hidden = std::collections::HashSet::new();
            let mut visible = Vec::new();
            // A hidden revision cannot be bypassed by selecting an older copy.
            for item in self
                .versions
                .iter()
                .rev()
                .filter(|v| v.scope == *scope && v.kind == Kind::Person && v.speaker == speaker)
            {
                if !allowed(item) {
                    hidden.insert(&item.id);
                } else if !hidden.contains(&item.id) {
                    visible.push(item);
                }
            }
            visible.reverse();
            return query.people(visible, speaker);
        }
        let mut rows = self.all(scope);
        rows.retain(|v| query.matches(v, speaker) && allowed(v));
        rows.sort_by_key(|v| (std::cmp::Reverse(v.at), &v.id));
        rows.into_iter().take(6).cloned().collect()
    }

    pub fn recall(&self, scope: &Scope, speaker: &str, text: &str) -> Vec<Learned> {
        self.recall_where(scope, speaker, text, |_| true)
    }

    /// Apply a source filter before ranking and limiting catalog recall.
    pub fn recall_where(
        &self,
        scope: &Scope,
        speaker: &str,
        text: &str,
        allowed: impl Fn(&Learned) -> bool,
    ) -> Vec<Learned> {
        if let Some(personal) = PersonalQuery::parse(text) {
            // A standalone catalog has no authenticated display-name history.
            return personal
                .resolve([])
                .speaker(speaker)
                .map_or_else(Vec::new, |id| {
                    self.personal_recall_where(scope, id, &personal, allowed)
                });
        }
        let query = text.to_lowercase();
        let matches = |v: &Learned| {
            let label = v.label.to_lowercase();
            if v.kind == Kind::Person && v.basis == Basis::ThirdPartyClaim {
                return 0;
            }
            if query.contains(&label) {
                return 6;
            }
            if v.kind == Kind::Sticker && ["表情", "sticker"].iter().any(|w| query.contains(w)) {
                return 5;
            }
            if v.kind == Kind::Expression
                && ["口头禅", "catchphrase"].iter().any(|w| query.contains(w))
                && v.speaker == speaker
            {
                return 5;
            }
            if v.kind == Kind::Memory
                && (["答应", "承诺", "记得", "promise", "remember"]
                    .iter()
                    .any(|w| query.contains(w))
                    || query.split(|c: char| !c.is_ascii_alphabetic()).any(|w| {
                        w.len() >= 4
                            && label
                                .split_whitespace()
                                .any(|word| word.trim_matches(|c: char| !c.is_alphabetic()) == w)
                    })
                    || query.chars().collect::<Vec<_>>().windows(2).any(|p| {
                        p.iter().all(|c| ('一'..='鿿').contains(c))
                            && label.contains(&p.iter().collect::<String>())
                    }))
            {
                return 4;
            }
            if v.kind == Kind::Person && v.speaker == speaker {
                return 3;
            }
            if v.kind == Kind::Expression && v.speaker == speaker && v.evidence.len() >= 2 {
                return 1;
            }
            0
        };
        let mut known = self.all(scope);
        let settings = self.settings();
        known.retain(|v| settings.category(v.kind).use_catalog && allowed(v) && matches(v) > 0);
        known.sort_by_key(|v| {
            (
                std::cmp::Reverse(matches(v)),
                std::cmp::Reverse(v.at),
                &v.id,
            )
        });
        known.into_iter().take(6).cloned().collect()
    }
}
