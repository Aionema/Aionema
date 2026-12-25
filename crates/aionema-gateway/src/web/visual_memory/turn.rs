//! Only a reference crosses the background boundary. Image bytes, captions and
//! lookup text are acquired after the relevant authorization and daily claim.
use super::*;
use aionema_runtime::{
    DecisionPlan, TokenQuote, VisualBasis,
    provider::{
        ApiModel,
        tasks::{Picture, TaskInput, TaskOutput},
    },
    store::personality::PersonalityBasis,
};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Source {
    app: App,
    life: LifeId,
    generation: String,
    image_generation: Option<String>,
    scope: Scope,
    id: String,
}

impl Source {
    fn authorized<T>(
        &self,
        work: impl FnOnce(&mut Ledger, &Connection, &Services, &Policy) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let mut db = self.app.ledger()?;
        self.app.settings()?.with_plugin_host(|c| {
            let services = Services::read(&self.app, c, &db)?;
            let policy = resolve_policy(c, &mut db, &services)?;
            if self.life != services.life
                || policy.generation.as_ref() != Some(&self.generation)
                || !policy.permits(&self.scope)
                || !db.eligible_visual(&self.generation, &self.scope, &self.id, &WallClock)?
            {
                return Err(StoreError::Stale.into());
            }
            work(&mut db, c, &services, &policy)
        })
    }

    fn perform(&self, kind: &str) -> Result<Option<Vec<f32>>, HostError> {
        enum Sample {
            Image(Vec<u8>),
            Text(String),
        }
        let prepared = self.authorized(|db, c, services, policy| {
            let (task, target) = match kind {
                "describe" => (ModelTask::Vision, &services.vision),
                "image"
                    if self.image_generation.is_some()
                        && self.image_generation.as_deref() == policy.image_generation() =>
                {
                    (ModelTask::ImageEmbedding, &services.image_embedding)
                }
                "embed" | "query" if policy.semantic => {
                    (ModelTask::TextEmbedding, &services.embedding)
                }
                _ => return Ok(None),
            };
            let (pin, probe) = target.as_ref().ok_or(StoreError::Stale)?;
            let model =
                local_e5::Runner::connect(&self.app, c, self.life, pin, task, Some(&self.scope))?
                    .with_instructions(services.prompts.clone(), policy.vision_output_tokens);
            let snapshot = db.snapshot()?;
            let event = snapshot.event(&self.id).ok_or(StoreError::Stale)?;
            let sample = match kind {
                "describe" | "image" => {
                    let EventKind::Message {
                        media: Some(media), ..
                    } = &event.kind
                    else {
                        return Ok(None);
                    };
                    let (_, bytes) = db
                        .chat_media(&self.scope, &media.digest)?
                        .ok_or(StoreError::Stale)?;
                    if media.animated || media.mime == "image/gif" {
                        if !policy.first_frame {
                            return Ok(None);
                        }
                        let Ok(png) = aionema_runtime::provider::tasks::first_frame_png(&bytes)
                        else {
                            return Ok(None);
                        };
                        Sample::Image(png)
                    } else {
                        Sample::Image(bytes)
                    }
                }
                "embed" => {
                    let Some(item) =
                        db.planning_picture(&self.generation, &self.scope, &self.id, &WallClock)?
                    else {
                        return Ok(None);
                    };
                    let mut text = item.picture.index_text();
                    if !item.caption.trim().is_empty() {
                        text.push('\n');
                        text.extend(item.caption.chars().take(500));
                    }
                    Sample::Text(text)
                }
                _ => {
                    if event.text.trim().is_empty()
                        || event.text.len() > 8192
                        || !db.has_visual_index(&self.generation, &self.scope)?
                    {
                        return Ok(None);
                    }
                    Sample::Text(event.text.clone())
                }
            };
            let claimed = if kind == "image" {
                db.claim_image_embedding(
                    &self.generation,
                    policy.image_generation().ok_or(StoreError::Stale)?,
                    &self.scope,
                    &self.id,
                    policy.daily_limit,
                    &WallClock,
                )?
            } else {
                db.claim_visual(
                    &self.generation,
                    &self.scope,
                    &self.id,
                    kind,
                    policy.daily_limit,
                    &WallClock,
                )?
            };
            if !claimed {
                return Ok(None);
            }
            Ok(Some((model, probe.clone(), sample)))
        })?;
        let Some((model, probe, sample)) = prepared else {
            return Ok(None);
        };
        let input = match &sample {
            Sample::Image(bytes) if kind == "image" => TaskInput::ImageEmbedding(bytes),
            Sample::Image(bytes) => TaskInput::Vision(bytes),
            Sample::Text(text) => TaskInput::TextEmbedding(text),
        };
        let outcome = model.run_task(&self.scope, &probe, input, kind == "query");
        self.authorized(|db, _, _, policy| {
            if kind == "image" {
                let generation = self.image_generation.as_deref().ok_or(StoreError::Stale)?;
                if policy.image_generation() != Some(generation) {
                    return Err(StoreError::Stale.into());
                }
                let values = match outcome.map(|response| response.output) {
                    Ok(TaskOutput::Embedding(values)) => Some(values),
                    _ => None,
                };
                db.finish_image_embedding(
                    &self.generation,
                    generation,
                    &self.scope,
                    &self.id,
                    values.as_deref(),
                    &WallClock,
                )?;
                return Ok(None);
            }
            match outcome.map(|response| response.output) {
                Ok(TaskOutput::Description(raw)) if kind == "describe" => {
                    if let Ok(picture) = Picture::parse(&raw) {
                        db.record_picture(
                            &self.generation,
                            &self.scope,
                            &self.id,
                            picture,
                            &WallClock,
                        )?;
                        return Ok(None);
                    }
                }
                Ok(TaskOutput::Embedding(values)) if kind == "query" => {
                    db.finish_visual_query(&self.generation, &self.scope, &self.id, &WallClock)?;
                    return Ok(Some(values));
                }
                Ok(TaskOutput::Embedding(values)) if kind == "embed" => {
                    db.record_embedding(
                        &self.generation,
                        &self.scope,
                        &self.id,
                        &values,
                        &WallClock,
                    )?;
                    return Ok(None);
                }
                _ => {}
            }
            db.visual_failure(&self.generation, &self.id, kind, &WallClock)?;
            Ok(None)
        })
    }

    fn index(&self, image: bool, semantic: bool) -> Option<Vec<f32>> {
        if !image {
            return self.perform("query").ok().flatten();
        }
        if self.image_generation.is_some() {
            // The image and caption indexes have independent grants.
            let _ = self.perform("image");
        }
        if semantic {
            let _ = self.perform("embed");
        }
        None
    }

    fn recall(&self, image: bool, semantic: bool) -> Result<Vec<VisualItem>, HostError> {
        let start = Instant::now();
        // Incoming turns already run in Life order. Finish the current
        // description under the vision profile's timeout before planning,
        // even if all background index workers are busy.
        if image {
            let reused = self.authorized(|db, _, _, _| {
                Ok(db.reuse_picture(&self.generation, &self.scope, &self.id, &WallClock)?)
            })?;
            if !reused {
                self.perform("describe")?;
            }
        }
        let mut vector = None;
        if let Some(slot) = (semantic || (image && self.image_generation.is_some()))
            .then(|| self.app.vision_slots.clone().try_acquire_owned().ok())
            .flatten()
        {
            let source = self.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            let log = aionema_runtime::provider::diagnostics::collector();
            let worker = std::thread::Builder::new()
                .name("aionema-vision-index".into())
                .spawn(move || {
                    let _slot = slot;
                    let _ = tx.send(log.run(|| source.index(image, semantic)));
                });
            if worker.is_ok() {
                let budget = Duration::from_millis(if image { 3500 } else { 900 });
                vector = rx
                    .recv_timeout(budget.saturating_sub(start.elapsed()))
                    .ok()
                    .flatten();
            }
        }
        self.authorized(|db, _, _, policy| {
            let mut rows =
                db.recall_pictures(&self.generation, &self.scope, &self.id, vector.as_deref())?;
            if self.image_generation.is_none()
                || self.image_generation.as_deref() != policy.image_generation()
            {
                rows.retain(|p| !uses_image_vector(p));
            }
            Ok(rows)
        })
    }
}

fn uses_image_vector(item: &VisualItem) -> bool {
    item.match_kind.as_deref() == Some("visual_similarity")
}

struct VisualPlanner {
    model: ApiModel,
    source: Source,
    pictures: Vec<VisualItem>,
    basis: VisualBasis,
}

impl VisualPlanner {
    fn request(&self, ctx: &Context) -> Result<Context, String> {
        let mut request = ctx.clone();
        if self.source.scope != ctx.question.scope || self.source.id != ctx.question.id {
            return Err("visual source changed".into());
        }
        self.source
            .authorized(|db, _, _, policy| {
                if self.basis.image_generation.is_some()
                    && policy.image_generation() != self.basis.image_generation.as_deref()
                {
                    return Err(StoreError::Stale.into());
                }
                for picture in &self.pictures {
                    let live = if picture.event == self.source.id {
                        db.planning_picture(
                            &self.source.generation,
                            &self.source.scope,
                            &picture.event,
                            &WallClock,
                        )?
                    } else {
                        db.lookup_picture(
                            &self.source.generation,
                            &self.source.scope,
                            &picture.event,
                        )?
                    };
                    if live.is_none_or(|item| !item.same_observation(picture)) {
                        return Err(StoreError::Stale.into());
                    }
                }
                Ok(())
            })
            .map_err(|_| "visual authorization changed".to_owned())?;
        request
            .chat
            .as_mut()
            .ok_or("missing chat context")?
            .pictures
            .clone_from(&self.pictures);
        Ok(request)
    }
}

fn sticker_candidate(ctx: &Context, plan: &DecisionPlan) -> Option<aionema_runtime::Hint> {
    use aionema_runtime::{Hint, LearnedKind, MediaPresentation};
    let chat = ctx.chat.as_ref()?;
    if plan.model.is_none()
        || plan.tool.is_some()
        || chat.recall_target.is_some()
        || chat.tool_result.is_some()
        || chat.required_retry
        || !ctx.knowledge.is_empty()
        || plan.meaning.as_ref().is_some_and(|m| m.privacy.private())
    {
        return None;
    }
    let EventKind::Message {
        media: Some(media), ..
    } = &ctx.question.kind
    else {
        return None;
    };
    let source = chat.pictures.iter().find(|item| {
        item.event == ctx.question.id
            && item.scope == ctx.question.scope
            && item.digest == media.digest
            && item.match_kind.is_none()
    })?;
    let picture = &source.picture;
    let declared = media.presentation == Some(MediaPresentation::Sticker);
    if picture.category != "sticker"
        && !(declared
            && matches!(
                picture.category.as_str(),
                "illustration" | "other" | "unknown"
            ))
    {
        return None;
    }
    // Never use another picture's description as a label for this one.
    if chat.pictures.len() == 1 {
        if let Some(hint) = plan.learning.iter().find(|h| {
            h.kind == LearnedKind::Sticker
                && h.claim.is_none()
                && h.quote == media.digest
                && !h.label.trim().is_empty()
                && h.label.chars().count() <= 128
                && !h.detail.trim().is_empty()
                && h.kind.detail_fits(&h.detail)
        }) {
            return Some(hint.clone());
        }
    }
    // The verified vision model can independently supply an interpretation
    // even on a silent planner turn. Do not copy OCR or uncertain fragments.
    Some(Hint {
        kind: LearnedKind::Sticker,
        label: picture.tags.first().cloned().unwrap_or_else(|| {
            if picture.description.chars().count() <= 128 {
                picture.description.clone()
            } else {
                "Sticker".into()
            }
        }),
        detail: picture.description.clone(),
        quote: media.digest.clone(),
        claim: None,
    })
}

impl Model for VisualPlanner {
    fn planner_stopped(&self) -> bool {
        self.model.planner_stopped()
    }

    fn take_turn_notes(&mut self) -> Option<aionema_runtime::provider::turn_notes::Notes> {
        self.model.take_turn_notes()
    }

    fn replyer(&self) -> Option<&aionema_runtime::store::chat_roles::Replyer> {
        self.model.replyer()
    }
    fn begin_reply(&mut self, draft: Option<&str>) -> Result<(), String> {
        self.model.begin_reply(draft)
    }
    fn chat_current(&self) -> bool {
        self.model.chat_current()
    }

    fn search_service(&self) -> Option<&dyn aionema_runtime::provider::search::SearchService> {
        self.model.search_service()
    }

    fn personality_basis(&self) -> Option<&PersonalityBasis> {
        self.model.personality_basis()
    }
    fn visual_basis(&self) -> Option<&VisualBasis> {
        Some(&self.basis)
    }
    fn token_quote(&self, ctx: &Context) -> Result<TokenQuote, String> {
        self.model.token_quote(&self.request(ctx)?)
    }
    fn decide(&mut self, ctx: &Context) -> Result<Choice, String> {
        self.plan(ctx).map(|p| p.choice)
    }
    fn plan(&mut self, ctx: &Context) -> Result<DecisionPlan, String> {
        let request = self.request(ctx)?;
        let mut plan = self.model.plan(&request)?;
        // Preserve the ban on general learning from visual context. A sticker
        // belongs only to its own current source and its separate Life policy.
        let sticker = sticker_candidate(&request, &plan);
        plan.learning = sticker.into_iter().collect();
        plan.knowledge = None;
        if self.request(ctx).is_err() {
            plan.learning.clear();
            plan.tool = None;
            plan.choice = Choice::Silence
        }
        Ok(plan)
    }
}

pub(in crate::web) fn plan(
    app: &App,
    db: &mut Ledger,
    scope: &Scope,
    id: &str,
    version: i64,
    model: ApiModel,
) -> Result<(), HostError> {
    let state = db.snapshot()?;
    let life = state.birth().life_id;
    let policy = app
        .settings()?
        .with_plugin_host(|c| Policy::read(c, life))?;
    if state.allows_chat_hooks(id) && policy.permits(scope) {
        if let Some(generation) = policy.generation {
            let image = state
                .event(id)
                .is_some_and(|e| matches!(e.kind, EventKind::Message { media: Some(_), .. }));
            let source = Source {
                app: app.clone(),
                life,
                generation,
                image_generation: policy.image.map(|grant| grant.generation),
                scope: scope.clone(),
                id: id.to_owned(),
            };
            let pictures = source.recall(image, policy.semantic).unwrap_or_default();
            if !db.snapshot()?.needs_plan(id) {
                return Ok(());
            }
            if !pictures.is_empty() {
                let basis = VisualBasis {
                    generation: source.generation.clone(),
                    image_generation: source
                        .image_generation
                        .clone()
                        .filter(|_| pictures.iter().any(uses_image_vector)),
                    sources: pictures.iter().map(VisualItem::evidence).collect(),
                };
                return plugins::decide(
                    app,
                    db,
                    id,
                    version,
                    VisualPlanner {
                        model,
                        source,
                        pictures,
                        basis,
                    },
                    true,
                );
            }
        }
    }
    plugins::decide(app, db, id, version, model, true)
}
