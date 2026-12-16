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

impl Picture {
    /// An API response must implement the advertised structured schema.
    /// No sentence or language identifies an error or a valid observation.
    pub fn parse(raw: &str) -> Result<Self, ProviderError> {
        if !valid_text(raw, 8192) {
            return Err(INVALID);
        }
        let picture = serde_json::from_str::<Self>(raw).map_err(|_| INVALID)?;
        picture.validate()?;
        Ok(picture)
    }

    /// Check persisted observations using the same UTF-8 byte and item limits.
    pub fn validate(&self) -> Result<(), ProviderError> {
        if !matches!(
            self.category.as_str(),
            "photo" | "screenshot" | "sticker" | "document" | "illustration" | "other" | "unknown"
        ) || !valid_text(&self.description, 1536)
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
