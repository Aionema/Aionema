//! One bounded draw decides whether the planner reads a batch of adjacent
//! messages from the same source. Only the planner can choose a response.
use super::*;

pub(super) fn window(msg: &turns::Incoming) -> Result<(usize, u16), HostError> {
    let Some(input) = msg
        .input
        .as_ref()
        .filter(|v| batchable(&msg.db, &msg.scope, msg.access, v))
    else {
        return Ok((1, 0));
    };
    let state = msg.db.snapshot()?;
    if state.group_capacity(&msg.scope)? < 2 {
        return Ok((1, 0));
    }
    let p = state.room_policy(&msg.scope).group_planning;
    let target = aionema_runtime::store::group_planning::draw(p.min_messages, p.max_messages);
    let immediate = input.addressed || input.reply_to.as_ref().is_some_and(|v| v.to_subject);
    Ok((usize::from(target), if immediate { 0 } else { p.wait_ms }))
}

// Keep the old media marker for text-only installations. With vision
// enabled the planner needs the actual observation before its first read.
pub(super) fn batchable(db: &Ledger, scope: &Scope, access: Access, input: &ChatInput) -> bool {
    scope.audience == Audience::Group
        && access.mode == Mode::Active
        && (input.attachment.is_none()
            || db
                .visual_generations()
                .is_ok_and(|(vision, _)| vision.is_none()))
        && input.interaction.is_none()
        && aionema_runtime::store::personality::ordinary_text(&input.text)
}

pub(super) fn capacity(app: &App, room: Option<&str>) -> Result<usize, HostError> {
    let Some(room) = room else { return Ok(0) };
    let snapshot = app.ledger()?.snapshot()?;
    match resolve_state(&snapshot, room) {
        Ok(scope) => Ok(snapshot.group_capacity(&scope)?),
        Err(HostError::NotFound) => Ok(0),
        Err(other) => Err(other),
    }
}

pub(super) fn review(
    app: &App,
    db: &mut Ledger,
    scope: &Scope,
    ids: &[String],
) -> Result<(), HostError> {
    if ids.is_empty() || !db.sample_group(scope, ids, &WallClock)? || ids.len() < 2 {
        return Ok(());
    }
    let result = (|| {
        let (version, model) = chat_roles::resolve(app, db, scope)?;
        let mut model = model.ok_or(StoreError::Stale)?;
        let state = db.snapshot()?;
        let settings = state.personality(scope)?;
        if settings.enabled && settings.binding_sha256.as_deref() != personality::binding(app) {
            return Err(HostError::Bad(
                "当前人格模型与授权版本不符或不可用，已停止本轮决策。",
            ));
        }
        let show_replies = plugins::include_review_replies(app, state.birth().life_id)?;
        logging::around(db, scope, ids, |db| {
            db.review_group(scope, ids, version, show_replies, &WallClock, &mut model)
        })?;
        Ok(())
    })();
    if result.is_err() {
        for id in ids {
            db.skip_chat_decision(scope, id, &WallClock)?;
        }
    }
    result
}
