//! Only a public query and bounded search options leave the host. Never
//! follow provider redirects, fetch result URLs, or return raw error bodies.
use super::*;
use reqwest::{Url, blocking::Client, header::HeaderValue, redirect, retry};
use std::{io::Read, time::Duration};

const MAX_RESPONSE: u64 = 512 * 1024;

impl Provider {
    pub(super) fn url(self) -> &'static str {
        match self {
            Self::Tavily => "https://api.tavily.com/search",
            Self::Keenable => "https://api.keenable.ai/v1/search",
            Self::DeepSeek => "https://api.deepseek.com/v1/tools/search",
        }
    }
    fn payload(self, query: &str, count: u8) -> Value {
        match self {
            Self::Tavily => json!({"query":query,"max_results":count,"search_depth":"basic",
              "include_answer":false,"include_raw_content":false,"include_images":false}),
            // Keep Keenable in search mode even for URL-like input.
            Self::Keenable => json!({"query":query,"max_results":count,"snippet_max_length":512,
                "exclude_domains":["example.invalid"]}),
            Self::DeepSeek => json!({"query":query,"count":count,"need_content":false}),
        }
    }
}

pub(super) fn search(b: &Binding, query: &str) -> Result<Vec<SearchHit>, &'static str> {
    let provider = b.policy.provider;
    let endpoint = Url::parse(provider.url()).map_err(|_| "transport")?;
    #[cfg(test)]
    let endpoint = super::tests::loopback(endpoint);
    let client = Client::builder()
        .https_only(!cfg!(test))
        .no_proxy()
        .referer(false)
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("Aionema/", env!("CARGO_PKG_VERSION")));
    let request = client.build().map_err(|_| "transport")?.post(endpoint);
    let request = if provider == Provider::Keenable {
        let mut header = HeaderValue::from_str(&b.key).map_err(|_| "credentials")?;
        header.set_sensitive(true);
        request.header("X-API-Key", header)
    } else {
        request.bearer_auth(&b.key)
    };
    let response = request
        .json(&provider.payload(query, b.policy.max_results))
        .send()
        .map_err(|e| {
            if e.is_timeout() {
                "timeout"
            } else {
                "transport"
            }
        })?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 => return Err("credentials"),
        429 => return Err("rate_limit"),
        _ => return Err("provider"),
    }
    if response.content_length().is_some_and(|n| n > MAX_RESPONSE) {
        return Err("response");
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "transport")?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err("response");
    }
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| "response")?;
    parse(b, &body)
}

pub(super) fn parse(b: &Binding, body: &Value) -> Result<Vec<SearchHit>, &'static str> {
    let provider = b.policy.provider;
    let rows = body["results"].as_array().ok_or("response")?;
    let mut hits = Vec::new();
    for row in rows.iter().take(usize::from(b.policy.max_results)) {
        let field = |key: &str| row[key].as_str().map(str::trim).filter(|s| !s.is_empty());
        let Some(url) = field("url") else { continue };
        if !aionema_runtime::provider::search::public_url(url) {
            continue;
        }
        let Some(title) = field("title") else {
            continue;
        };
        let snippet = match provider {
            Provider::Tavily => field("content"),
            Provider::Keenable => field("snippet"),
            Provider::DeepSeek => field("summary").or_else(|| field("snippet")),
        }
        .unwrap_or_default();
        if [url, title, snippet]
            .iter()
            .any(|text| text.contains(&b.key))
        {
            return Err("response");
        }
        hits.push(SearchHit {
            title: title.chars().take(128).collect(),
            url: url.into(),
            snippet: snippet.chars().take(512).collect(),
        });
    }
    if !rows.is_empty() && hits.is_empty() {
        return Err("response");
    }
    Ok(hits)
}
