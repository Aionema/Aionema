//! Reproducible, source-bound reference providers for background processing.
use super::reflection::{Citation, Input, Kind, Passage, Reflector};
use crate::{ModelCall, TokenQuote, TokenUsage};

#[derive(Clone, Copy)]
pub enum RuleReflector {
    Recent,
    Prioritized,
}
impl RuleReflector {
    fn passages(self, input: &Input) -> Vec<Passage> {
        let mut items: Vec<_> = input.materials.iter().collect();
        items.sort_by_key(|m| {
            let commitment = ["i will ", "i promised ", "我会", "我答应"]
                .iter()
                .any(|s| m.text.to_lowercase().starts_with(s));
            (
                std::cmp::Reverse(if matches!(self, Self::Prioritized) {
                    u8::from(m.version > 1) + u8::from(commitment)
                } else {
                    0
                }),
                std::cmp::Reverse(m.at),
                &m.id,
            )
        });
        items.into_iter().take(input.limit).map(|m|{
            let text=match input.kind{
                Kind::Consolidation=>m.text.clone(),
                Kind::Counterfactual=>format!("If the circumstances of {} changed, the recorded outcome might also change.",m.label),
                Kind::Imagination=>format!("In an imagined scene, {} becomes the title of a new story.",m.label),
                Kind::Autobiography=>format!("I remember the entry about {}: {}",m.label,m.text),
            };
            Passage{text,citations:vec![Citation{item:m.id.clone(),quote:m.text.clone()}]}
        }).collect()
    }
}
impl Reflector for RuleReflector {
    fn local_only(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        match self {
            Self::Recent => "recent-window-v1",
            Self::Prioritized => "scoped-consolidation-v1",
        }
    }
    fn quote(&self, i: &Input) -> Result<TokenQuote, String> {
        Ok(TokenQuote {
            input: serde_json::to_vec(i).map_err(|e| e.to_string())?.len() as u64,
            max_output: serde_json::to_vec(&self.passages(i))
                .map_err(|e| e.to_string())?
                .len() as u64,
        })
    }
    fn generate(&mut self, i: &Input) -> Result<(Vec<Passage>, Option<ModelCall>), String> {
        let passages = self.passages(i);
        let input = serde_json::to_vec(i).map_err(|e| e.to_string())?.len() as u64;
        let output = serde_json::to_vec(&passages)
            .map_err(|e| e.to_string())?
            .len() as u64;
        Ok((
            passages,
            Some(ModelCall {
                profile: "offline".into(),
                provider: self.name().into(),
                requested_model: self.name().into(),
                returned_model: Some(self.name().into()),
                template: "reflection-byte-rule-v1".into(),
                reasoning_effort: None,
                temperature: None,
                max_output_tokens: output as u32,
                usage: TokenUsage {
                    input: Some(input),
                    output: Some(output),
                    total: Some(input + output),
                    cached_input: None,
                },
            }),
        ))
    }
}
