//! Optional, explicit provider output for an authorized local operator.
//! Keep it separate from DecisionPlan, ModelCall and every subsequent prompt.
use super::*;
use aionema_memory::long_term::RecordRef;
use serde::Serialize;
use serde_json::Value;

const LIMIT: usize = 4096;

/// Opaque, single-turn notes. Only the native ledger can project the contents.
#[derive(Default)]
pub struct Notes(pub(crate) Vec<Recorded>);

pub(crate) struct Recorded {
    pub event: String,
    pub scope: Scope,
    pub call: ModelCall,
    pub detail: Detail,
    pub cited: Vec<RecordRef>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Detail {
    pub text: Option<String>,
    pub summary: bool,
    pub truncated: bool,
    pub withheld: bool,
    pub tool: Option<Shape>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Shape {
    pub plugin: String,
    pub component: String,
    pub arguments: Vec<Argument>,
    pub bytes: usize,
    pub characters: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<search::Summary>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Argument {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

fn shape(context: &Context) -> Option<Shape> {
    let output = context.chat.as_ref()?.tool_result.as_ref()?;
    let fields = output.arguments.as_object()?;
    if fields.len() > 12 || output.scope != context.question.scope {
        return None;
    }
    let mut arguments = Vec::new();
    for (name, value) in fields {
        let kind = match value {
            Value::String(_) => "text",
            Value::Number(n) if n.is_i64() => "integer",
            Value::Number(_) => "number",
            Value::Bool(_) => "boolean",
            _ => return None,
        };
        arguments.push(Argument {
            name: name.clone(),
            kind: kind.into(),
        });
    }
    Some(Shape {
        plugin: output.plugin.clone(),
        component: output.name.clone(),
        arguments,
        bytes: output.text.len(),
        characters: output.text.chars().count(),
        search: search::summary(output),
    })
}

fn extract(provider: Provider, response: &Value, protected: &[&str]) -> Detail {
    let mut text = String::new();
    let mut truncated = false;
    let mut withheld = false;
    // Accept content only from the documented public text slots, never an
    // encrypted payload, signature, prompt, message body or a tag in the answer.
    let mut append = |value: &Value| {
        let Some(part) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        let lower = part.to_ascii_lowercase();
        if [
            "authorization:",
            "bearer ",
            "x-goog-api-key",
            "encrypted_content",
            "thoughtsignature",
        ]
        .iter()
        .any(|key| lower.contains(key))
            || protected
                .iter()
                .any(|needle| !needle.is_empty() && part.contains(needle))
            || part
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
        {
            withheld = true;
            return;
        }
        if truncated {
            return;
        }
        for ch in (!text.is_empty())
            .then_some('\n')
            .into_iter()
            .chain(part.chars())
        {
            if text.len() + ch.len_utf8() > LIMIT {
                truncated = true;
                break;
            }
            text.push(ch);
        }
    };
    match provider {
        Provider::Openai => {
            for item in response["output"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["type"] == "reasoning")
            {
                for part in item["summary"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["type"] == "summary_text")
                {
                    append(&part["text"]);
                }
            }
        }
        Provider::Gemini => {
            for part in response["candidates"][0]["content"]["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["thought"] == true)
            {
                append(&part["text"]);
            }
        }
        Provider::OpenaiCompatible | Provider::Deepseek | Provider::Qwen => {
            append(&response["choices"][0]["message"]["reasoning_content"]);
        }
    }
    Detail {
        text: (!withheld && !text.is_empty()).then_some(text),
        summary: matches!(provider, Provider::Openai | Provider::Gemini),
        withheld,
        truncated: truncated && !withheld,
        tool: None,
    }
}

/// Accept only the tickets actually issued to this call. No model-supplied
/// string or opaque object ID goes into an audit row.
pub(super) fn citations(ctx: &Context, text: &mut String) -> Vec<RecordRef> {
    let Some(read) = ctx.chat.as_ref().and_then(|c| c.recall.as_ref()) else {
        return vec![];
    };
    let body = text.trim();
    let body = body
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(body);
    let Ok(mut object) = serde_json::from_str::<Value>(body) else {
        return vec![];
    };
    let Some(value) = object
        .as_object_mut()
        .and_then(|o| o.remove("memory_citations"))
    else {
        return vec![];
    };
    *text = object.to_string();
    if object["choice"] != "reply" {
        return vec![];
    }
    let Some(ids) = value.as_array().filter(|v| v.len() <= 16) else {
        return vec![];
    };
    let mut keys = vec![];
    for ticket in ids {
        if let Some(row) = read
            .results
            .iter()
            .find(|row| Some(u64::from(row.item.ticket)) == ticket.as_u64())
        {
            if !keys.contains(&row.key) {
                keys.push(row.key.clone());
            }
        }
    }
    keys
}

impl ApiModel {
    pub(super) fn note_response(
        &self,
        ctx: &Context,
        call: &ModelCall,
        response: &Value,
        instructions: &str,
        data: &str,
        cited: Vec<RecordRef>,
    ) {
        if ctx.chat.is_none() {
            return;
        }
        let mut protected = vec![data, instructions];
        protected.extend(
            instructions
                .lines()
                .map(str::trim)
                .filter(|s| s.len() >= 24),
        );
        if let Some(key) = self.auth.as_ref().and_then(|(_, v)| v.to_str().ok()) {
            protected.push(key.strip_prefix("Bearer ").unwrap_or(key));
        }
        let payload = serde_json::from_str::<Value>(data).ok();
        if let Some(prompt) = payload
            .as_ref()
            .and_then(|v| v.pointer("/chat/room_prompt"))
            .and_then(Value::as_str)
        {
            protected.push(prompt);
        }
        if let Some(chat) = &ctx.chat {
            protected.extend(chat.plugin_hints.iter().map(String::as_str));
            protected.extend(
                chat.recall
                    .iter()
                    .flat_map(|turn| &turn.results)
                    .map(|r| r.item.summary.as_str()),
            );
            if let Some(tool) = &chat.tool_result {
                protected.push(&tool.text);
                if let Some(fields) = tool.arguments.as_object() {
                    protected.extend(fields.values().filter_map(Value::as_str));
                }
            }
        }
        let mut detail = extract(self.profile.provider, response, &protected);
        detail.tool = shape(ctx);
        if let Ok(mut notes) = self.notes.lock() {
            if notes.0.len() >= 8
                || notes
                    .0
                    .first()
                    .is_some_and(|r| r.event != ctx.question.id || r.scope != ctx.question.scope)
            {
                notes.0.clear();
            }
            notes.0.push(Recorded {
                cited,
                event: ctx.question.id.clone(),
                scope: ctx.question.scope.clone(),
                call: call.clone(),
                detail,
            });
        }
    }

    pub(super) fn drain_notes(&mut self) -> Option<Notes> {
        let mut result = std::mem::take(self.notes.get_mut().ok()?);
        if let Some(writer) = self.writer.as_mut() {
            result.0.append(&mut writer.model.notes.get_mut().ok()?.0);
        }
        (!result.0.is_empty()).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_explicit_plaintext_fields_qualify() {
        let responses = json!({"output":[
            {"type":"reasoning","encrypted_content":"opaque","content":[{"type":"reasoning_text","text":"hidden"}],
             "summary":[{"type":"unknown","text":"ignore"},{"type":"summary_text","text":"public"}]},
            {"type":"message","content":[{"type":"output_text","text":"answer"}]}]});
        let note = extract(Provider::Openai, &responses, &[]);
        assert!(note.summary);
        assert_eq!(note.text.as_deref(), Some("public"));
        let gemini = json!({"candidates":[{"content":{"parts":[
            {"thought":true,"text":"summary","thoughtSignature":"opaque"},{"thoughtSignature":"private"},{"text":"answer"}
        ]}}]});
        let note = extract(Provider::Gemini, &gemini, &[]);
        assert!(note.summary);
        assert_eq!(note.text.as_deref(), Some("summary"));
        let answer = json!({"choices":[{"message":{"content":"<think>never parse me</think>","reasoning":{"text":"hidden"}}}]});
        assert!(
            extract(Provider::OpenaiCompatible, &answer, &[])
                .text
                .is_none()
        );
    }

    #[test]
    fn notes_are_bounded_on_unicode_boundaries_and_withhold_secrets() {
        let reply = |s: &str| json!({"choices":[{"message":{"reasoning_content":s}}]});
        let text = "恒".repeat(2000);
        for service in [
            Provider::Deepseek,
            Provider::OpenaiCompatible,
            Provider::Qwen,
        ] {
            let note = extract(service, &reply(&text), &[]);
            assert!(note.truncated && !note.summary);
            assert_eq!(note.text.unwrap().len(), 4095);
            let note = extract(service, &reply("external local-key echo"), &["local-key"]);
            assert!(note.withheld && note.text.is_none());
        }
    }
}
