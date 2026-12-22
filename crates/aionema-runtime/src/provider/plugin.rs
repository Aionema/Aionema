//! Plain text generation for an explicitly authorized plugin command.
//! The caller cannot supply a destination, credentials, or provider options
//! beyond the text, a lower output ceiling and an optional temperature.
use super::catalog::Prompt as PromptKey;
use super::*;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generate {
    prompt: Prompt,
    #[serde(default)]
    model: String,
    temperature: Option<serde_json::Number>,
    max_tokens: Option<NonZeroU32>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Prompt {
    Text(String),
    Messages(Vec<Message>),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: String,
    content: String,
}

impl Generate {
    pub fn valid_for(&self, model: &str) -> bool {
        if (!self.model.is_empty() && self.model != model)
            || self
                .temperature
                .as_ref()
                .is_some_and(|t| t.as_f64().is_none_or(|n| !(0.0..=2.0).contains(&n)))
        {
            return false;
        }
        match &self.prompt {
            Prompt::Text(text) => !text.trim().is_empty() && text.len() <= 16384,
            Prompt::Messages(items) => {
                (1..=32).contains(&items.len())
                    && items.last().is_some_and(|m| m.role == "user")
                    && items.iter().enumerate().all(|(i, m)| {
                        !m.content.trim().is_empty()
                            && (matches!(m.role.as_str(), "user" | "assistant")
                                || (i == 0 && m.role == "system"))
                    })
                    && items.iter().map(|m| m.content.len()).sum::<usize>() <= 16384
            }
        }
    }
}

pub(crate) struct Request {
    model: ApiModel,
    body: Value,
}

impl Request {
    pub(crate) fn new(
        mut model: ApiModel,
        scope: &Scope,
        input: Generate,
    ) -> Result<Self, ProviderError> {
        if !model.scopes.contains(scope) || !input.valid_for(&model.profile.model) {
            return Err(ProviderError::Scope);
        }
        let profile = &mut model.profile;
        if let Some(t) = input.temperature {
            profile.temperature = Some(t);
        }
        if let Some(max) = input.max_tokens {
            profile.max_output_tokens = profile.max_output_tokens.min(max);
        }
        profile.endpoint()?;
        let mut messages = match input.prompt {
            Prompt::Text(text) => vec![Message {
                role: "user".to_owned(),
                content: text,
            }],
            Prompt::Messages(m) => m,
        };
        // A plugin supplies the dynamic content. A Life may wrap or replace
        // its system instructions and final user message, never its credentials.
        if let Some(template) = model.prompts.custom(PromptKey::PluginSystem) {
            if let Some(first) = messages.first_mut().filter(|m| m.role == "system") {
                first.content = template.replace("{{system}}", &first.content);
            } else {
                let content = template.replace("{{system}}", "");
                if !content.trim().is_empty() {
                    messages.insert(
                        0,
                        Message {
                            role: "system".into(),
                            content,
                        },
                    );
                }
            }
        }
        if let Some(template) = model.prompts.custom(PromptKey::PluginUser) {
            let last = messages.last_mut().ok_or(ProviderError::Scope)?;
            last.content = template.replace("{{message}}", &last.content);
        }
        if messages.len() > 32
            || messages.iter().any(|m| m.content.trim().is_empty())
            || messages.iter().map(|m| m.content.len()).sum::<usize>() > 16384
        {
            return Err(ProviderError::Scope);
        }
        let (system, chat) = match messages.split_first() {
            Some((first, rest)) if first.role == "system" => (Some(&first.content), rest),
            _ => (None, messages.as_slice()),
        };
        let mut body = profile.request(system.map_or("", String::as_str), "");
        match profile.provider {
            Provider::Openai => {
                if system.is_none() {
                    body.as_object_mut().unwrap().remove("instructions");
                }
                body["input"] = json!(chat);
            }
            Provider::Gemini => {
                if system.is_none() {
                    body.as_object_mut().unwrap().remove("systemInstruction");
                }
                body["generationConfig"]["responseMimeType"] = json!("text/plain");
                body["contents"] = Value::Array(
                    chat.iter()
                        .map(|m| {
                            json!({
                                "role":if m.role=="assistant"{"model"}else{"user"},
                                "parts":[{"text":m.content}]
                            })
                        })
                        .collect(),
                );
            }
            _ => body["messages"] = json!(messages),
        }
        Ok(Self { model, body })
    }

    pub(crate) fn matches(&self, pin: &crate::store::binding::ModelRef) -> bool {
        self.model.label == pin.name
            && self.model.profile.model == pin.model
            && self.model.profile.provider.name() == pin.provider
    }

    pub(crate) fn quote(&self) -> Result<TokenQuote, String> {
        self.model.quote_body(self.body.clone())
    }

    pub(crate) fn run(self) -> Result<(String, ModelCall), ProviderError> {
        let reply = self
            .model
            .post("other", self.model.endpoint.clone(), &self.body)?;
        self.model
            .profile
            .decode(&self.model.label, "plugin-generate-v1", &reply)
    }
}
