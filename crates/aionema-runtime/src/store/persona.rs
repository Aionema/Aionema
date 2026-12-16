//! Operator-authored Life-wide persona and reversible first-person preferences.
//! One calendar day can contribute at most one experience per topic. Retiring
//! a witness immediately retracts its influence without rewriting the preset.
use super::*;
use crate::{
    Stage,
    meaning::{Feedback, Link, Privacy},
};
use aionema_life::persona::{Inclination, PersonaView};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const OPERATION: &str = "persona_profile";
const DAY: i64 = 86_400_000;
const LIMIT: usize = 24;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub description: String,
    pub aliases: Vec<String>,
    pub behavior: String,
    pub style: String,
    pub group_guidance: String,
    pub direct_guidance: String,
    pub likes: Vec<String>,
    pub dislikes: Vec<String>,
    pub evolve_preferences: bool,
}

fn valid_text(value: &str, limit: usize) -> bool {
    value.trim() == value
        && value.chars().count() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

fn label(value: &str) -> bool {
    !value.is_empty() && valid_text(value, 64) && !value.chars().any(char::is_control)
}

impl Profile {
    pub fn normalized(mut self) -> Result<Self> {
        for text in [
            &mut self.description,
            &mut self.behavior,
            &mut self.style,
            &mut self.group_guidance,
            &mut self.direct_guidance,
        ] {
            *text = text.replace("\r\n", "\n").trim().to_owned();
        }
        let mut aliases = BTreeSet::new();
        if self.aliases.len() > 16 {
            return Err(Error::InvalidEvent.into());
        }
        for v in &mut self.aliases {
            *v = v.trim().to_owned();
            if !label(v) || !aliases.insert(v.to_lowercase()) {
                return Err(Error::InvalidEvent.into());
            }
        }
        let mut keys = BTreeSet::new();
        for v in self.likes.iter_mut().chain(&mut self.dislikes) {
            *v = v.trim().to_owned();
            if !label(v) || !keys.insert(v.to_lowercase()) {
                return Err(Error::InvalidEvent.into());
            }
        }
        if self.likes.len() > LIMIT
            || self.dislikes.len() > LIMIT
            || !valid_text(&self.description, 4000)
            || [
                &self.behavior,
                &self.style,
                &self.group_guidance,
                &self.direct_guidance,
            ]
            .iter()
            .any(|v| !valid_text(v, 2000))
        {
            return Err(Error::InvalidEvent.into());
        }
        Ok(self)
    }

    fn initial(&self, topic: &str) -> i16 {
        if self.likes.iter().any(|v| v == topic) {
            40
        } else if self.dislikes.iter().any(|v| v == topic) {
            -40
        } else {
            0
        }
    }

    /// The initial state reads the shared preset once. Neither room-specific
    /// guidance nor later experiences belong in the initial conditions.
    fn seed(&self) -> Option<String> {
        let likes = self.likes.join("、");
        let dislikes = self.dislikes.join("、");
        let fields = [
            ("自我描述", &self.description),
            ("行为习惯", &self.behavior),
            ("说话风格", &self.style),
            ("喜好", &likes),
            ("厌恶", &dislikes),
        ];
        let active = fields.iter().filter(|(_, v)| !v.trim().is_empty()).count();
        if active == 0 {
            return None;
        }
        let mut seed = String::new();
        let mut left = active;
        for (field, v) in fields.into_iter().filter(|(_, v)| !v.trim().is_empty()) {
            let bytes = (4096 - seed.len()) / left;
            let prefix = format!("{field} · ");
            let mut end = v.len().min(bytes.saturating_sub(prefix.len() + 1));
            while !v.is_char_boundary(end) {
                end -= 1;
            }
            seed.push_str(&prefix);
            seed.push_str(&v[..end]);
            seed.push('\n');
            left -= 1;
        }
        Some(seed.trim_end().to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Control {
    version: i64,
    updated_at: i64,
    operator: String,
    profile: Profile,
    /// Once the first authorized state exists, later edits change the
    /// conversation guide, never the numerical origin of past reflections.
    seed: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feeling {
    Like,
    Dislike,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub topic: String,
    pub feeling: Feeling,
    pub quote: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Experience {
    topic: String,
    feeling: Feeling,
    span: [usize; 2],
    introduced: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retired: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Preference {
    pub label: String,
    pub initial: i16,
    pub score: i16,
    pub experiences: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct View {
    pub life: LifeId,
    pub name: String,
    pub version: i64,
    pub updated_at: Option<i64>,
    pub operator: Option<String>,
    pub imported: bool,
    pub ethos_seeded: bool,
    pub profile: Profile,
    pub current: Vec<Preference>,
}

impl Subject {
    fn profile_fields(&self) -> Profile {
        if let Some(row) = &self.profile {
            return row.profile.clone();
        }
        self.persona
            .as_ref()
            .map(|(_, p)| Profile {
                description: p.description.clone(),
                behavior: p.behavior.clone(),
                style: p.style.clone(),
                group_guidance: p.group_guidance.clone(),
                direct_guidance: p.direct_guidance.clone(),
                ..Profile::default()
            })
            .unwrap_or_default()
    }

    pub(crate) fn aliases(&self) -> &[String] {
        self.profile.as_ref().map_or(&[], |v| &v.profile.aliases)
    }

    pub(crate) fn persona_seed(&self) -> Option<String> {
        match &self.profile {
            Some(control) => control.seed.clone(),
            None => self
                .persona
                .as_ref()
                .and_then(|_| self.profile_fields().seed()),
        }
    }

    pub(crate) fn profile_version(&self) -> i64 {
        self.profile.as_ref().map_or(0, |p| p.version)
    }

    pub(crate) fn propose_preference(&mut self, event: &Event, proposal: Proposal) {
        let Some(profile) = self
            .profile
            .as_ref()
            .map(|p| &p.profile)
            .filter(|p| p.evolve_preferences)
        else {
            return;
        };
        if !label(&proposal.topic) || !valid_text(&proposal.quote, 192) || proposal.quote.is_empty()
        {
            return;
        }
        let Some(start) = event.text.find(&proposal.quote) else {
            return;
        };
        let Some(m) = self.meaning(&event.id) else {
            return;
        };
        if m.link != Link::Independent
            || m.feedback != Feedback::None
            || !self.eligible_source(event, None)
            || !matches!(event.kind, crate::EventKind::Message { reply_to: None, .. })
        {
            return;
        }
        let introduced = profile.initial(&proposal.topic) == 0;
        if introduced
            && (m.privacy != Privacy::General
                || !self.general_preference_allowed(event, &proposal.topic)
                || !proposal.quote.contains(&proposal.topic))
        {
            return;
        }
        if let Some(row) = self
            .trace
            .iter_mut()
            .rev()
            .find(|r| r.stage == Stage::Observed && r.event == event.id && r.reviewed)
        {
            row.preference = Some(Experience {
                topic: proposal.topic,
                feeling: proposal.feeling,
                span: [start, start + proposal.quote.len()],
                introduced,
                retired: false,
            });
        }
    }

    fn preference_state(
        &self,
        profile: &Profile,
        before: Option<&str>,
    ) -> (Vec<Preference>, Vec<String>) {
        let mut groups = BTreeMap::<&str, BTreeMap<i64, (&str, Feeling)>>::new();
        let mut pending = BTreeMap::new();
        let withdrawn = self
            .events
            .values()
            .filter_map(|event| match &event.kind {
                crate::EventKind::Withdraw { question } => Some(question.as_str()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for row in &self.trace {
            if row.stage == Stage::Observed && before == Some(&row.event) {
                break;
            }
            if let Some(v) = row.preference.as_ref().filter(|v| !v.retired) {
                pending.insert(row.event.as_str(), (row.at, v));
            }
            if !row.metered_review() || row.outdated() {
                continue;
            }
            let Some((at, v)) = pending.remove(row.event.as_str()) else {
                continue;
            };
            let Some(event) = self.event(&row.event) else {
                continue;
            };
            if self.social.holds.contains_key(&row.event)
                || self.social.superseded.contains_key(&row.event)
                || withdrawn.contains(row.event.as_str())
                || !self.grant(&event.scope).is_some_and(|g| g.can_send)
                || (v.introduced && !self.general_preference_allowed(event, &v.topic))
            {
                continue;
            }
            groups
                .entry(&v.topic)
                .or_default()
                .entry(at.div_euclid(DAY))
                .or_insert((&row.event, v.feeling));
        }
        let mut items = Vec::new();
        let mut sources = Vec::new();
        let extra = groups
            .iter()
            .filter(|(k, days)| profile.initial(k) == 0 && days.len() >= 2)
            .map(|(k, _)| *k)
            .take(LIMIT);
        for topic in profile
            .likes
            .iter()
            .chain(&profile.dislikes)
            .map(String::as_str)
            .chain(extra)
        {
            let initial = profile.initial(topic);
            let mut score = initial;
            let mut count = 0;
            if let Some(days) = groups.get(topic) {
                count = days.len();
                if count >= 2 {
                    for &(id, feeling) in days.values() {
                        score = (score
                            + match feeling {
                                Feeling::Like => 10,
                                Feeling::Dislike => -10,
                            })
                        .clamp(-100, 100);
                        sources.push(id.to_owned());
                    }
                }
            }
            items.push(Preference {
                label: topic.to_owned(),
                score,
                initial,
                experiences: count,
            });
        }
        (items, sources)
    }

    pub(crate) fn persona_for(&self, event: &Event) -> Option<PersonaView> {
        if self.profile.is_none() && self.persona.is_none() {
            return None;
        }
        let audience = &event.scope.audience;
        let mut view = self
            .persona
            .as_ref()
            .map(|(id, p)| p.view(audience, id))
            .unwrap_or_else(|| PersonaView {
                name: self.birth.profile.name.clone(),
                description: String::new(),
                behavior: String::new(),
                style: String::new(),
                audience_guidance: String::new(),
                alternatives: vec![],
                probability: 1.into(),
                evidence: String::new(),
                preferences: vec![],
                preference_sources: vec![],
                evolve_preferences: false,
            });
        view.name = self.birth.profile.name.clone();
        if let Some(control) = &self.profile {
            let profile = &control.profile;
            view.description.clone_from(&profile.description);
            view.behavior.clone_from(&profile.behavior);
            view.style.clone_from(&profile.style);
            view.audience_guidance = match audience {
                aionema_life::Audience::Direct => profile.direct_guidance.clone(),
                aionema_life::Audience::Group => profile.group_guidance.clone(),
            };
            let (preferences, sources) = self.preference_state(profile, Some(&event.id));
            view.preferences = preferences
                .into_iter()
                .map(|v| Inclination {
                    label: v.label,
                    score: v.score,
                })
                .collect();
            view.preference_sources = sources;
            view.evolve_preferences = profile.evolve_preferences;
        }
        Some(view)
    }

    pub(crate) fn preference_dependencies_current(&self, row: &Trace) -> bool {
        if row.preference_sources.is_empty() {
            return true;
        }
        self.event(&row.event)
            .and_then(|e| self.persona_for(e))
            .is_some_and(|p| p.preference_sources == row.preference_sources)
    }
}

impl Snapshot {
    pub fn persona(&self) -> Result<View> {
        if self.is_shadow() {
            return Err(Error::Scope.into());
        }
        self.validate_persona()?;
        let subject = &self.subject;
        let profile = subject.profile_fields();
        let control = subject.profile.as_ref();
        Ok(View {
            life: self.birth().life_id,
            name: self.birth().profile.name.clone(),
            version: subject.profile_version(),
            updated_at: control.map(|v| v.updated_at),
            operator: control.map(|v| v.operator.clone()),
            imported: subject.persona.is_some(),
            ethos_seeded: subject.persona_seed().is_some(),
            current: subject.preference_state(&profile, None).0,
            profile,
        })
    }

    pub(super) fn validate_persona(&self) -> Result<()> {
        if let Some(control) = &self.subject.profile {
            if self.is_shadow()
                || !(1..=self.revision).contains(&control.version)
                || !(self.birth().at..=self.committed_at).contains(&control.updated_at)
                || control.operator.trim().is_empty()
                || control.operator.len() > 512
                || control.profile.clone().normalized().ok().as_ref() != Some(&control.profile)
                || control
                    .seed
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.len() > 4096 || !valid_text(s, 4096))
            {
                return Err(StoreError::Format);
            }
        }
        let mut witnessed = BTreeSet::new();
        for row in self.trace() {
            if let Some(v) = &row.preference {
                let Some(control) = &self.subject.profile else {
                    return Err(StoreError::Format);
                };
                let event = self.event(&row.event).ok_or(StoreError::Format)?;
                let [start, end] = v.span;
                if !row.reviewed
                    || row.stage != Stage::Observed
                    || !label(&v.topic)
                    || row.meaning.as_ref().is_none_or(|m| {
                        m.link != Link::Independent
                            || m.feedback != Feedback::None
                            || m.privacy.private()
                            || v.introduced && m.privacy != Privacy::General
                    })
                    || !v.retired && (control.profile.initial(&v.topic) == 0) != v.introduced
                    || !matches!(event.kind, crate::EventKind::Message { reply_to: None, .. })
                    || event.text.get(start..end).is_none_or(|s| {
                        s.is_empty() || !valid_text(s, 192) || v.introduced && !s.contains(&v.topic)
                    })
                    || (v.introduced && !self.subject.verified_topic(event, &v.topic))
                {
                    return Err(StoreError::Format);
                }
                witnessed.insert(row.event.as_str());
            }
            if row.meaning.as_ref().is_some_and(|m| m.preference.is_some()) {
                return Err(StoreError::Format);
            }
            if !row.preference_sources.is_empty()
                && (!matches!(
                    row.stage,
                    Stage::Decision {
                        model_call: Some(_),
                        ..
                    } | Stage::Cancelled
                ) || row
                    .preference_sources
                    .iter()
                    .any(|id| id == &row.event || !witnessed.contains(id.as_str())))
            {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }
}

impl Ledger {
    /// Called only on a newly staged native Life, before it can receive input.
    pub fn initialize_persona(
        &mut self,
        profile: Profile,
        operator: &str,
        clock: &impl Clock,
    ) -> Result<()> {
        let profile = profile.normalized()?;
        self.change(clock, OPERATION, |_, s, at| {
            if s.lifecycle != Lifecycle::Staged
                || s.subject.profile.is_some()
                || s.subject.persona.is_some()
                || !s.trace().is_empty()
                || operator.trim().is_empty()
                || operator.len() > 512
            {
                return Err(Error::Scope.into());
            }
            s.subject.profile = Some(Control {
                version: 1,
                updated_at: at,
                operator: operator.to_owned(),
                seed: profile.seed(),
                profile,
            });
            Ok(((), true))
        })
    }

    /// The caller authenticates the operator in the host registry. The state
    /// owner also checks login, Life, revision and all room edit locks.
    pub fn update_persona(
        &mut self,
        who: &editor::EditorIdentity,
        life: LifeId,
        version: i64,
        profile: Profile,
        clock: &impl Clock,
    ) -> Result<()> {
        let profile = profile.normalized()?;
        self.change(clock, OPERATION, |tx, s, at| {
            s.active()?;
            editor::life_operator(tx, s, who, at)?;
            if s.birth().life_id != life || s.subject.profile_version() != version {
                return Err(StoreError::Stale);
            }
            if s.subject
                .profile
                .as_ref()
                .is_some_and(|v| v.profile == profile)
            {
                return Ok(((), false));
            }
            let old = s.subject.profile_fields();
            let seeded = s.subject.persona_seed().is_some()
                && s.subject
                    .trace
                    .iter()
                    .any(|r| r.reviewed && r.personality_version.is_some())
                || s.identity.active() != 0
                || s.subject.continuation.is_some();
            let previous_seed = s.subject.persona_seed();
            let seed = if seeded {
                previous_seed.clone()
            } else {
                profile.seed()
            };
            if seed != previous_seed {
                tx.execute_batch("DELETE FROM personality_cache; DELETE FROM personality_trials;")?;
            }
            // A changed initial inclination starts a new personal baseline
            // for just that topic. Other accumulated experiences survive.
            for row in &mut s.subject.trace {
                if let Some(v) = row
                    .preference
                    .as_mut()
                    .filter(|v| old.initial(&v.topic) != profile.initial(&v.topic))
                {
                    v.retired = true;
                }
            }
            s.subject.profile = Some(Control {
                version: version.checked_add(1).ok_or(StoreError::Stale)?,
                updated_at: at,
                operator: who.operator.clone(),
                profile,
                seed,
            });
            s.fence_chat_work(at);
            s.clear_commitment_menus(None);
            Ok(((), true))
        })
    }
}
