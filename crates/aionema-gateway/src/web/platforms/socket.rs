//! One forward OneBot v11 WebSocket session. The controller owns reconnection
//! and account checks. A timed-out send has an unknown outcome and is never retried.
use crate::HostError;
use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::mpsc as blocking, time::Duration};
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot, watch},
    time::{self, Instant, timeout, timeout_at},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, http::header, protocol::WebSocketConfig},
};
use uuid::Uuid;

const HANDSHAKE: Duration = Duration::from_secs(10);
const ACTION: Duration = Duration::from_secs(12);
const WRITE: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(20);
const MAX_MESSAGE: usize = 4 * 1024 * 1024; // Includes a 2 MiB image encoded as base64.
const EVENTS: usize = 16;
const QUEUED: usize = 8;
const IN_FLIGHT: usize = 16;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone)]
pub(super) struct Peer {
    commands: mpsc::Sender<Command>,
    stop: watch::Sender<bool>,
}

struct Command {
    echo: String,
    text: String,
    pending: Pending,
}

struct Pending {
    deadline: Instant,
    reply: Reply,
}

enum Reply {
    Blocking(blocking::SyncSender<Value>),
    Async(oneshot::Sender<Value>),
}

impl Pending {
    fn live(&self) -> bool {
        Instant::now() < self.deadline
            && !matches!(&self.reply, Reply::Async(sender) if sender.is_closed())
    }

    fn finish(self, payload: Value) {
        if self.live() {
            match self.reply {
                Reply::Blocking(tx) => {
                    let _ = tx.try_send(payload);
                }
                Reply::Async(tx) => {
                    let _ = tx.send(payload);
                }
            }
        }
    }
}

impl Peer {
    /// Called only from blocking platform workers, including the delivery handoff.
    pub fn call(&self, action: &str, params: Value) -> Result<Value, HostError> {
        let (tx, rx) = blocking::sync_channel(1);
        let deadline = Instant::now() + ACTION;
        self.enqueue(
            action,
            params,
            Pending {
                deadline,
                reply: Reply::Blocking(tx),
            },
        )?;
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| HostError::Platform)
    }

    /// Return the complete response, including explicit OneBot rejections.
    pub async fn request(&self, action: &str, params: Value) -> Result<Value, HostError> {
        self.request_until(action, params, Instant::now() + ACTION)
            .await
    }

    async fn request_until(
        &self,
        action: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, HostError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(
            action,
            params,
            Pending {
                deadline,
                reply: Reply::Async(tx),
            },
        )?;
        timeout_at(deadline, rx)
            .await
            .map_err(|_| HostError::Platform)?
            .map_err(|_| HostError::Platform)
    }

    fn enqueue(&self, action: &str, params: Value, pending: Pending) -> Result<(), HostError> {
        if self.is_closed() || action.is_empty() || action.len() > 128 || !params.is_object() {
            return Err(HostError::Platform);
        }
        let slot = self
            .commands
            .try_reserve()
            .map_err(|_| HostError::Platform)?;
        let echo = Uuid::new_v4().simple().to_string();
        let mut envelope = json!({"action":action,"echo":echo});
        envelope["params"] = params;
        let text = serde_json::to_string(&envelope).map_err(|_| HostError::Platform)?;
        if text.len() > MAX_MESSAGE || !pending.live() || self.is_closed() {
            return Err(HostError::Platform);
        }
        slot.send(Command {
            echo,
            text,
            pending,
        });
        Ok(())
    }

    pub fn close(&self) {
        self.stop.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.stop.borrow() || self.commands.is_closed()
    }
}

pub(super) async fn connect(
    endpoint: &str,
    token: &str,
) -> Result<(Peer, mpsc::Receiver<Value>), HostError> {
    open(endpoint, token, HEARTBEAT).await
}

async fn open(
    endpoint: &str,
    token: &str,
    heartbeat: Duration,
) -> Result<(Peer, mpsc::Receiver<Value>), HostError> {
    let mut url = Url::parse(endpoint).map_err(|_| HostError::Platform)?;
    if !matches!(url.scheme(), "ws" | "wss")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(HostError::Platform);
    }
    // Both authentication forms are used in deployed OneBot implementations.
    // Never propagate URLs, handshake failures or peer close reasons to logs.
    if !token.is_empty() {
        url.query_pairs_mut().append_pair("access_token", token);
    }
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| HostError::Platform)?;
    if !token.is_empty() {
        let mut value = header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| HostError::Platform)?;
        value.set_sensitive(true);
        request.headers_mut().insert(header::AUTHORIZATION, value);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
        .max_write_buffer_size(MAX_MESSAGE + 256 * 1024);
    // tokio-tungstenite performs one HTTP upgrade. Redirects fail the handshake.
    let (socket, _) = timeout(
        HANDSHAKE,
        connect_async_with_config(request, Some(config), true),
    )
    .await
    .map_err(|_| HostError::Platform)?
    .map_err(|_| HostError::Platform)?;
    let (commands, jobs) = mpsc::channel(QUEUED);
    let (events, incoming) = mpsc::channel(EVENTS);
    let (stop, closed) = watch::channel(false);
    tokio::spawn(session(socket, jobs, events, closed, heartbeat));
    Ok((Peer { commands, stop }, incoming))
}

// The session owns the only writer and all outstanding reply slots. Losing
// either endpoint drops pending and queued calls before the close handshake.
async fn session(
    mut socket: Socket,
    mut jobs: mpsc::Receiver<Command>,
    events: mpsc::Sender<Value>,
    mut stop: watch::Receiver<bool>,
    heartbeat: Duration,
) {
    let mut pending = HashMap::<String, Pending>::new();
    let mut ticks = time::interval_at(Instant::now() + heartbeat, heartbeat);
    ticks.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut ping: Option<Uuid> = None;
    loop {
        pending.retain(|_, slot| slot.live());
        let expiry = pending.values().map(|p| p.deadline).min();
        let mut command_deadline = None;
        let outgoing = tokio::select! {
            biased;
            _ = stop.changed() => break,
            _ = events.closed() => break,
            _ = time::sleep_until(expiry.unwrap_or_else(Instant::now)), if expiry.is_some() => continue,
            _ = ticks.tick() => {
                if ping.is_some() {
                    break;
                }
                let nonce = Uuid::new_v4();
                ping = Some(nonce);
                Some(Message::Ping(nonce.as_bytes().to_vec().into()))
            }
            job = jobs.recv(), if pending.len() < IN_FLIGHT => {
                let Some(job) = job else { break };
                if !job.pending.live() { continue; }
                command_deadline = Some(job.pending.deadline);
                pending.insert(job.echo, job.pending);
                Some(Message::Text(job.text.into()))
            }
            frame = socket.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    let Ok(payload @ Value::Object(_)) = serde_json::from_str(&text) else {
                        continue;
                    };
                    // Some adapters serialize an absent echo as null or "".
                    let echo = payload.get("echo").filter(|v| {
                        !v.is_null() && v.as_str().is_none_or(|id| !id.trim().is_empty())
                    });
                    if let Some(echo) = echo {
                        if let Some(reply) = echo.as_str().and_then(|id| pending.remove(id.trim())) {
                            reply.finish(payload);
                        }
                        // Unknown, late and duplicate replies are never events.
                    } else if events.try_send(payload).is_err() {
                        // Fail the session on overflow. Blocking here would stall
                        // responses to calls made by the event consumer itself.
                        break;
                    }
                    continue;
                }
                Some(Ok(Message::Ping(_))) => None, // Flush the automatically queued pong.
                Some(Ok(Message::Pong(data))) => {
                    if ping.is_some_and(|id| data.as_ref() == id.as_bytes()) {
                        ping = None;
                    }
                    continue;
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => continue,
            }
        };
        // A cancelled or timed-out write may have partially reached the peer.
        // Drop the socket directly so closing cannot flush a stale action.
        let write_limit = Instant::now() + WRITE;
        let until = command_deadline.map_or(write_limit, |d| d.min(write_limit));
        let write = async {
            match outgoing {
                Some(message) => socket.send(message).await,
                None => socket.flush().await,
            }
        };
        tokio::select! {
            biased;
            _ = stop.changed() => return,
            _ = events.closed() => return,
            result = timeout_at(until, write) => {
                if !matches!(result, Ok(Ok(()))) { return; }
            }
        }
    }
    drop(jobs);
    drop(pending);
    drop(events);
    let _ = timeout(Duration::from_secs(1), SinkExt::close(&mut socket)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{
        accept_hdr_async,
        tungstenite::{handshake::server, http},
    };

    type Adapter = WebSocketStream<TcpStream>;
    const WAIT: Duration = Duration::from_secs(3);

    async fn pair(auth: bool, heartbeat: Duration) -> (Peer, mpsc::Receiver<Value>, Adapter) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
        let token = if auth { "fixture+/=&" } else { "" };
        let accept = async {
            let (stream, _) = listener.accept().await.unwrap();
            accept_hdr_async(stream, |req: &server::Request, reply: server::Response| {
                let header = req.headers().get(header::AUTHORIZATION);
                if auth {
                    assert!(header.is_some_and(|h| h == "Bearer fixture+/=&"));
                    assert!(req.uri().query() == Some("access_token=fixture%2B%2F%3D%26"));
                } else {
                    assert!(header.is_none() && req.uri().query().is_none());
                }
                Ok(reply)
            })
            .await
            .unwrap()
        };
        let (connected, adapter) = timeout(WAIT, async {
            tokio::join!(open(&endpoint, token, heartbeat), accept)
        })
        .await
        .unwrap();
        let (peer, events) = connected.unwrap();
        (peer, events, adapter)
    }

    async fn read(ws: &mut Adapter) -> Value {
        let frame = timeout(WAIT, ws.next()).await.unwrap().unwrap().unwrap();
        let Message::Text(text) = frame else {
            panic!("expected an action")
        };
        serde_json::from_str(&text).unwrap()
    }

    async fn send(ws: &mut Adapter, payload: Value) {
        ws.send(Message::Text(payload.to_string().into()))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn correlates_blocking_and_async_calls_without_consuming_events() {
        let (peer, mut events, mut ws) = pair(true, HEARTBEAT).await;
        ws.send(Message::Ping(vec![7].into())).await.unwrap();
        let pong = timeout(WAIT, ws.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(pong, Message::Pong(vec![7].into()));
        let sender = peer.clone();
        let delivery = tokio::task::spawn_blocking(move || {
            sender.call(
                "send_group_msg",
                json!({"group_id":7,"message":"synthetic"}),
            )
        });
        let first = read(&mut ws).await;
        assert_eq!(first["action"], "send_group_msg");
        assert_eq!(first["params"]["message"], "synthetic");
        let probe = tokio::spawn(async move { peer.request("get_status", json!({})).await });
        let second = read(&mut ws).await;
        assert_eq!(second["action"], "get_status");
        assert_ne!(first["echo"], second["echo"]);
        assert_eq!(first["echo"].as_str().unwrap().len(), 32);

        let status =
            json!({"status":"ok","retcode":0,"data":{"online":true},"echo":second["echo"]});
        let failed = json!({"status":"failed","retcode":100,"data":null,"echo":first["echo"]});
        send(&mut ws, json!({"echo":"unknown","post_type":"message"})).await;
        send(&mut ws, status.clone()).await;
        send(&mut ws, status.clone()).await;
        let event =
            json!({"post_type":"notice","notice_type":"group_recall","message_id":19,"echo":null});
        send(&mut ws, event.clone()).await;
        send(&mut ws, failed.clone()).await;
        assert_eq!(timeout(WAIT, events.recv()).await.unwrap(), Some(event));
        assert_eq!(
            timeout(WAIT, probe).await.unwrap().unwrap().unwrap(),
            status
        );
        assert_eq!(
            timeout(WAIT, delivery).await.unwrap().unwrap().unwrap(),
            failed
        );
        assert!(timeout(WAIT, events.recv()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn timeout_does_not_retry_or_turn_a_late_response_into_an_event() {
        let (peer, mut events, mut ws) = pair(false, HEARTBEAT).await;
        let p = peer.clone();
        let lost = tokio::spawn(async move {
            p.request_until(
                "send_private_msg",
                json!({"user_id":7}),
                Instant::now() + Duration::from_millis(250),
            )
            .await
        });
        let original = read(&mut ws).await;
        assert!(timeout(WAIT, lost).await.unwrap().unwrap().is_err());
        send(
            &mut ws,
            json!({"echo":original["echo"],"status":"ok","retcode":0}),
        )
        .await;
        send(&mut ws, json!({"post_type":"meta_event"})).await;
        assert_eq!(
            timeout(WAIT, events.recv()).await.unwrap().unwrap()["post_type"],
            "meta_event"
        );
        let pending = tokio::spawn(async move { peer.request("get_login_info", json!({})).await });
        assert_eq!(read(&mut ws).await["action"], "get_login_info");
        drop(ws);
        assert!(timeout(WAIT, pending).await.unwrap().unwrap().is_err());
        assert!(timeout(WAIT, events.recv()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn explicit_close_cancels_waiters_and_dropping_either_endpoint_stops_the_session() {
        let (peer, mut events, mut ws) = pair(false, HEARTBEAT).await;
        let sender = peer.clone();
        let pending =
            tokio::task::spawn_blocking(move || sender.call("get_version_info", json!({})));
        read(&mut ws).await;
        peer.close();
        assert!(peer.is_closed());
        assert!(peer.request("get_status", json!({})).await.is_err());
        assert!(timeout(WAIT, pending).await.unwrap().unwrap().is_err());
        assert!(timeout(WAIT, events.recv()).await.unwrap().is_none());

        let (peer, events, _ws) = pair(false, HEARTBEAT).await;
        drop(events);
        timeout(WAIT, peer.commands.closed()).await.unwrap();
        assert!(peer.is_closed());

        let (peer, mut events, _ws) = pair(false, HEARTBEAT).await;
        drop(peer);
        assert!(timeout(WAIT, events.recv()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn missing_pong_or_saturated_event_receiver_closes_the_link() {
        let (peer, mut events, _silent) = pair(false, Duration::from_millis(100)).await;
        assert!(timeout(WAIT, events.recv()).await.unwrap().is_none());
        assert!(peer.is_closed());
        let (peer, mut events, mut ws) = pair(false, HEARTBEAT).await;
        for id in 0..=EVENTS {
            send(&mut ws, json!({"post_type":"message","message_id":id})).await;
        }
        timeout(WAIT, peer.commands.closed()).await.unwrap();
        for id in 0..EVENTS {
            assert_eq!(events.recv().await.unwrap()["message_id"], id);
        }
        assert!(events.recv().await.is_none());
    }

    #[tokio::test]
    async fn a_redirect_cannot_forward_the_credentials() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let destination = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
        let target = format!("ws://{}/", destination.local_addr().unwrap());
        let redirect = async {
            let (stream, _) = listener.accept().await.unwrap();
            let rejected = accept_hdr_async(stream, |_: &server::Request, _: server::Response| {
                Err(http::Response::builder()
                    .status(302)
                    .header(header::LOCATION, target)
                    .body(None)
                    .unwrap())
            })
            .await;
            assert!(rejected.is_err());
        };
        let (result, _) = timeout(WAIT, async {
            tokio::join!(connect(&endpoint, "synthetic-token"), redirect)
        })
        .await
        .unwrap();
        assert!(matches!(result, Err(HostError::Platform)));
        assert!(
            timeout(Duration::from_millis(60), destination.accept())
                .await
                .is_err()
        );
    }
}
