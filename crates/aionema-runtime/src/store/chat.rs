//! Native chat ingestion, scoped media and the operator's read-only catalog.

use super::*;
use crate::dialogue::Transcript;
use crate::{DialogueLine, EventKind, Learned, LearnedKind, LineRef, MediaRef, ReplyThread};
use crate::{Receipt, Stage};
use aionema_life::{Grant, Scope};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Cursor;

pub const MAX_MEDIA: usize = 2 * 1024 * 1024;
/// OneBot supplies an event-local classification, never a reusable URL
/// or remote path. Telegram can also supply a scoped resend handle.
pub enum PlatformMedia {
    Onebot(crate::MediaPresentation),
    Telegram { kind: String, handle: String },
}

pub struct ChatInput {
    pub interaction: Option<crate::Interaction>,
    pub platform_fingerprint: Option<String>,
    pub reply_to: Option<crate::ReplyRef>,
    pub platform_media: Option<PlatformMedia>,
    pub id: String,
    pub scope: Scope,
    pub speaker: String,
    pub display: String,
    pub text: String,
    pub addressed: bool,
    pub platform_time: Option<i64>,
    pub attachment: Option<Vec<u8>>,
}

/// Validate a live attachment using the ordinary chat limits.
pub fn validate_image(bytes: &[u8]) -> Result<MediaRef> {
    inspect(bytes)
}

pub(crate) fn inspect(bytes: &[u8]) -> Result<MediaRef> {
    inspect_bounded(bytes, MAX_MEDIA, 4096)
}

pub(super) fn inspect_bounded(bytes: &[u8], max_bytes: usize, max_edge: u32) -> Result<MediaRef> {
    use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(Error::InvalidEvent.into());
    }
    let format = image::guess_format(bytes).map_err(|_| Error::InvalidEvent)?;
    let mime = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        ImageFormat::WebP => "image/webp",
        _ => return Err(Error::InvalidEvent.into()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    // A tall screenshot may use the same pixel budget as a square photo.
    // Charge the output buffer before decoding, as ImageReader::decode does.
    let mut decoder = reader.into_decoder().map_err(|_| Error::InvalidEvent)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > 4096 * 4096 {
        return Err(Error::InvalidEvent.into());
    }
    let mut remaining = limits.clone();
    remaining
        .reserve(decoder.total_bytes())
        .map_err(|_| Error::InvalidEvent)?;
    decoder
        .set_limits(remaining)
        .map_err(|_| Error::InvalidEvent)?;
    image::DynamicImage::from_decoder(decoder).map_err(|_| Error::InvalidEvent)?;
    let animated = match format {
        ImageFormat::Gif => {
            use image::{AnimationDecoder, codecs::gif::GifDecoder};
            let mut decoder =
                GifDecoder::new(Cursor::new(bytes)).map_err(|_| Error::InvalidEvent)?;
            decoder
                .set_limits(limits)
                .map_err(|_| Error::InvalidEvent)?;
            decoder
                .into_frames()
                .nth(1)
                .transpose()
                .map_err(|_| Error::InvalidEvent)?
                .is_some()
        }
        ImageFormat::Png => image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), limits)
            .and_then(|d| d.is_apng())
            .map_err(|_| Error::InvalidEvent)?,
        ImageFormat::WebP => image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
            .map_err(|_| Error::InvalidEvent)?
            .has_animation(),
        _ => false,
    };
    Ok(MediaRef {
        presentation: None,
        animated,
        digest: format!("{:x}", Sha256::digest(bytes)),
        mime: mime.into(),
        bytes: bytes.len() as u64,
    })
}

pub(super) fn verify_media(tx: &Transaction<'_>, scope: &Scope, m: &MediaRef) -> Result<()> {
    let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_media WHERE scope=?1 AND digest=?2 AND mime=?3 AND length(data)=?4)",
        params![serde_json::to_string(scope)?,m.digest,m.mime,i64::try_from(m.bytes).map_err(|_|Error::InvalidEvent)?],|r|r.get(0))?;
    if !valid {
        return Err(Error::InvalidEvent.into());
    }
    Ok(())
}

pub(super) fn store_media(
    tx: &Transaction<'_>,
    state: &mut Snapshot,
    scope: &Scope,
    m: &MediaRef,
    bytes: &[u8],
) -> Result<()> {
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO chat_media VALUES (?1,?2,?3,?4)",
        params![serde_json::to_string(scope)?, m.digest, m.mime, bytes],
    )?;
    if inserted > 0 {
        if let Some(a) = &mut state.attention {
            a.charge_bytes(scope, m.bytes)?;
        }
    }
    Ok(())
}

pub(super) fn retire_media(tx: &Transaction<'_>, state: &Snapshot, id: &str) -> Result<()> {
    let Some(event) = state.event(id) else {
        return Ok(());
    };
    if matches!(event.kind, EventKind::Message { media: Some(_), .. }) {
        // A sticker may have several operator-supplied replacements. Recheck
        // every retained media reference in this scope after the withdrawal.
        governance::purge_unreferenced_media(
            tx,
            state,
            &event.scope,
            &serde_json::to_string(&event.scope)?,
        )?;
    }
    Ok(())
}

/// A current, same-room view of one source present in a delivered reply's recorded decision.
#[derive(serde::Serialize)]
pub struct ReplySource {
    pub event: String,
    pub kind: String,
    pub speaker: String,
    pub text: String,
    pub message: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture_version: Option<u64>,
}
impl Snapshot {
    pub fn queued_action(&self, id: &str) -> Option<&crate::Action> {
        self.subject.outbox.get(id).map(|q| &q.action)
    }
    pub fn receipt_event(&self, scope: &Scope, receipt: &str) -> Option<String> {
        self.trace().iter().rev().find(|row|matches!(&row.stage,crate::Stage::Receipt(crate::Receipt::Delivered(r)) if r==receipt)
            && self.event(&row.event).is_some_and(|e|e.scope==*scope)).map(|r|r.event.clone())
    }
    pub fn queued_reply(&self, id: &str) -> bool {
        self.subject.outbox.contains_key(id)
    }
    pub fn grants(&self) -> &[Grant] {
        self.subject.grants()
    }
    pub fn dialogue(&self, scope: &Scope) -> Vec<DialogueLine> {
        self.subject.dialogue_history(scope, None)
    }
    /// Resolve a current, quotable line, including delivery confirmation for answers.
    pub fn can_quote(&self, scope: &Scope, anchor: &LineRef) -> bool {
        self.subject.grant(scope).is_some_and(|g| g.can_send)
            && Transcript::new(&self.subject, scope, None).contains(anchor)
    }

    /// Receiving an inbound quote does not authorize an outgoing message.
    pub fn can_receive_quote(&self, scope: &Scope, anchor: &LineRef) -> bool {
        self.source_access(scope)
            .is_ok_and(|a| a.mode != access::Mode::Disabled)
            && Transcript::new(&self.subject, scope, None).contains(anchor)
    }

    /// Rebuild a bounded same-room thread using the current source boundaries.
    pub fn reply_thread(&self, scope: &Scope, anchor: &LineRef) -> Option<ReplyThread> {
        self.subject.grant(scope)?;
        Transcript::new(&self.subject, scope, None).review(anchor)
    }

    /// Keep focused text turns on their selected conversation. An unresolved
    /// quote has no historical pictures. An unquoted new image can still be
    /// matched against earlier pictures under its independent authorization.
    pub(in crate::store) fn reply_context_ids(&self, id: &str) -> Option<BTreeSet<String>> {
        let e = self.event(id)?;
        let EventKind::Message {
            reply_to: Some(link),
            ..
        } = &e.kind
        else {
            return None;
        };
        let view = Transcript::new(&self.subject, &e.scope, Some(id));
        let (history, _, _) = view.context(Some(link));
        Some(
            history
                .into_iter()
                .filter(|line| !line.from_subject && line.media.is_some())
                .map(|line| line.event)
                .collect(),
        )
    }

    pub fn reply_sources(&self, scope: &Scope, question: &str) -> Option<Vec<ReplySource>> {
        let subject = &self.subject;
        subject.grant(scope)?;
        if !subject.event(question).is_some_and(|e| {
            e.scope == *scope
                && matches!(
                    e.kind,
                    EventKind::Message { .. } | EventKind::Initiative { .. }
                )
        }) {
            return None;
        }
        let view = Transcript::new(subject, scope, None);
        if !view.has_source(question) {
            return None;
        }
        let trace = subject.trace();
        let receipt = trace.iter().rposition(|r| {
            r.event == question && matches!(r.stage, Stage::Receipt(Receipt::Delivered(_)))
        })?;
        let decision = trace[..receipt].iter().rev().find(|r| {
            r.event == question
                && matches!(&r.stage,Stage::Decision{choice,..} if choice.message().is_some())
        })?;
        let mut sources = vec![];
        for e in view.display_sources(decision) {
            let (kind, display, message) = match &e.kind {
                EventKind::Message { display, .. } => ("message", display.as_str(), true),
                EventKind::Inherited { category, .. } | EventKind::Continued { category, .. } => {
                    (category.as_str(), e.speaker.as_str(), false)
                }
                _ => continue,
            };
            sources.push(ReplySource {
                event: e.id.clone(),
                speaker: display.into(),
                kind: kind.into(),
                text: e.text.clone(),
                message,
                picture_version: decision
                    .picture_evidence
                    .iter()
                    .find(|p| p.event == e.id)
                    .map(|p| p.version),
            });
        }
        Some(sources)
    }
    /// Compare only the current entries in this chat. Polling another chat
    /// must not force a reload of the operator's entire learning catalog.
    pub fn catalog_revision(&self, scope: &Scope) -> Result<String> {
        let learned = self
            .subject
            .learned(scope)
            .into_iter()
            .map(|v| (&v.id, v.version, v.at, &v.evidence))
            .collect::<Vec<_>>();
        let facts = self
            .memory()
            .catalog(scope)
            .map(|f| (&f.key, (&f.event, f.version)))
            .collect::<std::collections::BTreeMap<_, _>>();
        archive::digest(&(scope, learned, facts))
    }

    pub fn catalog(&self, scope: &Scope) -> Vec<Learned> {
        let mut rows: Vec<_> = self.subject.learned(scope).into_iter().cloned().collect();
        let mut native = std::collections::BTreeMap::new();
        for f in self.memory().catalog(scope) {
            native.insert(f.key.as_str(), f);
        }
        rows.extend(native.into_values().map(native_fact));
        rows.sort_by(|a, b| b.at.cmp(&a.at).then(a.id.cmp(&b.id)));
        rows
    }
    pub fn item_history(&self, scope: &Scope, id: &str) -> Vec<Learned> {
        if let Some(key) = id.strip_prefix("fact:") {
            return self
                .memory()
                .catalog(scope)
                .filter(|f| f.key == key)
                .map(native_fact)
                .collect();
        }
        self.subject.library.history(scope, id).cloned().collect()
    }
}
pub(crate) fn native_fact(f: &aionema_memory::Fact) -> Learned {
    Learned {
        language: None,
        claims: vec![],
        id: format!("fact:{}", f.key),
        kind: LearnedKind::Memory,
        basis: match f.source {
            crate::SourceKind::ResearchEdit => aionema_memory::learning::Basis::ResearchEdit,
            crate::SourceKind::SelfReport => aionema_memory::learning::Basis::SelfReport,
            crate::SourceKind::Observation => aionema_memory::learning::Basis::Observation,
            crate::SourceKind::ThirdPartyClaim => aionema_memory::learning::Basis::ThirdPartyClaim,
        },
        scope: f.scope.clone(),
        speaker: f.speaker.clone(),
        label: f.key.clone(),
        detail: f.value.clone(),
        version: f.version,
        at: f.recorded_at,
        evidence: vec![f.event.clone()],
        media: None,
    }
}

impl Ledger {
    pub fn receive_chat(&mut self, input: ChatInput, clock: &impl Clock) -> Result<bool> {
        self.receive_chat_as(input, None, None, clock)
    }

    /// Bind delayed ingress (including downloaded attachments) to the exact
    /// source permission checked before the adapter started the operation.
    pub fn receive_chat_at_version(
        &mut self,
        input: ChatInput,
        version: i64,
        clock: &impl Clock,
    ) -> Result<bool> {
        self.receive_chat_as(input, None, Some(version), clock)
    }

    pub(super) fn receive_chat_as(
        &mut self,
        input: ChatInput,
        owner: Option<&branches::BranchIdentity>,
        version: Option<i64>,
        clock: &impl Clock,
    ) -> Result<bool> {
        if owner.is_some()
            && (input.platform_media.is_some() || input.platform_fingerprint.is_some())
        {
            return Err(Error::Scope.into());
        }
        if input.text.len() > 16 * 1024
            || input.display.chars().count() > 128
            || input.speaker.len() > 200
            || input.id.len() > 512
        {
            return Err(Error::InvalidEvent.into());
        }
        let mut media = input.attachment.as_deref().map(inspect).transpose()?;
        if let Some(source) = &input.platform_media {
            let item = media.as_mut().ok_or(Error::InvalidEvent)?;
            match source {
                PlatformMedia::Onebot(kind) if input.scope.platform == "onebot" => {
                    item.presentation = Some(*kind);
                }
                PlatformMedia::Telegram { kind, .. } if input.scope.platform == "telegram" => {
                    item.presentation = Some(if kind == "sticker" {
                        crate::MediaPresentation::Sticker
                    } else {
                        crate::MediaPresentation::Image
                    });
                }
                _ => return Err(Error::Scope.into()),
            }
        }
        self.change_in_room(clock, "chat_observe", &input.scope.clone(), |tx, s, at| {
            s.active()?;
            let access = s.source_access(&input.scope)?;
            if version.is_some_and(|expected| access.version != expected) {
                return Err(StoreError::Stale);
            }
            if access.mode == access::Mode::Disabled || (owner.is_some() && access.mode != access::Mode::Active) {
                return Err(Error::Scope.into());
            }
            if let (Some(m), Some(bytes)) = (&media, &input.attachment) {
                store_media(tx,s,&input.scope,m,bytes)?;
            }
            if let Some(link)=&input.reply_to {
                if link.platform_message.len()>200 || link.event.as_ref().is_some_and(|id|s.event(id).is_none_or(|e|e.scope!=input.scope)){
                    return Err(Error::InvalidEvent.into());
                }
                // Close the gap between the local quote picker and ingestion.
                // Identical retries still use the original event comparison.
                if matches!(input.scope.platform.as_str(), "console" | "bridge")
                    && link.platform_message.starts_with("line:")
                    && s.event(&input.id).is_none()
                    && !link.event.as_ref().is_some_and(|event| s.can_receive_quote(&input.scope, &LineRef {
                        event: event.clone(), from_subject: link.to_subject,
                    }))
                {
                    return Err(Error::InvalidEvent.into());
                }
            }
            if let (Some(PlatformMedia::Telegram {kind,handle}),Some(m))=(&input.platform_media,&media){
                if handle.is_empty() || handle.len()>1024 || !matches!(kind.as_str(),"photo"|"sticker"){return Err(Error::InvalidEvent.into());}
                tx.execute("INSERT INTO platform_media VALUES(?1,?2,?3,?4) ON CONFLICT(scope,digest) DO UPDATE SET kind=excluded.kind,handle=excluded.handle",
                    params![serde_json::to_string(&input.scope)?,m.digest,kind,handle])?;
            }
            if let Some(fp)=&input.platform_fingerprint {
                if fp.len()!=64 || !fp.bytes().all(|b|b.is_ascii_hexdigit()){return Err(Error::InvalidEvent.into());}
                let existing:Option<String>=tx.query_row("SELECT fingerprint FROM platform_ingress WHERE event=?1",[&input.id],|r|r.get(0)).optional()?;
                if existing.as_ref().is_some_and(|id|id!=fp){return Err(Error::Conflict.into());}
                tx.execute("INSERT OR IGNORE INTO platform_ingress VALUES(?1,?2,?3)",params![input.id,serde_json::to_string(&input.scope)?,fp])?;
            }
            let old = s.event(&input.id);
            let platform_time = input
                .platform_time
                .or_else(|| old.and_then(|e| e.platform_time))
                .or(Some(at));
            let deadline = old
                .and_then(|e| match &e.kind {
                    EventKind::Message { deadline, .. } => Some(*deadline),
                    _ => None,
                })
                .unwrap_or(at.saturating_add(180_000));
            let e = Event {
                version: crate::EVENT_VERSION,
                id: input.id,
                scope: input.scope,
                speaker: input.speaker,
                platform_time,
                text: input.text,
                kind: EventKind::Message {
                    interaction:input.interaction,
                    reply_to:input.reply_to,
                    display: input.display,
                    addressed: input.addressed,
                    deadline,
                    media,
                },
            };
            let id=e.id.clone();
            let changed = Self::observe_tx(tx, s, e, at)?;
            if changed {
                if let Some(who)=owner {branches::attribute(tx,s,who,s.event(&id).ok_or(StoreError::Format)?,at)?;}
            }
            Ok((changed, changed))
        })
    }

    pub fn seen_platform_message(
        &self,
        scope: &Scope,
        id: &str,
        fingerprint: &str,
    ) -> Result<bool> {
        if self.snapshot()?.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        if governance::erased(&self.connection, scope, id)? {
            return Ok(true);
        }
        let stored: Option<String> = self
            .connection
            .query_row(
                "SELECT fingerprint FROM platform_ingress WHERE event=?1 AND scope=?2",
                params![id, serde_json::to_string(scope)?],
                |r| r.get(0),
            )
            .optional()?;
        match stored {
            Some(old) if old != fingerprint => Err(Error::Conflict.into()),
            other => Ok(other.is_some()),
        }
    }

    /// A verified platform recall remains effective while cognition is suspended.
    pub fn recall_chat(&mut self, event: Event, clock: &impl Clock) -> Result<bool> {
        self.change_in_room(clock, "chat_recall", &event.scope.clone(), |tx, s, at| {
            let EventKind::Withdraw { question } = &event.kind else {
                return Err(Error::InvalidEvent.into());
            };
            let target = question.clone();
            let id = event.id.clone();
            let scope = event.scope.clone();
            let changed = s.subject.ingest(event, &Timestamp(at), false)?;
            if changed {
                if let Some(a) = &mut s.attention {
                    a.recalled(&mut s.subject, &scope, &target, at, &id);
                }
                s.subject.pending.remove(&target);
                s.subject.outbox.remove(&target);
                s.subject.log(
                    at,
                    &target,
                    crate::Stage::Withdrawn,
                    vec![target.clone(), id],
                );
                reflection::invalidate(tx, &target)?;
                study::invalidate(tx, &target)?;
                retire_media(tx, s, &target)?;
            }
            Ok((changed, changed))
        })
    }

    pub fn platform_media(&self, scope: &Scope, digest: &str) -> Result<Option<(String, String)>> {
        if self.snapshot()?.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        Ok(self
            .connection
            .query_row(
                "SELECT kind,handle FROM platform_media WHERE scope=?1 AND digest=?2",
                params![serde_json::to_string(scope)?, digest],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn chat_media(&self, scope: &Scope, digest: &str) -> Result<Option<(String, Vec<u8>)>> {
        let s = self.snapshot()?;
        if s.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        let row = self
            .connection
            .query_row(
                "SELECT mime,data FROM chat_media WHERE scope=?1 AND digest=?2 AND mime<>?3",
                params![
                    serde_json::to_string(scope)?,
                    digest,
                    archive::ORIGINAL_ONLY
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row)
    }
}
