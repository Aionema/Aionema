//! Parse only authenticated OneBot fields. Never turn display names, a
//! rendered tip, CQ descriptions or surrounding prose into an action.
use super::*;

const INVALID: HostError = HostError::Bad("invalid OneBot interaction");

fn digits(v: &Value) -> Result<String, HostError> {
    match v {
        Value::String(s)
            if (1..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit()) =>
        {
            Ok(s.clone())
        }
        _ => v.as_u64().map(|n| n.to_string()).ok_or(INVALID),
    }
}
fn value<'a>(v: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names
        .iter()
        .find_map(|k| v.get(*k).filter(|v| !v.is_null()))
}
fn required(v: &Value, names: &[&str]) -> Result<String, HostError> {
    digits(value(v, names).ok_or(INVALID)?)
}

fn emoji_description(row: &Value) -> Option<String> {
    value(row, &["emoji_name", "face_name", "name", "summary", "text"])?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

fn reactions(event: &Value) -> Result<Vec<Reaction>, HostError> {
    let rows = match value(event, &["likes", "reactions", "emoji_likes"]) {
        Some(Value::Array(rows)) if (1..=32).contains(&rows.len()) => rows.as_slice(),
        None => std::slice::from_ref(event),
        _ => return Err(INVALID),
    };
    let removed = event["notice_type"] == "group_msg_emoji_unlike"
        || matches!(event["sub_type"].as_str(), Some("remove" | "unlike"))
        || event["is_add"] == false
        || event["add_like"] == false;
    let mut result = Vec::new();
    for row in rows {
        let id = required(row, &["emoji_id", "face_id", "id"])?;
        let count = match value(row, &["count", "emoji_count"]) {
            _ if removed || row["is_add"] == false => 0,
            Some(n) => digits(n)?.parse::<u32>().map_err(|_| INVALID)?,
            None => 1,
        };
        result.push(Reaction {
            id,
            count,
            description: emoji_description(row),
        });
    }
    result.sort_by(|a, b| a.id.cmp(&b.id));
    if result.windows(2).any(|p| p[0].id == p[1].id) {
        return Err(INVALID);
    }
    Ok(result)
}

pub(super) fn face(data: &Value) -> Result<Reaction, HostError> {
    Ok(Reaction {
        id: required(data, &["id", "face_id"])?,
        description: emoji_description(data),
        count: 1,
    })
}

impl Onebot {
    pub(in crate::web::platforms) fn notice(
        &self,
        e: &Value,
    ) -> Result<Option<Incoming>, HostError> {
        if number(&e["self_id"])? != self.account {
            return Err(HostError::Forbidden);
        }
        if e["post_type"] != "notice" {
            return Ok(None);
        }
        let category = e["notice_type"].as_str();
        let kind = match (category, e["sub_type"].as_str()) {
            (Some("notify"), Some("poke")) | (Some("poke"), _) => InteractionKind::Poke,
            (Some("group_recall" | "friend_recall"), _) => InteractionKind::Recall,
            (
                Some(
                    "group_msg_emoji_like"
                    | "group_msg_emoji_unlike"
                    | "group_msg_reaction"
                    | "group_msg_emoji_reaction",
                ),
                _,
            )
            | (Some("notify"), Some("group_msg_emoji_like")) => InteractionKind::Reaction,
            (Some("group_ban"), Some("lift_ban" | "unban")) => InteractionKind::Unmute,
            (Some("group_ban"), Some("ban") | None) => {
                if digits(&e["duration"])?
                    .parse::<u64>()
                    .map_err(|_| INVALID)?
                    == 0
                {
                    InteractionKind::Unmute
                } else {
                    InteractionKind::Mute
                }
            }
            _ => return Ok(None),
        };
        let group = match kind {
            InteractionKind::Poke => {
                !e["group_id"].is_null() && e["group_id"] != 0 && e["group_id"] != "0"
            }
            InteractionKind::Recall => category == Some("group_recall"),
            _ => true,
        };
        let speaker = match kind {
            InteractionKind::Poke => required(e, &["user_id", "sender_id"])?,
            // An absent operator cannot be attributed to a speaker. It
            // does not invalidate a verified withdrawal or a local mute.
            InteractionKind::Mute | InteractionKind::Unmute => {
                required(e, &["operator_id"]).unwrap_or_default()
            }
            InteractionKind::Recall => required(e, &["operator_id", "user_id"]).unwrap_or_default(),
            _ => required(e, &["operator_id", "user_id", "sender_id"])?,
        };
        let scope = if group {
            self.scope(e, true)?
        } else {
            Scope {
                account: self.account.clone(),
                platform: "onebot".into(),
                audience: Audience::Direct,
                topic: None,
                conversation: required(e, &["user_id", "sender_id"])?,
            }
        };
        if !connections::valid_account(&scope.conversation) {
            return Err(INVALID);
        }
        let target = match kind {
            InteractionKind::Poke => Some(required(e, &["target_id", "target"])?),
            InteractionKind::Mute | InteractionKind::Unmute | InteractionKind::Recall => {
                Some(required(e, &["user_id"])?)
            }
            _ => value(e, &["target_id"]).map(digits).transpose()?,
        };
        let duration_seconds = match kind {
            InteractionKind::Mute => Some(
                digits(&e["duration"])?
                    .parse::<u64>()
                    .map_err(|_| INVALID)?,
            ),
            InteractionKind::Unmute => Some(0),
            _ => None,
        };
        let emojis = if kind == InteractionKind::Reaction {
            reactions(e)?
        } else {
            Vec::new()
        };
        let subject_target = target.as_ref() == Some(&self.account)
            || (duration_seconds.is_some() && target.as_deref() == Some("0"));
        let interaction = Interaction {
            kind,
            target,
            duration_seconds,
            emojis,
            subject_target,
        };
        let at = e
            .get("time")
            .and_then(|v| digits(v).ok()?.parse::<i64>().ok())
            .and_then(|time| {
                if time >= 1_000_000_000_000 {
                    Some(time)
                } else {
                    time.checked_mul(1000)
                }
            });
        let original = match kind {
            InteractionKind::Reaction | InteractionKind::Recall => {
                Some(number(value(e, &["message_id", "msg_id"]).ok_or(INVALID)?)?)
            }
            _ => None,
        };
        // A platform message ID is only a target for a reaction/withdrawal.
        // Never reuse it as this notice's own message key.
        let upstream = value(e, &["notice_id", "event_id", "notice_seq"])
            .filter(|id| id.is_number() || id.as_str().is_some_and(|s| s.len() <= 128));
        let identity =
            serde_json::to_vec(&(&scope, &speaker, &interaction, &original, at, upstream))?;
        let id = format!("notice-{:x}", Sha256::digest(identity));
        let reply = original
            .filter(|_| kind == InteractionKind::Reaction)
            .map(|id| (id, false));
        Ok(Some(Incoming {
            scope,
            id,
            display: speaker.clone(),
            speaker,
            text: String::new(),
            at,
            addressed: subject_target,
            reply,
            image: None,
            interaction: Some(interaction),
        }))
    }
}
