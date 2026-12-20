//! Byte/record counters only. A progress token is random per request and
//! scoped to the current authenticated browser session. No history is kept.
use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

const HEADER: &str = "x-aionema-progress";
type Key = (String, String);
#[derive(Default, Clone)]
pub(super) struct Tracker(Arc<Mutex<(&'static str, u64, u64)>>);
impl Tracker {
    pub fn report(&self, stage: &'static str, done: u64, total: u64) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = (stage, done, total);
    }
    pub fn counter(&self, stage: &'static str, done: usize, total: usize) {
        if done == total {
            self.report("index", 0, 0)
        } else {
            self.report(stage, done as u64, total as u64)
        }
    }
}
#[derive(Clone, Default)]
pub(super) struct Hub(Arc<Mutex<BTreeMap<Key, Tracker>>>);

fn key(headers: &HeaderMap, who: &EditorIdentity) -> Option<Key> {
    let id = headers.get(HEADER)?.to_str().ok()?;
    (id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| (who.login.clone(), id.into()))
}

struct Running(Hub, Key);
impl Drop for Running {
    fn drop(&mut self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.1);
    }
}

pub(super) async fn track(
    State(hub): State<Hub>,
    Extension(who): Extension<EditorIdentity>,
    mut req: Request,
    next: Next,
) -> Result<Response, HostError> {
    let tracker = Tracker::default();
    let _guard = if req.method() == Method::POST {
        if let Some(key) = key(req.headers(), &who) {
            let mut active = hub.0.lock().unwrap_or_else(|e| e.into_inner());
            if active.contains_key(&key) {
                return Err(StoreError::Stale.into());
            }
            active.insert(key.clone(), tracker.clone());
            Some(Running(hub.clone(), key))
        } else {
            None
        }
    } else {
        None
    };
    req.extensions_mut().insert(tracker);
    Ok(next.run(req).await)
}

pub(super) async fn read(
    Extension(hub): Extension<Hub>,
    Extension(who): Extension<EditorIdentity>,
    headers: HeaderMap,
) -> Result<Response, HostError> {
    let id = key(&headers, &who).ok_or(HostError::NotFound)?;
    let Some(t) = hub
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned()
    else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let (stage, done, total) = *t.0.lock().unwrap_or_else(|e| e.into_inner());
    Ok(Json(json!({"stage":stage,"done":done,"total":total})).into_response())
}
