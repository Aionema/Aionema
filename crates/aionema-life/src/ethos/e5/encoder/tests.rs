use super::*;
use tokenizers::{models::unigram::Unigram, processors::template::TemplateProcessing};

fn fixture() -> Tokenizer {
    let tokens = [
        "<s>",
        "<pad>",
        "</s>",
        "<unk>",
        "query: ",
        "a",
        "🌿",
        "passage: ",
    ];
    let vocab = tokens
        .into_iter()
        .map(|text| (text.to_owned(), -1.))
        .collect();
    let mut tokenizer = Tokenizer::new(Unigram::from(vocab, Some(3), false).unwrap());
    tokenizer.with_post_processor(Some(
        TemplateProcessing::builder()
            .try_single("<s> $A </s>")
            .unwrap()
            .special_tokens(vec![("<s>", 0), ("</s>", 2)])
            .build()
            .unwrap(),
    ));
    with_token_limit(tokenizer).unwrap()
}

#[test]
fn windows_use_unicode_scalars_and_stop_at_the_first_complete_tail() {
    for (count, lengths) in [
        (512, vec![512]),
        (768, vec![768]),
        (769, vec![768, 257]),
        (1280, vec![768, 768]),
        (1281, vec![768, 768, 257]),
    ] {
        let text = format!("\u{1d}{}\u{3000}", "🌿".repeat(count));
        let parts = windows(&text).unwrap();
        assert_eq!(
            parts.iter().map(|p| p.chars().count()).collect::<Vec<_>>(),
            lengths
        );
    }
    let text = format!("{} 🌿{}", "a".repeat(512), "a".repeat(255));
    assert!(windows(&text).unwrap()[1].starts_with(" 🌿"));
    assert_eq!(windows(&"树".repeat(MAX_CHARS)).unwrap().len(), 32);
    assert!(windows(&"树".repeat(MAX_CHARS + 1)).is_err());
}

#[test]
fn query_prefix_and_both_delimiters_share_the_256_token_limit() {
    let tokenizer = fixture();
    assert_eq!(tokenize(&tokenizer, "query: ", "🌿").unwrap(), [0, 4, 6, 2]);
    let ids = tokenize(&tokenizer, "query: ", &format!("{}🌿", "a".repeat(253))).unwrap();
    assert_eq!(ids.len(), MAX_TOKENS);
    assert_eq!(&ids[..2], &[0, 4]);
    assert!(ids[2..255].iter().all(|i| *i == 5));
    assert_eq!(ids[255], 2);
}

#[test]
fn passage_prefix_replaces_the_query_prefix_on_every_window() {
    let tokenizer = fixture();
    let result = encode_windows(&"a".repeat(900), &tokenizer, "passage: ", |ids| {
        assert_eq!(&ids[..3], &[0, 7, 5]);
        Ok(vec![1.; WIDTH])
    })
    .unwrap();
    assert_eq!(result.input_ids.len(), 2);
    assert!((math::norm(&result.embedding).unwrap() - 1.).abs() < EPS);
}

#[test]
fn blank_text_bypasses_the_model_and_normalized_windows_have_equal_weight() {
    let tokenizer = fixture();
    let blank = encode_windows("  \t\n", &tokenizer, "query: ", |_| panic!("empty query")).unwrap();
    assert!(blank.input_ids.is_empty());
    assert_eq!(blank.embedding, vec![0.; WIDTH]);
    let text = format!("{}{}", "a".repeat(512), "🌿".repeat(257));
    let pair = encode_windows(&text, &tokenizer, "query: ", |ids| {
        let mut out = vec![0.; WIDTH];
        match ids[2] {
            5 => out[0] = 3.,
            6 => out[1] = -9.,
            _ => panic!("missing window prefix"),
        }
        Ok(out)
    })
    .unwrap();
    assert_eq!(pair.input_ids.len(), 2);
    let expected = std::f32::consts::FRAC_1_SQRT_2;
    assert!((pair.embedding[0] - expected).abs() < 1e-6);
    assert!((pair.embedding[1] + expected).abs() < 1e-6);
    assert!(encode_windows("a", &tokenizer, "query: ", |_| Ok(vec![f32::NAN; WIDTH])).is_err());
}

#[test]
fn incompatible_encoder_assets_fail_before_inference() {
    validate_config(architecture().to_string().as_bytes()).unwrap();
    for (key, value) in [
        ("hidden_act", json!("gelu_new")),
        ("num_hidden_layers", json!(6)),
        ("layer_norm_eps", json!(1e-5)),
        ("position_embedding_type", json!("relative_key")),
        ("is_decoder", json!(true)),
        ("pruned_heads", json!({"2":[1]})),
    ] {
        let mut config = architecture();
        config[key] = value;
        assert!(validate_config(config.to_string().as_bytes()).is_err());
    }
    assert!(load_tokenizer(b"{}").is_err());
    assert!(Encoder::load(architecture().to_string().as_bytes(), b"{}", vec![0; 8]).is_err());
}
