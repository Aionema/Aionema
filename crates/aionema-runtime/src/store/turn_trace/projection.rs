//! Project ledger order without serializing an event, action, provider body or receipt ID.
use super::*;
use crate::{Choice, Receipt, ToolStatus};

#[derive(Default)]
struct Timeline {
    steps: Vec<Value>,
    model: Option<usize>,
    tool: Option<usize>,
    plugin: Option<usize>,
    continuation: bool,
}

fn empty() -> Value {
    json!({"state":"not_retained","kind":null,"text":null,"truncated":false})
}

fn reading(detail: &Detail) -> Value {
    if detail.withheld {
        return empty();
    }
    if let Some(text) = &detail.text {
        return json!({"state":"available","kind":if detail.summary{"summary"}else{"content"},
            "text":text,"truncated":detail.truncated});
    }
    json!({"state":"not_provided","kind":null,"text":null,"truncated":false})
}

impl Timeline {
    fn push(&mut self, kind: &str, role: &str, status: &str, at: i64) -> usize {
        let i = self.steps.len();
        self.steps.push(json!({
            "index":i+1,"kind":kind,"role":role,"status":status,"at_ms":at,
            "provider":null,"model":null,"profile":null,"plugin":null,
            "component":null,"usage":null,"reasoning":empty()
        }));
        i
    }

    fn model_result(&mut self, at: i64, call: &ModelCall, detail: Option<&Detail>, status: &str) {
        let i = self
            .model
            .take()
            .unwrap_or_else(|| self.push("model", "planner", "requested", at));
        let item = &mut self.steps[i];
        if call.template == "conversation-replyer-v1" {
            item["role"] = json!("replyer");
        }
        item["status"] = json!(status);
        item["finished_at_ms"] = json!(at);
        item["provider"] = json!(call.provider);
        item["profile"] = json!(call.profile);
        item["model"] = json!(call.requested_model);
        item["usage"] = json!(call.usage);
        item["reasoning"] = detail.map_or_else(empty, reading);
    }

    fn finish(&mut self, i: usize, status: Value, at: i64) {
        self.steps[i]["status"] = status;
        self.steps[i]["finished_at_ms"] = json!(at);
    }

    // Discard records retain usage, not provider output. Only pair them
    // with an adjacent stop recorded by the same transaction.
    fn explain_discard(&mut self, reason: Value, at: i64) {
        let Some(step) = self.steps.last_mut() else {
            return;
        };
        if step["status"] == "discarded" && step["finished_at_ms"] == at {
            step["reason"] = reason;
        }
    }

    fn interrupt(&mut self, status: &str, at: i64) {
        self.explain_discard(json!(status), at);
        if let Some(i) = self.model.take() {
            self.finish(i, json!(status), at);
        }
        if let Some(i) = self.plugin.take() {
            self.finish(i, json!(status), at);
        }
        if let Some(i) = self.tool.take() {
            self.finish(i, json!(status), at);
        }
    }
}

pub(super) fn steps(
    s: &Snapshot,
    event: &Event,
    extras: &[Detail],
    plugin: Option<&str>,
) -> Vec<Value> {
    let mut t = Timeline::default();
    let mut details = extras.iter().peekable();
    let mut sample = None;
    let mut receive_only = false;
    for row in s.trace().iter().filter(|r| r.event == event.id) {
        let at = row.at;
        match &row.stage {
            Stage::Observed => {
                sample = row.sampling;
                receive_only = row.receive_only;
            }
            Stage::ModelRequested => {
                if let Some(i) = t.tool.take() {
                    t.finish(i, json!("completed"), at);
                }
                let role = if t.continuation { "replyer" } else { "planner" };
                t.model = Some(t.push("model", role, "requested", at));
            }
            Stage::GroupReview(read) => {
                if let Some(call) = &read.model_call {
                    t.model_result(at, call, None, "completed");
                } else if let Some(i) = t.model.take() {
                    t.finish(i, json!(read.result), at);
                } else {
                    t.push("model", "planner", "completed", read.started_at);
                }
                if let Some(step) = t.steps.last_mut() {
                    step["review"] = json!({"position":read.position,"size":read.size,"result":read.result,"metered_here":read.model_call.is_some()});
                    step["finished_at_ms"] = json!(at);
                }
            }
            Stage::RequiredRetry(call) => {
                t.model_result(at, call, details.next(), "completed");
                t.continuation = false;
            }
            Stage::PlannerCall(call) | Stage::ReviewedInput(call) => {
                t.model_result(at, call, details.next(), "completed");
                t.continuation = true;
            }
            Stage::ToolCall {
                plugin,
                name,
                status,
                model_call,
            } => {
                t.model_result(at, model_call, details.next(), "completed");
                let is_search =
                    plugin.is_none() && name.as_deref() == Some(crate::provider::search::NAME);
                let role = if plugin.is_some() {
                    "plugin"
                } else if is_search {
                    "search"
                } else if name.is_some() {
                    "memory"
                } else {
                    "host"
                };
                let i = t.push("tool", role, "requested", at);
                let item = &mut t.steps[i];
                item["status"] = json!(status);
                item["plugin"] = json!(plugin);
                item["component"] = json!(name);
                // The result is an input to the immediately following model.
                // Repeated calls can have different results for the same name.
                if let Some(shape) = details
                    .peek()
                    .and_then(|e| e.tool.as_ref())
                    .filter(|v| name.as_ref() == Some(&v.component))
                {
                    if is_search {
                        item["result"] = json!(shape.search);
                    } else if plugin.as_ref() == Some(&shape.plugin) {
                        item["arguments"] = json!(shape.arguments);
                        item["result"] = json!({"bytes":shape.bytes,"characters":shape.characters});
                    }
                }
                if *status == ToolStatus::Requested {
                    t.tool = Some(i);
                } else {
                    item["signal"] = json!("STOP");
                }
                // After a tool the next decision belongs to the planner.
                t.continuation = false;
            }
            Stage::ToolStopped(reason) | Stage::ReplyStopped(reason) => {
                let detail = if matches!(row.stage, Stage::ReplyStopped(ToolStatus::Invalid))
                    && t.steps.last().is_some_and(|step| {
                        step["role"] == "replyer" && step["status"] == "discarded"
                    }) {
                    json!("reply_invalid")
                } else {
                    json!(reason)
                };
                t.explain_discard(detail.clone(), at);
                if let Some(i) = t.tool.take() {
                    t.finish(i, json!(reason), at);
                }
                if let Some(i) = t.model.take() {
                    t.finish(i, json!(reason), at);
                }
                let i = t.push("decision", "host", "stopped", at);
                t.steps[i]["reason"] = detail;
                t.steps[i]["signal"] = json!("STOP");
                if *reason == ToolStatus::PlanningRoundLimit {
                    // This stop occurs exactly at the ceiling. Count the
                    // original calls so later settings edits cannot change it.
                    let rounds = t.steps[..i]
                        .iter()
                        .filter(|s| s["kind"] == "model" && s["role"] == "planner")
                        .count();
                    t.steps[i]["planning_rounds"] = json!(rounds);
                    t.steps[i]["planning_round_limit"] = json!(rounds);
                }
            }
            Stage::PluginRequested => {
                let i = t.push("plugin", "plugin", "requested", at);
                t.steps[i]["plugin"] = json!(plugin);
                if plugin.is_some() {
                    t.steps[i]["component"] =
                        json!(plugins::command(&event.text).map(|(_, name, _)| name));
                }
                t.plugin = Some(i);
            }
            Stage::PluginHistory {
                plugin,
                messages,
                replies,
            } => {
                let i = t.push("history", "plugin", "completed", at);
                t.steps[i]["plugin"] = json!(plugin);
                t.steps[i]["component"] = json!("message.get_recent");
                t.steps[i]["result"] = json!({"messages":messages,"replies":replies});
            }
            Stage::PluginGeneration {
                plugin,
                attempted,
                status,
                model_call,
            } => {
                let i = if let Some(call) = model_call {
                    let i = t.model.unwrap_or(t.steps.len());
                    t.model_result(at, call, None, "completed");
                    i
                } else {
                    t.model
                        .take()
                        .unwrap_or_else(|| t.push("model", "planner", "requested", at))
                };
                t.finish(i, json!(status), at);
                t.steps[i]["attempted"] = json!(attempted);
                t.steps[i]["component"] = json!("llm.generate");
                t.steps[i]["plugin"] = json!(plugin);
            }
            Stage::DiscardedModelCall(call) => {
                t.model_result(at, call, None, "discarded");
                // Standalone discards are stale at settlement. A paired
                // stop below carries a more specific validation reason.
                t.explain_discard(json!("stale"), at);
            }
            Stage::Decision {
                choice, model_call, ..
            } => {
                if let Some(call) = model_call {
                    t.model_result(at, call, details.next(), "completed");
                }
                if let Some(i) = t.plugin.take() {
                    t.finish(i, json!("completed"), at);
                }
                let outcome = match choice {
                    Choice::Reply(_) if row.plugin_image.is_some() => "image",
                    Choice::Reply(_) => "reply",
                    Choice::Sticker { .. } => "sticker",
                    Choice::Rest => "rest",
                    Choice::Wait => "wait",
                    Choice::Decline => "decline",
                    Choice::Silence => "silence",
                };
                let i = t.push("decision", "host", outcome, at);
                if model_call.is_some() {
                    t.steps[i]["signal"] = json!("STOP");
                }
            }
            Stage::Dispatching => {
                t.push("delivery", "host", "dispatching", at);
            }
            Stage::Receipt(receipt) => {
                let status = match receipt {
                    Receipt::Delivered(_) => "delivered",
                    Receipt::Rejected(_) => "rejected",
                    Receipt::Unknown => "unknown",
                };
                t.push("delivery", "host", status, at);
            }
            Stage::ParticipationHeld(_) | Stage::SendDenied => {
                let i = t.push(
                    "delivery",
                    "host",
                    if row.stage == Stage::SendDenied {
                        "suppressed"
                    } else {
                        "held"
                    },
                    at,
                );
                if receive_only && row.stage == Stage::SendDenied {
                    t.steps[i]["reason"] = json!("receive_only");
                }
            }
            Stage::Gated
            | Stage::Cancelled
            | Stage::EvidenceChanged
            | Stage::Budget(_)
            | Stage::Expired
            | Stage::DecisionUnavailable => {
                let status = match row.stage {
                    Stage::Gated => "gated",
                    Stage::Cancelled => "cancelled",
                    Stage::EvidenceChanged => "stale",
                    Stage::Budget(_) => "budget",
                    Stage::Expired => "expired",
                    _ => "unavailable",
                };
                t.interrupt(status, at);
                let i = t.push("decision", "host", status, at);
                if t.steps[..i].iter().any(|step| step["kind"] == "model") {
                    t.steps[i]["signal"] = json!("STOP");
                }
            }
            _ => {}
        }
    }
    // Learning starts only after a non-sending decision or a confirmed
    // delivery. It is independent of the completed planner continuation.
    for audit in s
        .trace()
        .iter()
        .rev()
        .filter(|r| r.event == event.id)
        .find_map(|r| r.learner.as_ref())
        .into_iter()
        .flat_map(|a| a.generations())
    {
        let i = t.push("model", "learner", audit.status, audit.started);
        let step = &mut t.steps[i];
        step["finished_at_ms"] = json!(audit.finished);
        step["saved"] = json!(audit.saved);
        if audit.interpretation {
            step["operation"] = json!("language.review");
        }
        if let Some(call) = &audit.call {
            step["provider"] = json!(call.provider);
            step["profile"] = json!(call.profile);
            step["model"] = json!(call.requested_model);
            step["usage"] = json!(call.usage);
        }
    }
    // A draw costs no tokens. Attach it once to the first real step, never
    // manufacture another planning attempt or change the timeline order.
    if let (Some(first), Some(sample)) = (t.steps.first_mut(), sample) {
        first["sampling"] = json!(sample);
    }
    t.steps
}
