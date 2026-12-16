//! Acknowledgement and short-lived completion notices for the console.
//! The existing turn FIFO owns admission and the ledger owns idempotency.
//! No request, attachment, provider error or response text is cached here.
use super::*;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) type Submissions = Arc<Mutex<HashMap<Uuid, Submission>>>;

pub(super) struct Submission {
    login: String,
    room: String,
    life: aionema_life::LifeId,
    version: i64,
    result: Option<(Instant, Value)>,
}

impl Submission {
    pub(super) fn retired_by(&self, room: &str, life: aionema_life::LifeId, version: i64) -> bool {
        self.life == life && self.room == room && self.version < version
    }
}

fn completion(result: Result<Json<Value>, HostError>) -> Value {
    match result {
        Ok(Json(value)) => {
            let decision = value["decision"]
                .as_str()
                .filter(|s| matches!(*s, "silence" | "decline" | "wait" | "rest"));
            json!({"pending":false, "waiting":value["waiting"] == true, "decision":decision,
                "unavailable":value["unavailable"], "revision":value["revision"]})
        }
        Err(error) => {
            let reason = match &error {
                HostError::Bad("这条消息已无法引用，请重新选择。") => "quote",
                _ => "send",
            };
            json!({"pending":false, "failed":error.into_response().status().as_u16(), "reason":reason})
        }
    }
}

async fn submit(
    State(app): State<App>,
    Extension(op): Extension<config::Operator>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<SendMessage>,
) -> Result<Response, HostError> {
    let (Some(life), Some(version)) = (x.expected_life, x.expected_source_version) else {
        return Err(StoreError::Stale.into());
    };
    if x.expected_operator.as_ref() != Some(&op.name) {
        return Err(StoreError::Stale.into());
    }
    if x.id.trim().is_empty() || x.id.len() > 200 || room.len() != 64 {
        return Err(HostError::Bad("invalid message id"));
    }
    let ticket = Uuid::new_v4();
    let receipts = app.submissions.clone();
    {
        let mut map = receipts.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, entry| {
            entry
                .result
                .as_ref()
                .is_none_or(|(at, _)| at.elapsed() < Duration::from_secs(900))
        });
        // Bound both pending uploads and the window for collecting results.
        if map.values().filter(|entry| entry.result.is_none()).count() >= 32 {
            return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        if map.len() >= 512 {
            if let Some(oldest) = map
                .iter()
                .filter_map(|(id, entry)| Some((*id, entry.result.as_ref()?.0)))
                .min_by_key(|(_, at)| *at)
            {
                map.remove(&oldest.0);
            }
        }
        map.insert(
            ticket,
            Submission {
                login: who.login.clone(),
                room: room.clone(),
                life,
                version,
                result: None,
            },
        );
    }
    // Reserve the FIFO position before replying. Dropping the HTTP connection
    // must not cancel the worker, including a delayed burst handoff.
    let turn = enqueue(app, op, who, room, x, true);
    tokio::spawn(async move {
        let result = completion(turn.await);
        if let Some(entry) = receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&ticket)
        {
            entry.result = Some((Instant::now(), result));
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({"ticket":ticket}))).into_response())
}

async fn receipt(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route((room, ticket)): Route<(String, Uuid)>,
) -> Result<Json<Value>, HostError> {
    let (life, version, result) = {
        let map = app.submissions.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map
            .get(&ticket)
            .filter(|entry| entry.login == who.login && entry.room == room)
            .ok_or(HostError::NotFound)?;
        let Some((at, result)) = &entry.result else {
            return Ok(Json(json!({"pending":true})));
        };
        if at.elapsed() >= Duration::from_secs(900) {
            return Err(HostError::NotFound);
        }
        (entry.life, entry.version, result.clone())
    };
    blocking(move || {
        let state = Ledger::open_read_only(life_path(&app.data))?.snapshot()?;
        let scope = resolve_state(&state, &room)?;
        let access = state.source_access(&scope)?;
        if state.birth().life_id != life
            || access.version != version
            || access.mode != Mode::Active
            || scope.platform != "console"
        {
            return Err(StoreError::Stale.into());
        }
        Ok(Json(result))
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/rooms/{room}/submissions", post(submit))
        .route("/api/rooms/{room}/submissions/{ticket}", get(receipt))
}
