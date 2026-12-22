//! Life-wide task defaults and generation-specific model overrides.

use super::*;
use crate::config::{ModelTuning, Parameters, Settings};
use aionema_life::LifeId;
use aionema_runtime::provider::tasks::ModelTask;
use rusqlite::Connection;

fn view(c: &Connection, life: LifeId, tuning: &ModelTuning) -> Result<Json<Value>, HostError> {
    let vision_output_tokens = visual_memory::vision_output_tokens(c, life)?;
    let mut profiles = Vec::new();
    for pin in Settings::registry(c)?.values() {
        let profile = tuning.profile(c, pin)?;
        let mut effective = json!({"chat":profile.effective(tuning, None), "replyer":profile.chat_parameters(tuning,true),"learner":profile.role_parameters(tuning,"learner")});
        for task in ModelTask::ALL {
            effective[task.as_str()] = if profile.fingerprint(tuning, task)?.is_some() {
                json!(profile.effective(tuning, Some(task)))
            } else {
                Value::Null
            };
        }
        if let Some(tokens) = vision_output_tokens {
            if effective["vision"].is_object() {
                effective["vision"]["max_output_tokens"] = json!(tokens);
            }
        }
        profiles.push(json!({
            "name":pin.name,"generation":pin.generation,"model":pin.model,"provider":pin.provider,
            "provider_defaults":profile.provider_defaults,"overrides":profile.overrides,"role_overrides":profile.role_overrides,"effective":effective,"reasoning_efforts":profile.efforts()
        }));
    }
    Ok(Json(json!({
        "life":life,"version":tuning.version,"defaults":tuning.defaults,"profiles":profiles,
        "vision_output_tokens":vision_output_tokens
    })))
}

async fn get_tuning(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        model_tasks::with_operator(&app, &who, None, |c, life| {
            view(c, life, &ModelTuning::read(c, life)?)
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    life: LifeId,
    version: i64,
    task: Option<String>,
    name: Option<String>,
    generation: Option<String>,
    values: Parameters,
}

async fn save(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    body: Result<Json<Update>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, HostError> {
    let Json(update) = body.map_err(|_| HostError::Bad("请核对模型参数范围。"))?;
    blocking(move || {
        model_tasks::with_operator(&app, &who, Some(update.life), |c, life| {
            let mut tuning = ModelTuning::read(c, life)?;
            if tuning.version != update.version {
                return Err(StoreError::Stale.into());
            }
            update.values.validate()?;
            let registry = Settings::registry(c)?;
            let old = registry
                .values()
                .map(|pin| {
                    let profile = tuning.profile(c, pin)?;
                    Ok((
                        pin,
                        profile.effective(&tuning, None),
                        profile.chat_parameters(&tuning, true),
                        profile.role_parameters(&tuning, "learner"),
                    ))
                })
                .collect::<Result<Vec<_>, HostError>>()?;
            match (update.task, update.name, update.generation) {
                (Some(task), None, None) => tuning.set_default(&task, update.values)?,
                (role, Some(name), Some(generation)) => {
                    let pin = registry
                        .get(&name)
                        .filter(|pin| pin.generation == generation)
                        .ok_or(StoreError::Stale)?;
                    tuning.set_override(c, pin, role.as_deref(), update.values)?;
                }
                _ => return Err(HostError::Bad("请选择一个任务或一份模型配置。")),
            }
            let before = model_tasks::TaskBindings::read(c, life)?;
            tuning.save(c, life)?;
            before.invalidate_changed(c)?;
            visual_memory::synchronize(&app, c)?;
            // A comparison applies only to the generation parameters actually
            // tested. Keep unrelated reviews and the current chat binding.
            let mut changed = Vec::new();
            let mut db = app.ledger()?;
            let state = db.snapshot()?;
            let mut fence = false;
            for (pin, values, writer, learner) in old {
                let profile = tuning.profile(c, pin)?;
                if profile.effective(&tuning, None) != values {
                    changed.push(pin.name.as_str());
                    fence |= state.global_model_binding().target.as_ref() == Some(pin);
                }
                if state.learner().target.as_ref() == Some(pin)
                    && profile.role_parameters(&tuning, "learner") != learner
                {
                    db.learner_parameters_changed(&who, life, &WallClock)?;
                }
                fence |= state.replyer().target.as_ref() == Some(pin)
                    && profile.chat_parameters(&tuning, true) != writer;
            }
            if fence && state.replyer().target.is_some() {
                db.chat_parameters_changed(&who, life, &WallClock)?;
            }
            if !changed.is_empty() {
                app.ledger()?.retire_tuned_comparisons(life, &changed)?;
            }
            view(c, life, &tuning)
        })
    })
    .await
}

pub(super) fn routes() -> Router<App> {
    Router::new().route("/api/model-tuning", get(get_tuning).post(save))
}
