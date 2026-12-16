//! Private, deterministic daily transitions for host-approved reflections.
//! The ledger owns life/branch isolation, authority, evidence, budget and
//! commit. These inputs are constructed locally, never parsed from a request.
use super::*;
use crate::ethos::{hash, memory_ranking::Frozen, tag};

pub(super) const MAGIC: &[u8; 8] = b"AE5DAY\0\x04";
pub(crate) const FEATURE_SCHEMA: &str = "aionema-daily-self-reflection-v1";

/// A single host grant. The digest covers the resolved, versioned evidence,
/// including its life and branch. The anchor is the last ordinary observation
/// before this grant. The host must revalidate it after any removal.
#[derive(Clone)]
pub(crate) struct Reflection {
    pub id: String,
    pub anchor: String,
    pub at: i64,
    pub scope: Scope,
    pub text: String,
    pub evidence_sha256: String,
    pub policy_version: String,
    pub revision: i64,
    pub authority_revision: i64,
    pub cap: f32,
}

/// No text, embeddings, identity values or private reasoning enter a receipt.
/// A successful transition can have zero displacement.
pub(crate) struct Receipt {
    pub id: String,
    pub before_sha256: String,
    pub after_sha256: String,
    pub identity_delta_l2: f64,
    pub dt_seconds: f32,
    pub caps: [f32; 3],
}

impl Receipt {
    pub(super) fn new(
        r: &Reflection,
        frame: &EventInput,
        before: &State,
        after: &State,
    ) -> Result<Self> {
        let mut squared = 0.;
        for (&a, &b) in before.i.iter().zip(&after.i) {
            let delta = f64::from(b) - f64::from(a);
            // Both the recurrent input and proposed coordinate are bounded.
            require(
                delta.abs() <= 2. * f64::from(r.cap) + f64::from(f32::EPSILON),
                "identity displacement exceeds the authorized bound",
            )?;
            squared += delta * delta;
        }
        Ok(Self {
            id: r.id.clone(),
            before_sha256: state_hash(before),
            after_sha256: state_hash(after),
            identity_delta_l2: squared.sqrt(),
            dt_seconds: frame.dt_seconds,
            caps: frame.caps,
        })
    }
}

pub(crate) struct Outcome {
    pub readout: Readout,
    pub checkpoint: Vec<u8>,
    /// Computed reflections only. Replayed receipts never imply fresh charges.
    pub transitions: Vec<Receipt>,
}

/// Check the entire order before encoding anything. Never repair a missing
/// anchor by guessing from a timestamp: adjacent observations can share one.
fn sequence<'a>(
    model: &Ethos5M,
    scope: &Scope,
    events: &'a [PersonalityEvent],
    reflections: &'a [Reflection],
) -> Result<Vec<Source<'a>>> {
    require(scope.is_complete(), "incomplete personality scope")?;
    let mut frames = Vec::with_capacity(events.len() + reflections.len());
    let mut pending = reflections.iter().peekable();
    let mut revision = 0;
    let mut at = i64::MIN;
    for event in events {
        require(event.at >= at, "personality clock moved backwards")?;
        at = event.at;
        frames.push(Source::Observation(event));
        while let Some(r) = pending.next_if(|r| r.anchor == event.id) {
            require(
                r.at >= at
                    && r.revision > revision
                    && r.authority_revision >= 0
                    && r.scope.is_complete()
                    && !r.id.trim().is_empty()
                    && r.text.len() <= text::MAX_TEXT_BYTES
                    && tag(&r.policy_version, 256)
                    && hash(&r.evidence_sha256)
                    && !r.text.trim().is_empty(),
                "invalid reflection grant or revision",
            )?;
            require(
                r.cap > 0. && r.cap <= model.config().caps_max.identity.min(0.005),
                "reflection cap exceeds the identity contract",
            )?;
            at = r.at;
            revision = r.revision;
            frames.push(Source::Reflection(r));
        }
    }
    require(
        pending.next().is_none(),
        "missing or out-of-order reflection anchor",
    )?;
    Ok(frames)
}

/// Observation-only prefixes keep their original v3 bytes. In v4 every
/// reflection is bound to an exact insertion point, including equal-time ties.
fn prefix(
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
) -> Result<[u8; 32]> {
    let mut sha = prefix_hash(binding, scope, events)?;
    if !reflections.is_empty() {
        sha.update(b"\0aionema-daily-ethos-v4\0");
        sha.update(FEATURE_SCHEMA.as_bytes());
        for r in reflections {
            serde_json::to_writer(
                &mut sha,
                &(
                    &r.id,
                    &r.anchor,
                    r.at,
                    &r.scope,
                    &r.text,
                    &r.evidence_sha256,
                    &r.policy_version,
                    r.revision,
                    r.authority_revision,
                    r.cap.to_bits(),
                ),
            )?;
        }
    }
    Ok(sha.finalize().into())
}

pub(crate) fn advance(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    previous: Option<&[u8]>,
) -> Result<Outcome> {
    compute(
        (bundle.core.model(), &bundle.projection),
        &bundle.descriptor.binding_sha256,
        scope,
        events,
        reflections,
        previous,
        |text| Ok(bundle.encoder.encode(text)?.embedding),
    )
}

fn compute(
    (model, projection): (&Ethos5M, &MemoryProjection),
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    previous: Option<&[u8]>,
    encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<Outcome> {
    if reflections.is_empty() {
        let (readout, checkpoint) =
            incremental(model, projection, binding, scope, events, previous, encode)?;
        return Ok(Outcome {
            readout,
            checkpoint,
            transitions: Vec::new(),
        });
    }

    let frames = sequence(model, scope, events, reflections)?;
    let count = frames.len();
    let prior = previous.and_then(|bytes| {
        // Count is an untrusted hint. Confirm the entire matching prefix and
        // its provenance before accepting any state or cached semantic row.
        let n = usize::try_from(u64::from_le_bytes(
            bytes.get(HEADER - 8..HEADER)?.try_into().ok()?,
        ))
        .ok()?;
        if n == 0 || n >= count {
            return None;
        }
        let ordinary = frames[..n]
            .iter()
            .filter(|s| matches!(s, Source::Observation(_)))
            .count();
        let approved = &events[..ordinary];
        let grants = &reflections[..n - ordinary];
        let digest = prefix(binding, scope, approved, grants).ok()?;
        let checked = Snapshot::decode_prefix(bytes, model, approved, grants, &digest)?;
        Some((n, checked))
    });
    let (readout, snapshot, transitions) = run_frames(
        model,
        projection,
        scope,
        events.len(),
        frames.into_iter(),
        prior,
        encode,
    )?;
    let digest = prefix(binding, scope, events, reflections)?;
    Ok(Outcome {
        readout,
        checkpoint: snapshot.encode_as(MAGIC, count, &digest),
        transitions,
    })
}

fn checked(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: &[u8],
) -> Option<Snapshot> {
    if reflections.is_empty() {
        return checked_snapshot(model, binding, scope, events, bytes);
    }
    sequence(model, scope, events, reflections).ok()?;
    let digest = prefix(binding, scope, events, reflections).ok()?;
    Snapshot::decode_prefix(bytes, model, events, reflections, &digest)
}

pub(crate) fn current_readout(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: Option<&[u8]>,
) -> Result<Option<Readout>> {
    if reflections.is_empty() {
        return super::current_readout(bundle, scope, events, bytes);
    }
    let model = bundle.core.model();
    let binding = &bundle.descriptor.binding_sha256;
    let Some(s) = bytes.and_then(|b| checked(model, binding, scope, events, reflections, b)) else {
        return Ok(None);
    };
    summarize(model, &s.state, events.len(), s.change, s.recalled).map(Some)
}

pub(crate) fn cached_signal(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: &[u8],
) -> Option<([f32; 8], [f32; 8])> {
    if reflections.is_empty() {
        return super::cached_signal(bundle, scope, events, bytes);
    }
    let out = current_readout(bundle, scope, events, reflections, Some(bytes)).ok()??;
    Some((out.affect, out.change))
}

pub(crate) fn frozen_ranking(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: &[u8],
    observe: bool,
) -> Option<Frozen> {
    if reflections.is_empty() {
        return super::frozen_ranking(model, binding, scope, events, bytes, observe);
    }
    let s = checked(model, binding, scope, events, reflections, bytes)?;
    freeze(model, scope, events, s, observe)
}

mod signals;
pub(crate) use signals::{Access, Signals, Status};

/// The caller verifies the exact authorized committed prefix and holds the
/// read lease through the callback. A stale or missing checkpoint masks all
/// descendants, including z and affect. No fallback replay occurs here.
pub(crate) fn with_signals<T>(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: Option<&[u8]>,
    access: Access<'_>,
    read: impl FnOnce(Signals<'_>) -> T,
) -> Result<T> {
    signals::inspect(
        (bundle.core.model(), &bundle.descriptor.binding_sha256),
        scope,
        events,
        reflections,
        bytes,
        access,
        read,
    )
}

#[cfg(test)]
mod tests;
