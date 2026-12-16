//! Source-scoped knowledge, first-party permissions and the subject's use decisions.
mod controls;
mod observations;

use crate::*;
use aionema_life::social::{
    Actor, Change, Encounter, Prediction, Predictions, Relationships, Signal,
};
use aionema_memory::knowledge::{self, Kind, Proposition, Purpose};
use serde::Serializer;
use sha2::{Digest, Sha256};

pub(crate) fn is_knowledge_command(text: &str) -> bool {
    text.split_whitespace().next() == Some("/knowledge")
}

pub fn room_key(scope: &Scope) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(scope).expect("serializable scope"))
    )
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Autonomous,
    StrictConsent,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Use,
    Retell,
    Defer,
    KeepLocal,
}
impl Decision {
    pub fn permits(self) -> bool {
        matches!(self, Self::Use | Self::Retell)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Use {
    /// An actual incoming line in the destination binds a personal read to
    /// one platform member. This is never sent as a name or search key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) member_anchor: Option<String>,
    /// Repeat the same field selection when revalidating a participant read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) member_predicate: Option<aionema_memory::learning::claims::Predicate>,
    /// Pin the approved projection across planner, writer and delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) member_digest: Option<String>,
    pub request: String,
    pub source: String,
    pub version: u64,
    pub target: Scope,
    pub purpose: Purpose,
    pub expires_at: i64,
    pub decision: Decision,
    pub reason: String,
    pub mode: Mode,
    pub evidence: Vec<String>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SharedView {
    pub proposition: Proposition,
    pub basis: Kind,
    pub expression: Decision,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    pub permit: Use,
    pub view: SharedView,
}
pub(crate) fn serialize_views<S: Serializer>(
    rows: &[Selection],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    rows.iter()
        .map(|r| &r.view)
        .collect::<Vec<_>>()
        .serialize(serializer)
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Permission {
    pub source: String,
    pub version: u64,
    pub target: Scope,
    pub purpose: Purpose,
    pub issued_by: String,
    pub expires_at: i64,
    pub allowed: bool,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Control {
    event: String,
    source: Option<String>,
    reply: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Social {
    #[serde(skip)]
    pub(crate) legacy: bool,
    pub(crate) modes: Vec<(Scope, Mode)>,
    pub(crate) permissions: Vec<Permission>,
    pub(crate) holds: BTreeMap<String, String>,
    pub(crate) superseded: BTreeMap<String, String>,
    candidates: BTreeMap<String, Proposition>,
    controls: Vec<Control>,
    pub(crate) uses: Vec<Use>,
    pub(crate) relations: Relationships,
    pub(crate) predictions: Predictions,
}
#[derive(Clone, Debug, Serialize)]
pub struct Knowledge<'a> {
    pub event: &'a str,
    pub speaker: Actor,
    pub scope: &'a Scope,
    pub text: &'a str,
    pub basis: Kind,
    pub version: u64,
    pub media: Option<&'a MediaRef>,
    pub proposition: Option<Proposition>,
    pub can_predict: bool,
    pub confidential: bool,
    pub withdrawn: bool,
    pub superseded: bool,
}
pub(crate) fn legacy() -> Social {
    Social {
        legacy: true,
        ..Social::default()
    }
}
fn original_proposition(e: &Event) -> Option<Proposition> {
    let EventKind::Statement { key, .. } = &e.kind else {
        return None;
    };
    Proposition::from_parts(key, &e.text)
}
impl Subject {
    /// Recheck model-extracted propositions and source-room controls when accepting an archive.
    pub(crate) fn valid_archived_sources(&self) -> bool {
        self.social.candidates.iter().all(|(id, candidate)| {
            self.event(id).is_some_and(|e| {
                original_proposition(e).as_ref() == Some(candidate)
                    || candidate.grounded_in(&e.text)
            })
        }) && self.social.controls.iter().all(|c| {
            self.event(&c.event).is_some_and(|e| {
                is_knowledge_command(&e.text)
                    && c.source.as_ref().is_none_or(|id| {
                        self.event(id)
                            .is_some_and(|v| v.scope == e.scope && v.speaker == e.speaker)
                    })
            })
        })
    }

    pub fn knowledge<'a>(&'a self, e: &'a Event) -> Option<Knowledge<'a>> {
        let (kind, media, version) = match &e.kind {
            EventKind::Message { media, .. } => (None, media.as_ref(), 1),
            EventKind::Statement { source, key, .. } => (
                Some(*source),
                None,
                self.memory
                    .catalog(&e.scope)
                    .find(|f| f.key == *key && f.event == e.id)
                    .map_or(1, |f| f.version),
            ),
            EventKind::Chat
            | EventKind::Question { .. }
            | EventKind::FollowUp { .. }
            | EventKind::Answer { .. } => (None, None, 1),
            _ => return None,
        };
        let mut version = version;
        if matches!(e.kind, EventKind::Message { .. }) {
            let mut cursor = &e.id;
            while let Some((parent, _)) = self
                .social
                .superseded
                .iter()
                .find(|(_, child)| *child == cursor)
            {
                version += 1;
                cursor = parent;
            }
        }
        let proposition = self
            .social
            .candidates
            .get(&e.id)
            .cloned()
            .or_else(|| original_proposition(e));
        let superseded = self.social.superseded.contains_key(&e.id)
            || matches!(&e.kind,EventKind::Statement{key,..}
            if self.memory.current(&e.scope,key).is_none_or(|f|f.event!=e.id));
        Some(Knowledge {
            event: &e.id,
            scope: &e.scope,
            speaker: Actor::member(&e.scope, &e.speaker),
            text: &e.text,
            basis: kind
                .map(Kind::from)
                .or_else(|| self.meaning(&e.id).and_then(|v| v.source))
                .unwrap_or(Kind::Observation),
            version,
            media,
            proposition,
            can_predict: matches!(e.kind, EventKind::Message { .. })
                && self.control_feedback(&e.id).is_none(),
            confidential: self.social.holds.contains_key(&e.id),
            withdrawn: self.withdrawn(&e.id),
            superseded,
        })
    }
    pub fn knowledge_mode(&self, scope: &Scope) -> Mode {
        self.social
            .modes
            .iter()
            .find(|(s, _)| s == scope)
            .map(|p| p.1)
            .unwrap_or_default()
    }

    pub(crate) fn eligible_source(
        &self,
        e: &Event,
        destination: Option<(&Scope, Purpose, i64)>,
    ) -> bool {
        // Only a first-hand inbound observation can be proposed. A quote of a
        // reply that used another conversation does not acquire a new origin.
        if e.text.trim_start().starts_with('/') {
            return false;
        }
        let mut cursor = e;
        let mut seen = BTreeSet::new();
        while let EventKind::Message {
            reply_to: Some(link),
            ..
        } = &cursor.kind
        {
            let Some(referenced) = link.event.as_ref().and_then(|id| self.event(id)) else {
                return false;
            };
            if !seen.insert(&referenced.id)
                || referenced.scope != e.scope
                || self.withdrawn(&referenced.id)
                || self.social.holds.contains_key(&referenced.id)
                || self.control_feedback(&referenced.id).is_some()
                || (link.to_subject && self.used_elsewhere(&referenced.id))
            {
                return false;
            }
            if let Some((target, purpose, at)) = destination {
                let replacement = self.social.superseded.get(&referenced.id) == Some(&cursor.id);
                if !replacement {
                    let perm = self.social.permissions.iter().rev().find(|p| {
                        p.source == referenced.id && p.target == *target && p.purpose == purpose
                    });
                    if perm.is_some_and(|p| !p.allowed)
                        || (self.knowledge_mode(&referenced.scope) == Mode::StrictConsent
                            && perm.is_none_or(|p| at >= p.expires_at))
                    {
                        return false;
                    }
                }
            }
            if link.to_subject
                && self
                    .trace
                    .iter()
                    .filter(|t| {
                        t.event == referenced.id && matches!(t.stage, Stage::Decision { .. })
                    })
                    .flat_map(|t| &t.evidence)
                    .any(|id| {
                        self.social.holds.contains_key(id)
                            || self.social.superseded.contains_key(id)
                    })
            {
                return false;
            }
            cursor = referenced;
        }
        true
    }
    pub(crate) fn used_elsewhere(&self, id: &str) -> bool {
        self.social
            .uses
            .iter()
            .any(|u| u.request == id && u.decision.permits())
    }

    pub(crate) fn verified_topic(&self, event: &Event, topic: &str) -> bool {
        self.social
            .candidates
            .get(&event.id)
            .is_some_and(|p| p.topic == topic && p.grounded_in(&event.text))
    }

    /// New public topics must already be approved impersonal knowledge.
    /// A preference score can cross rooms, the source quote cannot.
    pub(crate) fn general_preference_allowed(&self, event: &Event, topic: &str) -> bool {
        if self.knowledge_mode(&event.scope) != Mode::Autonomous
            || self
                .social
                .permissions
                .iter()
                .any(|v| v.source == event.id && !v.allowed)
            || !self.verified_topic(event, topic)
            || !self.eligible_source(event, None)
            || !self.meaning(&event.id).is_some_and(|m| {
                m.privacy == meaning::Privacy::General
                    && m.link == meaning::Link::Independent
                    && matches!(m.source, Some(Kind::Claim | Kind::Observation))
            })
        {
            return false;
        }
        let text = topic.to_lowercase();
        let appears = |id: &str| !id.trim().is_empty() && text.contains(&id.trim().to_lowercase());
        !appears(&event.scope.account)
            && !appears(&event.scope.conversation)
            && !self
                .events
                .values()
                .filter(|v| v.scope == event.scope)
                .any(|v| {
                    appears(&v.speaker)
                        || matches!(&v.kind, EventKind::Message{display,..} if appears(display))
                })
    }

    fn judge(
        &self,
        e: &Event,
        k: &Knowledge<'_>,
        q: &Event,
        p: &Proposition,
        at: i64,
        until: i64,
        purpose: Purpose,
    ) -> Use {
        let mode = self.knowledge_mode(&e.scope);
        let mut u = Use {
            member_anchor: None,
            member_predicate: None,
            member_digest: None,
            request: q.id.clone(),
            source: e.id.clone(),
            version: k.version,
            target: q.scope.clone(),
            purpose,
            expires_at: until,
            decision: Decision::KeepLocal,
            reason: "source_boundary".into(),
            mode,
            evidence: vec![e.id.clone()],
        };
        if matches!(e.kind, EventKind::Message { .. })
            && self.meaning(&e.id).is_none_or(|m| {
                m.privacy != meaning::Privacy::General
                    || !matches!(
                        m.link,
                        meaning::Link::Independent | meaning::Link::Correction
                    )
                    || m.source.is_none()
            })
        {
            return u;
        }
        if k.withdrawn
            || k.superseded
            || k.confidential
            || !self.eligible_source(e, Some((&q.scope, purpose, at)))
        {
            return u;
        }
        let perm = self.social.permissions.iter().rev().find(|v| {
            v.source == e.id
                && v.target == q.scope
                && v.purpose == purpose
                && v.version == k.version
        });
        if perm.is_some_and(|v| !v.allowed)
            || (mode == Mode::StrictConsent && perm.is_none_or(|v| at >= v.expires_at))
        {
            u.reason = "consent".into();
            return u;
        }
        if let Some(v) = perm.filter(|v| v.allowed && mode == Mode::StrictConsent) {
            u.evidence.push(v.issued_by.clone());
            u.expires_at = u.expires_at.min(v.expires_at);
        }
        if matches!(k.basis, Kind::Hypothesis | Kind::Fiction | Kind::Inference)
            || p.topic.is_empty()
        {
            u.decision = Decision::Defer;
            u.reason = "unsettled_interpretation".into();
            return u;
        }
        // Withhold known source identifiers even if a model proposed disclosure.
        let fields = format!("{} {}", p.topic, p.content).to_lowercase();
        let identity = |id: &str| {
            let id = id.trim().to_lowercase();
            id.chars().count() >= 2 && fields.contains(&id)
        };
        if identity(&e.speaker) || identity(&e.scope.conversation)
            || self.events.values().filter(|v|v.scope==e.scope).any(|v|matches!(&v.kind, EventKind::Message{display,..} if identity(display)||identity(&v.speaker))) {
            return u;
        }
        let life = Actor::Life {
            id: self.birth.life_id,
        };
        let source_member = Actor::member(&e.scope, &e.speaker);
        let target_member = Actor::member(&q.scope, &q.speaker);
        let mut trust = 0;
        for (scope, member) in [(&e.scope, &source_member), (&q.scope, &target_member)] {
            if let Some(edge) = self
                .social
                .relations
                .scoped(scope)
                .into_iter()
                .find(|r| r.from == life && r.to == *member && r.scores.trust != 0)
            {
                trust += edge.scores.trust;
                u.evidence.extend(edge.evidence);
            }
        }
        let mut willingness = 0;
        for t in self
            .character
            .about(&e.scope, &p.topic)
            .into_iter()
            .chain(self.character.about(&q.scope, &p.topic))
        {
            willingness += i32::from(t.score);
            u.evidence.extend(t.evidence);
        }
        if trust < 0 || willingness < 0 {
            u.decision = Decision::Defer;
            u.reason = "relationship_or_attitude".into();
        } else if k.basis == Kind::Observation {
            u.decision = Decision::Use;
            u.reason = "observed".into();
        } else {
            u.decision = Decision::Retell;
            u.reason = "attributed_claim".into();
        }
        u
    }
    /// Only invoked for a first-party planner request or for revalidation
    /// of that exact request. No unsolicited destination lookup at ingress.
    pub(crate) fn consider_knowledge(
        &self,
        q: &Event,
        at: i64,
        purpose: Purpose,
    ) -> Vec<Selection> {
        if !store::personality::ordinary_message(q)
            || self.external_profile(&q.scope).is_none()
            || !self.grant(&q.scope).is_some_and(|g| g.can_send)
            || self.social.holds.contains_key(&q.id)
            || self.social.superseded.contains_key(&q.id)
            || !self.retrieve_for(q)
            || !self.library.settings().memory.use_catalog
        {
            return vec![];
        }
        let heard = self
            .trace
            .iter()
            .rev()
            .find(|t| t.event == q.id && t.stage == Stage::Observed)
            .map_or(at, |t| t.at);
        let until = heard.saturating_add(60_000);
        if at >= until {
            return vec![];
        }
        let mut out = Vec::new();
        for row in self
            .trace
            .iter()
            .rev()
            .filter(|t| t.stage == Stage::Observed)
        {
            let Some(e) = self
                .event(&row.event)
                .filter(|e| e.scope != q.scope && self.grant(&e.scope).is_some_and(|g| g.can_send))
            else {
                continue;
            };
            let Some(p) = self
                .social
                .candidates
                .get(&e.id)
                .filter(|p| p.affinity(&q.text) > 0)
            else {
                continue;
            };
            let Some(k) = self.knowledge(e) else {
                continue;
            };
            let permit = self.judge(e, &k, q, p, at, until, purpose);
            let expression = permit.decision;
            out.push(Selection {
                permit,
                view: SharedView {
                    proposition: p.clone(),
                    basis: k.basis,
                    expression,
                },
            });
        }
        out.sort_by_cached_key(|s| {
            std::cmp::Reverse((
                s.permit.decision.permits(),
                s.view.proposition.affinity(&q.text),
            ))
        });
        out.truncate(24);
        let disagreements: Vec<_> = out
            .iter()
            .filter(|s| s.permit.decision.permits())
            .map(|s| (&s.view.proposition, &s.permit.source))
            .map(|(p, id)| (p.topic.to_lowercase(), p.content.to_lowercase(), id.clone()))
            .collect();
        for s in out.iter_mut().filter(|s| s.permit.decision.permits()) {
            for (topic, content, id) in &disagreements {
                if s.view.proposition.topic.to_lowercase() == *topic
                    && s.view.proposition.content.to_lowercase() != *content
                {
                    s.permit.decision = Decision::Retell;
                    s.view.expression = Decision::Retell;
                    s.permit.reason = "conflicting_accounts".into();
                    if !s.permit.evidence.contains(id) {
                        s.permit.evidence.push(id.clone());
                    }
                }
            }
        }
        let mut used = 0;
        for s in &mut out {
            if s.permit.decision.permits() {
                used += 1;
                if used > 3 {
                    s.permit.decision = Decision::Defer;
                    s.permit.reason = "turn_capacity".into();
                    s.view.expression = Decision::Defer;
                }
            }
        }
        out
    }

    pub(crate) fn save_candidate(&mut self, e: &Event, c: Option<knowledge::Candidate>) {
        if self.meaning(&e.id).is_none_or(|m| m.source.is_none()) {
            return;
        }
        if let Some(p) = c.and_then(|v| Proposition::from_candidate(v, &e.text)) {
            self.social.candidates.insert(e.id.clone(), p);
        }
    }
}

impl Social {
    pub(crate) fn erase(&mut self, ids: &BTreeSet<String>) {
        self.erase_dependencies(ids, ids);
    }

    pub(crate) fn erase_dependencies(&mut self, roots: &BTreeSet<String>, ids: &BTreeSet<String>) {
        self.permissions.retain(|v| {
            !roots.contains(&v.source)
                && !roots.contains(&v.issued_by)
                && (!v.allowed || (!ids.contains(&v.source) && !ids.contains(&v.issued_by)))
        });
        self.holds.retain(|id, evidence| {
            if ids.contains(evidence) {
                evidence.clear();
            }
            !roots.contains(id)
        });
        // Do not turn a retired statement back into a live one when its
        // replacement lost the decision that attested the correction.
        for (old, new) in &self.superseded {
            if !roots.contains(old) && (ids.contains(old) || ids.contains(new)) {
                self.holds.entry(old.clone()).or_default();
            }
        }
        self.superseded
            .retain(|a, b| !ids.contains(a) && !ids.contains(b));
        self.candidates.retain(|k, _| !ids.contains(k));
        self.controls.retain(|v| {
            !ids.contains(&v.event) && v.source.as_ref().is_none_or(|id| !ids.contains(id))
        });
        self.uses.retain(|v| {
            !ids.contains(&v.request)
                && !ids.contains(&v.source)
                && !v.evidence.iter().any(|id| ids.contains(id))
        });
        self.relations.erase(ids);
        self.predictions.erase(ids);
    }
    pub(crate) fn extend_control_roots(&self, roots: &mut BTreeSet<String>) {
        for control in &self.controls {
            if control
                .source
                .as_ref()
                .is_some_and(|source| roots.contains(source))
            {
                roots.insert(control.event.clone());
            }
        }
        for (old, new) in &self.superseded {
            if roots.contains(old) || roots.contains(new) {
                roots.insert(old.clone());
                roots.insert(new.clone());
            }
        }
    }
}
