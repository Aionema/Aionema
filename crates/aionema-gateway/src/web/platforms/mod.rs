//! Native platform edges. Credentials never cross into the life ledger or model context.

mod onebot;
mod telegram;
use super::*;
use aionema_runtime::ReplyRef;
use axum::body::Bytes;
use reqwest::{
    Url,
    blocking::{Client, RequestBuilder},
};
use std::{io::Read, time::Duration};

mod connections;
mod socket;
mod stream;
pub(super) use connections::{Platforms, controls};
use std::sync::Arc;
use uuid::Uuid;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}
fn base(raw: &str) -> Result<Url, HostError> {
    let url = Url::parse(raw).map_err(|_| HostError::Bad("invalid platform API base"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(HostError::Bad("invalid platform API base"));
    }
    Ok(url)
}
fn endpoint(base: &Url, parts: &[&str]) -> Url {
    let mut url = base.clone();
    url.path_segments_mut()
        .expect("HTTP base")
        .pop_if_empty()
        .extend(parts.iter().copied());
    url
}
fn number(v: &Value) -> Result<String, HostError> {
    if let Some(id) = v.as_i64() {
        return Ok(id.to_string());
    }
    v.as_str()
        .and_then(|s| s.parse::<i64>().ok())
        .map(|i| i.to_string())
        .ok_or(HostError::Bad("invalid platform identifier"))
}
fn client() -> Result<Client, HostError> {
    Client::builder()
        .user_agent(concat!("Aionema/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| HostError::Platform)
}
fn bytes(response: reqwest::blocking::Response, limit: usize) -> Result<Vec<u8>, HostError> {
    let mut out = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| HostError::Platform)?;
    if out.len() > limit {
        return Err(HostError::Bad("platform payload exceeds its limit"));
    }
    Ok(out)
}
fn api(req: RequestBuilder) -> Result<Value, HostError> {
    let r = req.send().map_err(|_| HostError::Platform)?;
    if !r.status().is_success() {
        return Err(HostError::Platform);
    }
    serde_json::from_slice(&bytes(r, 256 * 1024)?).map_err(|_| HostError::Platform)
}
fn stamp(scope: &Scope, id: &str) -> String {
    format!("{}/{}/{}", scope.platform, room_id(scope), id)
}

struct Incoming {
    scope: Scope,
    id: String,
    speaker: String,
    display: String,
    text: String,
    at: Option<i64>,
    addressed: bool,
    reply: Option<(String, bool)>,
    image: Option<InboundImage>,
}
enum InboundImage {
    Onebot { file: String, url: Option<String> },
    Telegram { kind: String, file_id: String },
}
struct ImageData {
    content: Vec<u8>,
    handle: Option<(String, String)>,
}
struct OutboundImage {
    mime: String,
    content: Vec<u8>,
    handle: Option<(String, String)>,
}
trait Driver: Send + Sync {
    fn id(&self) -> Uuid;
    fn image(&self, http: &Client, source: &InboundImage) -> Result<Option<ImageData>, HostError>;
    fn deliver(
        &self,
        http: &Client,
        a: &Action,
        original: Option<&str>,
        image: Option<&OutboundImage>,
    ) -> Receipt;
}
struct Disconnected;
impl Sender for Disconnected {
    fn send(&mut self, _: &Action) -> Receipt {
        Receipt::Rejected("connection changed".into())
    }
}
struct Deliver<'a> {
    platforms: &'a Platforms,
    driver: &'a dyn Driver,
    http: &'a Client,
    original: Option<&'a str>,
    image: Option<OutboundImage>,
}
impl Sender for Deliver<'_> {
    fn send(&mut self, a: &Action) -> Receipt {
        if !self.platforms.current(&a.scope, self.driver.id()) {
            return Receipt::Rejected("connection changed".into());
        }
        self.driver
            .deliver(self.http, a, self.original, self.image.as_ref())
    }
}
fn process(
    app: &App,
    driver: &impl Driver,
    prior: sources::Arrival,
    mut msg: Incoming,
) -> Result<turns::Step, HostError> {
    if !app.platforms.current(&msg.scope, driver.id()) {
        return Err(StoreError::Stale.into());
    }
    let mut ledger = app.ledger()?;
    let state = ledger.snapshot()?;
    if !state.grants().iter().any(|g| g.scope == msg.scope) {
        app.platforms.discover(&msg.scope, driver.id());
        return Ok(turns::Step::Complete(Json(
            json!({"accepted":false,"reason":"unregistered_scope"}),
        )));
    }
    if state.lifecycle() != Lifecycle::Active {
        return Ok(turns::Step::Complete(Json(
            json!({"accepted":false,"reason":"inactive"}),
        )));
    }
    let access = state.source_access(&msg.scope)?;
    if let Some(result) = sources::skip(access, prior) {
        return Ok(result);
    }
    let id = event_id(&msg.scope, &msg.id)?;
    let attachment_identity = msg.image.as_ref().map(|m| match m {
        InboundImage::Onebot { file, url } => (
            "onebot",
            if file.is_empty() {
                url.as_deref().unwrap_or("")
            } else {
                file.as_str()
            },
        ),
        InboundImage::Telegram { kind, file_id } => (kind.as_str(), file_id.as_str()),
    });
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            &msg.scope,
            &msg.id,
            &msg.speaker,
            &msg.text,
            msg.at,
            msg.addressed,
            &msg.reply,
            attachment_identity
        ))?)
    );
    let already_seen = ledger.seen_platform_message(&msg.scope, &id, &fingerprint)?;
    let media_status;
    if already_seen {
        media_status = "redelivery";
    } else {
        let (reply_to, reply_addressed) = if let Some((remote, upstream_subject)) = msg.reply {
            let snap = ledger.snapshot()?;
            let own = snap.receipt_event(&msg.scope, &stamp(&msg.scope, &remote));
            let to_subject = own.is_some() || upstream_subject;
            let incoming = event_id(&msg.scope, &remote)?;
            let event = own.or_else(|| {
                snap.event(&incoming)
                    .filter(|e| e.scope == msg.scope)
                    .map(|e| e.id.clone())
            });
            (
                Some(ReplyRef {
                    platform_message: remote,
                    event,
                    to_subject,
                }),
                to_subject,
            )
        } else {
            (None, false)
        };
        let image = msg
            .image
            .as_ref()
            .map(|m| driver.image(&client()?, m))
            .transpose()?
            .flatten();
        media_status = match (&msg.image, &image) {
            (None, _) => "none",
            (_, Some(_)) => "stored",
            _ => "unavailable",
        };
        if msg.text.trim().is_empty() && image.is_none() {
            if msg.image.is_none() {
                return Ok(turns::Step::Complete(Json(
                    json!({"accepted":false,"reason":"unsupported_content"}),
                )));
            }
            msg.text = "[unavailable image]".into();
        }
        let source_request = matches!(msg.text.trim(), "/source" | "/源码");
        let (attachment, platform_media) = image
            .map(|m| (Some(m.content), m.handle))
            .unwrap_or_default();
        let listeners = if access.mode == Mode::Active {
            plugins::Batch::incoming(app, &ledger)
        } else {
            plugins::Batch::default()
        };
        if !app.platforms.current(&msg.scope, driver.id()) {
            return Err(StoreError::Stale.into());
        }
        let inserted = ledger.receive_chat_at_version(
            ChatInput {
                id: id.clone(),
                scope: msg.scope.clone(),
                speaker: msg.speaker,
                display: msg.display,
                text: msg.text,
                addressed: msg.addressed
                    || reply_addressed
                    || source_request
                    || msg.scope.audience == Audience::Direct,
                platform_time: msg.at,
                attachment,
                platform_media,
                reply_to,
                platform_fingerprint: Some(fingerprint.clone()),
            },
            access.version,
            &WallClock,
        );
        let inserted = match inserted {
            Err(StoreError::Stale) => {
                return Ok(turns::Step::Complete(sources::ignored("source_changed")));
            }
            other => other?,
        };
        listeners.observed(app, &ledger, &id, inserted);
    }
    turns::plan(
        app,
        &mut ledger,
        msg.scope,
        id,
        turns::Target::Platform {
            connection: driver.id(),
            remote: msg.id,
            media: media_status,
        },
    )
}

pub(super) fn deliver(
    app: &App,
    ledger: &mut Ledger,
    action: &Action,
    original: Option<&str>,
) -> Result<Option<DeliveryStatus>, HostError> {
    deliver_on(app, ledger, action, original, None)
}

pub(super) fn deliver_on(
    app: &App,
    ledger: &mut Ledger,
    action: &Action,
    original: Option<&str>,
    expected: Option<Uuid>,
) -> Result<Option<DeliveryStatus>, HostError> {
    let Some(driver) = app
        .platforms
        .driver(&action.scope)
        .filter(|d| expected.is_none_or(|id| id == d.id()))
    else {
        return handoff(app, ledger, &action.question, &mut Disconnected);
    };
    let data = if let Some(media) = &action.media {
        let (mime, content) = ledger
            .chat_media(&action.scope, &media.digest)?
            .ok_or(HostError::NotFound)?;
        Some(OutboundImage {
            mime,
            content,
            // An equal digest in a previous platform upload need not be the
            // same kind of attachment. Send the actual plugin bytes.
            handle: if ledger
                .snapshot()?
                .trace()
                .iter()
                .rev()
                .any(|row| row.event == action.question && row.plugin_image.is_some())
            {
                None
            } else {
                ledger.platform_media(&action.scope, &media.digest)?
            },
        })
    } else {
        None
    };
    let http = client()?;
    handoff(
        app,
        ledger,
        &action.question,
        &mut Deliver {
            platforms: &app.platforms,
            driver: driver.as_ref(),
            http: &http,
            original,
            image: data,
        },
    )
}

async fn qq(
    State(app): State<App>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, HostError> {
    let Some(connections::Link::Qq(d)) = app.platforms.callback(connections::Kind::Onebot) else {
        return Err(HostError::Forbidden);
    };
    d.authenticate(&headers, &body)?;
    let event: Value =
        serde_json::from_slice(&body).map_err(|_| HostError::Bad("invalid OneBot event"))?;
    incoming_qq(app, d, event).await
}

async fn incoming_qq(
    app: App,
    d: Arc<onebot::Onebot>,
    event: Value,
) -> Result<Json<Value>, HostError> {
    if !app.platforms.event(connections::Kind::Onebot, d.id()) {
        return Err(StoreError::Stale.into());
    }
    // Process a withdrawal immediately if it can invalidate an in-flight
    // request. Otherwise recheck after any initial observation has committed.
    if onebot::Onebot::is_recall(&event) {
        let host = app.clone();
        let recall = event.clone();
        let driver = d.clone();
        let result = blocking(move || driver.recall(&host, recall)).await?;
        if result.0["reason"] != "unobserved_message" {
            return Ok(result);
        }
        let turn = app.serial.clone().lock_owned().await;
        return blocking(move || {
            let _turn = turn;
            d.recall(&app, event)
        })
        .await;
    }
    let room = if event["post_type"] == "message"
        && matches!(event["message_type"].as_str(), Some("group" | "private"))
    {
        Some(room_id(&d.scope(&event, event["message_type"] == "group")?))
    } else {
        None
    };
    turns::run(app, room, move |app, prior| d.handle(app, event, prior)).await
}

async fn tg(
    State(app): State<App>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, HostError> {
    let Some(connections::Link::Tg(d)) = app.platforms.callback(connections::Kind::Telegram) else {
        return Err(HostError::Forbidden);
    };
    d.authenticate(&headers)?;
    let update: Value =
        serde_json::from_slice(&body).map_err(|_| HostError::Bad("invalid Telegram update"))?;
    incoming_tg(app, d, update).await
}
async fn incoming_tg(
    app: App,
    d: Arc<telegram::Telegram>,
    update: Value,
) -> Result<Json<Value>, HostError> {
    if !app.platforms.event(connections::Kind::Telegram, d.id()) {
        return Err(StoreError::Stale.into());
    }
    let Some(event) = d.incoming(&update)? else {
        return Ok(Json(json!({"accepted":false,"reason":"ignored_update"})));
    };
    turns::run(app, Some(room_id(&event.scope)), move |app, prior| {
        process(app, d.as_ref(), prior, event)
    })
    .await
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/platforms/onebot", post(qq))
        .route("/platforms/telegram", post(tg))
}
