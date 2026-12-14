use super::*;
use hmac::{Hmac, Mac};

pub(super) struct Onebot {
    base: Url,
    pub(super) account: String,
    secret: String,
    token: Option<String>,
    media_dir: Option<PathBuf>,
    origins: Vec<String>,
}
impl Onebot {
    pub fn environment() -> Result<Option<Self>, HostError> {
        let Some(url) = var("AIONEMA_ONEBOT_API_BASE") else {
            return Ok(None);
        };
        let base = base(&url)?;
        let account =
            var("AIONEMA_ONEBOT_SELF_ID").ok_or(HostError::Bad("OneBot self ID is required"))?;
        let secret = var("AIONEMA_ONEBOT_SECRET")
            .ok_or(HostError::Bad("OneBot callback secret is required"))?;
        let mut origins = vec![base.origin().ascii_serialization()];
        if let Some(list) = var("AIONEMA_ONEBOT_MEDIA_ORIGINS") {
            for origin in list.split(',') {
                origins.push(super::base(origin.trim())?.origin().ascii_serialization());
            }
        }
        let media_dir = var("AIONEMA_ONEBOT_MEDIA_DIR")
            .map(std::fs::canonicalize)
            .transpose()?;
        Ok(Some(Self {
            base,
            account,
            secret,
            token: var("AIONEMA_ONEBOT_ACCESS_TOKEN"),
            media_dir,
            origins,
        }))
    }
    pub fn authenticate(&self, h: &HeaderMap, body: &[u8]) -> Result<(), HostError> {
        let hex = h
            .get("x-signature")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("sha1="))
            .ok_or(HostError::Unauthorized)?;
        if hex.len() != 40 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(HostError::Unauthorized);
        }
        let mac: Vec<_> = (0..40)
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex checked"))
            .collect();
        let mut expected =
            Hmac::<sha1::Sha1>::new_from_slice(self.secret.as_bytes()).expect("HMAC key length");
        expected.update(body);
        expected
            .verify_slice(&mac)
            .map_err(|_| HostError::Unauthorized)
    }
    fn post(&self, http: &Client, method: &str, body: Value) -> RequestBuilder {
        let mut req = http.post(endpoint(&self.base, &[method])).json(&body);
        if let Some(k) = &self.token {
            req = req.bearer_auth(k);
        }
        req
    }
    pub(super) fn scope(&self, e: &Value, group: bool) -> Result<Scope, HostError> {
        Ok(Scope {
            platform: "onebot".into(),
            account: self.account.clone(),
            audience: if group {
                Audience::Group
            } else {
                Audience::Direct
            },
            conversation: number(&e[if group { "group_id" } else { "user_id" }])?,
            topic: None,
        })
    }
    pub(super) fn is_recall(e: &Value) -> bool {
        e["post_type"] == "notice"
            && matches!(
                e["notice_type"].as_str(),
                Some("group_recall" | "friend_recall")
            )
    }

    pub fn recall(&self, app: &App, e: Value) -> Result<Json<Value>, HostError> {
        if number(&e["self_id"])? != self.account {
            return Err(HostError::Forbidden);
        }
        let scope = self.scope(&e, e["notice_type"] == "group_recall")?;
        let mut ledger = app.ledger()?;
        let remote = number(&e["message_id"])?;
        let target = event_id(&scope, &remote)?;
        let snap = ledger.snapshot()?;
        let Some(original) = snap.event(&target).filter(|v| v.scope == scope) else {
            return Ok(Json(
                json!({"accepted":false,"reason":"unobserved_message"}),
            ));
        };
        if number(&e["user_id"])? != original.speaker {
            return Err(HostError::Forbidden);
        }
        ledger.recall_chat(
            aionema_runtime::Event {
                version: 1,
                id: format!("recall/{target}"),
                scope,
                speaker: original.speaker.clone(),
                platform_time: e["time"].as_i64().and_then(|t| t.checked_mul(1000)),
                text: "Platform recall".into(),
                kind: aionema_runtime::EventKind::Withdraw { question: target },
            },
            &WallClock,
        )?;
        Ok(Json(json!({"accepted":true,"recalled":true})))
    }
    pub fn handle(
        &self,
        app: &App,
        e: Value,
        prior: sources::Arrival,
    ) -> Result<turns::Step, HostError> {
        if number(&e["self_id"])? != self.account {
            return Err(HostError::Forbidden);
        }
        if e["post_type"] != "message"
            || !matches!(e["message_type"].as_str(), Some("group" | "private"))
        {
            return Ok(turns::Step::Complete(Json(
                json!({"accepted":false,"reason":"ignored_event"}),
            )));
        }
        let speaker = number(&e["user_id"])?;
        if speaker == self.account {
            return Ok(turns::Step::Complete(Json(
                json!({"accepted":false,"reason":"self_echo"}),
            )));
        }
        let segments = match &e["message"] {
            Value::Array(a) => a.clone(),
            Value::String(s) => cq(s),
            _ => return Err(HostError::Bad("invalid OneBot message segments")),
        };
        let (mut text, mut addressed, mut reply, mut image) = (String::new(), false, None, None);
        for seg in segments {
            let data = &seg["data"];
            match seg["type"].as_str() {
                Some("text") => text.push_str(data["text"].as_str().unwrap_or("")),
                Some("at") if number(&data["qq"]).ok().as_deref() == Some(&self.account) => {
                    addressed = true
                }
                Some("reply") => reply = Some((number(&data["id"])?, false)),
                Some("image") if image.is_none() => {
                    image = Some(InboundImage::Onebot {
                        file: data["file"].as_str().unwrap_or("").into(),
                        url: data["url"].as_str().map(str::to_owned),
                    })
                }
                _ => {}
            }
        }
        if addressed && text.trim().is_empty() && image.is_none() {
            text = format!("@{}", self.account);
        }
        let display = e["sender"]["card"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                e["sender"]["nickname"]
                    .as_str()
                    .filter(|v| !v.trim().is_empty())
            })
            .unwrap_or(&speaker)
            .to_owned();
        process(
            app,
            self,
            prior,
            Incoming {
                scope: self.scope(&e, e["message_type"] == "group")?,
                id: number(&e["message_id"])?,
                speaker,
                display,
                text,
                at: e["time"].as_i64().and_then(|t| t.checked_mul(1000)),
                addressed,
                reply,
                image,
            },
        )
    }
}
fn unescape(s: &str) -> String {
    s.replace("&#44;", ",")
        .replace("&#91;", "[")
        .replace("&#93;", "]")
        .replace("&amp;", "&")
}
fn cq(mut s: &str) -> Vec<Value> {
    let mut parts = vec![];
    while let Some(start) = s.find("[CQ:") {
        let Some(end) = s[start..].find(']') else {
            break;
        };
        if start > 0 {
            parts.push(json!({"type":"text","data":{"text":unescape(&s[..start])}}));
        }
        let mut fields = s[start + 4..start + end].split(',');
        let kind = fields.next().unwrap_or("");
        let data: serde_json::Map<String, Value> = fields
            .filter_map(|v| v.split_once('='))
            .map(|(k, v)| (k.into(), json!(unescape(v))))
            .collect();
        parts.push(json!({"type":kind,"data":data}));
        s = &s[start + end + 1..];
    }
    if !s.is_empty() {
        parts.push(json!({"type":"text","data":{"text":unescape(s)}}));
    }
    parts
}

impl Driver for Onebot {
    fn image(&self, http: &Client, source: &InboundImage) -> Result<Option<ImageData>, HostError> {
        let InboundImage::Onebot { file, url } = source else {
            return Err(HostError::Bad("invalid OneBot media"));
        };
        let content = if let Some(encoded) = file.strip_prefix("base64://") {
            decode(Some(encoded.into()))?.unwrap_or_default()
        } else if let Some(url) = url
            .as_deref()
            .and_then(|s| {
                super::base(s).ok().or_else(|| {
                    let u = Url::parse(s).ok()?;
                    (matches!(u.scheme(), "http" | "https")
                        && u.username().is_empty()
                        && u.password().is_none())
                    .then_some(u)
                })
            })
            .filter(|u| self.origins.contains(&u.origin().ascii_serialization()))
        {
            let r = http.get(url).send().map_err(|_| HostError::Platform)?;
            if !r.status().is_success() {
                return Err(HostError::Platform);
            }
            bytes(r, MAX_MEDIA)?
        } else if let Some(root) = &self.media_dir {
            if file.is_empty()
                || file.len() > 256
                || file.contains(['/', '\\', ':'])
                || matches!(file.as_str(), "." | "..")
            {
                return Ok(None);
            }
            let info = api(self.post(http, "get_image", json!({"file":file})))?;
            let Some(f) = info["data"]["file"].as_str() else {
                return Ok(None);
            };
            let path = std::fs::canonicalize(root.join(f)).map_err(|_| HostError::Platform)?;
            if !path.starts_with(root) {
                return Err(HostError::Forbidden);
            }
            let meta = std::fs::metadata(&path)?;
            if !meta.is_file() || meta.len() > MAX_MEDIA as u64 {
                return Err(HostError::Bad("unsupported adapter image"));
            }
            let mut out = vec![];
            std::fs::File::open(path)?
                .take(MAX_MEDIA as u64 + 1)
                .read_to_end(&mut out)?;
            out
        } else {
            return Ok(None);
        };
        Ok(Some(ImageData {
            content,
            handle: None,
        }))
    }
    fn deliver(
        &self,
        http: &Client,
        a: &Action,
        original: Option<&str>,
        image: Option<&OutboundImage>,
    ) -> Receipt {
        let group = a.scope.audience == Audience::Group;
        let mut segments = Vec::new();
        if let Some(original) = original {
            segments.push(json!({"type":"reply","data":{"id":original}}));
        }
        if !a.text.is_empty() {
            segments.push(json!({"type":"text","data":{"text":a.text}}));
        }
        if let Some(img) = image {
            segments.push(json!({"type":"image","data":{"file":format!("base64://{}",STANDARD.encode(&img.content))}}));
        }
        let Ok(dest) = a.scope.conversation.parse::<i64>() else {
            return Receipt::Rejected("invalid conversation".into());
        };
        let key = if group { "group_id" } else { "user_id" };
        let body = json!({key:dest,"message":segments});
        match api(self.post(
            http,
            if group {
                "send_group_msg"
            } else {
                "send_private_msg"
            },
            body,
        )) {
            Ok(v) if v["status"] == "ok" && v["retcode"] == 0 => number(&v["data"]["message_id"])
                .map_or(Receipt::Unknown, |id| {
                    Receipt::Delivered(stamp(&a.scope, &id))
                }),
            Ok(v) if v["status"] == "failed" => {
                Receipt::Rejected("OneBot rejected the action".into())
            }
            _ => Receipt::Unknown,
        }
    }
}
