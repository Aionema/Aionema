//! First-party chat controls are processed by the host in the authenticated source room.
use super::*;

impl Subject {
    pub(crate) fn control_feedback(&self, id: &str) -> Option<&str> {
        self.social
            .controls
            .iter()
            .find(|v| v.event == id)
            .map(|v| v.reply.as_str())
    }
    pub(super) fn last_item(&self, e: &Event) -> Option<String> {
        self.trace
            .iter()
            .rev()
            .filter(|t| t.stage == Stage::Observed)
            .filter_map(|t| self.event(&t.event))
            .find(|v| {
                v.scope == e.scope
                    && v.speaker == e.speaker
                    && matches!(
                        v.kind,
                        EventKind::Message { .. } | EventKind::Statement { .. }
                    )
                    && !v.text.trim_start().starts_with('/')
                    && !self.withdrawn(&v.id)
            })
            .map(|v| v.id.clone())
    }
    pub(super) fn knowledge_command(&mut self, e: &Event, at: i64) -> (Option<String>, String) {
        let args: Vec<_> = e.text.split_whitespace().collect();
        let denial = || {
            (
                None,
                "该指令需要本会话中本人发送的有效条目、目标会话和用途。".to_owned(),
            )
        };
        if args.as_slice() == ["/knowledge", "room"] {
            return (None, room_key(&e.scope));
        }
        if args.as_slice() == ["/knowledge", "item"] {
            let id = self.last_item(e);
            return (id.clone(), id.unwrap_or_else(|| "尚无条目".into()));
        }
        let (item, destination) = match args.as_slice() {
            ["/knowledge", "hold", item] => (*item, None),
            ["/knowledge", "allow", item, room, purpose] => {
                let purpose = match *purpose {
                    "answer" => Purpose::Answer,
                    "explain" => Purpose::Explain,
                    _ => return denial(),
                };
                let Some(g) = self
                    .grants()
                    .iter()
                    .find(|v| room_key(&v.scope) == *room && v.can_send && v.scope != e.scope)
                else {
                    return denial();
                };
                (*item, Some((g.scope.clone(), purpose)))
            }
            _ => return denial(),
        };
        let id = if item == "reply" {
            if let EventKind::Message {
                reply_to: Some(link),
                ..
            } = &e.kind
            {
                link.event.as_deref().filter(|_| !link.to_subject)
            } else {
                None
            }
        } else {
            Some(item)
        };
        let Some(old) = id.and_then(|id| self.event(id)).filter(|v| {
            // A participant can retire their own plugin input. This never
            // makes a command eligible for a cross-room permission.
            v.scope == e.scope
                && v.speaker == e.speaker
                && (self.eligible_source(v, None)
                    || (destination.is_none()
                        && matches!(v.kind, EventKind::Message { .. })
                        && crate::store::plugins::command(&v.text).is_some()))
        }) else {
            return denial();
        };
        let Some(k) = self
            .knowledge(old)
            .filter(|k| !k.withdrawn && !k.superseded)
        else {
            return denial();
        };
        let source = old.id.clone();
        let version = k.version;
        if let Some((target, purpose)) = destination {
            if k.confidential || !self.grant(&e.scope).is_some_and(|g| g.can_send) {
                return denial();
            }
            self.social.permissions.push(Permission {
                source: source.clone(),
                version,
                target: target.clone(),
                purpose,
                issued_by: e.id.clone(),
                expires_at: at.saturating_add(86_400_000),
                allowed: true,
            });
            (
                Some(source.clone()),
                format!(
                    "已同意条目 {source} 用于 {}（{:?}），24 小时内有效。",
                    target.conversation, purpose
                ),
            )
        } else {
            self.social.holds.insert(source.clone(), e.id.clone());
            (Some(source), "已将该条目保留在原会话。".into())
        }
    }
}
