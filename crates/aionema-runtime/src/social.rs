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
    let text = e
        .text
        .strip_prefix("Correction: ")
        .or_else(|| e.text.strip_prefix("更正："))
        .unwrap_or(&e.text);
    Proposition::from_text(text).or_else(|| match &e.kind {
        EventKind::Statement { key, .. } if !knowledge::confidential(text) => {
            Proposition::from_parts(key, text)
        }
        _ => None,
    })
}
fn standalone_hold(text: &str) -> bool {
    [
        "请保密",
        "保密",
        "别告诉别人",
        "不要告诉别人",
        "keep this private",
        "please keep this private",
        "don't share this",
        "keep this between us",
    ]
    .contains(
        &text
            .trim_matches(|c: char| c.is_whitespace() || "。.!！".contains(c))
            .to_lowercase()
            .as_str(),
    )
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

    pub(crate) fn cross_invitation(&self, e: &Event, at: i64) -> bool {
        self.consider_knowledge(e, at)
            .iter()
            .any(|v| v.permit.decision.permits())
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
        let text = e
            .text
            .strip_prefix("Correction: ")
            .or_else(|| e.text.strip_prefix("更正："))
            .unwrap_or(&e.text);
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
            basis: Kind::classify(text, kind),
            version,
            media,
            proposition,
            can_predict: matches!(e.kind, EventKind::Message { .. })
                && self.control_feedback(&e.id).is_none(),
            confidential: self.social.holds.contains_key(&e.id) || knowledge::confidential(&e.text),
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
                || knowledge::confidential(&referenced.text)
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
                            || self
                                .event(id)
                                .is_some_and(|v| knowledge::confidential(&v.text))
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

    fn judge(
        &self,
        e: &Event,
        k: &Knowledge<'_>,
        q: &Event,
        p: &Proposition,
        at: i64,
        until: i64,
    ) -> Use {
        let mode = self.knowledge_mode(&e.scope);
        let purpose = Purpose::for_query(&q.text);
        let mut u = Use {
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
        // Personal wording or a known source identity belongs to the source room.
        let fields = format!("{} {}", p.topic, p.content).to_lowercase();
        let identity = |id: &str| {
            let id = id.trim().to_lowercase();
            id.chars().count() >= 2 && fields.contains(&id)
        };
        if knowledge::personal(&fields) || identity(&e.speaker) || identity(&e.scope.conversation)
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
    pub(crate) fn consider_knowledge(&self, q: &Event, at: i64) -> Vec<Selection> {
        if !matches!(q.kind, EventKind::Message { .. })
            || q.text.trim_start().starts_with('/')
            || !self.grant(&q.scope).is_some_and(|g| g.can_send)
        {
            return vec![];
        }
        let lower = q.text.to_lowercase();
        if !q.text.contains(['?', '？'])
            && ![
                "what",
                "where",
                "when",
                "谁",
                "哪里",
                "几点",
                "是什么",
                "解释",
                "什么意思",
                "请问",
            ]
            .iter()
            .any(|s| lower.contains(s))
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
                .filter(|p| p.relevant(&q.text))
            else {
                continue;
            };
            let Some(k) = self.knowledge(e) else {
                continue;
            };
            let permit = self.judge(e, &k, q, p, at, until);
            let expression = permit.decision;
            out.push(Selection {
                permit,
                view: SharedView {
                    proposition: p.clone(),
                    basis: k.basis,
                    expression,
                },
            });
            if out.len() == 24 {
                break;
            }
        }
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
        out
    }

    pub(crate) fn save_candidate(&mut self, e: &Event, c: Option<knowledge::Candidate>) {
        if let Some(p) = c.and_then(|v| Proposition::from_candidate(v, &e.text)) {
            self.social.candidates.insert(e.id.clone(), p);
        }
    }
}

impl Social {
    pub(crate) fn erase(&mut self, ids: &BTreeSet<String>) {
        self.permissions
            .retain(|v| !ids.contains(&v.source) && !ids.contains(&v.issued_by));
        self.holds.retain(|id, evidence| {
            if ids.contains(evidence) {
                evidence.clear();
            }
            !ids.contains(id)
        });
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
    pub(crate) fn dependent_control(&self, event: &str, roots: &BTreeSet<String>) -> bool {
        self.controls
            .iter()
            .any(|v| v.event == event && v.source.as_ref().is_some_and(|s| roots.contains(s)))
            || self.superseded.iter().any(|(a, b)| {
                (event == a && roots.contains(b)) || (event == b && roots.contains(a))
            })
    }
}
