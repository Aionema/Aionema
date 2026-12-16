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
    pub prefix: [u8; 32],
    pub readout: Readout,
    pub checkpoint: Checkpoint,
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
pub(crate) fn prefix(
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
) -> Result<[u8; 32]> {
    finalize_prefix(prefix_hash(binding, scope, events)?, reflections)
}

fn finalize_prefix(mut sha: Sha256, reflections: &[Reflection]) -> Result<[u8; 32]> {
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

mod seed;
pub(crate) use seed::Seed;

pub(crate) fn advance(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    previous: Option<&Checkpoint>,
    initial: &Seed,
) -> Result<Outcome> {
    seeded(
        (bundle.core.model(), &bundle.projection),
        initial,
        scope,
        events,
        reflections,
        previous,
        |text| Ok(bundle.encoder.encode(text)?.embedding),
    )
}

#[cfg(test)]
pub(super) fn compute(
    model: (&Ethos5M, &MemoryProjection),
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    previous: Option<&Checkpoint>,
    encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<Outcome> {
    seeded(
        model,
        &Seed::new(binding, None)?,
        scope,
        events,
        reflections,
        previous,
        encode,
    )
}

fn seeded(
    (model, projection): (&Ethos5M, &MemoryProjection),
    initial: &Seed,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    previous: Option<&Checkpoint>,
    mut encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<Outcome> {
    let binding = initial.binding();
    let frames = sequence(model, scope, events, reflections)?;
    let count = frames.len();
    // Frame count is an untrusted hint. Hash the approved observations
    // once, then finalize separate grants for the old and new prefixes.
    let resume = previous
        .and_then(Checkpoint::frames)
        .filter(|&n| (n > 0 && n < count) || (n == 0 && initial.present()));
    let n = resume.unwrap_or(0);
    let ordinary = frames[..n]
        .iter()
        .filter(|s| matches!(s, Source::Observation(_)))
        .count();
    let approved = &events[..ordinary];
    let mut sha = prefix_hash(binding, scope, approved)?;
    let prior = previous.filter(|_| resume.is_some()).and_then(|bytes| {
        let grants = &reflections[..n - ordinary];
        let digest = finalize_prefix(sha.clone(), grants).ok()?;
        let checked = bytes.decode(model, approved, grants, &digest)?;
        Some((n, checked))
    });
    for event in &events[ordinary..] {
        hash_event(&mut sha, event);
    }
    let reusable = previous.filter(|_| prior.is_some());
    let prior = match prior {
        None if initial.present() => {
            Some((0, initial.snapshot(model, projection, scope, &mut encode)?))
        }
        _ => prior,
    };
    let (readout, snapshot, transitions) = if count == 0 {
        let (_, snapshot) = prior.ok_or(Error::Invalid("missing personality observations"))?;
        let readout = summarize(model, &snapshot.state, 0, snapshot.change, 0)?;
        (readout, snapshot, vec![])
    } else {
        run_frames(
            model,
            projection,
            scope,
            events.len(),
            frames.iter().copied(),
            prior,
            encode,
        )?
    };
    let digest = finalize_prefix(sha, reflections)?;
    Ok(Outcome {
        prefix: digest,
        readout,
        checkpoint: Checkpoint::encode(
            &snapshot,
            if reflections.is_empty() {
                super::MAGIC
            } else {
                MAGIC
            },
            count,
            &digest,
            reusable,
        )?,
        transitions,
    })
}

fn checked(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: &Checkpoint,
) -> Option<Snapshot> {
    checked_prefix(model, binding, scope, events, reflections, bytes).map(|p| p.0)
}

#[cfg(test)]
thread_local! {
    static DECODES:std::cell::Cell<usize>=const {std::cell::Cell::new(0)};
}

fn checked_prefix(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: &Checkpoint,
) -> Option<(Snapshot, [u8; 32])> {
    if events.is_empty() && !seed::derived(binding) {
        return None;
    }
    sequence(model, scope, events, reflections).ok()?;
    let digest = prefix(binding, scope, events, reflections).ok()?;
    #[cfg(test)]
    DECODES.with(|n| n.set(n.get() + 1));
    let snapshot = bytes.decode(model, events, reflections, &digest)?;
    Some((snapshot, digest))
}

pub(crate) fn current_readout(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: Option<&Checkpoint>,
    initial: &Seed,
) -> Result<Option<Readout>> {
    let model = bundle.core.model();
    if events.is_empty() && reflections.is_empty() && !initial.present() {
        require(scope.is_complete(), "incomplete personality scope")?;
        return summarize(model, &State::initial(), 0, [0.; 8], 0).map(Some);
    }
    let binding = initial.binding();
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
    bytes: &Checkpoint,
    initial: &Seed,
) -> Option<([f32; 8], [f32; 8])> {
    let out = current_readout(bundle, scope, events, reflections, Some(bytes), initial).ok()??;
    Some((out.affect, out.change))
}

pub(crate) fn frozen_ranking(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: &Checkpoint,
    observe: bool,
) -> Option<Frozen> {
    let s = checked(model, binding, scope, events, reflections, bytes)?;
    freeze(model, scope, events, &s, observe)
}

mod signals;
pub(crate) use signals::{Access, Signals, Status, with_frozen_signals};

/// The caller verifies the exact authorized committed prefix and holds the
/// read lease through the callback. A stale or missing checkpoint masks all
/// descendants, including z and affect. No fallback replay occurs here.
pub(crate) fn with_signals<T>(
    (bundle, initial): (&Bundle, &Seed),
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: Option<&Checkpoint>,
    access: Access<'_>,
    read: impl FnOnce(Signals<'_>) -> T,
) -> Result<T> {
    signals::inspect(
        (bundle.core.model(), initial.binding()),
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
