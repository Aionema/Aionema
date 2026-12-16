//! Frozen multilingual E5 text encoder. Each unpadded window is evaluated independently.
use crate::ethos::{Error, Result, assets, math};
use serde_json::json;
use tokenizers::{AddedToken, PostProcessor, Tokenizer, TruncationParams};

mod bert;
#[cfg(test)]
mod tests;
mod weights;
use bert::Bert;

const WIDTH: usize = 384;
const LAYERS: usize = 12;
const HEADS: usize = 12;
const INTERMEDIATE: usize = 1536;
const POSITIONS: usize = 512;
const WORDS: usize = 250_037;
const VOCAB: usize = 250_002;
const MAX_TOKENS: usize = 256;
const WINDOW: usize = 768;
const STRIDE: usize = 512;
const MAX_CHARS: usize = 16_384;
const EPS: f32 = 1e-6;

/// A frozen encoder shared by all scopes. No per-message cache is retained.
pub struct Encoder {
    tokenizer: Tokenizer,
    model: Bert,
}

/// Unpadded token IDs for each query window and the final 384-dimensional representation.
#[derive(Debug)]
pub struct Encoding {
    pub input_ids: Vec<Vec<u32>>,
    pub embedding: Vec<f32>,
}

impl Encoder {
    pub(super) fn load(config: &[u8], tokenizer: &[u8], weights: Vec<u8>) -> Result<Self> {
        validate_config(config)?;
        let tokenizer = load_tokenizer(tokenizer)?;
        let model = Bert::load(weights)?;
        Ok(Self { tokenizer, model })
    }

    /// Encode up to 16,384 Unicode scalar values. Blank text has no tokens and a zero vector.
    pub fn encode(&self, text: &str) -> Result<Encoding> {
        encode_windows(text, &self.tokenizer, "query: ", |ids| {
            self.model.forward(ids)
        })
    }

    /// Encode index documents using the E5 passage prefix on every window.
    /// The original query encoder remains the Ethos personality input.
    pub fn encode_passage(&self, text: &str) -> Result<Encoding> {
        encode_windows(text, &self.tokenizer, "passage: ", |ids| {
            self.model.forward(ids)
        })
    }
}

fn encode_windows(
    text: &str,
    tokenizer: &Tokenizer,
    prefix: &str,
    mut forward: impl FnMut(&[u32]) -> Result<Vec<f32>>,
) -> Result<Encoding> {
    let mut input_ids = Vec::new();
    let mut embedding = vec![0.; WIDTH];
    for window in windows(text)? {
        let ids = tokenize(tokenizer, prefix, window)?;
        let pooled = forward(&ids)?;
        for (dst, value) in embedding.iter_mut().zip(math::normalize(pooled, EPS)?) {
            *dst += value;
        }
        input_ids.push(ids);
    }
    if !input_ids.is_empty() {
        for value in &mut embedding {
            *value /= input_ids.len() as f32;
        }
        let norm = math::norm(&embedding)?;
        if norm > EPS {
            for value in &mut embedding {
                *value /= norm;
            }
        } else {
            embedding.fill(0.);
        }
    }
    Ok(Encoding {
        input_ids,
        embedding,
    })
}

fn architecture() -> serde_json::Value {
    json!({
        "architectures":["BertModel"], "model_type":"bert", "torch_dtype":"float32",
        "hidden_act":"gelu", "layer_norm_eps":1e-12, "position_embedding_type":"absolute",
        "type_vocab_size":2, "pad_token_id":0, "tokenizer_class":"XLMRobertaTokenizer",
        "hidden_size":WIDTH, "num_hidden_layers":LAYERS, "num_attention_heads":HEADS,
        "intermediate_size":INTERMEDIATE, "max_position_embeddings":POSITIONS, "vocab_size":WORDS
    })
}

fn validate_config(bytes: &[u8]) -> Result<()> {
    if bytes.len() > 64 * 1024 {
        return Err(Error::new("E5 configuration exceeds size limit"));
    }
    let config = assets::document("E5 config", bytes)?;
    let expected = architecture();
    for (field, value) in expected.as_object().expect("fixed configuration") {
        if config[field] != *value {
            return Err(Error::new(format!("unsupported E5 setting: {field}")));
        }
    }
    if ["is_decoder", "is_encoder_decoder", "add_cross_attention"]
        .iter()
        .any(|key| config.get(*key).is_some_and(|v| v != false))
        || config.get("pruned_heads").is_some_and(|v| v != &json!({}))
    {
        return Err(Error::new("E5 requires twelve unpruned encoder heads"));
    }
    Ok(())
}

// Deserialize the encode-side components separately so the Unigram cache can be
// disabled before moving the vocabulary and trie into the read-only tokenizer.
#[derive(serde::Deserialize)]
struct TokenizerSpec {
    version: String,
    added_tokens: Vec<AddedToken>,
    normalizer: tokenizers::normalizers::NormalizerWrapper,
    pre_tokenizer: tokenizers::pre_tokenizers::PreTokenizerWrapper,
    post_processor: tokenizers::processors::PostProcessorWrapper,
    model: tokenizers::models::unigram::Unigram,
}

fn load_tokenizer(bytes: &[u8]) -> Result<Tokenizer> {
    if bytes.len() > 24 * 1024 * 1024 {
        return Err(Error::new("E5 tokenizer exceeds size limit"));
    }
    let mut spec: TokenizerSpec =
        serde_json::from_slice(bytes).map_err(|_| Error::new("invalid E5 tokenizer"))?;
    if spec.version != "1.0" || spec.post_processor.added_tokens(false) != 2 {
        return Err(Error::new("unsupported E5 tokenizer format"));
    }
    spec.model.resize_cache(0);
    let mut tokenizer = Tokenizer::new(spec.model);
    tokenizer
        .with_normalizer(Some(spec.normalizer))
        .with_pre_tokenizer(Some(spec.pre_tokenizer))
        .with_post_processor(Some(spec.post_processor));
    tokenizer.add_tokens(&spec.added_tokens);
    let special = [
        ("<s>", 0),
        ("<pad>", 1),
        ("</s>", 2),
        ("<unk>", 3),
        ("<mask>", 250001),
    ];
    if tokenizer.get_vocab_size(false) != VOCAB
        || spec.added_tokens.len() != special.len()
        || special
            .iter()
            .any(|(s, id)| tokenizer.token_to_id(s) != Some(*id))
    {
        return Err(Error::new("incompatible E5 vocabulary"));
    }
    with_token_limit(tokenizer)
}

fn with_token_limit(mut tokenizer: Tokenizer) -> Result<Tokenizer> {
    tokenizer
        .with_truncation(Some(TruncationParams {
            max_length: MAX_TOKENS,
            ..Default::default()
        }))
        .map_err(|_| Error::new("invalid E5 truncation settings"))?;
    Ok(tokenizer)
}

fn windows(text: &str) -> Result<Vec<&str>> {
    if text.chars().take(MAX_CHARS + 1).count() > MAX_CHARS {
        return Err(Error::new("E5 input exceeds 16384 characters"));
    }
    // Python's strip also treats the four ASCII information separators as whitespace.
    let text = text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c));
    let mut windows = Vec::new();
    let mut tail = text;
    while !tail.is_empty() {
        let mut indices = tail.char_indices();
        let Some((next, _)) = indices.nth(STRIDE) else {
            windows.push(tail);
            break;
        };
        let Some((end, _)) = indices.nth(WINDOW - STRIDE - 1) else {
            windows.push(tail);
            break;
        };
        windows.push(&tail[..end]);
        tail = &tail[next..];
    }
    Ok(windows)
}

fn tokenize(tokenizer: &Tokenizer, prefix: &str, window: &str) -> Result<Vec<u32>> {
    let tokens = tokenizer
        .encode(format!("{prefix}{window}"), true)
        .map_err(|_| Error::new("E5 tokenization failed"))?;
    let ids = tokens.get_ids();
    if !(2..=MAX_TOKENS).contains(&ids.len())
        || ids.first() != Some(&0)
        || ids.last() != Some(&2)
        || ids.iter().any(|&id| id as usize >= VOCAB)
        || tokens.get_type_ids().iter().any(|&x| x != 0)
        || tokens.get_attention_mask().iter().any(|&x| x != 1)
    {
        return Err(Error::new("invalid E5 token sequence"));
    }
    Ok(ids.to_vec())
}
