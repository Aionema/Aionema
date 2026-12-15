use super::*;
use aionema_runtime::{
    ChatView, EVENT_VERSION, Event, EventKind, Learned, ModelCall, SimulatedSender, TokenUsage,
    provider::ApiModel,
    store::{
        binding::{PROBE_COUNT, PROBE_OUTPUT_LIMIT, Pick, ReviewRequest, SwitchPreview},
        study::{StudyChoice, StudyInput, StudyModel},
    },
};
use uuid::Uuid;

async fn detail(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move||{
        let mut ledger=app.ledger()?;let scope=resolve(&ledger,&room)?;
        app.settings()?.with_registry(&mut ledger,Some(&who),|_,registry,ledger|{
            let state=ledger.snapshot()?;let history=ledger.model_history(&scope)?;
            let binding = state.model_binding(&scope)?;
            let can_rollback = history.first().is_some_and(|last| last.version == binding.version
                && last.previous != binding.target
                && last.previous.as_ref().is_none_or(|p|registry.get(&p.name)==Some(p)));
            Ok(Json(json!({"life_id":state.birth().life_id,"binding":binding,"history":history,
                "can_rollback":can_rollback,"evidence":state.binding_evidence(&scope)?,"pending":ledger.pending_model_review(&who,&scope,&WallClock)?})))
        })
    }).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
    id: Uuid,
    version: i64,
    candidate: String,
    generation: String,
    objects: Vec<Pick>,
    prompts: [String; PROBE_COUNT],
}
async fn prepare(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<New>,
) -> Result<Json<SwitchPreview>, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        app.settings()?
            .with_registry(&mut ledger, Some(&who), |conn, registry, ledger| {
                let target = registry
                    .get(&x.candidate)
                    .filter(|p| p.generation == x.generation)
                    .cloned()
                    .ok_or(StoreError::Stale)?;
                let until =
                    config::Settings::login_expiry(conn, &who)?.min(config::now() + 900_000);
                Ok(Json(ledger.prepare_model_review(
                    &who,
                    &scope,
                    ReviewRequest {
                        id: x.id,
                        expected_version: x.version,
                        candidate: target,
                        objects: x.objects,
                        prompts: x.prompts,
                    },
                    until,
                    &WallClock,
                )?))
            })
    })
    .await
}
async fn preview(
    State(app): State<App>,
    Route((room, id)): Route<(String, Uuid)>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<SwitchPreview>, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        app.settings()?
            .with_registry(&mut ledger, Some(&who), |_, _, ledger| {
                Ok(Json(ledger.model_review(&who, &scope, id, &WallClock)?))
            })
    })
    .await
}
struct ShadowSink;
impl Sender for ShadowSink {
    fn send(&mut self, a: &Action) -> Receipt {
        Receipt::Delivered(format!("shadow/{}", a.idempotency_key()))
    }
}
impl SimulatedSender for ShadowSink {}
enum Backend {
    Local(String),
    Remote(Box<ApiModel>),
}
impl StudyModel for Backend {
    fn local_only(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    fn choose(&mut self, input: &StudyInput) -> Result<(StudyChoice, ModelCall), String> {
        let name = match self {
            Self::Local(name) => name,
            Self::Remote(model) => {
                return model
                    .continuity_probe(PROBE_OUTPUT_LIMIT)
                    .map_err(|e| e.to_string())?
                    .choose(input);
            }
        };
        // Present only the selected textual evidence to the same local rule used in chat.
        let scope = input.scope();
        let learned = input
            .memories
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let (label, detail) = entry.split_once(" · ").unwrap_or((entry, entry));
                Learned {
                    id: i.to_string(),
                    scope: scope.clone(),
                    speaker: String::new(),
                    kind: LearnedKind::Memory,
                    basis: Default::default(),
                    label: label.into(),
                    detail: detail.into(),
                    version: 1,
                    at: 0,
                    evidence: vec![],
                    media: None,
                }
            })
            .collect();
        let turn = Context {
            persona: None,
            question: Event {
                version: EVENT_VERSION,
                id: "shadow".into(),
                scope: scope.clone(),
                speaker: "operator".into(),
                platform_time: None,
                text: input.invitation.clone(),
                kind: EventKind::Message {
                    reply_to: None,
                    display: "Operator".into(),
                    addressed: true,
                    deadline: i64::MAX,
                    media: None,
                },
            },
            fact: None,
            consolidated: vec![],
            dispositions: vec![],
            related: vec![],
            knowledge: vec![],
            chat: Some(ChatView {
                room_prompt: String::new(),
                subject_name: name.clone(),
                tools: vec![],
                tool_result: None,
                recall: None,
                commitments: None,
                topic: None,
                follow_up_seconds: None,
                thread: None,
                pictures: Vec::new(),
                plugin_hints: Vec::new(),
                recall_target: None,
                history: vec![],
                learned,
                referenced: None,
            }),
        };
        let choice = match LocalChat.decide(&turn)? {
            Choice::Reply(t) | Choice::Sticker { text: t, .. } => StudyChoice::Accept(t),
            Choice::Decline => StudyChoice::Decline,
            _ => StudyChoice::Silence,
        };
        Ok((
            choice,
            ModelCall {
                profile: "local".into(),
                provider: "local".into(),
                requested_model: "local-chat".into(),
                returned_model: None,
                template: "local-checkpoint-v1".into(),
                max_output_tokens: 0,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage::default(),
            },
        ))
    }
}
async fn run(
    State(app): State<App>,
    Route((room, id)): Route<(String, Uuid)>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<SwitchPreview>, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        let (mut reference, mut candidate) =
            app.settings()?
                .with_registry(&mut ledger, Some(&who), |conn, _, ledger| {
                    let v = ledger.model_review(&who, &scope, id, &WallClock)?;
                    let remote = |pin| {
                        config::Settings::connect_pin(
                            conn,
                            v.life_id,
                            pin,
                            &scope,
                            Some(PROBE_OUTPUT_LIMIT),
                        )
                        .map(|m| Backend::Remote(Box::new(m)))
                    };
                    Ok((
                        v.source
                            .as_ref()
                            .map(remote)
                            .transpose()?
                            .unwrap_or(Backend::Local(
                                ledger.snapshot()?.birth().profile.name.clone(),
                            )),
                        remote(&v.candidate)?,
                    ))
                })?;
        Ok(Json(ledger.run_model_review(
            &who,
            &scope,
            id,
            (&mut reference, &mut candidate),
            &WallClock,
            &mut ShadowSink,
        )?))
    })
    .await
}
async fn activate(
    State(app): State<App>,
    Route((room, id)): Route<(String, Uuid)>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        app.settings()?
            .with_registry(&mut ledger, Some(&who), |c, _, ledger| {
                let result = ledger.activate_model_review(&who, &scope, id, &WallClock)?;
                visual_memory::synchronize(&app, c)?;
                Ok(Json(json!(result)))
            })
    })
    .await
}
async fn cancel(
    State(app): State<App>,
    Route((room, id)): Route<(String, Uuid)>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<StatusCode, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        ledger.cancel_model_review(&who, &scope, id)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rollback {
    version: i64,
    restore_version: Option<i64>,
}
async fn rollback(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<Rollback>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        app.settings()?
            .with_registry(&mut ledger, Some(&who), |c, registry, ledger| {
                let result = ledger.rollback_room_model_as(
                    &scope,
                    x.version,
                    x.restore_version,
                    registry,
                    &who,
                    &WallClock,
                )?;
                visual_memory::synchronize(&app, c)?;
                Ok(Json(json!(result)))
            })
    })
    .await
}
async fn recorded(
    State(app): State<App>,
    Route((room, id)): Route<(String, Uuid)>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<SwitchPreview>, HostError> {
    blocking(move || {
        let mut ledger = app.ledger()?;
        let scope = resolve(&ledger, &room)?;
        app.settings()?
            .with_registry(&mut ledger, Some(&who), |_, _, ledger| {
                Ok(Json(ledger.applied_model_review(&scope, id, &WallClock)?))
            })
    })
    .await
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/rooms/{room}/binding", get(detail))
        .route("/api/rooms/{room}/binding/history/{id}", get(recorded))
        .route("/api/rooms/{room}/binding/reviews", post(prepare))
        .route(
            "/api/rooms/{room}/binding/reviews/{id}",
            get(preview).delete(cancel),
        )
        .route("/api/rooms/{room}/binding/reviews/{id}/run", post(run))
        .route(
            "/api/rooms/{room}/binding/reviews/{id}/activate",
            post(activate),
        )
        .route("/api/rooms/{room}/binding/rollback", post(rollback))
}
