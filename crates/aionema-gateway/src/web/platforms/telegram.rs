use super::*;
use reqwest::blocking::multipart::{Form, Part};

pub(super) struct Telegram {
    id: Uuid,
    base: Url,
    token: String,
    secret: String,
    pub(super) account: String,
    username: Option<String>,
}
impl Telegram {
    pub fn environment() -> Result<Option<Self>, HostError> {
        let Some(token) = var("AIONEMA_TELEGRAM_BOT_TOKEN") else {
            return Ok(None);
        };
        let (account, key) = token
            .split_once(':')
            .ok_or(HostError::Bad("invalid Telegram bot token format"))?;
        if account.parse::<u64>().is_err() || key.is_empty() {
            return Err(HostError::Bad("invalid Telegram bot token format"));
        }
        let secret = var("AIONEMA_TELEGRAM_WEBHOOK_SECRET")
            .ok_or(HostError::Bad("Telegram webhook secret is required"))?;
        if secret.len() > 256
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(HostError::Bad("invalid Telegram webhook secret format"));
        }
        let base = base(
            var("AIONEMA_TELEGRAM_API_BASE")
                .as_deref()
                .unwrap_or("https://api.telegram.org"),
        )?;
        Ok(Some(Self {
            id: Uuid::new_v4(),
            base,
            account: account.into(),
            username: var("AIONEMA_TELEGRAM_USERNAME")
                .map(|s| s.trim_start_matches('@').to_lowercase()),
            token,
            secret,
        }))
    }
    pub(super) fn polling(
        base: Url,
        token: String,
        account: String,
        username: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            base,
            token,
            account,
            username,
            secret: String::new(),
        }
    }
    pub fn authenticate(&self, h: &HeaderMap) -> Result<(), HostError> {
        if self.secret.is_empty() {
            return Err(HostError::Forbidden);
        }
        let actual = h
            .get("x-telegram-bot-api-secret-token")
            .and_then(|v| v.to_str().ok())
            .ok_or(HostError::Unauthorized)?;
        if !bool::from(
            Sha256::digest(actual.as_bytes()).ct_eq(&Sha256::digest(self.secret.as_bytes())),
        ) {
            return Err(HostError::Unauthorized);
        }
        Ok(())
    }
    pub(super) fn method(&self, method: &str) -> Url {
        endpoint(&self.base, &[&format!("bot{}", self.token), method])
    }
    fn mentioned(&self, m: &Value, text: &str) -> bool {
        let units: Vec<_> = text.encode_utf16().collect();
        let entities = m["entities"]
            .as_array()
            .or_else(|| m["caption_entities"].as_array());
        entities.into_iter().flatten().any(|e| {
            if e["type"] == "text_mention" {
                return number(&e["user"]["id"]).ok().as_ref() == Some(&self.account);
            }
            if e["type"] != "mention" {
                return false;
            }
            let bounds = e["offset"]
                .as_u64()
                .zip(e["length"].as_u64())
                .and_then(|(a, n)| {
                    Some(usize::try_from(a).ok()?..usize::try_from(a.checked_add(n)?).ok()?)
                });
            let handle = bounds
                .and_then(|r| units.get(r))
                .and_then(|v| String::from_utf16(v).ok());
            handle
                .zip(self.username.as_ref())
                .is_some_and(|(h, name)| h.trim_start_matches('@').eq_ignore_ascii_case(name))
        })
    }
    pub fn incoming(&self, u: &Value) -> Result<Option<Incoming>, HostError> {
        let m = &u["message"];
        if m.is_null() || m["from"].is_null() || m["from"]["is_bot"] == true {
            return Ok(None);
        }
        let audience = match m["chat"]["type"].as_str() {
            Some("private") => Audience::Direct,
            Some("group" | "supergroup") => Audience::Group,
            _ => return Ok(None),
        };
        let scope = Scope {
            platform: "telegram".into(),
            account: self.account.clone(),
            audience,
            conversation: number(&m["chat"]["id"])?,
            topic: m.get("message_thread_id").map(number).transpose()?,
        };
        let speaker = number(&m["from"]["id"])?;
        let display = [
            m["from"]["first_name"].as_str(),
            m["from"]["last_name"].as_str(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        let mut text = m["text"]
            .as_str()
            .or_else(|| m["caption"].as_str())
            .unwrap_or("")
            .to_owned();
        let image = if let Some(id) = m["sticker"]["file_id"].as_str() {
            if text.is_empty() {
                text = m["sticker"]["emoji"].as_str().unwrap_or("表情包").into();
            }
            let supported = m["sticker"]["is_animated"] != true
                && m["sticker"]["is_video"] != true
                && m["sticker"]["file_size"]
                    .as_u64()
                    .is_none_or(|n| n <= MAX_MEDIA as u64);
            Some(InboundImage::Telegram {
                kind: if supported { "sticker" } else { "unsupported" }.into(),
                file_id: id.into(),
            })
        } else {
            m["photo"]
                .as_array()
                .and_then(|photos| {
                    photos.iter().rev().find(|p| {
                        p["file_size"]
                            .as_u64()
                            .is_none_or(|n| n <= MAX_MEDIA as u64)
                    })
                })
                .and_then(|p| p["file_id"].as_str())
                .map(|id| InboundImage::Telegram {
                    kind: "photo".into(),
                    file_id: id.into(),
                })
        };
        let reply = if m["reply_to_message"].is_null()
            || m["reply_to_message"]["chat"]
                .get("id")
                .is_some_and(|id| number(id).ok().as_deref() != Some(&scope.conversation))
        {
            None
        } else {
            Some((
                number(&m["reply_to_message"]["message_id"])?,
                number(&m["reply_to_message"]["from"]["id"]).ok().as_ref() == Some(&self.account),
            ))
        };
        Ok(Some(Incoming {
            interaction: None,
            scope,
            id: number(&m["message_id"])?,
            display: if display.trim().is_empty() {
                speaker.clone()
            } else {
                display
            },
            speaker,
            at: m["date"].as_i64().and_then(|t| t.checked_mul(1000)),
            addressed: self.mentioned(m, &text),
            text,
            reply,
            image,
        }))
    }

    fn result(&self, req: RequestBuilder, scope: &Scope) -> Receipt {
        let Ok(res) = req.send() else {
            return Receipt::Unknown;
        };
        let status = res.status();
        let Ok(payload) = bytes(res, 256 * 1024) else {
            return Receipt::Unknown;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&payload) else {
            return Receipt::Unknown;
        };
        if status.is_success() && v["ok"] == true {
            if v["result"]["chat"]
                .get("id")
                .is_some_and(|id| number(id).ok().as_deref() != Some(&scope.conversation))
            {
                return Receipt::Unknown;
            }
            return v["result"]["message_id"]
                .as_i64()
                .filter(|id| *id > 0)
                .map_or(Receipt::Unknown, |id| {
                    Receipt::Delivered(stamp(scope, &id.to_string()))
                });
        }
        if status.is_client_error() && v["ok"] == false {
            return Receipt::Rejected(format!(
                "Telegram rejected the action (HTTP {})",
                status.as_u16()
            ));
        }
        Receipt::Unknown
    }
}
impl Driver for Telegram {
    fn id(&self) -> Uuid {
        self.id
    }
    fn image(&self, http: &Client, source: &InboundImage) -> Result<Option<ImageData>, HostError> {
        let InboundImage::Telegram { kind, file_id } = source else {
            return Err(HostError::Bad("invalid Telegram media"));
        };
        if kind == "unsupported" {
            return Ok(None);
        }
        let f = api(http
            .post(self.method("getFile"))
            .json(&json!({"file_id":file_id})))?;
        if f["ok"] != true
            || f["result"]["file_size"]
                .as_u64()
                .is_some_and(|b| b > MAX_MEDIA as u64)
        {
            return Ok(None);
        }
        let Some(path) = f["result"]["file_path"].as_str() else {
            return Ok(None);
        };
        let parts: Vec<_> = path.split('/').collect();
        if parts
            .iter()
            .any(|s| s.is_empty() || *s == "." || *s == ".." || s.contains('\\'))
        {
            return Err(HostError::Bad("invalid Telegram media path"));
        }
        let mut url = endpoint(&self.base, &["file", &format!("bot{}", self.token)]);
        url.path_segments_mut().expect("HTTP base").extend(parts);
        let res = http.get(url).send().map_err(|_| HostError::Platform)?;
        if !res.status().is_success() {
            return Err(HostError::Platform);
        }
        Ok(Some(ImageData {
            content: bytes(res, MAX_MEDIA)?,
            handle: Some(PlatformMedia::Telegram {
                kind: kind.clone(),
                handle: file_id.clone(),
            }),
        }))
    }

    fn deliver(
        &self,
        http: &Client,
        a: &Action,
        original: Option<&str>,
        image: Option<&OutboundImage>,
    ) -> Receipt {
        let Ok(chat) = a.scope.conversation.parse::<i64>() else {
            return Receipt::Rejected("invalid conversation".into());
        };
        let Ok(message) = original.map(str::parse::<i64>).transpose() else {
            return Receipt::Rejected("invalid reply target".into());
        };
        let thread = match a.scope.topic.as_ref().map(|t| t.parse::<i64>()).transpose() {
            Ok(t) => t,
            Err(_) => return Receipt::Rejected("invalid Telegram topic".into()),
        };
        let payload = |mut v: Value| {
            if let Some(id) = message {
                v["reply_parameters"] = json!({"message_id":id});
            }
            if let Some(t) = thread {
                v["message_thread_id"] = json!(t);
            }
            v
        };

        let Some(img) = image else {
            if a.text.encode_utf16().count() > 4096 {
                return Receipt::Rejected("message exceeds Telegram text limit".into());
            }
            let body = json!({"chat_id":chat,"text":a.text});
            return self.result(
                http.post(self.method("sendMessage")).json(&payload(body)),
                &a.scope,
            );
        };
        if a.text.encode_utf16().count() > 1024 {
            return Receipt::Rejected("caption exceeds Telegram limit".into());
        }
        if let Some((kind, id)) = &img.handle {
            if kind == "sticker" && a.text.is_empty() {
                return self.result(
                    http.post(self.method("sendSticker"))
                        .json(&payload(json!({"chat_id":chat,"sticker":id}))),
                    &a.scope,
                );
            }
            if kind == "photo" {
                return self.result(
                    http.post(self.method("sendPhoto")).json(&payload(
                        json!({"chat_id":chat,"photo":id,"caption":a.text}),
                    )),
                    &a.scope,
                );
            }
        }
        let (method, field, filename) = match img.mime.as_str() {
            "image/png" => ("sendPhoto", "photo", "image.png"),
            "image/jpeg" => ("sendPhoto", "photo", "image.jpg"),
            "image/gif" => ("sendAnimation", "animation", "image.gif"),
            _ => ("sendDocument", "document", "image.webp"),
        };
        let Ok(part) = Part::bytes(img.content.clone())
            .file_name(filename)
            .mime_str(&img.mime)
        else {
            return Receipt::Rejected("unsupported media type".into());
        };
        let form = Form::new()
            .text("chat_id", chat.to_string())
            .text("caption", a.text.clone())
            .part(field, part);
        let form = if let Some(id) = message {
            form.text("reply_parameters", json!({"message_id":id}).to_string())
        } else {
            form
        };
        let form = if let Some(t) = thread {
            form.text("message_thread_id", t.to_string())
        } else {
            form
        };
        self.result(http.post(self.method(method)).multipart(form), &a.scope)
    }
}
