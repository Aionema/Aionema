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

impl Kind {
    /// A sticker meaning may be the complete description of its source picture.
    pub fn detail_fits(self, text: &str) -> bool {
        text.chars().count() <= 512 || (self == Self::Sticker && text.len() <= 1536)
    }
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

/// One Life's retrieval behavior. No field grants access to a source or
/// changes whether a proposition is true. The observation log stays intact.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryPreferences {
    pub history_limit: u8,
    pub learning_threshold: u8,
    pub half_life_days: u16,
    pub recall_limit: u8,
    pub cooldown_minutes: u16,
}

impl Default for MemoryPreferences {
    fn default() -> Self {
        Self {
            history_limit: 12,
            learning_threshold: 1,
            half_life_days: 14,
            recall_limit: 4,
            cooldown_minutes: 10,
        }
    }
}

impl MemoryPreferences {
    pub const MAX_HISTORY: u8 = 128;

    pub fn valid(self) -> bool {
        self.history_limit <= Self::MAX_HISTORY
            && (1..=5).contains(&self.learning_threshold)
            && (1..=3650).contains(&self.half_life_days)
            && self.recall_limit <= 4
            && self.cooldown_minutes <= 1440
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Count distinct qualified experiential reinforcements after the first
    /// observation. Merely retrieving or quoting a record adds no support.
    pub fn learned(self, independent_events: usize) -> bool {
        independent_events.saturating_add(1) >= usize::from(self.learning_threshold)
    }

    pub fn cooldown_ms(self) -> i64 {
        i64::from(self.cooldown_minutes) * 60_000
    }
}

/// Life-wide limits for ordinary group traffic. Sampling is independent
/// of message content. These settings never grant access to a conversation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupPlanning {
    pub min_messages: u8,
    pub max_messages: u8,
    /// Inclusive percentages for submitting a batch to the planner.
    pub min_probability: u8,
    pub max_probability: u8,
    pub wait_ms: u16,
    /// Also bounded by the effective history limit for the conversation.
    pub recent_messages: u8,
    /// Per-message preview in Unicode characters. Zero keeps the full text.
    pub preview_chars: u16,
}

impl Default for GroupPlanning {
    fn default() -> Self {
        Self {
            min_messages: 2,
            max_messages: 5,
            min_probability: 60,
            max_probability: 100,
            wait_ms: 800,
            recent_messages: 3,
            preview_chars: 384,
        }
    }
}

impl GroupPlanning {
    pub fn valid(self) -> bool {
        (1..=16).contains(&self.min_messages)
            && (self.min_messages..=16).contains(&self.max_messages)
            && self.min_probability <= self.max_probability
            && self.max_probability <= 100
            && self.wait_ms <= 5000
            && self.recent_messages <= MemoryPreferences::MAX_HISTORY
            && (self.preview_chars == 0 || (64..=4096).contains(&self.preview_chars))
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

const fn default_planning_round_limit() -> u8 {
    8
}
const fn default_interpretation_threshold() -> u8 {
    3
}
fn default_rounds(value: &u8) -> bool {
    *value == default_planning_round_limit()
}
fn default_threshold(value: &u8) -> bool {
    *value == default_interpretation_threshold()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningSettings {
    /// Maximum planner decisions for a single incoming turn, including the first.
    #[serde(
        default = "default_planning_round_limit",
        skip_serializing_if = "default_rounds"
    )]
    pub planning_round_limit: u8,
    /// Number of distinct uses required between contextual language reviews.
    #[serde(
        default = "default_interpretation_threshold",
        skip_serializing_if = "default_threshold"
    )]
    pub interpretation_threshold: u8,
    #[serde(default, skip_serializing_if = "MemoryPreferences::is_default")]
    pub preferences: MemoryPreferences,
    #[serde(default, skip_serializing_if = "GroupPlanning::is_default")]
    pub group_planning: GroupPlanning,
    pub expression: CategorySettings,
    pub jargon: CategorySettings,
    pub sticker: CategorySettings,
    // Preserve the serialized form (and checkpoint digest) of existing policies.
    #[serde(default, skip_serializing_if = "CategorySettings::enabled")]
    pub person: CategorySettings,
    #[serde(default, skip_serializing_if = "CategorySettings::enabled")]
    pub memory: CategorySettings,
}
impl Default for LearningSettings {
    fn default() -> Self {
        Self {
            planning_round_limit: default_planning_round_limit(),
            interpretation_threshold: default_interpretation_threshold(),
            preferences: MemoryPreferences::default(),
            group_planning: GroupPlanning::default(),
            expression: CategorySettings::default(),
            jargon: CategorySettings::default(),
            sticker: CategorySettings::default(),
            person: CategorySettings::default(),
            memory: CategorySettings::default(),
        }
    }
}
impl LearningSettings {
    pub fn valid(self) -> bool {
        (1..=32).contains(&self.planning_round_limit)
            && (1..=100).contains(&self.interpretation_threshold)
            && self.preferences.valid()
            && self.group_planning.valid()
    }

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

/// Message presentation reported by the authenticated adapter. This is
/// independent of both the file format and any visual interpretation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaPresentation {
    Image,
    Sticker,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    pub digest: String,
    pub mime: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<MediaPresentation>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub animated: bool,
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

/// Uses are distinct grounded observations, independent of catalog edits and reads.
/// The optional count pins the last interpretation to the uses that informed it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageUse {
    pub count: u64,
    pub interpreted_at: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<LanguageUse>,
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
    /// Supplied structure only. Older, untyped records stay verbatim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<claims::PersonFact>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Hint {
    pub kind: Kind,
    pub label: String,
    pub detail: String,
    /// Exact text span or, for a sticker, this message's attachment digest.
    pub quote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<claims::PersonFact>,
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
        if !item.valid_import() || self.get(&item.scope, &item.id).is_some() {
            return Err("invalid or duplicate archive projection");
        }
        self.versions.push(item);
        Ok(())
    }

    /// Check the entire group before appending. A short-lived index covers
    /// prior versions and duplicates within this group without copying the text.
    pub fn import_attributed_batch(&mut self, items: Vec<Learned>) -> Result<(), &'static str> {
        if items.is_empty() {
            return Ok(());
        }
        let mut keys = std::collections::HashSet::with_capacity(self.versions.len() + items.len());
        keys.extend(self.versions.iter().map(|row| (&row.scope, &row.id)));
        for row in &items {
            if !row.valid_import() || !keys.insert((&row.scope, &row.id)) {
                return Err("invalid or duplicate archive projection");
            }
        }
        if self.versions.is_empty() {
            self.versions = items;
        } else {
            self.versions.extend(items);
        }
        Ok(())
    }

    pub fn erase_derived(
        &mut self,
        scope: &Scope,
        ids: &std::collections::BTreeSet<String>,
    ) -> Vec<String> {
        self.remove_lineages(Some(scope), ids).into_iter().collect()
    }
    /// Remove affected catalog lineages across scopes without treating
    /// equal item ids in unrelated conversations as a shared lineage.
    pub fn erase_sources(
        &mut self,
        ids: &std::collections::BTreeSet<String>,
    ) -> std::collections::BTreeSet<String> {
        self.remove_lineages(None, ids)
    }

    fn remove_lineages(
        &mut self,
        scope: Option<&Scope>,
        ids: &std::collections::BTreeSet<String>,
    ) -> std::collections::BTreeSet<String> {
        let mut affected =
            std::collections::HashMap::<Scope, std::collections::HashSet<String>>::new();
        for row in &self.versions {
            if scope.is_none_or(|s| *s == row.scope)
                && row.evidence.iter().any(|id| ids.contains(id))
            {
                affected
                    .entry(row.scope.clone())
                    .or_default()
                    .insert(row.id.clone());
            }
        }
        let mut sources = std::collections::BTreeSet::new();
        self.versions.retain(|row| {
            if affected
                .get(&row.scope)
                .is_some_and(|items| items.contains(&row.id))
            {
                sources.extend(row.evidence.iter().cloned());
                false
            } else {
                true
            }
        });
        sources
    }
    /// Retire the entire sticker lineage, including revisions dependent on
    /// visual observations whose grant or classification has changed.
    pub fn retire_sticker(&mut self, scope: &Scope, item: &str) {
        self.versions
            .retain(|v| v.scope != *scope || v.kind != Kind::Sticker || v.id != item);
    }

    pub fn withdraw(&mut self, scope: &Scope, id: &str) {
        self.withdraw_with_sources(scope, id);
    }

    /// Return original memory sources that must stay covered after retirement.
    pub fn withdraw_with_sources(
        &mut self,
        scope: &Scope,
        id: &str,
    ) -> std::collections::BTreeSet<String> {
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
        let mut removed = std::collections::BTreeSet::new();
        self.versions.retain(|v| {
            let keep = v.scope != *scope
                || (!affected.contains(&v.id) && !v.evidence.iter().any(|e| e == id));
            if !keep && matches!(v.kind, Kind::Person | Kind::Memory) {
                removed.extend(v.evidence.iter().cloned());
            }
            keep
        });
        removed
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
        if item.detail != old.detail && item.claims == old.claims {
            item.sync_edited_claims();
        }
        item.version = old
            .version
            .checked_add(1)
            .ok_or("catalog version exhausted")?;
        item.at = at;
        item.basis = Basis::ResearchEdit;
        // An operator revision is never an additional use or a model inference.
        let usage = if old.id.starts_with("archive-") {
            old.language
        } else {
            old.language_usage()
        };
        item.language = usage.map(|usage| LanguageUse {
            count: usage.count,
            interpreted_at: None,
        });
        if !item.valid_claims() {
            return Err("invalid edited claim");
        }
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
            && kind.detail_fits(detail)
    }

    /// Match catalog keys only after the planner has supplied the category.
    /// A correction may name one unambiguous lineage from an authorized reply.
    fn existing(
        &self,
        obs: &Observation<'_>,
        hint: &Hint,
        label: &str,
        detail: &str,
        corrected: Option<&str>,
    ) -> Option<&Learned> {
        let mut visited = std::collections::HashSet::new();
        let mut found = self.versions.iter().rev().filter(|v| {
            v.scope == *obs.scope
                && v.speaker == obs.speaker
                && v.kind == hint.kind
                && visited.insert(&v.id)
                && !v.id.starts_with("archive-")
                && match hint.kind {
                    Kind::Sticker => {
                        v.media.as_ref().map(|m| &m.digest) == obs.media.map(|m| &m.digest)
                    }
                    Kind::Person => claims::same_slot(v, hint.claim.as_ref(), detail, corrected),
                    _ => v.label == label,
                }
        });
        let first = found.next()?;
        if hint.claim.as_ref().is_some_and(|c| c.correction) && found.next().is_some() {
            return None;
        }
        Some(first)
    }

    /// The caller resolves the optional correction target from the actual
    /// inbound reply edge. Neither the hint nor free text supplies an ID.
    pub fn proposal_fields_with_reference<'a>(
        &self,
        obs: &Observation<'a>,
        hint: &'a Hint,
        corrected: Option<&str>,
    ) -> Option<(&'a str, &'a str)> {
        self.context_fields(obs, hint, corrected, None)
    }

    /// A clarification may refer to a literal local term in a previous
    /// authorized message by this sender. Its new quote must be current.
    pub fn context_fields<'a>(
        &self,
        obs: &Observation<'a>,
        hint: &'a Hint,
        corrected: Option<&str>,
        anchor: Option<&Observation<'_>>,
    ) -> Option<(&'a str, &'a str)> {
        let term = hint.label.trim();
        if obs.basis != Basis::Inference
            || !obs.scope.is_complete()
            || obs.event.trim().is_empty()
            || obs.speaker.trim().is_empty()
            || term.is_empty()
            || term.chars().count() > 128
            || hint.quote.trim().is_empty()
            || hint.quote.chars().count() > 512
            || (hint.kind != Kind::Person && hint.claim.is_some())
        {
            return None;
        }
        // Literal checks prove provenance only. They never assign a meaning.
        if let Some(prior) = anchor {
            if hint.kind != Kind::Jargon
                || prior.basis != Basis::Inference
                || prior.scope != obs.scope
                || prior.speaker != obs.speaker
                || prior.event == obs.event
                || prior.event.is_empty()
                || !prior.text.contains(term)
            {
                return None;
            }
        }
        if hint.kind != Kind::Sticker
            && (!obs.text.contains(&hint.quote) || (anchor.is_none() && !hint.quote.contains(term)))
        {
            return None;
        }
        let (label, detail) = match hint.kind {
            Kind::Expression | Kind::Jargon => (term, hint.detail.trim()),
            Kind::Person => {
                if hint
                    .claim
                    .as_ref()
                    .is_some_and(|c| !c.valid_for(&hint.quote))
                {
                    return None;
                }
                (obs.display.trim(), hint.quote.as_str())
            }
            Kind::Memory => (term, hint.quote.as_str()),
            Kind::Sticker => {
                let media = obs.media?;
                if media.digest != hint.quote
                    || media.bytes == 0
                    || media.digest.len() != 64
                    || !media
                        .digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                    || !matches!(
                        media.mime.as_str(),
                        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                    )
                {
                    return None;
                }
                (term, hint.detail.trim())
            }
        };
        if !self.accepts(hint.kind, label, detail) {
            return None;
        }
        if hint.kind == Kind::Person
            && self.versions.iter().any(|v| {
                v.kind == Kind::Person
                    && v.scope == *obs.scope
                    && v.speaker == obs.speaker
                    && v.evidence.iter().any(|e| e == obs.event)
                    && match &hint.claim {
                        // An untyped suggestion cannot add details to the same source span.
                        None => v.detail.contains(detail) || detail.contains(&v.detail),
                        Some(c) => v.claims.contains(c),
                    }
            })
        {
            return None;
        }
        let old = self.existing(obs, hint, label, detail, corrected);
        if hint.claim.as_ref().is_some_and(|c| c.correction) && old.is_none() {
            return None;
        }
        if hint.kind != Kind::Person
            && old.is_some_and(|v| v.evidence.iter().any(|e| e == obs.event))
        {
            return None;
        }
        Some((label, detail))
    }

    pub fn proposal_fields<'a>(
        &self,
        obs: &Observation<'a>,
        hint: &'a Hint,
    ) -> Option<(&'a str, &'a str)> {
        self.proposal_fields_with_reference(obs, hint, None)
    }

    /// Commit only an explicitly proposed, grounded catalog item. Unrecognized
    /// proposals leave the other decisions in this turn untouched.
    pub fn propose(&mut self, obs: &Observation<'_>, hint: &Hint) {
        self.propose_with_reference(obs, hint, None);
    }

    pub fn propose_with_reference(
        &mut self,
        obs: &Observation<'_>,
        hint: &Hint,
        corrected: Option<&str>,
    ) {
        self.propose_context(obs, hint, corrected, None);
    }

    /// Attribute a resolved term to both the original use and its explanation.
    pub fn propose_context(
        &mut self,
        obs: &Observation<'_>,
        hint: &Hint,
        corrected: Option<&str>,
        anchor: Option<&Observation<'_>>,
    ) {
        let Some((label, detail)) = self.context_fields(obs, hint, corrected, anchor) else {
            return;
        };
        let existing = self.existing(obs, hint, label, detail, corrected);
        if hint.kind == Kind::Sticker
            && existing.is_some_and(|v| {
                v.basis == Basis::ResearchEdit || v.evidence.iter().any(|id| id == obs.event)
            })
        {
            return;
        }
        let existing = existing.filter(|item| !item.evidence.iter().any(|id| id == obs.event));
        // Preserve the host-verified quotation only. Neither a paraphrase
        // nor a lineage containing an inference can become a raw extract.
        let verbatim = anchor.is_none()
            && matches!(hint.kind, Kind::Expression | Kind::Jargon)
            && hint.detail == hint.quote
            && detail == hint.quote
            && existing.is_none_or(|item| item.basis == Basis::Observation);
        let language = matches!(hint.kind, Kind::Jargon | Kind::Expression).then(|| {
            let previous = existing.and_then(Learned::language_usage);
            let repeated_anchor = anchor.is_some_and(|prior| {
                existing.is_some_and(|old| old.evidence.iter().any(|id| id == prior.event))
            });
            LanguageUse {
                count: previous
                    .map_or(0, |v| v.count)
                    .saturating_add(u64::from(!repeated_anchor)),
                interpreted_at: if anchor.is_some() {
                    None
                } else {
                    previous.and_then(|v| v.interpreted_at)
                },
            }
        });
        // A later occurrence does not replace a contextual interpretation.
        let detail = existing
            .filter(|_| language.is_some_and(|x| x.interpreted_at.is_some()))
            .map_or(detail, |v| v.detail.as_str());
        let (id, version, mut evidence) = match existing {
            Some(v) => {
                let Some(next) = v.version.checked_add(1) else {
                    return;
                };
                // A new personal statement stands on its own evidence. The
                // catalog ID links it to the full retained revision history.
                (
                    v.id.clone(),
                    next,
                    if hint.kind == Kind::Person {
                        vec![]
                    } else {
                        v.evidence.clone()
                    },
                )
            }
            None => (
                format!("learned-{}", uuid::Uuid::new_v4().simple()),
                1,
                vec![],
            ),
        };
        if let Some(prior) = anchor {
            if !evidence.iter().any(|id| id == prior.event) {
                evidence.push(prior.event.into());
            }
        }
        evidence.push(obs.event.into());
        self.versions.push(Learned {
            language,
            basis: match &hint.claim {
                Some(c) if c.third_party => Basis::ThirdPartyClaim,
                Some(_) => Basis::SelfReport,
                None if verbatim => Basis::Observation,
                None => Basis::Inference,
            },
            id,
            kind: hint.kind,
            scope: obs.scope.clone(),
            speaker: obs.speaker.into(),
            label: label.into(),
            detail: detail.into(),
            version,
            at: obs.at,
            evidence,
            media: obs.media.filter(|_| hint.kind == Kind::Sticker).cloned(),
            claims: hint.claim.clone().into_iter().collect(),
        });
    }

    /// Stage revisions of live language entries until a reply built from the
    /// preceding version has been handed off. First sightings have no preceding
    /// revision and stay on the ordinary learning path.
    pub fn defer_language_revisions(&mut self, before: usize) -> Vec<Learned> {
        if before >= self.versions.len() {
            return Vec::new();
        }
        let mut pending = Vec::new();
        for row in self.versions.split_off(before) {
            if row.language.is_some() && row.version > 1 {
                pending.push(row);
            } else {
                self.versions.push(row);
            }
        }
        pending
    }

    /// Reject a delayed observation if its evidence, authority or preceding
    /// catalog version changed while the reply was waiting.
    pub fn commit_language_revisions(&mut self, obs: &Observation<'_>, rows: Vec<Learned>) {
        for row in rows {
            let Some(old) = self.get(obs.scope, &row.id) else {
                continue;
            };
            if row.scope != *obs.scope
                || row.speaker != obs.speaker
                || row.kind != old.kind
                || !matches!(row.kind, Kind::Jargon | Kind::Expression)
                || !matches!(row.basis, Basis::Inference | Basis::Observation)
                || old.speaker != row.speaker
                || old.label != row.label
                || !self.accepts(row.kind, &row.label, &row.detail)
                || old.version.checked_add(1) != Some(row.version)
                || row.evidence.len() != old.evidence.len() + 1
                || !row.evidence.starts_with(&old.evidence)
                || row.evidence.last().is_none_or(|id| id != obs.event)
                || !obs.text.contains(&row.label)
                || row.language.map(|v| v.count)
                    != old.language_usage().map(|v| v.count.saturating_add(1))
            {
                continue;
            }
            self.versions.push(row);
        }
    }

    /// Save a context-based meaning as a revision of a grounded live entry.
    /// Reviews preserve both the occurrence count and the original evidence.
    pub fn interpret_language(
        &mut self,
        scope: &Scope,
        id: &str,
        version: u64,
        detail: &str,
        at: i64,
    ) -> Result<(), &'static str> {
        let detail = detail.trim();
        let old = self.get(scope, id).ok_or("missing language entry")?;
        let mut usage = old.language.ok_or("missing usage evidence")?;
        if old.version != version
            || !matches!(old.kind, Kind::Jargon | Kind::Expression)
            || !matches!(old.basis, Basis::Observation | Basis::Inference)
            || !self.accepts(old.kind, &old.label, detail)
            || usage
                .count
                .saturating_sub(usage.interpreted_at.unwrap_or(0))
                < u64::from(self.settings().interpretation_threshold)
        {
            return Err("language interpretation is stale");
        }
        let mut updated = old.clone();
        updated.version = version.checked_add(1).ok_or("catalog version exhausted")?;
        updated.detail = detail.into();
        updated.at = at;
        updated.basis = Basis::Inference;
        usage.interpreted_at = Some(usage.count);
        updated.language = Some(usage);
        self.versions.push(updated);
        Ok(())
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
        _speaker: &str,
        text: &str,
        allowed: impl Fn(&Learned) -> bool,
    ) -> Vec<Learned> {
        let settings = self.settings();
        let mut known: Vec<_> = self
            .all(scope)
            .into_iter()
            .filter(|v| {
                v.kind != Kind::Person && settings.category(v.kind).use_catalog && allowed(v)
            })
            .filter_map(|v| {
                let score = v.overlap(text);
                // Keep up to two recent reaction options when there is no
                // lexical match. The planner, never this shortlist, decides.
                (score > 0 || v.kind == Kind::Sticker).then_some((score, v))
            })
            .collect();
        known.sort_by_key(|(score, v)| (std::cmp::Reverse(*score), std::cmp::Reverse(v.at), &v.id));
        let mut extra = 0;
        known
            .into_iter()
            .filter(|(score, _)| {
                if *score != 0 {
                    return true;
                }
                extra += 1;
                extra <= 2
            })
            .take(6)
            .map(|(_, v)| v.clone())
            .collect()
    }
}

impl Learned {
    /// Previously stored language entries have no explicit count. Read their
    /// existing evidence without changing the historical snapshot encoding.
    pub fn language_usage(&self) -> Option<LanguageUse> {
        self.language.or_else(|| {
            matches!(self.kind, Kind::Expression | Kind::Jargon).then(|| LanguageUse {
                count: if matches!(self.basis, Basis::Inherited | Basis::Continued) {
                    1
                } else {
                    self.evidence.len().max(1) as u64
                },
                interpreted_at: None,
            })
        })
    }

    fn valid_import(&self) -> bool {
        self.valid_claims()
            && self.version == 1
            && matches!(self.basis, Basis::Inherited | Basis::Continued)
            && !self.evidence.is_empty()
    }

    /// Keep a typed field synchronized in both a branch preview and the
    /// authoritative repair. A free-form replacement has no clause mapping.
    pub fn set_editor_detail(&mut self, detail: String) {
        if self.detail != detail {
            self.detail = detail;
            self.sync_edited_claims();
        }
    }

    fn sync_edited_claims(&mut self) {
        if let [fact] = self.claims.as_mut_slice() {
            fact.value = self.detail.clone();
            fact.correction = false;
        } else {
            self.claims.clear();
        }
    }

    /// Character bigram overlap for a content shortlist only. No tokens,
    /// language or punctuation are treated as an invitation or intent.
    pub fn overlap(&self, query: &str) -> usize {
        fn grams(text: &str) -> std::collections::HashSet<(char, char)> {
            let lowered = text.to_lowercase();
            lowered.chars().zip(lowered.chars().skip(1)).collect()
        }
        let mut content = grams(&self.label);
        content.extend(grams(&self.detail));
        grams(query).intersection(&content).count()
    }

    /// Old rows without typed evidence retain their original serialized form.
    pub fn valid_claims(&self) -> bool {
        self.claims.is_empty()
            || (self.kind == Kind::Person
                && self.claims.len() <= 4
                && self.claims.iter().all(|c| {
                    c.valid_for(&self.detail)
                        && match self.basis {
                            Basis::SelfReport => !c.third_party,
                            Basis::ThirdPartyClaim => c.third_party,
                            Basis::ResearchEdit | Basis::Inherited | Basis::Continued => true,
                            Basis::Observation | Basis::Inference => false,
                        }
                }))
    }
}

#[cfg(test)]
mod group_planning_tests {
    use super::*;

    #[test]
    fn old_policies_keep_their_bytes_and_new_group_limits_round_trip() {
        let old = r#"{"expression":{"learn":true,"use":true},"jargon":{"learn":true,"use":true},"sticker":{"learn":true,"use":true}}"#;
        let mut settings: LearningSettings = serde_json::from_str(old).unwrap();
        assert_eq!(
            settings.group_planning,
            GroupPlanning {
                min_messages: 2,
                max_messages: 5,
                min_probability: 60,
                max_probability: 100,
                wait_ms: 800,
                recent_messages: 3,
                preview_chars: 384,
            }
        );
        assert_eq!(serde_json::to_string(&settings).unwrap(), old);
        for (low, high, min, max, wait, history, chars, valid) in [
            (1, 1, 100, 100, 0, 0, 0, true),
            (1, 16, 0, 0, 0, 8, 64, true),
            (16, 16, 0, 100, 5000, 128, 4096, true),
            (0, 3, 60, 100, 800, 3, 384, false),
            (8, 7, 60, 100, 800, 3, 384, false),
            (1, 17, 60, 100, 800, 3, 384, false),
            (2, 5, 65, 64, 800, 3, 384, false),
            (2, 5, 0, 101, 800, 3, 384, false),
            (2, 5, 60, 100, 5001, 3, 384, false),
            (2, 5, 60, 100, 800, 129, 128, false),
            (2, 5, 60, 100, 800, 128, 1, false),
            (2, 5, 60, 100, 800, 3, 63, false),
            (2, 5, 60, 100, 800, 3, 4097, false),
        ] {
            settings.group_planning = GroupPlanning {
                min_messages: low,
                max_messages: high,
                min_probability: min,
                max_probability: max,
                wait_ms: wait,
                recent_messages: history,
                preview_chars: chars,
            };
            assert_eq!(settings.valid(), valid);
            if valid {
                let wire = serde_json::to_vec(&settings).unwrap();
                let decoded: LearningSettings = serde_json::from_slice(&wire).unwrap();
                assert_eq!(decoded, settings);
            }
        }
        let incomplete = r#"{"max_messages":8,"recent_messages":3,"preview_chars":384}"#;
        assert!(serde_json::from_str::<GroupPlanning>(incomplete).is_err());
        settings.group_planning = GroupPlanning::default();
        assert_eq!(serde_json::to_string(&settings).unwrap(), old);
    }
}
