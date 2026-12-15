//! Authenticated file review. The browser sends bytes, never host paths.
mod birth;
use super::*;
use aionema_migration::{
    Intake, inspect_upload,
    transfer::{self, Mapping},
};
use hmac::{Hmac, Mac};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    data: String,
}
impl File {
    fn inspect(&self) -> Result<Intake, HostError> {
        if self.name.is_empty() || self.name.len() > 240 || self.name.contains(['\\', '/']) {
            return Err(HostError::Bad("invalid upload name"));
        }
        let bytes = STANDARD
            .decode(&self.data)
            .map_err(|_| HostError::Bad("invalid file encoding"))?;
        Ok(inspect_upload(&self.name, &bytes)?)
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
async fn inspect(Json(file): Json<File>) -> Result<Json<Value>, HostError> {
    blocking(move ||{
        let src=file.inspect()?;
        let mut origins=std::collections::BTreeMap::new();
        for row in &src.entries{
            for o in &row.origins {
                let current=origins.entry(&o.key).or_insert(None);
                if current.is_none(){*current=o.audience.clone();}
            }
        }
        let items:Vec<_>=src.entries.iter().map(|e|json!({"key":e.item.key,"category":e.item.category,
            "title":e.item.title,"status":e.item.status,"parents":e.item.parents,"origins":e.origins})).collect();
        Ok(Json(json!({"source":src.source,"origins":origins,"items":items})))
    }).await
}
async fn preview(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<RequestBody>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        if x.mapping.birth_persona.is_some() {
            return Err(HostError::Bad("birth requires a staged ledger"));
        }
        let src = x.file.inspect()?;
        let review = transfer::review(&life_path(&app.data), &src, &x.mapping, &WallClock)?;
        let ticket = sign(&who, &review.impact.receipt);
        Ok(Json(json!({"review":review,"ticket":ticket})))
    })
    .await
}
async fn apply(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(x): Json<Commit>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        if x.mapping.birth_persona.is_some()
            || !bool::from(x.ticket.as_bytes().ct_eq(sign(&who, &x.receipt).as_bytes()))
        {
            return Err(HostError::Forbidden);
        }
        let src = x.file.inspect()?;
        let settings = app.settings()?;
        let mut db = app.ledger()?;
        let result = settings.with_registry(&mut db, Some(&who), |_, _, db| {
            let prepared = transfer::prepare(&src, &x.mapping)?;
            if db.snapshot()?.birth().life_id != x.mapping.life {
                return Err(HostError::Forbidden);
            }
            let impact = db.apply_reviewed_import(
                &prepared.batch,
                &prepared.images,
                &x.receipt,
                Some(&who),
                &WallClock,
            )?;
            Ok(json!({"impact":impact,"omitted":prepared.omitted}))
        })?;
        Ok(Json(result))
    })
    .await
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .merge(birth::routes())
        .route("/api/intake/inspect", post(inspect))
        .route("/api/intake/preview", post(preview))
        .route("/api/intake/apply", post(apply))
}
