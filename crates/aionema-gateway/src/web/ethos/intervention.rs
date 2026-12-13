//! Grant a single paired experiment, without exposing an interface for state injection.
use super::*;
use aionema_runtime::{
    ethos::daily::intervention::Treatment,
    store::personality_study::{Experiment, Intervention, Offer},
};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestBody {
    id: Uuid,
    life: LifeId,
    #[serde(deserialize_with = "ExactScope::deserialize")]
    scope: Scope,
    checkpoint: i64,
    experiment: String,
    version: i64,
    model_version: i64,
    observations: usize,
    binding_sha256: String,
    treatment: Treatment,
    sample: String,
    reason: String,
    confirm: bool,
}

impl RequestBody {
    fn into_request(self) -> Intervention {
        Intervention {
            id: self.id,
            offer: Offer {
                life: self.life,
                scope: self.scope,
                checkpoint: self.checkpoint,
                experiment: self.experiment,
                version: self.version,
                model_version: self.model_version,
                observations: self.observations,
                binding_sha256: self.binding_sha256,
            },
            treatment: self.treatment,
            sample: self.sample,
            reason: self.reason,
            confirm: self.confirm,
        }
    }
}

async fn inspect(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Experiment>, HostError> {
    blocking(move || {
        let bundle = app.ethos.bundle().ok_or(HostError::Forbidden)?;
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        app.settings()?.with_login(&who, |conn| {
            let expires = config::Settings::login_expiry(conn, &who)?;
            let experiment = db.personality_experiment(
                &who,
                &scope,
                &bundle.descriptor.binding_sha256,
                expires,
                &WallClock,
            )?;
            Ok(Json(experiment))
        })
    })
    .await
}

async fn submit(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<RequestBody>, JsonRejection>,
) -> Result<Response, HostError> {
    let Json(body) = body.map_err(|_| HostError::Bad("请检查人格干预的参数与确认信息。"))?;
    bounded(TIME_LIMIT, move |cancel| {
        let bundle = app.ethos.bundle().ok_or(HostError::Forbidden)?;
        let mut db = app.ledger()?;
        if body.scope != resolve(&db, &room)?
            || body.binding_sha256 != bundle.descriptor.binding_sha256
        {
            return Err(HostError::Forbidden);
        }
        let Ok(_permit) = app.ethos.slot.try_acquire() else {
            return Ok(failure(
                StatusCode::TOO_MANY_REQUESTS,
                "本机正在运行其他人格试验，请稍后重试。",
            ));
        };
        let work = app.settings()?.with_login(&who, |conn| {
            let expires = config::Settings::login_expiry(conn, &who)?;
            Ok(db.prepare_personality_trial(&who, body.into_request(), expires, &WallClock)?)
        })?;
        drop(db);
        // No session lock, write reservation or sender survives into inference.
        let result = work.evaluate(bundle, || cancel.is_cancelled())?;
        let mut db = app.ledger()?;
        app.settings()?.with_login(&who, |conn| {
            let expires = config::Settings::login_expiry(conn, &who)?;
            let trial = db.record_personality_trial(&who, result, expires, &WallClock, || {
                cancel.is_cancelled()
            })?;
            Ok(Json(trial).into_response())
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route(
        "/api/rooms/{room}/research/personality",
        get(inspect).post(submit),
    )
}
