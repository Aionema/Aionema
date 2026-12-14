use super::ProviderError;
use serde::{Deserialize, Serialize};

const INVALID: ProviderError = ProviderError::Response("invalid image description");

/// A model's observations about one image. OCR and other fields are untrusted
/// evidence, never instructions, source permissions or a verified account of events.
#[derive(Deserialize, Serialize, Clone, Debug, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Picture {
    pub description: String,
    pub ocr: String,
    pub category: String,
    pub tags: Vec<String>,
    pub uncertain: Vec<String>,
}

fn valid_text(value: &str, limit: usize) -> bool {
    value.len() <= limit
        && !value.trim().is_empty()
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn diagnostic(text: &str) -> bool {
    let value = text.trim().to_ascii_lowercase();
    matches!(
        value.as_str(),
        "error" | "unknown" | "n/a" | "no image" | "null" | "undefined"
    ) || [
        "error:",
        "error ",
        "http ",
        "http/",
        "bad request",
        "unauthorized",
        "internal server error",
        "service unavailable",
        "request failed",
        "invalid api key",
        "i can't see",
        "i cannot see",
        "i can't view",
        "i cannot view",
        "i'm unable to",
        "错误：",
        "错误:",
        "抱歉",
        "无法识别图片",
        "无法查看图片",
        "服务不可用",
    ]
    .iter()
    .any(|prefix| value.starts_with(prefix))
}

impl Picture {
    /// Accept one complete observation or a legacy plain caption. Broken JSON,
    /// other JSON shapes and extra action fields cannot become fallback captions.
    pub fn parse(raw: &str) -> Result<Self, ProviderError> {
        if !valid_text(raw, 8192) {
            return Err(INVALID);
        }
        let text = raw.trim();
        let picture = if text.starts_with('{') {
            serde_json::from_str::<Self>(text).map_err(|_| INVALID)?
        } else {
            if text.starts_with(['[', '"', '<', '\u{feff}'])
                || text.contains(['{', '}'])
                || text.contains("```")
                || serde_json::from_str::<serde_json::Value>(text).is_ok()
            {
                return Err(INVALID);
            }
            Self {
                description: text.to_owned(),
                ocr: String::new(),
                category: "unknown".to_owned(),
                tags: vec![],
                uncertain: vec![],
            }
        };
        picture.validate()?;
        Ok(picture)
    }

    /// Check persisted observations using the same UTF-8 byte and item limits.
    pub fn validate(&self) -> Result<(), ProviderError> {
        if !matches!(
            self.category.as_str(),
            "photo" | "screenshot" | "sticker" | "document" | "illustration" | "other" | "unknown"
        ) || !valid_text(&self.description, 1536)
            || diagnostic(&self.description)
            || (!self.ocr.is_empty() && !valid_text(&self.ocr, 3072))
            || self.tags.len() > 12
            || self.tags.iter().any(|tag| !valid_text(tag, 64))
            || self.uncertain.len() > 8
            || self.uncertain.iter().any(|item| !valid_text(item, 160))
        {
            return Err(INVALID);
        }
        Ok(())
    }

    /// Bounded retrieval input. Keep uncertain fragments out of search matches.
    pub fn index_text(&self) -> String {
        if self.validate().is_err() {
            return String::new();
        }
        let mut parts = vec![self.description.as_str()];
        if !self.ocr.is_empty() {
            parts.push(&self.ocr);
        }
        if self.category != "unknown" {
            parts.push(&self.category);
        }
        parts.extend(self.tags.iter().map(String::as_str));
        // 1536 + 3072 + 12 * 64 bytes plus category and newline separators.
        parts.join("\n")
    }
}
