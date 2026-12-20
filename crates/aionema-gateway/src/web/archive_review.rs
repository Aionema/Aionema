//! Administrator archive browsing and review of unproven message receipts.
use super::*;
use aionema_runtime::store::archive::{ArchiveReview, ReviewAction, ReviewChange, ReviewStatus};
use hmac::{Hmac, Mac};

const PAGE: u32 = 25;
#[derive(Deserialize)]
struct Listing {
    status: Option<ReviewStatus>,
    #[serde(default)]
    offset: u64,
}
#[derive(Deserialize)]
struct Item {
    event: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    event: String,
    version: u64,
    action: ReviewAction,
    reason: String,
    ticket: String,
}

fn ticket(
    who: &EditorIdentity,
    life: aionema_life::LifeId,
    scope: &Scope,
    r: &ArchiveReview,
) -> Result<String, HostError> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(who.login.as_bytes())
        .expect("HMAC permits any key length");
    mac.update(b"aionema-archive-receipt-attestation-v1\0");
    mac.update(&serde_json::to_vec(&(
        life, scope, &r.event, r.version, &r.status,
    ))?);
    Ok(format!("{:x}", mac.finalize().into_bytes()))
}
async fn list(
    State(app): State<App>,
    Route(room): Route<String>,
    Query(q): Query<Listing>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let mut rows = db.archive_reviews_page(&scope, q.status, q.offset, PAGE + 1)?;
        let has_more = rows.len() > PAGE as usize;
        rows.truncate(PAGE as usize);
        Ok(Json(
            json!({"items":rows,"offset":q.offset,"has_more":has_more}),
        ))
    })
    .await
}
#[derive(Deserialize)]
struct HistoryPage {
    #[serde(default)]
    offset: u64,
}

async fn history(
    State(app): State<App>,
    Route(room): Route<String>,
    Query(query): Query<HistoryPage>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        let scope = resolve(&db, &room)?;
        let mut rows = db.archive_history(&scope, query.offset, PAGE + 1)?;
        let has_more = rows.len() > PAGE as usize;
        rows.truncate(PAGE as usize);
        let items: Vec<_> = rows.into_iter().map(|row|{
            let item = row.item;
            let meta = &item.metadata;
            let sender = ["user_cardname","user_nickname","user_id"].into_iter()
                .filter_map(|field| meta[field].as_str()).find(|s| !s.trim().is_empty());
            let media: Vec<_> = row.attachments.into_iter().map(|m|json!({
                "room":room_id(&m.scope),"event":m.event,"category":m.category,
                "status":m.status,"description":m.description,"has_file":m.has_file
            })).collect();
            json!({"event":row.event,"category":item.category,"text":item.text,"review":row.review,
                "sender":sender,"direction":meta["direction"],"timestamp":meta["timestamp"],
                "processed":meta["processed_plain_text"],"persona":item.persona,
                "media":media,"resource_status":meta["resource_status"],
                "unlinked":meta["media_refs"].as_array().map_or(0,Vec::len).saturating_sub(media.len())})
        }).collect();
        Ok(Json(json!({"items":items,"offset":query.offset,"has_more":has_more})))
    }).await
}

async fn original(
    State(app): State<App>,
    Route(room): Route<String>,
    Query(q): Query<Item>,
) -> Result<Response, HostError> {
    blocking(move || {
        let db = Ledger::open_read_only(life_path(&app.data))?;
        let scope = resolve(&db, &room)?;
        let (mime, bytes) = db
            .archived_original(&scope, &q.event)?
            .ok_or(HostError::NotFound)?;
        let file = match mime.as_str() {
            "image/jpeg" => "attachment; filename=archive.jpg",
            "image/png" => "attachment; filename=archive.png",
            "image/webp" => "attachment; filename=archive.webp",
            "image/gif" => "attachment; filename=archive.gif",
            _ => return Err(HostError::NotFound),
        };
        Ok((
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, file),
            ],
            Body::from(bytes),
        )
            .into_response())
    })
    .await
}

async fn detail(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Query(q): Query<Item>,
) -> Result<Json<Value>, HostError> {
    blocking(move||{
        let db=app.ledger()?;let scope=resolve(&db,&room)?;
        let detail=db.archive_review(&scope,&q.event)?.ok_or(HostError::NotFound)?;
        let material=&detail.archive.material;
        let grant=if app.is_shadow(){None}else{Some(ticket(&who,db.snapshot()?.birth().life_id,&scope,&detail.review)?)};
        Ok(Json(json!({"review":detail.review,"history":detail.history,"ticket":grant,
            "source":{"text":material.text,"key":material.key,"actor":material.actor,"at":material.source_time_ms,
                "original":material.metadata,"namespace":detail.archive.namespace,"sha256":detail.archive.archive_sha256}})))
    }).await
}
async fn change(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(room): Route<String>,
    Json(x): Json<Change>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let mut db = app.ledger()?;
        let scope = resolve(&db, &room)?;
        let settings = app.settings()?;
        let result = settings.with_registry(&mut db, Some(&who), |_, _, db| {
            let detail = db
                .archive_review(&scope, &x.event)?
                .ok_or(HostError::NotFound)?;
            let signed = ticket(&who, db.snapshot()?.birth().life_id, &scope, &detail.review)?;
            if x.version != detail.review.version {
                return Err(StoreError::Stale.into());
            }
            if !bool::from(x.ticket.as_bytes().ct_eq(signed.as_bytes())) {
                return Err(HostError::Forbidden);
            }
            let next = db.review_archive_entry(
                &who,
                &scope,
                &x.event,
                ReviewChange {
                    version: x.version,
                    action: x.action,
                    reason: &x.reason,
                },
                &WallClock,
            )?;
            Ok(json!({"review":next.review,"history":next.history}))
        })?;
        Ok(Json(result))
    })
    .await
}
pub(super) fn routes(shadow: bool) -> Router<App> {
    let queries = Router::new()
        .route("/api/rooms/{room}/archive-history", get(history))
        .route("/api/rooms/{room}/archive-original", get(original))
        .route("/api/rooms/{room}/archive-reviews", get(list))
        .route("/api/rooms/{room}/archive-reviews/item", get(detail));
    if shadow {
        queries
    } else {
        queries.route("/api/rooms/{room}/archive-reviews/item", post(change))
    }
}
