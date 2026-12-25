//! Local operator notes are linked to committed decisions, never serialized
//! into snapshots, research checkpoints, model input or portable archives.
use super::*;
use crate::{
    EventKind, LineRef, ModelCall, Stage, VisualBasis,
    dialogue::Transcript,
    provider::turn_notes::{Detail, Notes},
};
use aionema_life::Scope;
use serde_json::{Value, json};

mod projection;

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE operator_turns(
          event TEXT NOT NULL PRIMARY KEY, room TEXT NOT NULL, hooks TEXT,
          visual TEXT REFERENCES visual_access(generation) ON DELETE CASCADE,
          images TEXT REFERENCES image_access(generation) ON DELETE CASCADE,
          details TEXT NOT NULL);
         CREATE INDEX operator_turns_by_room ON operator_turns(room);",
    )?;
    Ok(())
}

pub(super) struct Capture {
    notes: Notes,
    hooks: Option<String>,
    visual: Option<VisualBasis>,
}

pub(super) fn take(model: &mut impl Model) -> Option<Capture> {
    let notes = model.take_turn_notes()?;
    let hooks = model.hook_generation().map(str::to_owned);
    if hooks.is_some() && !model.tool_current() {
        return None;
    }
    Some(Capture {
        notes,
        hooks,
        visual: model.visual_basis().cloned(),
    })
}

fn call(stage: &Stage) -> Option<&ModelCall> {
    match stage {
        Stage::ToolCall { model_call, .. }
        | Stage::PlannerCall(model_call)
        | Stage::RequiredRetry(model_call)
        | Stage::Decision {
            model_call: Some(model_call),
            ..
        } => Some(model_call),
        _ => None,
    }
}

fn decision<'a>(s: &'a Snapshot, id: &str) -> Option<&'a Trace> {
    s.trace().iter().rev().find(|r| {
        r.event == id
            && matches!(
                r.stage,
                Stage::Decision {
                    model_call: Some(_),
                    ..
                }
            )
    })
}

// An operator may inspect the original room only. Withhold the entire note
// when a cross-room permission, an unavailable quote or a correction is involved.
fn visible(s: &Snapshot, scope: &Scope, row: &Trace) -> bool {
    visible_in(s, scope, row, &Transcript::new(&s.subject, scope, None))
}

fn visible_in(s: &Snapshot, scope: &Scope, row: &Trace, view: &Transcript<'_>) -> bool {
    if row.outdated()
        || s.subject.used_elsewhere(&row.event)
        || !s.subject.grant(scope).is_some_and(|g| g.can_send)
    {
        return false;
    }
    let plugin = s.trace().iter().rev().find_map(|r| {
        if r.event != row.event {
            return None;
        }
        match &r.stage {
            Stage::ToolCall {
                plugin: Some(id), ..
            } => Some(id.as_str()),
            _ => None,
        }
    });
    // A decision stores the actual prompt sources first and the continuous
    // personality trajectory afterwards. The latter is a dependency for
    // erasure and replay, not text supplied by another room.
    let prefix = row.context_evidence_count.unwrap_or(row.evidence.len());
    if prefix == 0 || prefix > row.evidence.len() || row.evidence[0] != row.event {
        return false;
    }
    let local = |id: &str| {
        s.event(id).is_some_and(|e| e.scope == *scope)
            && (view.has_source(id)
                || plugin.is_some_and(|p| plugins::tool_source(&s.subject, scope, id, p)))
    };
    if !row.evidence[..prefix].iter().all(|id| local(id))
        || !row.picture_evidence.iter().all(|p| local(&p.event))
        || !s.subject.preference_dependencies_current(row)
    {
        return false;
    }
    if prefix < row.evidence.len() {
        let Some(event) = s.event(&row.event) else {
            return false;
        };
        let trajectory: std::collections::HashSet<_> =
            s.subject.personality_sources(event).into_iter().collect();
        if !row.evidence[prefix..]
            .iter()
            .all(|id| trajectory.contains(id) || local(id))
        {
            return false;
        }
    }
    row.reply_evidence.iter().all(|id| {
        view.contains(&LineRef {
            event: id.clone(),
            from_subject: true,
        })
    })
}

pub(super) fn record(
    tx: &Transaction<'_>,
    s: &Snapshot,
    id: &str,
    capture: Option<Capture>,
) -> Result<()> {
    let Some(capture) = capture else {
        return Ok(());
    };
    let Some(row) = decision(s, id) else {
        return Ok(());
    };
    let Some(event) = s.event(id) else {
        return Ok(());
    };
    let scope = &event.scope;
    let notes = capture.notes.0;
    let mut calls = s
        .trace()
        .iter()
        .filter(|r| r.event == id)
        .filter_map(|r| call(&r.stage));
    if notes.is_empty()
        || notes.len() > 8
        || notes
            .iter()
            .any(|r| r.event != id || r.scope != *scope || calls.next() != Some(&r.call))
        || calls.next().is_some()
        || !visible(s, scope, row)
    {
        return Ok(());
    }
    if let Some(last) = notes.last() {
        recall::cite(tx, s, id, &last.cited)?;
    }
    let detail: Vec<_> = notes.into_iter().map(|n| n.detail).collect();
    let data = serde_json::to_string(&detail)?;
    if data.len() > 64 * 1024 {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO operator_turns(event,room,hooks,visual,images,details)
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            id,
            serde_json::to_string(scope)?,
            capture.hooks,
            capture.visual.as_ref().map(|b| &b.generation),
            capture
                .visual
                .as_ref()
                .and_then(|b| b.image_generation.as_ref()),
            data
        ],
    )?;
    tx.execute(
        "DELETE FROM operator_turns WHERE rowid IN
        (SELECT rowid FROM operator_turns ORDER BY rowid DESC LIMIT -1 OFFSET 256)",
        [],
    )?;
    Ok(())
}

pub(super) fn retire(
    tx: &Transaction<'_>,
    s: &Snapshot,
    operation: &str,
    room: Option<&Scope>,
) -> Result<()> {
    match operation {
        "terminate"
        | "model_selection"
        | "model_switch"
        | "model_rollback"
        | "model_registry"
        | "chat_replyer"
        | "chat_parameters"
        | learning::OPERATION
        | personality::OPERATION => {
            tx.execute("DELETE FROM operator_turns", [])?;
        }
        "room_options" | "catalog_repair" | access::OPERATION => {
            tx.execute(
                "DELETE FROM operator_turns WHERE ?1 IS NULL OR room=?1",
                [room.map(serde_json::to_string).transpose()?],
            )?;
        }
        "observe"
        | "chat_observe"
        | "chat_recall"
        | "picture_edit"
        | "picture_repair"
        | "erase_evidence"
        | "knowledge_revocation"
        | "review_archive_entry"
        | "import_archive" => {
            if matches!(operation, "observe" | "chat_observe") {
                let latest = s
                    .trace()
                    .iter()
                    .rev()
                    .find(|r| r.stage == Stage::Observed)
                    .and_then(|r| s.event(&r.event));
                if latest.is_some_and(|e| {
                    matches!(e.kind, EventKind::Message { .. })
                        && !s.subject.social.holds.values().any(|id| id == &e.id)
                        && !s.subject.social.superseded.values().any(|id| id == &e.id)
                }) {
                    return Ok(());
                }
            }
            // A withdrawn ancestor may invalidate a later quoted answer. Recheck
            // all retained decisions in the affected scope against the live view.
            let ids = {
                let mut stmt =
                    tx.prepare("SELECT event FROM operator_turns WHERE ?1 IS NULL OR room=?1")?;
                stmt.query_map([room.map(serde_json::to_string).transpose()?], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut views = std::collections::HashMap::new();
            for id in ids {
                let current = s.event(&id).zip(decision(s, &id)).is_some_and(|(e, row)| {
                    let view = views
                        .entry(&e.scope)
                        .or_insert_with(|| Transcript::new(&s.subject, &e.scope, None));
                    visible_in(s, &e.scope, row, view)
                });
                if !current {
                    tx.execute("DELETE FROM operator_turns WHERE event=?1", [id])?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

impl Ledger {
    /// The caller holds the deployment settings lock while refreshing this
    /// exact set of hook grants. Rows with no plugin dependency are untouched.
    pub fn retire_turn_hooks(&self, generation: Option<&str>) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let removed = tx.execute(
            "DELETE FROM operator_turns WHERE hooks IS NOT NULL AND hooks IS NOT ?1",
            [generation],
        )?;
        if removed > 0 {
            diagnostics::invalidate(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Return a bounded, single-event operator projection. A foreign event
    /// and an unknown event have the same result.
    pub fn turn_trace(
        &self,
        who: &editor::EditorIdentity,
        scope: &Scope,
        id: &str,
        hooks: Option<&str>,
        clock: &impl Clock,
    ) -> Result<Option<Value>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        let at = clock.now();
        state.check_time(at)?;
        let floor: i64 = tx.query_row("SELECT wall_floor FROM life", [], |r| r.get(0))?;
        if state.is_shadow()
            || state.lifecycle == Lifecycle::Terminated
            || at < floor
            || state.source_access(scope)?.mode != access::Mode::Active
        {
            return Err(Error::Scope.into());
        }
        editor::daily_operator(&tx, &state, who, scope, at)?;
        let report = |status: &str, steps: Vec<Value>| {
            Some(json!({
                "life":state.birth().life_id,"room":crate::social::room_key(scope),"event":id,
                "revision":state.revision(),"state":status,"steps":steps
            }))
        };
        if governance::erased(&tx, scope, id)? {
            return Ok(report("erased", vec![]));
        }
        let Some(event) = state.event(id).filter(|e| {
            e.scope == *scope
                && matches!(
                    e.kind,
                    EventKind::Message { .. } | EventKind::Initiative { .. }
                )
        }) else {
            return Ok(None);
        };
        if state.subject.withdrawn(id) {
            return Ok(report("withdrawn", vec![]));
        }
        if state.subject.social.holds.contains_key(id)
            || state.subject.social.superseded.contains_key(id)
        {
            return Ok(report("revoked", vec![]));
        }
        let room = serde_json::to_string(scope)?;
        let allowed = decision(&state, id).is_none_or(|row| visible(&state, scope, row));
        let extras: Vec<Detail> = if allowed {
            let raw: Option<String> = tx
                .query_row(
                    "SELECT details FROM operator_turns
                WHERE event=?1 AND room=?2 AND (hooks IS NULL OR hooks=?3)",
                    params![id, room, hooks],
                    |r| r.get(0),
                )
                .optional()?;
            raw.and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let plugin: Option<String> = tx
            .query_row(
                "SELECT plugin FROM plugin_command_calls WHERE event=?1 AND room=?2",
                params![id, room],
                |r| r.get(0),
            )
            .optional()?;
        let steps = projection::steps(&state, event, &extras, plugin.as_deref());
        // The authorized destination may inspect the fact of a cross-chat
        // read and its metering. Never project the underlying excerpts or
        // reasoning about another chat into that room's operator panel.
        let cross_chat = state
            .subject
            .social
            .uses
            .iter()
            .any(|u| u.target == *scope && u.request == id && u.is_cross_chat_read());
        let mut data = report(
            if allowed || cross_chat {
                "available"
            } else {
                "revoked"
            },
            steps,
        );
        if cross_chat {
            if let Some(view) = &mut data {
                view["cross_chat"] = json!(true);
            }
        }
        if let Some(view) = data.as_mut().filter(|_| allowed) {
            view["recall"] = recall::report(&tx, &state, scope, id)?;
        }
        Ok(data)
    }
}
