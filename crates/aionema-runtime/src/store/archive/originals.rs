//! Scoped storage for originals that cannot safely enter the decoder.
//! Container checks never grant use as a chat image or visual model input.
use super::*;
use crate::LearnedKind;
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

/// The catalog retains a reference for accounting and erasure. Only the
/// event-bound operator lookup can recover the display type of this blob.
pub(in crate::store) const ORIGINAL_ONLY: &str = "application/octet-stream";

pub(in crate::store) fn original_only(item: &Material) -> Result<bool> {
    if item.metadata["resource_status"] != "original_only" {
        return Ok(false);
    }
    if !matches!(item.category.as_str(), "legacy-image" | "legacy-emoji")
        || item.image.is_none()
        || item.projection != Some(LearnedKind::Memory)
    {
        return Err(bad(
            "an oversized original must be an archived picture memory",
        ));
    }
    Ok(true)
}

/// Check a static, oversized JPEG or PNG without decoding its pixel payload.
/// This verifies dimensions, container framing, PNG chunk checksums and the
/// original digest. It does not certify that every pixel can be reconstructed.
/// Use validate_image for normally decodable images.
pub fn validate_original(bytes: &[u8]) -> Result<MediaRef> {
    if bytes.is_empty() || bytes.len() > MAX_ARCHIVE_MEDIA {
        return Err(Error::InvalidEvent.into());
    }
    let format = image::guess_format(bytes).map_err(|_| Error::InvalidEvent)?;
    let mime = match format {
        ImageFormat::Jpeg if complete_jpeg(bytes) => "image/jpeg",
        ImageFormat::Png if complete_png(bytes) => "image/png",
        _ => return Err(Error::InvalidEvent.into()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(65_535);
    limits.max_image_height = Some(65_535);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|_| Error::InvalidEvent)?;
    let (w, h) = decoder.dimensions();
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0
        || pixels > 256 * 1024 * 1024
        || (pixels <= 4096 * 4096 && decoder.total_bytes() <= 64 * 1024 * 1024)
    {
        return Err(Error::InvalidEvent.into());
    }
    Ok(MediaRef {
        digest: sha(bytes),
        bytes: bytes.len() as u64,
        mime: mime.into(),
        presentation: None,
        animated: false,
    })
}

fn complete_png(bytes: &[u8]) -> bool {
    let Some(mut chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") else {
        return false;
    };
    let mut data = 0usize;
    let mut ended = false;
    while chunks.len() >= 12 {
        let size = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        if size > chunks.len() - 12
            || crc32fast::hash(&chunks[4..8 + size]).to_be_bytes() != chunks[8 + size..12 + size]
        {
            return false;
        }
        match &chunks[4..8] {
            b"IDAT" if !ended => data += size,
            b"IEND" => return size == 0 && data > 0 && chunks.len() == 12,
            b"acTL" | b"fcTL" | b"fdAT" | b"IDAT" => return false,
            _ if data != 0 => ended = true,
            _ => {}
        }
        chunks = &chunks[12 + size..];
    }
    false
}

// Walk all scan boundaries, including progressive scans and escaped FF
// bytes. A header or an arbitrary trailing EOI alone is insufficient.
fn complete_jpeg(bytes: &[u8]) -> bool {
    jpeg_frame(bytes, true)
}

// A phone photo may contain a second JPEG (e.g. a gain map). Verify its
// exact offset and size from the APP2 multi-picture directory. Some editors
// leave a stale primary size, so use the first scan's actual EOI for it.
fn secondary_jpeg(segment: &[u8], base: usize, total: usize) -> Option<usize> {
    let tiff = segment.strip_prefix(b"MPF\0")?;
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let word = |at: usize| {
        let v = tiff.get(at..)?.get(..4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        } as usize)
    };
    let half = |at: usize| {
        let v = tiff.get(at..)?.get(..2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        } as usize)
    };
    let dir = word(4)?;
    let count = half(dir)?;
    for i in 0..count {
        let at = dir + 2 + i * 12;
        if half(at)? == 0xb002 && half(at + 2)? == 7 && word(at + 4)? == 32 {
            let second = word(at + 8)?.checked_add(16)?;
            tiff.get(second..)?.get(..16)?;
            let pos = base.checked_add(word(second + 8)?)?;
            return (pos.checked_add(word(second + 4)?)? == total).then_some(pos);
        }
    }
    None
}

fn jpeg_frame(bytes: &[u8], allow_secondary: bool) -> bool {
    let mut second = None;
    let Some(mut tail) = bytes.strip_prefix(&[0xff, 0xd8]) else {
        return false;
    };
    let mut scanned = false;
    while tail.len() >= 2 && tail[0] == 0xff {
        let marker = tail[1];
        if marker == 0xff {
            tail = &tail[1..];
            continue;
        }
        if marker == 0xd9 {
            if !scanned || tail.len() == 2 {
                return scanned;
            }
            let end = bytes.len() - tail.len() + 2;
            return second.is_some_and(|offset: usize| {
                offset >= end && offset - end < 4096 && jpeg_frame(&bytes[offset..], false)
            });
        }
        if matches!(marker, 0 | 1 | 0xd0..=0xd8) || tail.len() < 4 {
            return false;
        }
        let length = usize::from(u16::from_be_bytes([tail[2], tail[3]]));
        if length < 2 || length > tail.len() - 2 {
            return false;
        }
        if allow_secondary && marker == 0xe2 && length >= 6 {
            second = secondary_jpeg(
                &tail[4..length + 2],
                bytes.len() - tail.len() + 8,
                bytes.len(),
            )
            .or(second);
        }
        tail = &tail[length + 2..];
        if marker == 0xda {
            let mut end = 0;
            while end + 1 < tail.len() {
                if tail[end] != 0xff {
                    end += 1;
                } else if matches!(tail[end + 1], 0 | 0xd0..=0xd7) {
                    end += 2;
                } else {
                    break;
                }
            }
            if end == 0 {
                return false;
            }
            scanned = true;
            tail = &tail[end..];
        }
    }
    false
}

impl Ledger {
    /// Resolve a live primary archive event, never an arbitrary media digest.
    /// Oversized originals are returned only for deliberate operator access.
    pub fn archived_original(
        &self,
        scope: &Scope,
        event: &str,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let tx = self.connection.unchecked_transaction()?;
        let state = Self::read(&tx)?;
        if state.lifecycle() == Lifecycle::Terminated
            || state.source_access(scope)?.mode == access::Mode::Disabled
            || state.room_deleted(scope)
        {
            return Err(Error::Scope.into());
        }
        let Some(source) = state.event(event).filter(|e| e.scope == *scope) else {
            return Ok(None);
        };
        let EventKind::Inherited { category, .. } = &source.kind else {
            return Ok(None);
        };
        if !matches!(category.as_str(), "legacy-image" | "legacy-emoji")
            || governance::erased(&tx, scope, event)?
        {
            return Ok(None);
        }
        let room = serde_json::to_string(scope)?;
        let stored: Option<(String, String)> = tx
            .query_row(
                "SELECT namespace,record FROM archive_objects WHERE event=?1 AND scope=?2
             AND status IN ('active','protected')",
                params![event, room],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((namespace, record)) = stored else {
            return Ok(None);
        };
        let placed = semantics::verified(scope, event, &namespace, &record)?;
        let item = placed.item;
        let Some(hash) = item.image.as_deref() else {
            return Ok(None);
        };
        if &item.category != category || item.projection.is_none() {
            return Ok(None);
        }
        let id = format!("archive-{}", key(&namespace, &item.key)?);
        let reference = state
            .subject
            .library
            .history(scope, &id)
            .next()
            .filter(|v| v.version == 1 && v.evidence.first().is_some_and(|e| e == event))
            .and_then(|v| v.media.as_ref())
            .ok_or(StoreError::Format)?;
        let stored_original = original_only(&item)?;
        if reference.digest != hash
            || reference.bytes > MAX_ARCHIVE_MEDIA as u64
            || stored_original != (reference.mime == ORIGINAL_ONLY)
        {
            return Err(StoreError::Format);
        }
        let bytes: Vec<u8> = tx.query_row(
            "SELECT data FROM chat_media WHERE scope=?1 AND digest=?2 AND mime=?3 AND length(data)=?4",
            params![room, hash, reference.mime, reference.bytes as i64], |r| r.get(0),
        )?;
        let media = if stored_original {
            validate_original(&bytes)?
        } else {
            let checked = validate_image(&bytes)?;
            if checked.mime != reference.mime {
                return Err(StoreError::Format);
            }
            checked
        };
        if media.digest != hash {
            return Err(StoreError::Format);
        }
        tx.commit()?;
        Ok(Some((media.mime, bytes)))
    }
}
