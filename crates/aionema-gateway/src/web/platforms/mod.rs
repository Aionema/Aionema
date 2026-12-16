//! Native platform edges. Credentials never cross into the life ledger or model context.

mod events;
pub(super) use events::{Permit, Pin};
mod onebot;
mod qq_ui;
pub(super) use qq_ui::{console_rooms, qq_controls};
mod reply_target;
mod telegram;
use super::*;
use aionema_runtime::{
    Interaction, InteractionKind, MediaPresentation, Reaction, ReplyRef, store::chat::PlatformMedia,
};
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
    bounded_api(req, 256 * 1024)
}
fn bounded_api(req: RequestBuilder, limit: usize) -> Result<Value, HostError> {
    let r = req.send().map_err(|_| HostError::Platform)?;
    if !r.status().is_success() {
        return Err(HostError::Platform);
    }
    serde_json::from_slice(&bytes(r, limit)?).map_err(|_| HostError::Platform)
}
fn stamp(scope: &Scope, id: &str) -> String {
    format!("{}/{}/{}", scope.platform, room_id(scope), id)
}

struct Incoming {
    interaction: Option<Interaction>,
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
    Onebot {
        file: String,
        url: Option<String>,
        presentation: Option<MediaPresentation>,
    },
    Telegram {
        kind: String,
        file_id: String,
    },
}
struct ImageData {
    content: Vec<u8>,
    handle: Option<PlatformMedia>,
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
        if !self.platforms.may_speak(a) {
            return Receipt::Rejected("QQ account muted or event permission changed".into());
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
    policy: events::Policy,
) -> Result<turns::Step, HostError> {
    if !app.platforms.current(&msg.scope, driver.id()) {
        return Err(StoreError::Stale.into());
    }
    let mut ledger = app.ledger()?;
    let state = ledger.snapshot()?;
    if state.lifecycle() != Lifecycle::Active {
        return Ok(turns::Step::Complete(sources::ignored("inactive")));
    }
    let id = event_id(&msg.scope, &msg.id)?;
    let notice = msg.interaction.as_ref().is_some_and(Interaction::notice);
    let known = state.grants().iter().any(|g| g.scope == msg.scope);
    let inbox = msg.scope.platform == "onebot" && !notice;
    let access = if known {
        state.source_access(&msg.scope)?
    } else if inbox && !matches!(prior, sources::Arrival::Registered(_)) {
        // Never create a room for an empty/filtered event or for an invalid
        // source. Authentication and echo suppression precede this step.
        let face = msg
            .interaction
            .as_ref()
            .is_some_and(|i| policy.permit(i.kind).is_some());
        if (msg.text.trim().is_empty() && msg.image.is_none() && !face)
            || msg.text.len() > 16 * 1024
        {
            return Ok(turns::Step::Complete(sources::ignored(
                "unsupported_content",
            )));
        }
        ledger.register_qq_inbox(state.birth().life_id, &msg.scope, &WallClock)?
    } else {
        app.platforms.discover(&msg.scope, driver.id());
        return Ok(turns::Step::Complete(sources::ignored(
            "unregistered_scope",
        )));
    };
    // Two first messages can both arrive before their FIFO slot opens.
    // Pin both to the initial receive-only grant. Never borrow a later
    // activation or a disabled-then-reopened source on an in-flight request.
    let prior = if inbox && (!known || matches!(prior, sources::Arrival::Unknown)) {
        sources::Arrival::Registered(Access {
            mode: Mode::ReceiveOnly,
            version: 1,
        })
    } else {
        prior
    };
    if let Some(result) = sources::skip(access, prior) {
        return Ok(result);
    }
    let permit = msg
        .interaction
        .as_ref()
        .and_then(|i| policy.permit(i.kind))
        .filter(|value| app.platforms.permits(&msg.scope, Some(*value)));
    if notice && permit.is_none() {
        return Ok(turns::Step::Complete(sources::ignored("event_disabled")));
    }
    let attachment_identity = msg.image.as_ref().map(|m| match m {
        InboundImage::Onebot { file, url, .. } => (
            "onebot",
            if file.is_empty() {
                url.as_deref().unwrap_or("")
            } else {
                file.as_str()
            },
        ),
        InboundImage::Telegram { kind, file_id } => (kind.as_str(), file_id.as_str()),
    });
    // Keep the historical digest for messages without an interaction.
    // Bind face metadata even when filtered out of the visible text so a
    // redelivery under different forwarding settings never reopens a turn.
    let fields = (
        &msg.scope,
        &msg.id,
        &msg.speaker,
        &msg.text,
        msg.at,
        msg.addressed,
        &msg.reply,
        attachment_identity,
    );
    let wire = match &msg.interaction {
        Some(value) => serde_json::to_vec(&(fields, value))?,
        None => serde_json::to_vec(&fields)?,
    };
    let fingerprint = format!("{:x}", Sha256::digest(wire));
    if permit.is_none() {
        msg.interaction = None;
    }
    let already_seen = ledger.seen_platform_message(&msg.scope, &id, &fingerprint)?;
    let media_status;
    let mut input = None;
    if already_seen {
        if state.queued_reply(&id)
            && state.event(&id).is_some_and(|e| {
                matches!(
                    &e.kind,
                    aionema_runtime::EventKind::Message {
                        interaction: Some(_),
                        ..
                    }
                )
            })
        {
            // Only the original request retained the version of the event
            // permit. A retry must not claim its draft after a policy change.
            return Ok(turns::Step::Complete(Json(json!({
                "accepted":true,"event":id,"media":"redelivery","status":null,"waiting":true
            }))));
        }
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
            if let Some(action) = msg
                .interaction
                .as_mut()
                .filter(|v| v.kind == InteractionKind::Reaction)
            {
                let Some(event_id) = event.as_deref() else {
                    return Ok(turns::Step::Complete(sources::ignored(
                        "unknown_reaction_source",
                    )));
                };
                if !snap.can_receive_quote(
                    &msg.scope,
                    &aionema_runtime::LineRef {
                        event: event_id.to_owned(),
                        from_subject: to_subject,
                    },
                ) {
                    return Ok(turns::Step::Complete(sources::ignored(
                        "unknown_reaction_source",
                    )));
                }
                let author = if to_subject {
                    msg.scope.account.as_str()
                } else {
                    &snap.event(event_id).ok_or(StoreError::Stale)?.speaker
                };
                if action.target.as_deref().is_some_and(|id| id != author) {
                    return Err(HostError::Forbidden);
                }
                action.subject_target = to_subject;
                action.target = Some(author.into());
            }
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
        if msg.text.trim().is_empty() && image.is_none() && msg.interaction.is_none() {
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
        if !app.platforms.current(&msg.scope, driver.id()) {
            return Err(StoreError::Stale.into());
        }
        input = Some(ChatInput {
            interaction: msg.interaction,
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
            platform_fingerprint: Some(fingerprint),
        });
    }
    let target = turns::Target::Platform {
        connection: driver.id(),
        remote: if notice { String::new() } else { msg.id },
        media: media_status,
        permit,
    };
    Ok(match input {
        Some(input) => turns::Step::receive(ledger, input, access, target),
        None => turns::Step::duplicate(ledger, msg.scope, id, access, target),
    })
}

pub(super) fn current(app: &App, scope: &Scope, id: Uuid) -> bool {
    app.platforms.current(scope, id)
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
    let resolved;
    let original = match &action.reply_to {
        aionema_runtime::ReplyTarget::Default => original,
        aionema_runtime::ReplyTarget::None => None,
        aionema_runtime::ReplyTarget::Line(target) => {
            let Some(id) = reply_target::resolve(&ledger.snapshot()?, action, target) else {
                return handoff(
                    app,
                    ledger,
                    &action.question,
                    &mut reply_target::Unavailable,
                );
            };
            resolved = id;
            Some(resolved.as_str())
        }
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

type Inbound = futures_util::future::BoxFuture<'static, Result<Json<Value>, HostError>>;

fn incoming_qq(app: App, d: Arc<onebot::Onebot>, event: Value) -> Inbound {
    if !app.platforms.event(connections::Kind::Onebot, d.id()) {
        return Box::pin(std::future::ready(Err(StoreError::Stale.into())));
    }
    let policy = app.platforms.policy(&d.account);
    if event["post_type"] == "notice" {
        return match d.notice(&event) {
            Ok(Some(msg)) => incoming_notice(app, d, msg, event, policy),
            Ok(None) => Box::pin(std::future::ready(Ok(sources::ignored("ignored_event")))),
            Err(error) => Box::pin(std::future::ready(Err(error))),
        };
    }
    let room = if event["post_type"] == "message"
        && matches!(event["message_type"].as_str(), Some("group" | "private"))
    {
        match d.scope(&event, event["message_type"] == "group") {
            Ok(scope) => Some(room_id(&scope)),
            Err(error) => return Box::pin(std::future::ready(Err(error))),
        }
    } else {
        None
    };
    Box::pin(turns::run(
        app,
        room,
        turns::Origin::Platform(d.id()),
        move |app, prior| d.handle(app, event, prior, policy),
    ))
}

fn incoming_notice(
    app: App,
    d: Arc<onebot::Onebot>,
    msg: Incoming,
    event: Value,
    policy: events::Policy,
) -> Inbound {
    let interaction = msg.interaction.as_ref().expect("parsed notice");
    let recall = interaction.kind == InteractionKind::Recall;
    let mute = interaction
        .duration_seconds
        .filter(|_| interaction.subject_target);
    let eligible = !msg.speaker.is_empty()
        && msg.speaker != d.account
        && policy.permit(interaction.kind).is_some();
    let room = Some(room_id(&msg.scope));
    if !recall && mute.is_none() {
        if !eligible {
            return Box::pin(std::future::ready(Ok(sources::ignored("event_disabled"))));
        }
        return Box::pin(turns::run(
            app,
            room,
            turns::Origin::Platform(d.id()),
            move |app, prior| process(app, d.as_ref(), prior, msg, policy),
        ));
    }

    // Revocation and a ban against the connected account must be able to
    // interrupt a turn already inside a provider. Their optional planner
    // notification still passes through the same admission checks.
    Box::pin(async move {
        let host = app.clone();
        let driver = d.clone();
        let raw = event.clone();
        let scope = msg.scope.clone();
        let at = msg.at;
        let id = msg.id.clone();
        let (governed, arrival) = tokio::join!(
            blocking(move || {
                if let Some(seconds) = mute {
                    let changed = events::silence(&host, driver.id(), &scope, at, seconds, &id)?;
                    Ok(Json(
                        json!({"accepted":changed,"restricted":seconds>0 && changed}),
                    ))
                } else {
                    driver.recall(&host, raw)
                }
            }),
            sources::arrival(life_path(&app.data), room.clone().filter(|_| eligible))
        );
        let mut status = governed?;
        if recall && status.0["reason"] == "unobserved_message" {
            let driver = d.clone();
            status = turns::run(
                app.clone(),
                None,
                turns::Origin::Platform(d.id()),
                move |app, _| driver.recall(app, event).map(turns::Step::Complete),
            )
            .await?;
        }
        if !eligible || status.0["accepted"] != true || status.0["duplicate"] == true {
            return Ok(status);
        }
        let prior = arrival?;
        let mut result = turns::run(app, room, turns::Origin::Platform(d.id()), move |app, _| {
            process(app, d.as_ref(), prior, msg, policy)
        })
        .await?;
        if recall {
            result.0["recalled"] = json!(true);
        }
        Ok(result)
    })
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
// Reserve the FIFO position in poll order, before returning the future.
fn incoming_tg(app: App, d: Arc<telegram::Telegram>, update: Value) -> Inbound {
    if !app.platforms.event(connections::Kind::Telegram, d.id()) {
        return Box::pin(std::future::ready(Err(StoreError::Stale.into())));
    }
    match d.incoming(&update) {
        Err(error) => Box::pin(std::future::ready(Err(error))),
        Ok(None) => Box::pin(std::future::ready(Ok(Json(
            json!({"accepted":false,"reason":"ignored_update"}),
        )))),
        Ok(Some(event)) => Box::pin(turns::run(
            app,
            Some(room_id(&event.scope)),
            turns::Origin::Platform(d.id()),
            move |app, prior| process(app, d.as_ref(), prior, event, events::Policy::default()),
        )),
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/platforms/onebot", post(qq))
        .route("/platforms/telegram", post(tg))
}
