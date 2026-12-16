use super::*;
mod media;
mod notices;
use hmac::{Hmac, Mac};

pub(super) struct Onebot {
    id: Uuid,
    pub(super) groups: qq_ui::GroupNames,
    peer: Option<socket::Peer>,
    snowluma: bool,
    base: Option<Url>,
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
            id: Uuid::new_v4(),
            groups: Default::default(),
            peer: None,
            snowluma: false,
            base: Some(base),
            account,
            secret,
            token: var("AIONEMA_ONEBOT_ACCESS_TOKEN"),
            media_dir,
            origins,
        }))
    }
    pub(super) fn websocket(
        peer: socket::Peer,
        account: String,
        snowluma: bool,
        origins: Vec<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            groups: Default::default(),
            peer: Some(peer),
            account,
            snowluma,
            origins,
            base: None,
            secret: String::new(),
            token: None,
            media_dir: var("AIONEMA_ONEBOT_MEDIA_DIR")
                .and_then(|path| std::fs::canonicalize(path).ok()),
        }
    }
    pub(super) fn close(&self) {
        if let Some(peer) = &self.peer {
            peer.close()
        }
    }
    pub(super) fn ready(&self) -> bool {
        self.peer.as_ref().is_none_or(|p| !p.is_closed())
    }
    pub fn authenticate(&self, h: &HeaderMap, body: &[u8]) -> Result<(), HostError> {
        if self.peer.is_some() || self.secret.is_empty() {
            return Err(HostError::Forbidden);
        }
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
    pub(super) fn call(
        &self,
        http: &Client,
        method: &str,
        body: Value,
    ) -> Result<Value, HostError> {
        if let Some(peer) = &self.peer {
            return peer.call(method, body);
        }
        let mut req = http
            .post(endpoint(
                self.base.as_ref().ok_or(HostError::Platform)?,
                &[method],
            ))
            .json(&body);
        if let Some(k) = &self.token {
            req = req.bearer_auth(k);
        }
        if method == "get_image" {
            bounded_api(req, 4 * MAX_MEDIA.div_ceil(3) + 32 * 1024)
        } else {
            api(req)
        }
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
    pub fn recall(&self, app: &App, e: Value) -> Result<Json<Value>, HostError> {
        if number(&e["self_id"])? != self.account {
            return Err(HostError::Forbidden);
        }
        let scope = self.scope(&e, e["notice_type"] == "group_recall")?;
        if !app.platforms.current(&scope, self.id) {
            return Err(StoreError::Stale.into());
        }
        let mut ledger = app.ledger()?;
        let remote = number(e.get("message_id").unwrap_or(&e["msg_id"]))?;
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
        let changed = ledger.recall_chat(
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
        Ok(Json(
            json!({"accepted":true,"recalled":true,"duplicate":!changed}),
        ))
    }
    pub fn handle(
        &self,
        app: &App,
        e: Value,
        prior: sources::Arrival,
        policy: events::Policy,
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
        let mut faces = Vec::new();
        for seg in segments {
            let data = &seg["data"];
            match seg["type"].as_str() {
                Some("face" | "qqface") => {
                    if faces.len() < 32 {
                        if let Ok(face) = notices::face(data) {
                            faces.push(face);
                        }
                    }
                }
                Some("text") => text.push_str(data["text"].as_str().unwrap_or("")),
                Some("at") if number(&data["qq"]).ok().as_deref() == Some(&self.account) => {
                    addressed = true
                }
                Some("reply") => reply = Some((number(&data["id"])?, false)),
                Some(kind @ ("image" | "sticker" | "mface")) if image.is_none() => {
                    image = Some(media::segment(kind, data))
                }
                _ => {}
            }
        }
        if addressed && text.trim().is_empty() && image.is_none() && faces.is_empty() {
            text = format!("@{}", self.account);
        }
        let group = e["message_type"] == "group";
        let scope = self.scope(&e, group)?;
        if !connections::valid_account(&speaker) || !connections::valid_account(&scope.conversation)
        {
            return Err(HostError::Bad("invalid OneBot account or chat"));
        }
        let display = group
            .then(|| qq_ui::name(&e["sender"]["card"]))
            .flatten()
            .or_else(|| qq_ui::name(&e["sender"]["nickname"]))
            .unwrap_or_else(|| speaker.clone());
        let step = process(
            app,
            self,
            prior,
            Incoming {
                scope,
                id: number(&e["message_id"])?,
                speaker,
                display,
                text,
                at: e["time"].as_i64().and_then(|t| t.checked_mul(1000)),
                addressed,
                reply,
                image,
                interaction: (!faces.is_empty()).then_some(Interaction {
                    kind: InteractionKind::Face,
                    target: None,
                    subject_target: false,
                    duration_seconds: None,
                    emojis: faces,
                }),
            },
            policy,
        )?;
        if let turns::Step::Receive(incoming) = &step {
            if group && incoming.input.is_some() {
                if let Some(name) = qq_ui::name(&e["group_name"]) {
                    self.groups
                        .record(&incoming.scope, incoming.access.version, name);
                }
            }
        }
        Ok(step)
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
    fn id(&self) -> Uuid {
        self.id
    }
    fn image(&self, http: &Client, source: &InboundImage) -> Result<Option<ImageData>, HostError> {
        let InboundImage::Onebot {
            file,
            url,
            presentation,
        } = source
        else {
            return Err(HostError::Bad("invalid OneBot media"));
        };
        Ok(self
            .image_bytes(http, file, url.as_deref())
            .map(|content| ImageData {
                content,
                handle: presentation.map(PlatformMedia::Onebot),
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
            let mut data = json!({"file":format!("base64://{}",STANDARD.encode(&img.content))});
            if a.media
                .as_ref()
                .is_some_and(|m| m.presentation == Some(MediaPresentation::Sticker))
            {
                data["sub_type"] = json!(1);
            }
            segments.push(json!({"type":"image","data":data}));
        }
        let Ok(dest) = a.scope.conversation.parse::<i64>() else {
            return Receipt::Rejected("invalid conversation".into());
        };
        let key = if group { "group_id" } else { "user_id" };
        let body = json!({key:dest,"message":segments});
        match self.call(
            http,
            if group {
                "send_group_msg"
            } else {
                "send_private_msg"
            },
            body,
        ) {
            Ok(v) if v["status"] == "ok" && v["retcode"] == 0 => {
                let Ok(id) = number(&v["data"]["message_id"]) else {
                    return Receipt::Unknown;
                };
                if group && self.snowluma {
                    let Some(mid) = id.parse::<i64>().ok() else {
                        return Receipt::Unknown;
                    };
                    let Ok(check) = self.call(http, "get_msg", json!({"message_id":mid})) else {
                        return Receipt::Unknown;
                    };
                    let detail = &check["data"];
                    // A cached local echo can have a valid ID but no server sequence.
                    let seq = detail["message_seq"].as_i64();
                    if check["retcode"] != 0
                        || check["status"] != "ok"
                        || number(&detail["message_id"]).ok().as_ref() != Some(&id)
                        || number(&detail["group_id"]).ok().as_ref() != Some(&a.scope.conversation)
                        || !seq.is_some_and(|s| s > 0)
                    {
                        return Receipt::Unknown;
                    }
                }
                Receipt::Delivered(stamp(&a.scope, &id))
            }
            Ok(v) if v["status"] == "failed" => {
                Receipt::Rejected("OneBot rejected the action".into())
            }
            _ => Receipt::Unknown,
        }
    }
}
