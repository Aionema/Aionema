//! Life-wide reply policy and scope-filtered projections of the native trace.
//! No message text, draft, adapter handle or provider response is returned here.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::{
    Stage, TokenUsage, ToolStatus,
    store::{
        Snapshot,
        participation::{Policy, Reason},
        plugins::command,
    },
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Configure {
        life: LifeId,
        version: i64,
        policy: Policy,
    },
    Pause {
        life: LifeId,
        version: i64,
        minutes: u32,
    },
}

#[derive(Default, Serialize)]
pub(super) struct Today {
    messages: u64,
    #[serde(skip_serializing_if = "is_zero")]
    initiatives: u64,
    planning: u64,
    delivered: u64,
    held: u64,
    uncertain: u64,
    known_tokens: u64,
    unmetered: u64,
}
fn is_zero(v: &u64) -> bool {
    *v == 0
}

#[derive(Serialize)]
struct ToolDetail {
    plugin: Option<String>,
    name: Option<String>,
    status: ToolStatus,
    calls: u8,
    #[serde(skip)]
    first_at: i64,
    #[serde(skip)]
    first_tokens: Option<u64>,
}

#[derive(Serialize)]
struct PluginHistory {
    plugin: String,
    messages: u8,
    replies: u8,
}

#[derive(Serialize)]
struct PluginModel {
    plugin: String,
    model: Option<String>,
    status: ToolStatus,
}

#[derive(Serialize)]
struct Record<'a> {
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    anchor: Option<&'a str>,
    at: i64,
    addressed: bool,
    mention_kind: Option<&'static str>,
    kind: &'static str,
    planner: &'static str,
    decision: Option<&'static str>,
    outcome: &'static str,
    reason: Option<Reason>,
    tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<ToolDetail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin_model: Option<PluginModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin_history: Option<PluginHistory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    filters: Option<aionema_runtime::store::plugins::FilterReport>,
    #[serde(skip)]
    request_at: Option<i64>,
    #[serde(skip)]
    first_call: Option<(i64, Option<u64>)>,
    #[serde(skip)]
    review_meter: Option<(i64, Option<u64>)>,
    #[serde(skip)]
    retry_meter: Option<(i64, Option<u64>)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sampling: Option<aionema_runtime::store::group_planning::Sample>,
    #[serde(skip)]
    outcome_at: i64,
}

fn day(at: i64) -> i64 {
    at.div_euclid(86_400_000)
}

fn usage(usage: &TokenUsage) -> Option<u64> {
    usage
        .total
        .or_else(|| usage.input?.checked_add(usage.output?))
}

impl Record<'_> {
    fn observe(&mut self, stage: &Stage, at: i64) {
        let outcome = match stage {
            Stage::Observed
            | Stage::Imported
            | Stage::Nominated
            | Stage::Topic { .. }
            | Stage::Coalesced => return,
            Stage::ModelRequested => {
                if self.planner != "plugin" {
                    self.planner = "external";
                }
                self.request_at = Some(at);
                if let Some(tool) = &mut self.tool {
                    tool.calls += 1;
                }
                "planning"
            }
            Stage::GroupReview(read) => {
                use aionema_runtime::store::group_planning::Outcome;
                self.planner = "external";
                self.review =
                    json!({"position":read.position,"size":read.size,"result":read.result,
                    "metered_here":read.model_call.is_some()})
                    .into();
                if let Some(start) = self.request_at.take() {
                    self.review_meter = Some((
                        start,
                        read.model_call.as_ref().and_then(|c| usage(&c.usage)),
                    ));
                }
                match read.result {
                    Outcome::Listen | Outcome::Hold => {
                        self.decision = Some("silence");
                        "no_decision"
                    }
                    Outcome::Focus => "planning",
                    Outcome::Budget => "budget",
                    Outcome::Stale => "changed",
                    Outcome::Invalid | Outcome::Unavailable => "unavailable",
                }
            }
            Stage::RequiredRetry(call) => {
                self.retry_meter = Some((self.request_at.take().unwrap_or(at), usage(&call.usage)));
                self.planner = "external";
                "planning"
            }
            Stage::PlannerCall(call) => {
                self.first_call = Some((self.request_at.take().unwrap_or(at), usage(&call.usage)));
                self.planner = "external";
                "planning"
            }
            Stage::ReplyStopped(status) => match status {
                ToolStatus::Stale => "changed",
                ToolStatus::Budget => "budget",
                _ => "unavailable",
            },
            Stage::ToolCall {
                plugin,
                name,
                status,
                model_call,
            } => {
                self.planner = "external";
                self.tool = Some(ToolDetail {
                    plugin: plugin.clone(),
                    name: name.clone(),
                    status: *status,
                    calls: 1,
                    first_at: self.request_at.take().unwrap_or(at),
                    first_tokens: usage(&model_call.usage),
                });
                match status {
                    ToolStatus::Requested => "planning",
                    ToolStatus::Budget => "budget",
                    ToolStatus::Stale => "changed",
                    _ => "unavailable",
                }
            }
            Stage::ToolStopped(status) => {
                if let Some(tool) = &mut self.tool {
                    tool.status = *status;
                }
                match status {
                    ToolStatus::Stale => "changed",
                    ToolStatus::Budget => "budget",
                    _ => "unavailable",
                }
            }
            Stage::PluginHistory {
                plugin,
                messages,
                replies,
            } => {
                self.plugin_history = Some(PluginHistory {
                    plugin: plugin.clone(),
                    messages: *messages,
                    replies: *replies,
                });
                "planning"
            }
            Stage::PluginGeneration {
                plugin,
                attempted,
                status,
                model_call,
            } => {
                if !attempted {
                    self.request_at = None;
                }
                self.plugin_model = Some(PluginModel {
                    plugin: plugin.clone(),
                    model: model_call.as_ref().map(|m| m.requested_model.clone()),
                    status: *status,
                });
                self.tokens = model_call.as_ref().and_then(|m| usage(&m.usage));
                match status {
                    ToolStatus::Completed => "planning",
                    ToolStatus::Stale => "changed",
                    ToolStatus::Budget => "budget",
                    _ => "unavailable",
                }
            }
            Stage::PluginRequested => {
                self.planner = "plugin";
                "planning"
            }
            Stage::Decision {
                choice, model_call, ..
            } => {
                if let Some(tool) = &mut self.tool {
                    tool.status = ToolStatus::Completed;
                }
                if let Some(call) = model_call {
                    self.planner = "external";
                    self.request_at.get_or_insert(at);
                    self.tokens = usage(&call.usage);
                } else if self.planner == "none" {
                    self.planner = match self.kind {
                        "plugin" => "plugin",
                        "control" => "control",
                        _ => "local",
                    };
                }
                self.decision = Some(match choice {
                    Choice::Reply(_) => "reply",
                    Choice::Sticker { .. } => "sticker",
                    Choice::Decline => "decline",
                    Choice::Silence => "silence",
                    Choice::Rest => "rest",
                    Choice::Wait => "wait",
                });
                if choice.message().is_some() {
                    "queued"
                } else {
                    "no_decision"
                }
            }
            Stage::DiscardedModelCall(call) => {
                if let Some(tool) = &mut self.tool {
                    tool.status = ToolStatus::Stale;
                }
                self.planner = "external";
                self.request_at.get_or_insert(at);
                self.tokens = usage(&call.usage);
                "changed"
            }
            Stage::ParticipationHeld(reason) => {
                self.reason = Some(*reason);
                "held"
            }
            Stage::Dispatching | Stage::Receipt(Receipt::Unknown) => "uncertain",
            Stage::Receipt(Receipt::Delivered(_)) => "delivered",
            Stage::Receipt(Receipt::Rejected(_)) => "rejected",
            Stage::DecisionUnavailable => "unavailable",
            Stage::Gated => "gated",
            Stage::Expired => "expired",
            Stage::Answered => "answered",
            Stage::EvidenceChanged => "changed",
            Stage::Cancelled | Stage::Withdrawn => "cancelled",
            Stage::Budget(_) => "budget",
            Stage::SendDenied => "suppressed",
        };
        self.outcome_at = at;
        self.outcome = outcome;
    }

    fn count(&self, today: &mut Today, now: i64) {
        if day(self.at) == day(now) {
            if self.anchor.is_some() {
                today.initiatives += 1;
            } else {
                today.messages += 1;
            }
        }
        // An unknown receipt can later be reconciled. Count only the current
        // outcome for an event, never both the handoff and its confirmation.
        if day(self.outcome_at) == day(now) {
            match self.outcome {
                "delivered" => today.delivered += 1,
                "held" => today.held += 1,
                "uncertain" => today.uncertain += 1,
                _ => {}
            }
        }
        // Charge each request on its own UTC day, including a failed continuation.
        let first = self.tool.as_ref().map(|t| (t.first_at, t.first_tokens));
        for (requested, total) in first
            .into_iter()
            .chain(self.review_meter)
            .chain(self.retry_meter)
            .chain(self.first_call)
            .chain(self.request_at.map(|at| (at, self.tokens)))
        {
            if day(requested) != day(now) {
                continue;
            }
            today.planning += 1;
            if let Some(tokens) = total {
                today.known_tokens = today.known_tokens.saturating_add(tokens);
            } else {
                today.unmetered += 1;
            }
        }
    }
}

// Only the reply log returns event identifiers. The source dashboard keeps
// aggregate usage for recalled messages without returning their identifiers.
enum Projection<'a> {
    Log(&'a Scope),
    Totals,
}

fn records<'a>(s: &'a Snapshot, projection: Projection<'_>) -> Vec<Record<'a>> {
    let withdrawn: BTreeSet<_> = match projection {
        Projection::Totals => BTreeSet::new(),
        Projection::Log(scope) => s
            .trace()
            .iter()
            .filter_map(|row| {
                if row.stage != Stage::Observed {
                    return None;
                }
                let event = s.event(&row.event)?;
                match &event.kind {
                    EventKind::Withdraw { question } if event.scope == *scope => {
                        Some(question.as_str())
                    }
                    _ => None,
                }
            })
            .collect(),
    };
    let mut records: Vec<Record<'_>> = Vec::new();
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    for row in s.trace() {
        let id = row.event.as_str();
        if let Some(&i) = index.get(id) {
            // A recall cannot undo a completed handoff or a charge.
            if row.stage == Stage::Withdrawn && matches!(projection, Projection::Totals) {
                continue;
            }
            // A later receipt resolves the original handoff. Its accounting
            // date stays with that attempt even if confirmation came tomorrow.
            let at = if row.reconciled {
                records[i].outcome_at
            } else {
                row.at
            };
            if let Some(stats) = row.filters {
                records[i].filters = Some(stats);
            }
            records[i].observe(&row.stage, at);
            if row.plugin_image.is_some() {
                records[i].decision = Some("image");
            }
            continue;
        }
        if row.stage != Stage::Observed || withdrawn.contains(id) {
            continue;
        }
        let Some(event) = s.event(id) else {
            continue;
        };
        if matches!(projection, Projection::Log(scope) if event.scope != *scope) {
            continue;
        }
        let (kind, addressed, anchor) = match &event.kind {
            EventKind::Initiative { anchor, reason, .. }
                if !withdrawn.contains(anchor.as_str()) =>
            {
                let kind = match reason {
                    aionema_runtime::InitiativeKind::FollowUp => "follow_up",
                    aionema_runtime::InitiativeKind::Commitment => "commitment",
                    aionema_runtime::InitiativeKind::Opening => "opening",
                };
                (kind, false, Some(anchor.as_str()))
            }
            EventKind::Message {
                addressed,
                reply_to,
                ..
            } => {
                let kind = if matches!(event.text.trim(), "/source" | "/源码")
                    || event.text.split_whitespace().next() == Some("/knowledge")
                {
                    "control"
                } else if command(&event.text).is_some() {
                    "plugin"
                } else {
                    "chat"
                };
                (
                    kind,
                    *addressed || reply_to.as_ref().is_some_and(|link| link.to_subject),
                    None,
                )
            }
            _ => continue,
        };
        index.insert(id, records.len());
        records.push(Record {
            event: id,
            at: row.at,
            addressed: addressed || s.mention_kind(event).is_some(),
            mention_kind: s.mention_kind(event),
            anchor,
            kind,
            planner: "none",
            decision: None,
            outcome: "observed",
            reason: None,
            tokens: None,
            tool: None,
            plugin_model: None,
            plugin_history: None,
            filters: None,
            request_at: None,
            first_call: None,
            review: None,
            sampling: row.sampling,
            review_meter: None,
            retry_meter: None,
            outcome_at: row.at,
        });
    }
    for record in &mut records {
        if record.outcome == "queued" && !s.queued_reply(record.event) {
            record.outcome = "suppressed";
        }
    }
    records
}

impl Today {
    pub(super) fn overview(&self) -> Result<Value, HostError> {
        let mut result = serde_json::to_value(self)?;
        result["initiatives"] = json!(self.initiatives);
        Ok(result)
    }
}

pub(super) fn usage_by_source(s: &Snapshot, now: i64) -> (Today, HashMap<&Scope, Today>) {
    let mut totals = Today::default();
    let mut by_source = HashMap::new();
    for record in records(s, Projection::Totals) {
        let source = &s.event(record.event).expect("recorded observation").scope;
        record.count(&mut totals, now);
        record.count(by_source.entry(source).or_default(), now);
    }
    (totals, by_source)
}

fn history<'a>(s: &'a Snapshot, scope: &Scope, now: i64) -> (Today, Vec<Record<'a>>) {
    let mut records = records(s, Projection::Log(scope));
    let mut today = Today::default();
    for record in &mut records {
        record.count(&mut today, now);
        for tokens in [
            record.retry_meter.and_then(|(_, total)| total),
            record.review_meter.and_then(|(_, total)| total),
            record.tool.as_ref().and_then(|t| t.first_tokens),
            record.first_call.and_then(|(_, total)| total),
        ]
        .into_iter()
        .flatten()
        {
            record.tokens = Some(tokens.saturating_add(record.tokens.unwrap_or(0)));
        }
    }
    // Trace insertion order is authoritative, even at identical timestamps.
    records.reverse();
    records.truncate(50);
    (today, records)
}

fn view(_app: &App, s: &Snapshot, scope: &Scope, now: i64) -> Result<Json<Value>, HostError> {
    let settings = s.participation()?;
    let status = s.participation_status(scope, now)?;
    let (today, records) = history(s, scope, now);
    let planning_mode = if s.source_access(scope)?.mode != Mode::Active {
        "off"
    } else if s
        .global_model_binding()
        .target
        .is_some_and(|t| t.provider != "local")
    {
        "external"
    } else {
        "unbound"
    };
    Ok(Json(json!({
        "life":settings.life, "room":room_id(scope), "now":now,
        "planning_mode":planning_mode,
        "version":settings.version, "operator":settings.operator, "updated_at":settings.updated_at,
        "policy":settings.policy,"effective":s.room_policy(scope),"status":status,"today":today,"records":records,
    })))
}

async fn get_policy(
    State(app): State<App>,
    Route(room): Route<String>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        view(&app, &db.snapshot()?, &scope, WallClock.now())
    })
    .await
}

async fn update(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    Json(change): Json<Change>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        // Do not wait on the ingress mutex. An operator must be able to
        // pause a conversation while a model is preparing its answer.
        app.settings()?.with_login(&who, |_| {
            match change {
                Change::Configure {
                    life,
                    version,
                    policy,
                } => {
                    db.set_participation(&who, life, version, policy, &WallClock)?;
                }
                Change::Pause {
                    life,
                    version,
                    minutes,
                } => {
                    db.pause_replies(&who, life, &scope, version, minutes, &WallClock)?;
                }
            }
            view(&app, &db.snapshot()?, &scope, WallClock.now())
        })
    })
    .await
}

use aionema_runtime::store::options;

async fn get_options(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<options::View>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        app.settings()?.with_login(&who, |_| {
            Ok(Json(db.room_options(&who, &scope, &WallClock)?))
        })
    })
    .await
}

async fn save_options(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    Json(update): Json<options::Update>,
) -> Result<Json<options::View>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let result = app.settings()?.with_login(&who, |_| {
            Ok(Json(db.set_room_options(&who, &scope, update, &WallClock)?))
        })?;
        app.initiative_ready.notify_one();
        Ok(result)
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/api/rooms/{room}/options",
            get(get_options).post(save_options),
        )
        .route(
            "/api/rooms/{room}/participation",
            get(get_policy).post(update),
        )
}
