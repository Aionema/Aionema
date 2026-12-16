//! Opt-in, bounded diagnostics for one synchronous host operation.
//! The caller owns authorization and retention. No collector persists data.
mod redact;
#[cfg(test)]
mod tests;

use super::{ApiModel, ProviderError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;
use std::io::Read;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

const MAX_CALLS: usize = 128;
const MAX_BODIES: usize = 16 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct Call {
    pub role: String,
    pub provider: String,
    pub model: String,
    pub status: Option<u16>,
    pub duration_ms: u64,
    pub ok: bool,
    pub reason: Option<String>,
    pub request: Option<String>,
    pub response: Option<String>,
}

impl Call {
    fn mark(&mut self, code: &str) {
        if let Some(reason) = self.reason.as_mut() {
            reason.push(',');
            reason.push_str(code);
        } else {
            self.reason = Some(code.to_owned());
        }
    }
}

struct State {
    bodies: bool,
    remaining: usize,
    slots: Vec<Option<Call>>,
    overflow: bool,
    closed: bool,
}

/// An explicit, short-lived handle for a worker belonging to this operation.
/// Clones do not extend the capture lifetime or inherit a future capture.
#[derive(Clone, Default)]
pub struct Collector(Option<Weak<Mutex<State>>>);
thread_local! {
    static CURRENT:RefCell<Collector>=const { RefCell::new(Collector(None)) };
}

pub fn collector() -> Collector {
    CURRENT.with_borrow(Clone::clone)
}

struct Restore(Collector);
impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.replace(std::mem::take(&mut self.0));
    }
}

impl Collector {
    /// Enter this scope, even when it is inactive, and restore the calling
    /// thread's previous scope on return or panic.
    pub fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        let _restore = Restore(CURRENT.replace(self.clone()));
        f()
    }
}

/// Return completed calls in start order. Join any workers inside the closure.
/// byte_limit bounds the combined UTF-8 request and response strings. A
/// separate fixed call limit bounds metadata even in metadata-only mode.
pub fn capture<T>(bodies: bool, byte_limit: usize, f: impl FnOnce() -> T) -> (T, Vec<Call>) {
    let state = Arc::new(Mutex::new(State {
        bodies,
        remaining: byte_limit.min(MAX_BODIES),
        slots: Vec::new(),
        overflow: false,
        closed: false,
    }));
    let result = Collector(Some(Arc::downgrade(&state))).run(f);
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    state.closed = true;
    let mut calls: Vec<_> = std::mem::take(&mut state.slots)
        .into_iter()
        .flatten()
        .collect();
    if let Some(last) = calls.last_mut().filter(|_| state.overflow) {
        last.mark("call_limit");
    }
    (result, calls)
}

struct Ticket {
    state: Weak<Mutex<State>>,
    index: usize,
    room: usize,
    start: Instant,
}

impl Ticket {
    fn start() -> Option<Self> {
        let handle = collector().0?;
        let owner = handle.upgrade()?;
        let mut state = owner.lock().ok()?;
        if state.closed {
            return None;
        }
        if state.slots.len() == MAX_CALLS {
            state.overflow = true;
            return None;
        }
        let index = state.slots.len();
        state.slots.push(None);
        Some(Self {
            state: handle,
            index,
            room: if state.bodies { state.remaining } else { 0 },
            start: Instant::now(),
        })
    }

    fn finish(
        self,
        mut call: Call,
        request: &Value,
        response: Option<Body<'_>>,
        secret: Option<&str>,
        omitted: bool,
    ) {
        let Some(owner) = self.state.upgrade() else {
            return;
        };
        let Ok(mut state) = owner.lock() else { return };
        if state.closed {
            return;
        }
        if state.bodies {
            if omitted {
                call.mark("body_limit");
            } else {
                match redact::pair(request, response, secret, state.remaining, &mut call.model) {
                    Ok((input, output)) => {
                        state.remaining -= input.len() + output.as_ref().map_or(0, String::len);
                        call.request = Some(input);
                        call.response = output;
                    }
                    Err(reason) => call.mark(reason),
                }
            }
        }
        state.slots[self.index] = Some(call);
    }
}

enum Body<'a> {
    Json(&'a Value),
    Text(&'a str),
}

/// Record only the explicit request and result already approved by the host.
pub fn record_tool(name: &str, elapsed_ms: u64, ok: bool, request: &Value, response: &str) {
    let Some(ticket) = Ticket::start() else {
        return;
    };
    let call = Call {
        role: "tool".into(),
        provider: "host".into(),
        model: redact::identifier(name, None),
        status: None,
        duration_ms: elapsed_ms,
        ok,
        reason: (!ok).then(|| "tool_error".into()),
        request: None,
        response: None,
    };
    ticket.finish(call, request, Some(Body::Text(response)), None, false);
}

#[derive(Default)]
pub(super) struct Exchange {
    ticket: Option<Ticket>,
    pub(super) status: Option<u16>,
    bytes: Option<Vec<u8>>,
    omitted: bool,
    incomplete: bool,
}

impl Exchange {
    pub(super) fn start() -> Self {
        Self {
            ticket: Ticket::start(),
            ..Self::default()
        }
    }

    fn room(&self) -> usize {
        self.ticket
            .as_ref()
            .map_or(0, |t| t.room.min(4 * 1024 * 1024))
    }

    /// The normal error path never needs the error body. Read only a bounded
    /// body for an explicit developer capture, preserving the original status.
    pub(super) fn error_body(&mut self, response: reqwest::blocking::Response) {
        let room = self.room();
        if room == 0 || response.content_length().is_some_and(|n| n > room as u64) {
            self.omitted = true;
            return;
        }
        let mut bytes = Vec::new();
        if response
            .take(room as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            self.incomplete = true;
            return;
        }
        self.invalid_body(bytes);
    }

    pub(super) fn invalid_body(&mut self, bytes: Vec<u8>) {
        if bytes.len() > self.room() {
            self.omitted = true;
        } else if !bytes.is_empty() {
            if std::str::from_utf8(&bytes).is_ok() {
                self.bytes = Some(bytes);
            } else {
                self.incomplete = true;
            }
        }
    }

    pub(super) fn finish(
        self,
        api: &ApiModel,
        role: &str,
        request: &Value,
        result: &Result<Value, ProviderError>,
    ) {
        let Some(ticket) = self.ticket else { return };
        let duration_ms = ticket.start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let reason = match result {
            Err(ProviderError::Http(_)) => Some("http_error"),
            Err(ProviderError::TooLarge) => Some("response_too_large"),
            Err(ProviderError::Timeout) => Some("timeout"),
            Err(ProviderError::Transport) if self.status.is_some() => Some("response_incomplete"),
            Err(ProviderError::Transport) => Some("transport"),
            Err(_) => Some("invalid_json"),
            Ok(body) if !body["error"].is_null() => Some("provider_error"),
            Ok(body)
                if body["status"] == "incomplete"
                    || body["choices"][0]["finish_reason"] == "length"
                    || body["candidates"][0]["finishReason"] == "MAX_TOKENS" =>
            {
                Some("incomplete")
            }
            Ok(_) => None,
        };
        let secret = api
            .auth
            .as_ref()
            .and_then(|(_, v)| v.to_str().ok())
            .map(|s| s.strip_prefix("Bearer ").unwrap_or(s));
        let mut call = Call {
            role: role.to_owned(),
            provider: api.profile.provider.name().to_owned(),
            model: redact::identifier(&api.profile.model, secret),
            status: self.status,
            duration_ms,
            ok: reason.is_none(),
            reason: reason.map(str::to_owned),
            request: None,
            response: None,
        };
        if self.incomplete {
            call.mark("response_incomplete");
        }
        let response = result.as_ref().ok().map(Body::Json).or_else(|| {
            std::str::from_utf8(self.bytes.as_deref()?)
                .ok()
                .map(Body::Text)
        });
        ticket.finish(call, request, response, secret, self.omitted);
    }
}
