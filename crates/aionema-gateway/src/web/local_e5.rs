//! A task-only, credential-free view of the currently authorized Ethos encoder.
//! No fallback to a network recipient is allowed for this provider.
use super::*;
use aionema_life::LifeId;
#[cfg(feature = "ethos5m")]
use aionema_runtime::provider::tasks::TaskOutput;
use aionema_runtime::{
    provider::{
        ApiModel, ProviderError,
        tasks::{ModelTask, TaskInput, TaskProbe, TaskResult},
    },
    store::binding::ModelRef,
};
use rusqlite::Connection;

pub(super) const PROVIDER: &str = "local_e5";
pub(super) const DIMENSIONS: usize = 384;
#[cfg(feature = "ethos5m")]
const TASK: ModelTask = ModelTask::TextEmbedding;

#[derive(Serialize)]
pub(super) struct Profile {
    #[serde(flatten)]
    pub pin: ModelRef,
    pub revision: String,
    pub personality_version: i64,
    pub dimensions: usize,
    #[serde(skip)]
    pub fingerprint: String,
}

#[cfg(feature = "ethos5m")]
pub(super) fn available(app: &App, state: &Snapshot) -> Option<Profile> {
    let descriptor = &app.ethos.bundle()?.descriptor;
    let (version, hash) = state.active_personality_binding()?;
    if state.is_shadow() || hash != descriptor.binding_sha256 {
        return None;
    }
    let fingerprint = aionema_runtime::store::archive::digest(&(
        "aionema-local-e5-query-passage-v1",
        state.birth().life_id,
        version,
        hash,
        &descriptor.revision,
        &descriptor.frontend,
        DIMENSIONS,
    ))
    .ok()?;
    Some(Profile {
        pin: ModelRef {
            name: "Ethos · E5 Small".into(),
            generation: format!("local-e5/{fingerprint}"),
            provider: PROVIDER.into(),
            model: descriptor.encoder_id.clone(),
        },
        revision: descriptor.revision.clone(),
        personality_version: version,
        dimensions: DIMENSIONS,
        fingerprint,
    })
}

#[cfg(not(feature = "ethos5m"))]
pub(super) fn available(_: &App, _: &Snapshot) -> Option<Profile> {
    None
}

pub(super) enum Runner {
    Remote(Box<ApiModel>),
    #[cfg(feature = "ethos5m")]
    Local(Box<Local>),
}

impl Runner {
    pub(super) fn connect(
        app: &App,
        c: &Connection,
        life: LifeId,
        pin: &ModelRef,
        task: ModelTask,
        scope: Option<&Scope>,
    ) -> Result<Self, HostError> {
        if pin.provider == PROVIDER {
            #[cfg(feature = "ethos5m")]
            if task == TASK && pin.generation.starts_with("local-e5/") {
                return Ok(Self::Local(Box::new(Local {
                    app: app.clone(),
                    life,
                    pin: pin.clone(),
                    scope: scope.cloned(),
                })));
            }
            return Err(StoreError::Stale.into());
        }
        let _ = app;
        let model = match scope {
            Some(scope) => config::Settings::connect_scopes(
                c,
                life,
                pin,
                vec![scope.clone()],
                Some(task),
                None,
            )?,
            None => config::Settings::connect_task_pin(c, life, pin, task)?,
        };
        Ok(Self::Remote(Box::new(model)))
    }

    pub(super) fn with_instructions(
        self,
        prompts: aionema_runtime::store::prompts::Instructions,
        vision_output_tokens: Option<std::num::NonZeroU32>,
    ) -> Self {
        match self {
            Self::Remote(model) => Self::Remote(Box::new(
                model
                    .with_prompts(prompts)
                    .with_vision_output_tokens(vision_output_tokens),
            )),
            #[cfg(feature = "ethos5m")]
            Self::Local(_) => self,
        }
    }

    pub(super) fn probe_task(&self, task: ModelTask) -> Result<TaskProbe, ProviderError> {
        match self {
            Self::Remote(model) => model.probe_task(task),
            #[cfg(feature = "ethos5m")]
            Self::Local(local) => {
                if task != TASK || local.scope.is_some() {
                    return Err(ProviderError::Scope);
                }
                let profile = local.verify()?;
                let start = std::time::Instant::now();
                let sample = "A red circle on a blue square.";
                local.encode(sample, true)?;
                local.encode(sample, false)?;
                Ok(TaskProbe {
                    task,
                    fingerprint: profile.fingerprint,
                    returned_model: Some(profile.pin.model),
                    dimensions: Some(DIMENSIONS),
                    usage: Default::default(),
                    latency_ms: start.elapsed().as_millis() as u64,
                    preview: None,
                })
            }
        }
    }

    pub(super) fn run_task(
        &self,
        scope: &Scope,
        probe: &TaskProbe,
        input: TaskInput<'_>,
        query: bool,
    ) -> Result<TaskResult, ProviderError> {
        let _ = query;
        match self {
            Self::Remote(model) => model.run_task(scope, probe, input),
            #[cfg(feature = "ethos5m")]
            Self::Local(local) => {
                let TaskInput::TextEmbedding(text) = input else {
                    return Err(ProviderError::Scope);
                };
                let profile = local.verify()?;
                if local.scope.as_ref() != Some(scope)
                    || !probe.matches(TASK, &profile.fingerprint)
                    || probe.dimensions != Some(DIMENSIONS)
                    || probe.returned_model.as_ref() != Some(&profile.pin.model)
                {
                    return Err(ProviderError::Scope);
                }
                let start = std::time::Instant::now();
                let output = TaskOutput::Embedding(local.encode(text, query)?);
                Ok(TaskResult {
                    output,
                    usage: Default::default(),
                    returned_model: Some(profile.pin.model),
                    latency_ms: start.elapsed().as_millis() as u64,
                })
            }
        }
    }
}

#[cfg(feature = "ethos5m")]
pub(super) struct Local {
    app: App,
    life: LifeId,
    pin: ModelRef,
    scope: Option<Scope>,
}

#[cfg(feature = "ethos5m")]
impl Local {
    fn verify(&self) -> Result<Profile, ProviderError> {
        let state = Ledger::open_read_only(life_path(&self.app.data))
            .and_then(|db| db.snapshot())
            .map_err(|_| ProviderError::Scope)?;
        let profile = available(&self.app, &state).ok_or(ProviderError::Scope)?;
        if state.lifecycle() != Lifecycle::Active
            || state.birth().life_id != self.life
            || self.pin.generation != profile.pin.generation
            || self.pin.model != profile.pin.model
            || self.scope.as_ref().is_some_and(|scope| {
                !state
                    .source_access(scope)
                    .is_ok_and(|v| v.mode == Mode::Active)
            })
        {
            return Err(ProviderError::Scope);
        }
        Ok(profile)
    }

    fn encode(&self, text: &str, query: bool) -> Result<Vec<f32>, ProviderError> {
        let bundle = self.app.ethos.bundle().ok_or(ProviderError::Scope)?;
        let result = self
            .app
            .local_inference(self.life, || {
                if query {
                    bundle.encoder.encode(text)
                } else {
                    bundle.encoder.encode_passage(text)
                }
            })
            .map_err(|_| ProviderError::Response("local E5 inference failed"))?;
        let values = result.embedding;
        if values.len() != DIMENSIONS
            || !values.iter().all(|n| n.is_finite())
            || !values.iter().any(|n| *n != 0.)
        {
            return Err(ProviderError::Response("invalid local E5 output"));
        }
        Ok(values)
    }
}
