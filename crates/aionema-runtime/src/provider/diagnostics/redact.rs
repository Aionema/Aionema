//! Redact a request and its response together. Sensitive values can be
//! reflected outside their original fields, including in serialized JSON.
use super::Body;
use serde_json::Value;
use std::io::{self, Write};

const REDACTED: &str = "[redacted]";
const LIMIT: &str = "body_limit";
const UNSAFE: &str = "redaction_limit";

type Result<T> = std::result::Result<T, &'static str>;

struct Budget(usize);
impl Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or(io::ErrorKind::WriteZero)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn compact(key: &str) -> String {
    key.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|b| b.to_ascii_lowercase() as char)
        .collect()
}

fn credential(key: &str) -> bool {
    matches!(
        key,
        "auth"
            | "key"
            | "bearer"
            | "jwt"
            | "session"
            | "sessionid"
            | "sessionkey"
            | "cookie"
            | "setcookie"
            | "headers"
            | "apikeyenv"
            | "baseurl"
            | "endpoint"
            | "credentials"
            | "credential"
            | "connectionstring"
            | "privatekey"
            | "accesskey"
            | "secretkey"
            | "password"
            | "passwd"
            | "passphrase"
            | "signature"
            | "csrf"
            | "xsrf"
            | "authheader"
            | "authentication"
            | "passwordhash"
            | "apitoken"
            | "clientsecret"
            | "oauth"
            | "authorization"
            | "proxy"
    ) || key.ends_with("password")
        || key.ends_with("privatekey")
        || key.ends_with("token")
        || key.ends_with("apikey")
        || key.ends_with("secret")
        || key.starts_with("proxy")
        || key.ends_with("authorization")
}

fn hidden(key: &str) -> bool {
    key.starts_with("encrypted")
        || matches!(
            key,
            "thoughtsignature"
                | "signature"
                | "thinkingtext"
                | "reasoningcontent"
                | "reasoningdetails"
                | "reasoningtext"
                | "reasoningsignature"
                | "analysis"
                | "rawreasoning"
                | "rawthinking"
                | "internalreasoning"
                | "chainofthought"
                | "redactedthinking"
                | "hiddenthoughts"
                | "hiddenthinking"
                | "thoughts"
                | "cot"
        )
}

// Guard unstructured error strings and free-text echoes. This has no effect
// on inference, tool selection or the provider's original response.
fn risky(value: &str) -> bool {
    let v = value.to_ascii_lowercase();
    [
        "://",
        "authorization:",
        "authorization\":",
        "proxy:",
        "proxy=",
        "passwd=",
        "password ",
        "api key:",
        "api key=",
        "access-token",
        "api-key:",
        "consumer_secret",
        "client_secret",
        "private_key",
        "authorization=",
        "x-goog-api-key",
        "x-api-key",
        "bearer ",
        "api_key=",
        "api_key:",
        "apikey=",
        "api-key:",
        "api-key=",
        "secret=",
        "password=",
        "password:",
        "access_token",
        "refresh_token",
        "token=",
        "token:",
        "cookie:",
        "cookie=",
        "proxy_url",
        "proxyurl",
        "-----begin private key",
        "<think>",
        "<analysis>",
        "thoughtsignature",
        "encrypted_content",
        "reasoning_content",
        "\"password\"",
        "\"authorization\"",
        "\"api_key\"",
        "\"token\"",
        "\"secret\"",
    ]
    .iter()
    .any(|marker| v.contains(marker))
        || v.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.'))
            .any(|piece| {
                piece.starts_with("sk-") && piece.len() >= 12
                    || piece.starts_with("eyj") && piece.matches('.').count() >= 2
            })
}

pub(super) fn identifier(name: &str, key: Option<&str>) -> String {
    if name.len() > 256
        || name.chars().any(char::is_control)
        || key.is_some_and(|s| !s.is_empty() && name.contains(s))
        || risky(name)
    {
        REDACTED.into()
    } else {
        name.to_string()
    }
}

struct Scrub<'a> {
    header: Option<&'a str>,
    sensitive: Vec<String>,
    nodes: usize,
}

impl Scrub<'_> {
    fn protect(&mut self, value: &Value) -> Result<()> {
        match value {
            Value::String(s) if !s.is_empty() => {
                if self.sensitive.len() >= 48 || s.len() > 16 * 1024 {
                    return Err(UNSAFE);
                }
                let part = if s
                    .get(..7)
                    .is_some_and(|p| p.eq_ignore_ascii_case("bearer "))
                {
                    &s[7..]
                } else {
                    s
                };
                if !part.is_empty() {
                    self.sensitive.push(part.to_string());
                }
            }
            Value::Object(v) => {
                for part in v.values() {
                    self.protect(part)?;
                }
            }
            Value::Array(v) => {
                for part in v {
                    self.protect(part)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn reflected(&self, s: &str) -> bool {
        self.header
            .is_some_and(|secret| !secret.is_empty() && s.contains(secret))
            || self.sensitive.iter().any(|secret| s.contains(secret))
    }

    // First pass removes private fields and gathers values from both halves.
    // The second pass suppresses echoes regardless of key or field order.
    fn walk(&mut self, value: &mut Value, depth: u8, echoes: bool) -> Result<()> {
        self.nodes = self.nodes.checked_sub(1).ok_or(UNSAFE)?;
        if depth > 64 {
            return Err(UNSAFE);
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    self.walk(item, depth + 1, echoes)?;
                }
            }
            Value::Object(map) => {
                let reasoning = map.get("type").and_then(Value::as_str) == Some("reasoning");
                let opaque = matches!(
                    map.get("type").and_then(Value::as_str),
                    Some("reasoning_text" | "redacted_thinking" | "thinking" | "analysis")
                );
                if opaque {
                    map.clear();
                    return Ok(());
                }
                let mut remove = Vec::new();
                for (key, child) in map.iter_mut() {
                    let k = compact(key);
                    if hidden(&k) || (reasoning && !matches!(k.as_str(), "type" | "summary")) {
                        remove.push(key.clone());
                    } else if credential(&k) {
                        if !echoes {
                            self.protect(child)?;
                        }
                        remove.push(key.clone());
                    } else if echoes && (self.reflected(key) || risky(key)) {
                        remove.push(key.clone());
                    } else if k == "reasoning" {
                        if let Some(fields) = child.as_object_mut() {
                            fields.retain(|name, _| matches!(name.as_str(), "summary" | "effort"));
                            self.walk(child, depth + 1, echoes)?;
                        } else {
                            remove.push(key.clone());
                        }
                    } else if k == "thinking"
                        && !child.as_object().is_some_and(|v| {
                            v.len() == 1
                                && matches!(
                                    v.get("type").and_then(Value::as_str),
                                    Some("enabled" | "disabled")
                                )
                        })
                    {
                        remove.push(key.clone());
                    } else {
                        self.walk(child, depth + 1, echoes)?;
                    }
                }
                for key in remove {
                    map.remove(&key);
                }
            }
            Value::String(s) => {
                if matches!(s.trim_start().as_bytes().first(), Some(b'{' | b'[' | b'"')) {
                    if let Ok(mut inner) = serde_json::from_str::<Value>(s) {
                        self.walk(&mut inner, depth + 1, echoes)?;
                        *s = inner.to_string();
                        return Ok(());
                    }
                }
                if echoes && (self.reflected(s) || risky(s)) {
                    *s = REDACTED.into();
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn pair(
    request: &Value,
    response: Option<Body<'_>>,
    secret: Option<&str>,
    limit: usize,
    model: &mut String,
) -> Result<(String, Option<String>)> {
    // Bound serialized input before making a copy. Never store a substring
    // of an incomplete large JSON document.
    let mut budget = Budget(limit);
    serde_json::to_writer(&mut budget, request).map_err(|_| LIMIT)?;
    let mut output = match response {
        Some(Body::Json(v)) => {
            serde_json::to_writer(&mut budget, v).map_err(|_| LIMIT)?;
            Some(v.clone())
        }
        Some(Body::Text(text)) => {
            if text.len() > budget.0 {
                return Err(LIMIT);
            }
            Some(Value::String(text.to_owned()))
        }
        None => None,
    };
    let mut input = request.clone();
    let mut scrub = Scrub {
        header: secret,
        sensitive: vec![],
        nodes: 500_000,
    };
    for echoes in [false, true] {
        scrub.walk(&mut input, 0, echoes)?;
        if let Some(output) = &mut output {
            scrub.walk(output, 0, echoes)?;
        }
    }
    if scrub.reflected(model) {
        *model = REDACTED.into();
    }
    let input = input.to_string();
    let output = output.map(|value| match value {
        Value::String(s) => s,
        v => v.to_string(),
    });
    if input.len() + output.as_ref().map_or(0, String::len) > limit {
        return Err(LIMIT);
    }
    Ok((input, output))
}
