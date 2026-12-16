//! Local research samples and explicitly confirmed checkpoint interventions.
mod intervention;
use super::*;
use aionema_life::{
    LifeId,
    ethos::{
        Candidate,
        assets::{LoadedCore, load_preencoded},
        e5::Bundle,
    },
};
use aionema_runtime::ethos::{
    EventInput, Mode, Request as ReplayRequest, replay,
    text::{self, TextCandidate, TextEvent, TextRequest},
};
use axum::extract::rejection::JsonRejection;
use serde::de::DeserializeOwned;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const BODY_LIMIT: usize = 256 * 1024;
const MAX_FRAMES: usize = 8;
const MAX_TEXT_CANDIDATES: usize = 8;
const MAX_TEXT_BYTES: usize = 1024;
const MAX_TOTAL_TEXT_BYTES: usize = 8 * 1024;
pub(super) const TIME_LIMIT: Duration = Duration::from_secs(30);

enum Model {
    Unconfigured,
    Invalid,
    Encoded {
        core: Box<LoadedCore>,
        invalid_text: bool,
    },
    Text(Arc<Bundle>),
}

impl Model {
    fn open(root: &Path) -> Self {
        let e5 = std::env::var_os("AIONEMA_ETHOS_E5");
        if let Some(path) = &e5 {
            match Bundle::open(root, Path::new(path)) {
                Ok(bundle) => return Self::Text(Arc::new(bundle)),
                Err(_) => eprintln!("Ethos text probe failed local asset validation."),
            }
        }
        match load_preencoded(root) {
            Ok(core) => Self::Encoded {
                core: Box::new(core),
                invalid_text: e5.is_some(),
            },
            Err(_) => {
                eprintln!("Ethos research probe failed local model validation.");
                Self::Invalid
            }
        }
    }
}

pub(super) struct Backend {
    model: Model,
    pub(super) slot: Semaphore,
    managed: bool,
    installed: OnceLock<Model>,
    transfer: Mutex<Transfer>,
}

#[derive(Default)]
struct Transfer {
    fetching: bool,
    bytes: u64,
    error: Option<String>,
}

impl Backend {
    fn current(&self) -> &Model {
        self.installed.get().unwrap_or(&self.model)
    }

    pub(super) fn shared_bundle(&self) -> Option<Arc<Bundle>> {
        match self.current() {
            Model::Text(bundle) => Some(Arc::clone(bundle)),
            _ => None,
        }
    }

    pub(super) fn bundle(&self) -> Option<&Bundle> {
        match self.current() {
            Model::Text(bundle) => Some(bundle),
            _ => None,
        }
    }

    pub(super) fn configured(shadow: bool, data: &Path) -> Self {
        let manual = std::env::var_os("AIONEMA_ETHOS_BUNDLE");
        let managed = !shadow && manual.is_none() && std::env::var_os("AIONEMA_ETHOS_E5").is_none();
        let mut transfer = Transfer::default();
        let model = if managed {
            match hub::cached(data) {
                Ok(Some(bundle)) => Model::Text(Arc::new(bundle)),
                Ok(None) => Model::Unconfigured,
                Err(message) => {
                    transfer.error = Some(message);
                    Model::Unconfigured
                }
            }
        } else {
            manual
                .filter(|_| !shadow)
                .map_or(Model::Unconfigured, |path| Model::open(Path::new(&path)))
        };
        Self {
            model,
            slot: Semaphore::new(1),
            managed,
            installed: OnceLock::new(),
            transfer: Mutex::new(transfer),
        }
    }

    pub(super) fn download_status(&self) -> Value {
        let transfer = self.transfer.lock().unwrap_or_else(|e| e.into_inner());
        let total = hub::total_bytes();
        let (repo, revision, e5_repo, e5_revision) = hub::metadata();
        let ready = self.bundle().is_some();
        let status = if !self.managed {
            "manual"
        } else if ready {
            "ready"
        } else if transfer.fetching {
            "downloading"
        } else if transfer.error.is_some() {
            "failed"
        } else {
            "not_installed"
        };
        json!({"supported":self.managed && total!=0,"status":status,"total":total,
            "bytes":if ready {total}else{transfer.bytes},"error":transfer.error,
            "repo":repo,"revision":revision,"e5_repo":e5_repo,"e5_revision":e5_revision})
    }

    /// This operation owns no account/ledger lock. Downloaded assets are shared,
    /// but installation never enables a room by itself.
    pub(super) fn install(&self, data: &Path) -> Result<(), HostError> {
        if !self.managed {
            return Err(HostError::Bad("已设置手动模型路径，不能自动覆盖。"));
        }
        {
            let mut state = self.transfer.lock().unwrap_or_else(|e| e.into_inner());
            if self.bundle().is_some() {
                return Ok(());
            }
            if state.fetching {
                return Err(StoreError::Research("本机正在下载模型，请等待安装完成。").into());
            }
            *state = Transfer {
                fetching: true,
                ..Default::default()
            };
        }
        let result = hub::install(data, |done, total| {
            self.transfer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .bytes = done.min(total);
        });
        let mut state = self.transfer.lock().unwrap_or_else(|e| e.into_inner());
        state.fetching = false;
        match result {
            Ok(bundle) => {
                self.installed
                    .set(Model::Text(Arc::new(bundle)))
                    .map_err(|_| StoreError::Stale)?;
                Ok(())
            }
            Err(error) => {
                state.error = Some(error.clone());
                Err(HostError::ModelDownload(error))
            }
        }
    }

    pub(super) fn status(&self) -> (&'static str, &'static str) {
        match self.current() {
            Model::Unconfigured => ("unconfigured", "unconfigured"),
            Model::Invalid => ("invalid", "unconfigured"),
            Model::Encoded {
                invalid_text: true, ..
            } => ("ready", "invalid"),
            Model::Encoded { .. } => ("ready", "unconfigured"),
            Model::Text(_) => ("ready", "ready"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample<E, C> {
    events: Vec<E>,
    #[serde(default = "Vec::new")]
    candidates: Vec<C>,
}
type EncodedSample = Sample<EventInput, Candidate>;
type TextSample = Sample<TextEvent, TextCandidate>;

// Scope is extensible on older APIs. Probes accept only the bound room fields.
#[derive(Deserialize)]
#[serde(remote = "Scope", deny_unknown_fields)]
struct ExactScope {
    platform: String,
    account: String,
    audience: aionema_life::Audience,
    conversation: String,
    topic: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe<S> {
    life: LifeId,
    #[serde(deserialize_with = "ExactScope::deserialize")]
    scope: Scope,
    experiment: String,
    sample: S,
}

#[derive(PartialEq, Eq)]
struct Binding {
    life: LifeId,
    scope: Scope,
    branch: String,
    experiment: String,
    checkpoint: i64,
    expires_at: i64,
}

fn authorized(
    app: &App,
    room: &str,
    token: &str,
    who: &EditorIdentity,
) -> Result<Binding, HostError> {
    let op = app.settings()?.session(token)?;
    if op.name != who.operator || app.shadow {
        return Err(HostError::Forbidden);
    }
    let mut db = app.ledger()?;
    let scope = resolve(&db, room)?;
    let session = db
        .editor_status(who, &scope, &WallClock)?
        .ok_or(HostError::Forbidden)?;
    if session.mode != "experiment" || who.expected_branch.as_deref() != Some(&session.branch) {
        return Err(HostError::Forbidden);
    }
    let snapshot = db.snapshot()?;
    if snapshot.is_shadow() || snapshot.lifecycle() != Lifecycle::Active {
        return Err(HostError::Forbidden);
    }
    Ok(Binding {
        life: snapshot.birth().life_id,
        scope,
        branch: session.branch,
        experiment: session.experiment,
        checkpoint: session.checkpoint,
        expires_at: session.expires_at,
    })
}

fn failure(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"error":message}))).into_response()
}

trait Input {
    fn compute(
        self,
        model: &Model,
        basis: &Binding,
        cancel: &CancellationToken,
    ) -> Result<Response, HostError>;
}

impl Input for EncodedSample {
    fn compute(
        self,
        model: &Model,
        basis: &Binding,
        cancel: &CancellationToken,
    ) -> Result<Response, HostError> {
        let core = match model {
            Model::Encoded { core, .. } => core.as_ref(),
            Model::Text(bundle) => &bundle.core,
            _ => {
                return Ok(failure(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "当前部署的神经探针不可用。",
                ));
            }
        };
        let request = ReplayRequest {
            life: basis.life,
            scope: basis.scope.clone(),
            branch: basis.branch.clone(),
            initial_state: None,
            candidates: self.candidates,
            events: self.events,
        };
        let result = evaluate(core, basis, request, cancel)?;
        Ok(Json(result).into_response())
    }
}

impl Input for TextSample {
    fn compute(
        self,
        model: &Model,
        basis: &Binding,
        cancel: &CancellationToken,
    ) -> Result<Response, HostError> {
        let Model::Text(bundle) = model else {
            return Ok(failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "本机文本编码器不可用。请使用预编码样本。",
            ));
        };
        if !(1..=MAX_FRAMES).contains(&self.events.len())
            || self.candidates.len() > MAX_TEXT_CANDIDATES
        {
            return Err(HostError::Bad(
                "原文样本须包含 1 至 8 个事件，最多 8 个候选。",
            ));
        }
        let mut bytes = 0;
        for text in self
            .events
            .iter()
            .map(|e| &e.text)
            .chain(self.candidates.iter().map(|c| &c.text))
        {
            bytes += text.len();
            if text.len() > MAX_TEXT_BYTES || bytes > MAX_TOTAL_TEXT_BYTES {
                return Err(HostError::Bad("每条文本最多 1 KiB，合计最多 8 KiB。"));
            }
        }
        let request = TextRequest {
            life: basis.life,
            scope: basis.scope.clone(),
            branch: basis.branch.clone(),
            events: self.events,
            candidates: self.candidates,
        };
        let prepared = text::try_prepare(
            request,
            &bundle.projection,
            bundle.core.model().config(),
            |t| {
                if cancel.is_cancelled() {
                    return Err(aionema_runtime::ethos::Error::Invalid("probe cancelled"));
                }
                Ok(bundle.encoder.encode(t)?.embedding)
            },
        )
        .map_err(|_| HostError::Bad("无法编码原文样本，请检查事件顺序、文本、元数据与候选。"))?;
        let mut result = evaluate(&bundle.core, basis, prepared.request, cancel)?;
        result["traces"] = json!(prepared.traces);
        result["encoder_revision"] = json!(bundle.descriptor.revision);
        result["binding_sha256"] = json!(bundle.descriptor.binding_sha256);
        Ok(Json(result).into_response())
    }
}

fn run<S: Input>(
    app: App,
    room: String,
    token: String,
    who: EditorIdentity,
    x: Probe<S>,
    cancel: CancellationToken,
) -> Result<Response, HostError> {
    let basis = authorized(&app, &room, &token, &who)?;
    if x.life != basis.life || x.scope != basis.scope || x.experiment != basis.experiment {
        return Err(HostError::Forbidden);
    }
    // The blocking worker owns the permit even when its HTTP future times out or is dropped.
    let Ok(_permit) = app.ethos.slot.try_acquire() else {
        return Ok(failure(
            StatusCode::TOO_MANY_REQUESTS,
            "本机探针正在计算，请稍后重试。",
        ));
    };
    let result = x.sample.compute(app.ethos.current(), &basis, &cancel);
    // Reopen both stores at the result boundary: erasure, expiry, logout and branch closure
    // must discard a finished result, even if the request was authorized when it started.
    // The sample has no mainline inputs. Changes in other rooms do not invalidate this branch.
    if cancel.is_cancelled() || authorized(&app, &room, &token, &who)? != basis {
        return Err(HostError::Forbidden);
    }
    result
}

fn evaluate(
    core: &LoadedCore,
    basis: &Binding,
    mut input: ReplayRequest,
    cancel: &CancellationToken,
) -> Result<Value, HostError> {
    if !(1..=MAX_FRAMES).contains(&input.events.len()) {
        return Err(HostError::Bad("每个样本须包含 1 至 8 个事件。"));
    }
    if input
        .events
        .iter()
        .any(|e| e.mode == Mode::SelfReflection || e.caps[1] != 0.0 || e.evidence.is_some())
    {
        return Err(HostError::Bad(
            "网页探针仅接受 active、idle 或 padding 事件，身份写入上限须为零，证据引用须留空。",
        ));
    }
    // Resume only from the immediately preceding in-memory frame of this request.
    // Expose public action labels and scores, never user text, features, heads or tensors.
    let mut checkpoint = None;
    let mut ranks = Vec::new();
    let mut scores = Vec::new();
    let events = std::mem::take(&mut input.events);
    for event in events {
        if cancel.is_cancelled() {
            return Err(HostError::Forbidden);
        }
        let candidates = event.candidates.as_deref().unwrap_or(&input.candidates);
        let mut valid: Vec<_> = candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| c.valid)
            .map(|(i, c)| (i, c.type_id))
            .collect();
        let frame = ReplayRequest {
            events: vec![event],
            ..input.clone()
        };
        let result = replay(core, frame, checkpoint)
            .map_err(|_| HostError::Bad("样本未通过推理检查，请核对事件序号、特征与候选。"))?;
        scores.clear();
        if let Some(heads) = &result.heads {
            valid.sort_by(|(a, _), (b, _)| {
                heads.scores[*b]
                    .total_cmp(&heads.scores[*a])
                    .then_with(|| a.cmp(b))
            });
            for (i, type_id) in valid {
                scores.push(json!({"candidate_index":i,"type_id":type_id,"score":heads.scores[i]}));
            }
            if let Some(r) = result.ranks.first() {
                ranks.push(json!({
                    "sequence":r.sequence,"candidate_index":r.best,"type_id":scores[0]["type_id"],
                    "near_tie":r.near_tie,"margin":r.margin,"ranking":scores,
                }));
            }
        }
        checkpoint = Some(result.checkpoint);
    }
    let checkpoint = checkpoint.expect("validated nonempty trace");
    let s = &checkpoint.state;
    let mut sha = Sha256::new();
    for v in
        s.f.iter()
            .chain(&s.a)
            .chain(&s.p)
            .chain(&s.i)
            .chain(&s.plastic)
    {
        sha.update(v.to_le_bytes());
    }
    Ok(
        json!({"life":basis.life,"scope":basis.scope,"branch":basis.branch,"experiment":basis.experiment,
        "model_id":checkpoint.model.model_id,"model_sha256":checkpoint.model.model_sha256,
        "state_sha256":format!("{:x}",sha.finalize()),
        "checkpoint_sha256":checkpoint.checksum,"events":checkpoint.event_count,
        "ranks":ranks,"final_ranking":scores}),
    )
}

async fn probe<S: Input + DeserializeOwned + Send + 'static>(
    State(app): State<App>,
    Route(room): Route<String>,
    Extension(who): Extension<EditorIdentity>,
    headers: HeaderMap,
    body: Result<Json<Probe<S>>, JsonRejection>,
) -> Result<Response, HostError> {
    let token = cookie(&headers).ok_or(HostError::Unauthorized)?.to_owned();
    let x = match body {
        Ok(Json(x)) => x,
        // Serde diagnostics can contain the submitted value or an unknown field name.
        Err(err) => {
            let message = match err.status() {
                StatusCode::PAYLOAD_TOO_LARGE => "样本请求超过 256 KiB。",
                StatusCode::UNSUPPORTED_MEDIA_TYPE => "样本请求须使用 JSON。",
                _ => "样本格式无效，请检查样本类型和字段。",
            };
            return Ok(failure(err.status(), message));
        }
    };
    bounded(TIME_LIMIT, move |cancel| {
        run(app, room, token, who, x, cancel)
    })
    .await
}

pub(super) async fn bounded(
    limit: Duration,
    work: impl FnOnce(CancellationToken) -> Result<Response, HostError> + Send + 'static,
) -> Result<Response, HostError> {
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    match tokio::time::timeout(limit, blocking(move || work(cancel))).await {
        Ok(result) => result,
        Err(_) => Ok(failure(
            StatusCode::GATEWAY_TIMEOUT,
            "本机计算已超时，请缩短样本后重试。",
        )),
    }
}

#[cfg(test)]
#[tokio::test]
async fn timeout_discards_output_without_releasing_a_busy_worker() {
    let slot = Arc::new(Semaphore::new(1));
    let worker_slot = slot.clone();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (finish, release) = std::sync::mpsc::channel::<()>();
    let job = tokio::spawn(bounded(Duration::from_millis(50), move |token| {
        let _permit = worker_slot.try_acquire().unwrap();
        started.send(token).unwrap();
        release.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(StatusCode::OK.into_response())
    }));
    let token = ready.await.unwrap();
    let response = job.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    assert!(token.is_cancelled());
    assert!(slot.try_acquire().is_err());
    finish.send(()).unwrap();
    let _permit = tokio::time::timeout(Duration::from_secs(5), slot.acquire())
        .await
        .unwrap()
        .unwrap();
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .merge(intervention::routes())
        .route(
            "/api/rooms/{room}/research/ethos",
            post(probe::<EncodedSample>),
        )
        .route(
            "/api/rooms/{room}/research/ethos/text",
            post(probe::<TextSample>),
        )
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}
