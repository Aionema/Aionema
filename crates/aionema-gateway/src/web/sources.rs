//! Operator view of one Life's source permissions and UTC allowances. Expose
//! counters and routing information, never message bodies or provider secrets.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::store::{attention::BudgetView, learning::LearningSettings};
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    expected_operator: Option<String>,
    version: i64,
    mode: Mode,
}

pub(super) fn ignored(reason: &str) -> Json<Value> {
    Json(json!({"accepted":false,"reason":reason}))
}

pub(super) enum Arrival {
    Immediate,
    Unknown,
    Registered(Access),
}

pub(super) async fn arrival(path: PathBuf, room: Option<String>) -> Result<Arrival, HostError> {
    let Some(room) = room else {
        return Ok(Arrival::Immediate);
    };
    blocking(move || {
        let state = Ledger::open_read_only(path)?.snapshot()?;
        match resolve_state(&state, &room) {
            Ok(scope) => Ok(Arrival::Registered(state.source_access(&scope)?)),
            Err(HostError::NotFound) => Ok(Arrival::Unknown),
            Err(error) => Err(error),
        }
    })
    .await
}

pub(super) fn skip(access: Access, prior: Arrival) -> Option<turns::Step> {
    let reason = match prior {
        Arrival::Unknown => "unregistered_scope",
        Arrival::Registered(old) if old.mode == Mode::Disabled => "source_disabled",
        _ if access.mode == Mode::Disabled => "source_disabled",
        Arrival::Registered(old) if old != access => "source_changed",
        _ => return None,
    };
    Some(turns::Step::Complete(ignored(reason)))
}

// Strict scheduling is optional. Its reserved token counts differ from
// provider-reported usage, and each group shares one call allowance across topics.
struct Strict {
    limits: Value,
    groups: HashMap<Scope, u64>,
    calls: u64,
}

impl Strict {
    fn new(mut budget: BudgetView, now: i64) -> Self {
        let limits = budget.limits;
        let usage = budget
            .days
            .remove(&now.div_euclid(86_400_000))
            .unwrap_or_default();
        Self {
            limits: json!({
                "tokens":{"used":usage.tokens,"limit":limits.online_tokens_per_day},
                "background_jobs":{"used":usage.background_jobs,"limit":limits.background_jobs_per_day},
                "background_tokens":{"used":usage.background_tokens,"limit":limits.background_tokens_per_day}
            }),
            groups: usage
                .groups
                .into_iter()
                .map(|g| (g.scope, g.calls))
                .collect(),
            calls: limits.calls_per_group_per_day,
        }
    }

    fn allowance(&self, scope: &Scope) -> Value {
        let mut group = scope.clone();
        group.topic = None;
        json!({"used":self.groups.get(&group).copied().unwrap_or_default(),"limit":self.calls})
    }
}

struct ReadTime(i64);
impl Clock for ReadTime {
    fn now(&self) -> i64 {
        self.0
    }
}

fn view(
    app: &App,
    db: &Ledger,
    c: &rusqlite::Connection,
    who: &EditorIdentity,
) -> Result<Json<Value>, HostError> {
    let state = db.snapshot()?;
    let now = config::now().max(state.committed_at());
    let clock = ReadTime(now);
    let editable = db.editable_sources(who, &state, &clock)?;
    let policy = state.participation()?.policy;
    let (used, limit, enabled) = state.initiative_usage(now);
    let strict = state.budget()?.map(|budget| Strict::new(budget, now));
    let visual = visual_memory::budget(c, db, &state, &clock)?;
    let (today, mut usage) = participation::usage_by_source(&state, now);
    let external = state
        .global_model_binding()
        .target
        .is_some_and(|p| p.provider != "local");
    let sample = state.grants().first().map(|g| &g.scope);
    let learning = match sample {
        Some(scope) => state.learning_settings(scope)?.settings,
        None => LearningSettings::default(),
    };
    let personality = sample
        .map(|scope| state.personality(scope))
        .transpose()?
        .is_some_and(|p| p.enabled);
    let planner = |local: bool| {
        if external {
            "external"
        } else if local && !personality {
            "local"
        } else {
            "unbound"
        }
    };
    let mut sources = Vec::new();
    for (grant, status) in state.participation_overview(now)? {
        let scope = &grant.scope;
        let access = state.source_access(scope)?;
        let route = if grant.can_send {
            planner(scope.platform == "console" || app.local_simulation)
        } else {
            "off"
        };
        let totals = usage.remove(scope).unwrap_or_default().overview()?;
        sources.push(json!({
            "id":room_id(scope), "scope":scope, "mode":access.mode, "version":access.version,
            "ready":initiative::available(app,scope), "can_send":grant.can_send,
            "editable":editable.contains(scope), "initiative_authorized":state.initiative_authorized(scope),
            "paused_until":status.paused_until, "reason":status.reason, "planner":route,
            "today":totals, "group_used":status.today_unaddressed,
            "group_limit":if scope.audience == Audience::Group {policy.group_daily_limit} else {0},
            "strict_calls":strict.as_ref().map(|s|s.allowance(scope)),
        }));
    }
    Ok(Json(json!({
        "life":state.birth().life_id,"operator":who.operator,"lifecycle":state.lifecycle(),
        "now":now, "planner":planner(app.local_simulation), "learning":learning_settings::controls(learning),
        "today":today.overview()?, "budgets":{
            "initiative":{"used":used,"limit":limit,"enabled":enabled},
            "visual":visual, "strict":strict.map(|s|s.limits)
        },
        "sources": sources,
    })))
}

async fn get_sources(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        app.settings()?
            .with_login(&who, |c| view(&app, &db, c, &who))
    })
    .await
}

async fn update(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(change): Json<Update>,
) -> Result<Json<Value>, HostError> {
    // Never queue a revocation behind inference. The live ledger and the
    // adapter check permission again when accepting a result and at handoff.
    blocking(move || {
        if change
            .expected_operator
            .as_ref()
            .is_some_and(|operator| operator != &who.operator)
        {
            return Err(StoreError::Stale.into());
        }
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        app.settings()?.with_login(&who, |c| {
            db.set_source_access(
                &who,
                change.life,
                change.version,
                &scope,
                change.mode,
                &WallClock,
            )?;
            app.initiative_ready.notify_one();
            view(&app, &db, c, &who)
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/sources", get(get_sources))
        .route("/api/sources/{room}", post(update))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waiting_callbacks_cannot_use_a_later_grant() {
        let current = Access {
            mode: Mode::Active,
            version: 3,
        };
        for mode in [Mode::Active, Mode::ReceiveOnly, Mode::Disabled] {
            let arrival = Arrival::Registered(Access { mode, version: 1 });
            let Some(turns::Step::Complete(Json(body))) = skip(current, arrival) else {
                panic!("unexpected admission after a permission change");
            };
            assert_eq!(body["accepted"], false);
            assert!(body.get("action").is_none());
        }
        assert!(skip(current, Arrival::Unknown).is_some());
        assert!(skip(current, Arrival::Registered(current)).is_none());
    }
}
