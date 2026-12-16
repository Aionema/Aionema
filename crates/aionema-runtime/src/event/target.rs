//! An outbound quote identifies an immutable, direction-specific ledger line.
//! Only provider input uses a one-based position in the filtered history.
use super::{Context, DecisionPlan, Event, EventKind, LineRef, Stage};
use crate::{Error, Subject, dialogue::Transcript, store::personality::ordinary_message};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ReplyTarget {
    /// Omit this field and preserve the adapter's existing routing.
    #[default]
    Default,
    /// Send a standalone message even on a normally threaded platform.
    None,
    /// Quote the incoming line or a confirmed outgoing message.
    Line(LineRef),
}

impl ReplyTarget {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }

    pub(crate) fn resolve(ctx: &Context, choice: Option<Value>) -> Option<Self> {
        let Some(choice) = choice else {
            return Some(Self::Default);
        };
        let line = match choice {
            Value::String(s) if s == "none" => return Some(Self::None),
            Value::String(s) if s == "current" => {
                if !quotable_input(&ctx.question) {
                    return None;
                }
                LineRef {
                    event: ctx.question.id.clone(),
                    from_subject: false,
                }
            }
            Value::Number(n) => {
                let index = usize::try_from(n.as_u64()?).ok()?.checked_sub(1)?;
                let line = ctx.chat.as_ref()?.history.get(index)?;
                if line.scope != ctx.question.scope
                    || line.quote_unavailable
                    || line.event == ctx.question.id
                    || line
                        .interaction
                        .as_ref()
                        .is_some_and(|action| action.notice())
                {
                    return None;
                }
                LineRef {
                    event: line.event.clone(),
                    from_subject: line.from_subject,
                }
            }
            _ => return None,
        };
        Some(Self::Line(line))
    }
}

// Omitted, "none", or the same LineRef shape used by native chat ingress.
// The model API cannot deserialize this type or provide a platform ID.
impl Serialize for ReplyTarget {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Default => s.serialize_none(),
            Self::None => s.serialize_str("none"),
            Self::Line(line) => line.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for ReplyTarget {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Line(LineRef),
            Mode(String),
        }
        match Option::<Wire>::deserialize(d)? {
            None => Ok(Self::Default),
            Some(Wire::Mode(mode)) if mode == "none" => Ok(Self::None),
            Some(Wire::Line(line)) => Ok(Self::Line(line)),
            _ => Err(serde::de::Error::custom("invalid reply target")),
        }
    }
}

fn quotable_input(event: &Event) -> bool {
    matches!(&event.kind,EventKind::Message{interaction,..} if !interaction.as_ref().is_some_and(|a|a.notice()))
}

impl Subject {
    pub(crate) fn validate_reply_target(&self, p: &DecisionPlan, c: &Context) -> Result<(), Error> {
        if p.reply_to.is_default() {
            return Ok(());
        }
        if p.model.is_none()
            || p.tool.is_some()
            || p.choice.message().is_none()
            || !ordinary_message(&c.question)
            || self.external_profile(&c.question.scope).is_none()
            || !self.target_current(c, &p.reply_to)
        {
            return Err(Error::Model("invalid or unavailable reply target".into()));
        }
        Ok(())
    }

    pub(crate) fn target_current(&self, c: &Context, target: &ReplyTarget) -> bool {
        let ReplyTarget::Line(line) = target else {
            return true;
        };
        let question = &c.question;
        let Some(event) = self
            .event(&line.event)
            .filter(|e| e.scope == question.scope)
        else {
            return false;
        };
        if !line.from_subject && !quotable_input(event) {
            return false;
        }
        let current = line.event == question.id;
        if current {
            if line.from_subject {
                return false;
            }
        } else if !c.chat.as_ref().is_some_and(|chat| {
            chat.history.iter().any(|entry| {
                entry.event == line.event
                    && entry.from_subject == line.from_subject
                    && entry.scope == question.scope
                    && !entry.quote_unavailable
            })
        }) {
            return false;
        }
        self.trace()
            .iter()
            .any(|r| r.stage == Stage::Observed && r.event == line.event && !r.receive_only)
            && Transcript::new(
                self,
                &question.scope,
                (!current).then_some(question.id.as_str()),
            )
            .contains(line)
    }
}
