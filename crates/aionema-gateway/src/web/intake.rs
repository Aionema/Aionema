//! Authenticated file review. The browser sends bytes, never host paths.
mod birth;
mod live;
mod progress;
use super::*;
use aionema_migration::{
    Intake, inspect_upload,
    transfer::{self, Mapping},
};
use hmac::{Hmac, Mac};

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum File {
    Inline { name: String, data: String },
    Cached { upload: String },
}
impl File {
    fn inline(&self) -> Result<Arc<Intake>, HostError> {
        let Self::Inline { name, data } = self else {
            return Err(HostError::Forbidden);
        };
        if name.is_empty() || name.len() > 240 || name.contains(['\\', '/']) {
            return Err(HostError::Bad("invalid upload name"));
        }
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| HostError::Bad("invalid file encoding"))?;
        Ok(Arc::new(inspect_upload(name, &bytes)?.for_chat_import()))
    }
    fn resolve(
        &self,
        cache: &live::Backups,
        who: &EditorIdentity,
        map: &Mapping,
    ) -> Result<Arc<Intake>, HostError> {
        match self {
            Self::Inline { .. } => self.inline(),
            Self::Cached { upload } => cache.read(upload, who, map.life),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestBody {
    file: File,
    mapping: Mapping,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    file: File,
    mapping: Mapping,
    receipt: String,
    ticket: String,
}
fn sign(who: &EditorIdentity, receipt: &str) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(who.login.as_bytes())
        .expect("HMAC permits any key length");
    mac.update(b"aionema-import-review-v1\0");
    mac.update(receipt.as_bytes());
    format!("{:x}", mac.finalize().into_bytes())
}
fn listing(src: &Intake, compact: bool) -> Value {
    let mut origins = std::collections::BTreeMap::new();
    for row in &src.entries {
        for o in &row.origins {
            let current = origins.entry(&o.key).or_insert(None);
            if current.is_none() {
                *current = o.audience.clone();
            }
        }
    }
    let items=src.entries.iter().map(|e|{
        if compact {
            json!({"key":e.item.key,"category":e.item.category,"status":e.item.status,"title":e.item.title})
        }else{
            json!({"key":e.item.key,"category":e.item.category,
                "title":e.item.title,"status":e.item.status,"parents":e.item.parents,"origins":e.origins})
        }
    }).collect();
    let mut result = json!({"source":src.source,"origins":origins});
    result["items"] = Value::Array(items);
    result
}

async fn inspect(Json(file): Json<File>) -> Result<Json<Value>, HostError> {
    blocking(move || Ok(Json(listing(file.inline()?.as_ref(), false)))).await
}
async fn preview(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(cache): Extension<live::Backups>,
    Extension(tracker): Extension<progress::Tracker>,
    Json(x): Json<RequestBody>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        if x.mapping.birth_persona.is_some() {
            return Err(HostError::Bad("birth requires a staged ledger"));
        }
        let src = x.file.resolve(&cache, &who, &x.mapping)?;
        tracker.report("mapping", 0, 0);
        let review = transfer::review_with_progress(
            &life_path(&app.data),
            &src,
            &x.mapping,
            &WallClock,
            &mut |done, total| tracker.counter("replay", done, total),
        )?;
        let ticket = sign(&who, &review.impact.receipt);
        Ok(Json(json!({"review":review,"ticket":ticket})))
    })
    .await
}
async fn apply(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Extension(cache): Extension<live::Backups>,
    Extension(tracker): Extension<progress::Tracker>,
    Json(x): Json<Commit>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        if x.mapping.birth_persona.is_some()
            || !bool::from(x.ticket.as_bytes().ct_eq(sign(&who, &x.receipt).as_bytes()))
        {
            return Err(HostError::Forbidden);
        }
        let src = x.file.resolve(&cache, &who, &x.mapping)?;
        tracker.report("mapping", 0, 0);
        let settings = app.settings()?;
        let mut db = app.ledger()?;
        let result = settings.with_registry(&mut db, Some(&who), |_, _, db| {
            let prepared = transfer::prepare(&src, &x.mapping)?;
            if db.snapshot()?.birth().life_id != x.mapping.life {
                return Err(HostError::Forbidden);
            }
            let impact = db.apply_import_streamed(
                &prepared.batch,
                &mut |id| src.load_image(id),
                &x.receipt,
                Some(&who),
                &WallClock,
                &mut |done, total| tracker.counter("write", done, total),
            )?;
            Ok(json!({"impact":impact,"omitted":prepared.omitted}))
        })?;
        if let File::Cached { upload } = x.file {
            cache.discard(&upload, &who);
        }
        Ok(Json(result))
    })
    .await
}
pub(super) fn routes() -> Router<App> {
    let hub = progress::Hub::default();
    Router::new()
        .merge(birth::routes())
        .route("/api/intake/backup", post(live::upload))
        .route("/api/intake/backup/cancel", post(live::cancel))
        .route("/api/intake/progress", get(progress::read))
        .route("/api/intake/inspect", post(inspect))
        .route("/api/intake/preview", post(preview))
        .route("/api/intake/apply", post(apply))
        .route_layer(middleware::from_fn_with_state(hub.clone(), progress::track))
        .layer(Extension(live::Backups::default()))
        .layer(Extension(hub))
}
