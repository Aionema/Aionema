//! Resolve a reference by its exact scope, inbound id and side of the turn.
//! A client never supplies the quoted text, speaker or delivery receipt.
use super::*;
use aionema_runtime::{LineRef, ReplyRef};

pub(super) fn quote(
    ledger: &Ledger,
    scope: &Scope,
    id: &str,
    target: Option<LineRef>,
) -> Result<Option<ReplyRef>, HostError> {
    let Some(target) = target else {
        return Ok(None);
    };
    if target.event.is_empty() || target.event.len() > 512 || target.event == id {
        return Err(HostError::Bad("这条消息已无法引用，请重新选择。"));
    }
    let state = ledger.snapshot()?;
    // Retries still pass through the ledger's exact event comparison. A
    // previously accepted id must never acquire a different parent.
    if state.event(id).is_none() && !state.can_receive_quote(scope, &target) {
        return Err(HostError::Bad("这条消息已无法引用，请重新选择。"));
    }
    let key = Sha256::digest(serde_json::to_vec(&(scope, &target))?);
    Ok(Some(ReplyRef {
        platform_message: format!("line:{key:x}"),
        event: Some(target.event),
        to_subject: target.from_subject,
    }))
}

async fn get_thread(
    State(app): State<App>,
    Route(room): Route<String>,
    Query(anchor): Query<LineRef>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let state = db.snapshot()?;
        let thread = state
            .reply_thread(&scope, &anchor)
            .ok_or(HostError::NotFound)?;
        Ok(Json(json!({
            "life":state.birth().life_id, "room":room,
            "anchor":thread.anchor,"lines":thread.lines,"truncated":thread.truncated,
        })))
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route("/api/rooms/{room}/thread", get(get_thread))
}
