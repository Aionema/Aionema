//! Reconstruct one authorized personality trajectory from the native observation ledger.
//! The caller owns consent and the exact scope. This module has no planner, action or sender.

pub(crate) mod identity;
pub mod intervention;
pub mod ranking;

use super::{
    Error, EventInput, Result, require,
    text::{self, EventMetadata, History, TextEvent, TextKind},
};
use crate::store::personality::PersonalityEvent;
use aionema_life::{
    Audience, Scope,
    ethos::{Ethos5M, InferenceConfig, State, Step, assets::MemoryProjection, e5::Bundle},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::Arc,
};

/// Only the affect values and their change are intended for the language model.
/// The counters and state fingerprint are local diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub struct Readout {
    pub affect: [f32; 8],
    /// Change since the preceding daily frame, or since the initial state for the first one.
    pub change: [f32; 8],
    pub observations: usize,
    pub state_sha256: String,
    /// Number of prior observations contributing to the current valid memory projection.
    pub recalled: usize,
}

/// Rebuild the complete approved prefix, including the current event. The ledger must
/// select one life and exact scope and exclude withdrawn or unauthorized observations.
/// All evidence, embeddings and dynamic state are dropped on return.
pub fn readout(bundle: &Bundle, scope: &Scope, events: &[PersonalityEvent]) -> Result<Readout> {
    run(
        bundle.core.model(),
        &bundle.projection,
        scope,
        events,
        None,
        |text| Ok(bundle.encoder.encode(text)?.embedding),
    )
    .map(|(out, _)| out)
}

/// Read the child's starting affect, current affect and their difference.
/// The caller supplies only the authorized parent prefix and this child's own
/// observations. No checkpoint is loaded, published or shared with the parent.
pub(crate) fn branch_readout(
    bundle: &Bundle,
    scope: &Scope,
    inherited: &[PersonalityEvent],
    own: &[PersonalityEvent],
    cancelled: impl Fn() -> bool,
) -> Result<([f32; 8], [f32; 8], [f32; 8])> {
    branch_signals(
        bundle.core.model(),
        &bundle.projection,
        scope,
        inherited,
        own,
        cancelled,
        |text| Ok(bundle.encoder.encode(text)?.embedding),
    )
}

fn branch_signals(
    model: &Ethos5M,
    projection: &MemoryProjection,
    scope: &Scope,
    inherited: &[PersonalityEvent],
    own: &[PersonalityEvent],
    cancelled: impl Fn() -> bool,
    mut encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<([f32; 8], [f32; 8], [f32; 8])> {
    let check = || require(!cancelled(), "branch personality replay cancelled");
    check()?;
    require(scope.is_complete(), "incomplete personality scope")?;
    let mut state = State::initial();
    let mut z = model.readout(&state)?;
    let mut initial = affect(model, &z)?;
    if inherited.is_empty() && own.is_empty() {
        return Ok((initial, initial, [0.; 8]));
    }

    // Keep the same causal memory and clock across the fork. The first
    // independent observation can retrieve the final inherited observation.
    walk(
        scope,
        inherited.iter().chain(own),
        model.config(),
        projection,
        None,
        |text| {
            check()?;
            encode(text)
        },
        |frame| {
            check()?;
            let next =
                model.transition(&state, &frame.x, frame.dt_seconds, Step::Active, frame.caps)?;
            state = next.state;
            z = next.z;
            if frame.sequence == inherited.len() as u64 {
                initial = affect(model, &z)?;
            }
            Ok(())
        },
    )?;
    check()?;
    let current = if own.is_empty() {
        initial
    } else {
        affect(model, &z)?
    };
    let change = std::array::from_fn(|i| current[i] - initial[i]);
    require(
        change.iter().all(|v| v.is_finite()),
        "non-finite branch affect change",
    )?;
    Ok((initial, current, change))
}

/// Advance from a local checkpoint of the approved prefix ending immediately before
/// the current event. The caller must bind the cache to the same life, scope and
/// authorization generation. A missing or invalid checkpoint triggers reconstruction.
/// The returned bytes contain sensitive derived data. An empty buffer means no cache.
pub fn advance(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    previous: Option<&[u8]>,
) -> Result<(Readout, Vec<u8>)> {
    incremental(
        bundle.core.model(),
        &bundle.projection,
        &bundle.descriptor.binding_sha256,
        scope,
        events,
        previous,
        |text| Ok(bundle.encoder.encode(text)?.embedding),
    )
}

/// Read the signal only for an exact, authorized checkpoint. A miss never runs
/// the encoder, consumes an observation, or writes a replacement checkpoint.
pub(crate) fn cached_signal(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    bytes: &[u8],
) -> Option<([f32; 8], [f32; 8])> {
    signal(
        bundle.core.model(),
        &bundle.descriptor.binding_sha256,
        scope,
        events,
        bytes,
    )
}

/// Read an unchanged trajectory for a host timer. A cache miss with
/// observations requires a replay of real inputs before returning a signal.
pub(crate) fn current_readout(
    bundle: &Bundle,
    scope: &Scope,
    events: &[PersonalityEvent],
    bytes: Option<&[u8]>,
) -> Result<Option<Readout>> {
    current_signal(
        bundle.core.model(),
        &bundle.descriptor.binding_sha256,
        scope,
        events,
        bytes,
    )
}

fn current_signal(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    bytes: Option<&[u8]>,
) -> Result<Option<Readout>> {
    require(scope.is_complete(), "incomplete personality scope")?;
    let (state, change, recalled) = if events.is_empty() {
        (State::initial(), [0.; 8], 0)
    } else {
        let Some(snapshot) =
            bytes.and_then(|bytes| checked_snapshot(model, binding, scope, events, bytes))
        else {
            return Ok(None);
        };
        (snapshot.state, snapshot.change, snapshot.recalled)
    };
    summarize(model, &state, events.len(), change, recalled).map(Some)
}

fn summarize(
    model: &Ethos5M,
    state: &State,
    observations: usize,
    change: [f32; 8],
    recalled: usize,
) -> Result<Readout> {
    Ok(Readout {
        affect: affect(model, &model.readout(state)?)?,
        change,
        observations,
        state_sha256: state_hash(state),
        recalled,
    })
}

fn signal(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    bytes: &[u8],
) -> Option<([f32; 8], [f32; 8])> {
    let snapshot = checked_snapshot(model, binding, scope, events, bytes)?;
    let current = affect(model, &model.readout(&snapshot.state).ok()?).ok()?;
    Some((current, snapshot.change))
}

/// Decode only an exact, consent-bound daily checkpoint. No input is
/// encoded, no transition is run and no replacement cache is produced.
pub(crate) fn frozen_ranking(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    bytes: &[u8],
    observe: bool,
) -> Option<super::memory_ranking::Frozen> {
    let checked = checked_snapshot(model, binding, scope, events, bytes)?;
    freeze(model, scope, events, checked, observe)
}

fn freeze(
    model: &Ethos5M,
    scope: &Scope,
    events: &[PersonalityEvent],
    checked: Snapshot,
    observe: bool,
) -> Option<super::memory_ranking::Frozen> {
    let z = model.readout(&checked.state).ok()?;
    let readings = aionema_life::memory_rank::Signals {
        affect: affect(model, &z).ok()?,
        change: checked.change,
        z: z.try_into().ok()?,
    };
    let mut frozen = super::memory_ranking::Frozen::new(readings);
    if observe {
        for (sequence, unit) in checked.history.shared_rows() {
            let event = events.get(sequence as usize - 1)?;
            if event.scope == *scope {
                frozen.remember(&event.id, &event.text, unit);
            }
        }
    }
    Some(frozen)
}

fn checked_snapshot(
    model: &Ethos5M,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    bytes: &[u8],
) -> Option<Snapshot> {
    if events.is_empty() || !scope.is_complete() {
        return None;
    }
    let prefix = prefix_hash(binding, scope, events).ok()?.finalize();
    Snapshot::decode(bytes, model, events, &prefix)
}

fn incremental(
    model: &Ethos5M,
    projection: &MemoryProjection,
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    previous: Option<&[u8]>,
    encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<(Readout, Vec<u8>)> {
    let (current, prefix) = events
        .split_last()
        .ok_or(Error::Invalid("missing personality observations"))?;
    let mut sha = prefix_hash(binding, scope, prefix)?;
    let prior = previous
        .filter(|_| !prefix.is_empty())
        .and_then(|bytes| Snapshot::decode(bytes, model, prefix, &sha.clone().finalize()));
    hash_event(&mut sha, current);
    let (out, snapshot) = run(model, projection, scope, events, prior, encode)?;
    Ok((out, snapshot.encode(events.len(), &sha.finalize())))
}

fn prefix_hash(binding: &str, _scope: &Scope, events: &[PersonalityEvent]) -> Result<Sha256> {
    let mut sha = Sha256::new();
    sha.update(b"aionema-daily-ethos-v3\0");
    serde_json::to_writer(&mut sha, binding)?;
    for event in events {
        hash_event(&mut sha, event);
    }
    Ok(sha)
}

fn hash_event(sha: &mut Sha256, event: &PersonalityEvent) {
    serde_json::to_writer(&mut *sha, &event.scope).expect("serializable scope");
    for field in [&event.id, &event.text] {
        sha.update((field.len() as u64).to_le_bytes());
        sha.update(field.as_bytes());
    }
    sha.update(event.at.to_le_bytes());
    sha.update([u8::from(event.reply_to_self)]);
}

// Binary v3: magic, prefix hash, observation count, five little-endian FP32
// tensors, zero or more (sequence, unit vector) rows, eight changes, the last
// recall count and a SHA-256 checksum.
// The checksum detects corruption. Ownership and authorization remain ledger checks.
const MAGIC: &[u8; 8] = b"AE5DAY\0\x03";
const HEADER: usize = MAGIC.len() + 32 + 8;
const STATE_BYTES: usize = (384 + 128 + 320 + 192 + 128 * 128) * 4;
const ROW_BYTES: usize = 8 + 384 * 4;
const CHANGE_BYTES: usize = 8 * 4;
const RECALL_BYTES: usize = 8;
const BASE: usize = HEADER + STATE_BYTES + CHANGE_BYTES + RECALL_BYTES + 32;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_ROWS: usize = (MAX_BYTES - BASE) / ROW_BYTES;

struct Snapshot {
    state: State,
    history: History,
    change: [f32; 8],
    recalled: usize,
}

impl Snapshot {
    fn encode(&self, count: usize, prefix: &[u8]) -> Vec<u8> {
        self.encode_as(MAGIC, count, prefix)
    }

    fn encode_as(&self, magic: &[u8; 8], count: usize, prefix: &[u8]) -> Vec<u8> {
        let rows = self.history.rows();
        if rows.len() > MAX_ROWS {
            return Vec::new();
        }
        let mut bytes = Vec::with_capacity(BASE + rows.len() * ROW_BYTES);
        bytes.extend_from_slice(magic);
        bytes.extend_from_slice(prefix);
        bytes.extend_from_slice(&(count as u64).to_le_bytes());
        let s = &self.state;
        for tensor in [&s.f, &s.a, &s.p, &s.i, &s.plastic] {
            for value in tensor {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        for (sequence, unit) in rows {
            bytes.extend_from_slice(&sequence.to_le_bytes());
            for value in unit {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        for value in self.change {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&(self.recalled as u64).to_le_bytes());
        bytes.extend_from_slice(&Sha256::digest(&bytes));
        bytes
    }

    fn decode(
        bytes: &[u8],
        model: &Ethos5M,
        events: &[PersonalityEvent],
        prefix: &[u8],
    ) -> Option<Self> {
        Self::decode_prefix(bytes, model, events, &[], prefix)
    }

    // The host resolves the exact prefix first. No flag in the untrusted
    // payload can grant permission to restore a nonzero identity.
    fn decode_prefix(
        bytes: &[u8],
        model: &Ethos5M,
        events: &[PersonalityEvent],
        reflections: &[identity::Reflection],
        prefix: &[u8],
    ) -> Option<Self> {
        let magic = if reflections.is_empty() {
            MAGIC
        } else {
            identity::MAGIC
        };
        let frames = events.len() + reflections.len();
        if !(BASE..=MAX_BYTES).contains(&bytes.len())
            || (bytes.len() - BASE) % ROW_BYTES != 0
            || (bytes.len() - BASE) / ROW_BYTES > events.len()
            || !bytes.starts_with(magic)
            || &bytes[MAGIC.len()..HEADER - 8] != prefix
            || bytes[HEADER - 8..HEADER] != (frames as u64).to_le_bytes()
        {
            return None;
        }
        let (body, checksum) = bytes.split_at(bytes.len() - 32);
        if Sha256::digest(body)[..] != *checksum {
            return None;
        }
        let (body, recalled) = body.split_at(body.len() - RECALL_BYTES);
        let recalled = usize::try_from(u64::from_le_bytes(recalled.try_into().ok()?)).ok()?;
        let last_is_reflection = reflections
            .last()
            .is_some_and(|r| events.last().is_some_and(|e| e.id == r.anchor));
        let eligible = events
            .len()
            .saturating_sub(usize::from(!last_is_reflection));
        if recalled > eligible.min(4) {
            return None;
        }
        let (body, delta) = body.split_at(body.len() - CHANGE_BYTES);
        let mut change = [0.; 8];
        for (dst, chunk) in change.iter_mut().zip(delta.chunks_exact(4)) {
            *dst = f32::from_le_bytes(chunk.try_into().ok()?);
            if !dst.is_finite() {
                return None;
            }
        }
        let mut state = State::initial();
        let mut payload = &body[HEADER..];
        for tensor in [
            &mut state.f,
            &mut state.a,
            &mut state.p,
            &mut state.i,
            &mut state.plastic,
        ] {
            let (block, tail) = payload.split_at_checked(tensor.len() * 4)?;
            for (dst, chunk) in tensor.iter_mut().zip(block.chunks_exact(4)) {
                *dst = f32::from_le_bytes(chunk.try_into().ok()?);
            }
            payload = tail;
        }
        model.validate_state(&state).ok()?;
        // Starting from zero, a convex identity update can increase the
        // absolute coordinate by at most its cap, plus FP32 rounding.
        let identity_bound: f64 = reflections
            .iter()
            .map(|r| f64::from(r.cap) + f64::from(f32::EPSILON))
            .sum();
        if state.i.iter().any(|v| f64::from(v.abs()) > identity_bound)
            || state
                .f
                .iter()
                .chain(&state.a)
                .chain(&state.p)
                .chain(&state.i)
                .any(|v| v.abs() > 1.00001)
        {
            return None;
        }
        let mut history = History::default();
        let mut last = 0;
        for row in payload.chunks_exact(ROW_BYTES) {
            let sequence = u64::from_le_bytes(row[..8].try_into().ok()?);
            if sequence <= last
                || sequence > events.len() as u64
                || events[sequence as usize - 1].text.trim().is_empty()
            {
                return None;
            }
            let unit: Vec<_> = row[8..]
                .chunks_exact(4)
                .map(|v| f32::from_le_bytes(v.try_into().expect("four-byte coordinate")))
                .collect();
            if !super::unit_or_zero(&unit).ok()? {
                return None;
            }
            history.commit(sequence, unit.into());
            last = sequence;
        }
        Some(Self {
            state,
            history,
            change,
            recalled,
        })
    }
}

fn affect(model: &Ethos5M, z: &[f32]) -> Result<[f32; 8]> {
    model
        .affect_readout(z)?
        .try_into()
        .map_err(|_| Error::Invalid("invalid affect width"))
}

fn state_hash(state: &State) -> String {
    let mut sha = Sha256::new();
    for tensor in [&state.f, &state.a, &state.p, &state.i, &state.plastic] {
        for value in tensor {
            sha.update(value.to_le_bytes());
        }
    }
    format!("{:x}", sha.finalize())
}

fn run(
    model: &Ethos5M,
    projection: &MemoryProjection,
    scope: &Scope,
    events: &[PersonalityEvent],
    prior: Option<Snapshot>,
    encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<(Readout, Snapshot)> {
    let (out, snapshot, _) = run_frames(
        model,
        projection,
        scope,
        events.len(),
        events.iter().map(Source::Observation),
        prior.map(|s| (events.len().saturating_sub(1), s)),
        encode,
    )?;
    Ok((out, snapshot))
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Observation(&'a PersonalityEvent),
    Reflection(&'a identity::Reflection),
}

impl<'a> Source<'a> {
    fn fields(self) -> (&'a str, &'a str, i64, &'a Scope) {
        match self {
            Self::Observation(e) => (&e.id, &e.text, e.at, &e.scope),
            Self::Reflection(r) => (&r.id, &r.text, r.at, &r.scope),
        }
    }
}

fn run_frames<'a>(
    model: &Ethos5M,
    projection: &MemoryProjection,
    scope: &Scope,
    observations: usize,
    frames: impl ExactSizeIterator<Item = Source<'a>>,
    prior: Option<(usize, Snapshot)>,
    encode: impl FnMut(&str) -> Result<Vec<f32>>,
) -> Result<(Readout, Snapshot, Vec<identity::Receipt>)> {
    let count = frames.len();
    let mut receipts = Vec::new();
    let (mut state, history) = match prior {
        Some((offset, snapshot)) => (snapshot.state, Some((offset, snapshot.history))),
        None => (State::initial(), None),
    };
    let mut z = model.readout(&state)?;
    let mut previous = [0.; 8];
    let (recalled, history) = walk_frames(
        scope,
        frames,
        model.config(),
        projection,
        history,
        encode,
        |frame, source| {
            if frame.sequence == count as u64 {
                previous = affect(model, &z)?;
            }
            let step = match source {
                Source::Observation(_) => Step::Active,
                Source::Reflection(r) => super::frame_features(frame, &r.scope)?,
            };
            let next = model.transition(&state, &frame.x, frame.dt_seconds, step, frame.caps)?;
            if let Source::Reflection(r) = source {
                receipts.push(identity::Receipt::new(r, frame, &state, &next.state)?);
            }
            state = next.state;
            z = next.z;
            Ok(())
        },
    )?;
    let affect = affect(model, &z)?;
    let change = std::array::from_fn(|i| affect[i] - previous[i]);
    require(
        change.iter().all(|v| v.is_finite()),
        "non-finite affect change",
    )?;
    let out = Readout {
        affect,
        change,
        observations,
        state_sha256: state_hash(&state),
        recalled,
    };
    Ok((
        out,
        Snapshot {
            state,
            history,
            change,
            recalled,
        },
        receipts,
    ))
}

fn walk<'a>(
    scope: &Scope,
    events: impl IntoIterator<Item = &'a PersonalityEvent>,
    config: &InferenceConfig,
    projection: &MemoryProjection,
    prior: Option<(usize, History)>,
    encode: impl FnMut(&str) -> Result<Vec<f32>>,
    mut advance: impl FnMut(&EventInput) -> Result<()>,
) -> Result<(usize, History)> {
    walk_frames(
        scope,
        events.into_iter().map(Source::Observation),
        config,
        projection,
        prior,
        encode,
        |frame, _| advance(frame),
    )
}

fn walk_frames<'a>(
    scope: &Scope,
    frames: impl Iterator<Item = Source<'a>>,
    config: &InferenceConfig,
    projection: &MemoryProjection,
    prior: Option<(usize, History)>,
    mut encode: impl FnMut(&str) -> Result<Vec<f32>>,
    mut advance: impl FnMut(&EventInput, Source<'a>) -> Result<()>,
) -> Result<(usize, History)> {
    require(scope.is_complete(), "incomplete personality scope")?;
    let mut frames = frames.peekable();
    let mut at = frames
        .peek()
        .ok_or(Error::Invalid("missing personality observations"))?
        .fields()
        .2;
    let mut seen = HashSet::new();
    let (offset, mut history) = prior.unwrap_or_default();
    // One recurrent state advances in host observation order. The retrieval
    // context, including its centering mean, only sees this event's room.
    let mut scoped = HashMap::<&Scope, History>::new();
    let mut cached = history
        .shared_rows()
        .collect::<Vec<_>>()
        .into_iter()
        .peekable();
    // Borrow text only for this invocation. Duplicate messages share an immutable
    // vector, while each distinct observation still contributes its own transition.
    let mut vectors = HashMap::<&str, Arc<[f32]>>::new();
    let mut recalled = 0;
    let mut observation = 0u64;
    for (index, source) in frames.enumerate() {
        let (id, body, now, scope) = source.fields();
        require(
            !id.trim().is_empty() && seen.insert(id),
            "invalid or repeated personality event",
        )?;
        require(
            body.len() <= text::MAX_TEXT_BYTES,
            "personality event text exceeds 16 KiB",
        )?;
        require(now >= at, "personality clock moved backwards")?;
        require(scope.is_complete(), "incomplete event scope")?;
        let local = scoped.entry(scope).or_default();
        let dt_seconds = (now.abs_diff(at) as f64 / 1000.) as f32;
        at = now;
        let sequence = index as u64 + 1;
        // The recurrent clock counts every frame. History keys remain ordinary
        // observation ordinals so a summary can never become a recall source.
        let remember = matches!(source, Source::Observation(_));
        observation += u64::from(remember);
        if index < offset {
            if remember {
                if let Some((seq, vector)) = cached.next_if(|(seq, _)| *seq == observation) {
                    local.commit(seq, vector);
                }
            }
            continue;
        }
        let (kind, metadata) = match source {
            Source::Observation(e) => (
                TextKind::Observation,
                EventMetadata {
                    reply_to_self: Some(f32::from(e.reply_to_self)),
                    group_chat: Some(f32::from(scope.audience == Audience::Group)),
                    private_chat: Some(f32::from(scope.audience == Audience::Direct)),
                    ..Default::default()
                },
            ),
            Source::Reflection(_) => (
                TextKind::SelfTick,
                EventMetadata {
                    self_initiated: Some(1.),
                    ..Default::default()
                },
            ),
        };
        let mut frame = TextEvent {
            // External identifiers are opaque deduplication keys, not input features.
            id: if remember {
                format!("observation-{sequence}")
            } else {
                format!("reflection-{sequence}")
            },
            sequence,
            kind,
            dt_seconds,
            metadata,
            text: String::new(),
            remember,
        }
        .frame(scope, config)?;
        if let Source::Reflection(r) = source {
            frame.mode = super::Mode::SelfReflection;
            frame.evidence = Some(r.evidence_sha256.clone());
            frame.caps[1] = r.cap;
        }
        let raw = body.trim();
        let unit = match vectors.entry(raw) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(text::semantic(raw, &mut encode)?.into()),
        };
        let trace = local.fill(&mut frame, scope, unit, projection)?;
        advance(&frame, source)?;
        if remember && frame.x[408] == 1. {
            local.commit(observation, Arc::clone(unit));
            history.commit(observation, Arc::clone(unit));
        }
        recalled = if trace.memory_valid {
            trace.selected.len()
        } else {
            0
        };
    }
    Ok((recalled, history))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aionema_life::ethos::{PARAMETERS, Tensor};
    use text::tests::projection;

    fn observe(
        scope: &Scope,
        events: &[PersonalityEvent],
        config: &InferenceConfig,
        projection: &MemoryProjection,
        encode: impl FnMut(&str) -> Result<Vec<f32>>,
        advance: impl FnMut(&EventInput) -> Result<()>,
    ) -> Result<usize> {
        walk(scope, events, config, projection, None, encode, advance).map(|(count, _)| count)
    }

    pub(super) fn room() -> Scope {
        Scope {
            platform: "replay".into(),
            account: "local".into(),
            audience: Audience::Group,
            conversation: "garden".into(),
            topic: Some("herbs".into()),
        }
    }

    pub(super) fn event(index: usize, text: &str) -> PersonalityEvent {
        PersonalityEvent {
            scope: room(),
            id: format!("observation-{index}"),
            text: text.into(),
            at: 1_800_000_000_000 + index as i64 * 1250,
            reply_to_self: index == 1,
        }
    }

    pub(super) fn encode(text: &str) -> Result<Vec<f32>> {
        let mut v = vec![0.; 384];
        v[usize::from(text == "basil")] = 2.;
        Ok(v)
    }

    // The first projected memory coordinate is the only external feature driving
    // this fixture. Nonzero recurrent biases also make any state reset observable.
    pub(super) fn synthetic_model() -> Ethos5M {
        model_with_identity_bias(1.)
    }

    pub(super) fn model_with_identity_bias(bias: f32) -> Ethos5M {
        let tensors = PARAMETERS
            .iter()
            .map(|spec| {
                let mut values = vec![0.; spec.shape.iter().product()];
                match spec.name {
                    "enc.0.weight" => values[448] = 1.,
                    "enc.1.weight" => values.fill(1.),
                    "fast.weight_ih" => values[2 * 384 * spec.shape[1]] = 0.05,
                    "identity.bias_ih" => values[2 * spec.shape[0] / 3] = bias,
                    "fast.bias_ih" | "affect.bias_ih" | "slow.bias_ih" => {
                        values[2 * spec.shape[0] / 3] = 1.;
                    }
                    "key.bias" | "value.bias" | "readout.0.weight" | "affect_head.weight" => {
                        values[0] = 1.
                    }
                    "readout.0.bias" => values[1] = 1.,
                    "readout.1.weight" => values.fill(1.),
                    _ => {}
                }
                (
                    spec.name.to_owned(),
                    Tensor {
                        shape: spec.shape.to_vec(),
                        values,
                    },
                )
            })
            .collect();
        Ethos5M::from_tensors(tensors).unwrap()
    }

    #[test]
    fn branch_start_and_current_share_one_causal_history() {
        let model = synthetic_model();
        let events = [event(0, "mint"), event(1, "basil"), event(2, "mint")];
        let branch = |prefix: &[PersonalityEvent], own: &[PersonalityEvent]| {
            branch_signals(&model, projection(), &room(), prefix, own, || false, encode).unwrap()
        };
        let birth = affect(&model, &model.readout(&State::initial()).unwrap()).unwrap();
        assert_eq!(branch(&[], &[]), (birth, birth, [0.; 8]));
        let (initial, current, change) = branch(&events[..1], &events[1..]);
        assert_eq!(branch(&events[..1], &[]), (initial, initial, [0.; 8]));
        assert_eq!(branch(&[], &events).0, birth);
        assert_eq!(
            current,
            run(&model, projection(), &room(), &events, None, encode)
                .unwrap()
                .0
                .affect
        );
        assert_eq!(change, std::array::from_fn(|i| current[i] - initial[i]));
        assert!(
            branch_signals(&model, projection(), &room(), &events, &[], || true, encode).is_err()
        );
    }

    #[test]
    fn daily_affect_matches_two_consecutive_transitions_and_erasure_rebuilds_from_zero() {
        let model = synthetic_model();
        let events = [event(0, "mint"), event(1, "basil")];
        let run = |prefix| {
            run(&model, projection(), &room(), prefix, None, encode)
                .unwrap()
                .0
        };
        let pair = run(&events);
        let single = run(&events[1..]);
        assert_eq!((pair.observations, pair.recalled), (2, 1));
        assert_eq!((single.observations, single.recalled), (1, 0));
        assert_ne!(pair.state_sha256, single.state_sha256);
        assert_ne!(pair.affect, single.affect);
        let caps = [
            model.config().caps_max.slow,
            0.,
            model.config().caps_max.plastic,
        ];
        let first = model
            .transition(&State::initial(), &[0.; 512], 0., Step::Active, caps)
            .unwrap();
        let no_memory = model
            .transition(&first.state, &[0.; 512], 1.25, Step::Active, caps)
            .unwrap();
        let mut with_memory = [0.; 512];
        with_memory[448] = 1.;
        let second = model
            .transition(&first.state, &with_memory, 1.25, Step::Active, caps)
            .unwrap();
        let s = &second.state;
        assert!(s.f[0] > 0. && s.a[0] > 0. && s.p[0] > 0. && s.plastic[0] > 0.);
        assert!(s.i.iter().all(|v| *v == 0.));
        assert_eq!(single.state_sha256, state_hash(&first.state));
        assert_eq!(pair.state_sha256, state_hash(s));
        assert_eq!(pair.affect, affect(&model, &second.z).unwrap());
        assert_ne!(pair.affect, affect(&model, &no_memory.z).unwrap());
        assert_eq!(
            pair.change,
            std::array::from_fn(|i| pair.affect[i] - single.affect[i])
        );
        assert!(model.affect_readout(&[0.; 383]).is_err());
        assert!(model.affect_readout(&[f32::NAN; 384]).is_err());
    }

    #[test]
    fn memory_precedes_commit_and_clock_metadata_is_observed_without_guessed_mentions() {
        let mut events = [
            event(0, "mint"),
            event(1, "basil"),
            event(2, ""),
            event(3, "mint"),
        ];
        events[2].at = events[1].at;
        let config = InferenceConfig::default();
        let mut frames = Vec::new();
        let count = observe(&room(), &events, &config, projection(), encode, |frame| {
            frames.push(frame.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(
            frames.iter().map(|f| f.dt_seconds).collect::<Vec<_>>(),
            [0., 1.25, 0., 2.5]
        );
        let x = &frames[1].x;
        assert_eq!(&x[395..399], &[0., 1., 1., 0.]);
        assert_eq!(&x[427..431], &[0., 1., 1., 1.]);
        assert_eq!(frames[0].x[409], 0.);
        assert_eq!((x[0], x[1], x[448], x[449]), (0., 1., 1., 0.));
        assert_eq!(&frames[2].x[408..410], &[0., 0.]);
        assert!(frames[2].x[448..].iter().all(|v| *v == 0.));
        assert!(
            frames
                .iter()
                .all(|f| f.caps[1] == 0. && f.candidates.is_none() && f.evidence.is_none())
        );
        // A separate invocation with the same IDs never receives the previous room's rows.
        let private = Scope {
            audience: Audience::Direct,
            topic: None,
            ..room()
        };
        events[1].scope = private.clone();
        let count = observe(
            &private,
            &events[1..2],
            &config,
            projection(),
            encode,
            |frame| {
                assert_eq!(&frame.x[397..399], &[0., 1.]);
                assert_eq!(frame.x[409], 0.);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn long_history_reuses_only_encodings_and_advances_every_observation() {
        let events: Vec<_> = (0..text::MAX_EVENTS + 9)
            .map(|i| event(i, "mint"))
            .collect();
        let mut calls = 0;
        for expected in 1..=2 {
            let mut consumed = 0;
            let count = observe(
                &room(),
                &events,
                &InferenceConfig::default(),
                projection(),
                |text| {
                    calls += 1;
                    encode(text)
                },
                |frame| {
                    consumed += 1;
                    assert_eq!(frame.sequence, consumed as u64);
                    assert_eq!(frame.x[409], f32::from(consumed > 1));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!((count, consumed, calls), (4, events.len(), expected));
        }
    }

    #[test]
    fn incremental_prefixes_match_every_step_of_an_uninterrupted_trajectory() {
        let model = synthetic_model();
        let events: Vec<_> = (0..text::MAX_EVENTS + 2)
            .map(|i| {
                let mut row = event(i, ["mint", "basil", "", "mint", "mint"][i % 5]);
                row.at = 1_800_000_000_000 + (i / 2) as i64 * 333;
                row
            })
            .collect();
        let mut state = State::initial();
        let mut before = affect(&model, &model.readout(&state).unwrap()).unwrap();
        let mut change = [0.; 8];
        let mut cache: Option<Vec<u8>> = None;
        let mut encoded = 0;
        let mut valid = 0;
        let (recalled, history) = walk(
            &room(),
            &events,
            model.config(),
            projection(),
            None,
            encode,
            |frame| {
                let step = model.transition(
                    &state,
                    &frame.x,
                    frame.dt_seconds,
                    Step::Active,
                    frame.caps,
                )?;
                let expected = affect(&model, &step.z)?;
                let end = frame.sequence as usize;
                let (out, next) = incremental(
                    &model,
                    projection(),
                    "fixture",
                    &room(),
                    &events[..end],
                    cache.as_deref(),
                    |text| {
                        encoded += 1;
                        encode(text)
                    },
                )?;
                assert_eq!(out.observations, end);
                assert_eq!(out.state_sha256, state_hash(&step.state));
                assert_eq!(out.affect, expected);
                assert_eq!(out.change, std::array::from_fn(|i| expected[i] - before[i]));
                change = out.change;
                assert_eq!(
                    out.recalled,
                    if frame.x[409] == 1. { valid.min(4) } else { 0 }
                );
                valid += usize::from(frame.x[408] == 1.);
                assert_eq!(encoded, valid, "only new nonempty text should be encoded");
                assert_eq!(next.len(), BASE + valid * ROW_BYTES);
                cache = Some(next);
                state = step.state;
                before = expected;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(recalled, 4);
        let cache = cache.unwrap();
        assert_eq!(
            signal(&model, "fixture", &room(), &events, &cache),
            Some((before, change))
        );
        let snapshot = Snapshot {
            state,
            history,
            change,
            recalled,
        };
        assert_eq!(
            cache,
            snapshot.encode(events.len(), &cache[MAGIC.len()..HEADER - 8])
        );
    }

    #[test]
    fn corrupt_or_unrelated_checkpoints_recompute_the_approved_prefix() {
        let model = synthetic_model();
        let events = [
            event(0, "synthetic observation of a rooftop garden"),
            event(1, "basil"),
        ];
        let step =
            |scope: &Scope, binding: &str, rows: &[PersonalityEvent], prior: Option<&[u8]>| {
                let mut calls = 0;
                let pair = incremental(&model, projection(), binding, scope, rows, prior, |s| {
                    calls += 1;
                    encode(s)
                })
                .unwrap();
                (calls, pair)
            };
        let (_, (_, cache)) = step(&room(), "fixture", &events[..1], None);
        for field in [&events[0].id, &events[0].text, &room().conversation] {
            assert!(
                !cache
                    .windows(field.len())
                    .any(|bytes| bytes == field.as_bytes())
            );
        }
        let (calls, full) = step(&room(), "fixture", &events, None);
        assert_eq!(calls, 2);
        let mut damaged = cache.clone();
        damaged[HEADER] ^= 1;
        let other = Scope {
            topic: Some("fruit".into()),
            ..room()
        };
        for (scope, binding, bytes) in [
            (room(), "fixture", damaged.as_slice()),
            (room(), "fixture", &cache[..HEADER]),
            (room(), "different", &cache),
        ] {
            let (calls, (out, _)) = step(&scope, binding, &events, Some(bytes));
            assert_eq!(calls, 2);
            assert_eq!(out, full.0);
        }
        // The authorized event's provenance, not a selected UI room, binds the cache.
        let mut mixed = events.clone();
        mixed[0].scope = other.clone();
        let (calls, changed) = step(&room(), "fixture", &mixed, Some(&cache));
        assert_eq!(calls, 2);
        assert_eq!(changed.0.recalled, 0);
        let (_, (_, other_cache)) = step(&other, "fixture", &mixed[..1], None);
        let (calls, continued) = step(&room(), "fixture", &mixed, Some(&other_cache));
        assert_eq!(calls, 1);
        assert_eq!(continued, changed);
        let mut corrected = events.clone();
        corrected[0].text = "basil".into();
        let (_, expected) = step(&room(), "fixture", &corrected, None);
        assert_ne!(expected.0.state_sha256, full.0.state_sha256);
        assert_eq!(
            step(&room(), "fixture", &corrected, Some(&cache)).1,
            expected
        );

        // Even with a new checksum, invalid tensors, sequence numbers and vectors fail.
        let prefix = &cache[MAGIC.len()..HEADER - 8];
        let start = HEADER + STATE_BYTES;
        for (offset, replacement) in [
            (0, vec![0]),
            (HEADER, f32::NAN.to_le_bytes().to_vec()),
            (HEADER + (384 + 128 + 320) * 4, 1f32.to_le_bytes().to_vec()),
            (start, 0u64.to_le_bytes().to_vec()),
            (start + 8, f32::INFINITY.to_le_bytes().to_vec()),
            (start + 8, 0.1f32.to_le_bytes().to_vec()),
            (
                cache.len() - 32 - RECALL_BYTES - CHANGE_BYTES,
                f32::NAN.to_le_bytes().to_vec(),
            ),
            (cache.len() - 32 - RECALL_BYTES, 2u64.to_le_bytes().to_vec()),
        ] {
            let mut invalid = cache[..cache.len() - 32].to_vec();
            invalid[offset..offset + replacement.len()].copy_from_slice(&replacement);
            invalid.extend_from_slice(&Sha256::digest(&invalid));
            assert!(Snapshot::decode(&invalid, &model, &events[..1], prefix).is_none());
        }
    }

    #[test]
    fn timer_reads_initial_or_exact_life_state_without_a_transition() {
        let model = synthetic_model();
        let room = room();
        let mut events = [event(0, "mint"), event(1, "basil")];
        events[1].scope.conversation = "another room".into();
        let initial = current_signal(&model, "fixture", &room, &[], None)
            .unwrap()
            .unwrap();
        assert_eq!(initial.observations, 0);
        assert_eq!(initial.change, [0.; 8]);
        assert_eq!(initial.state_sha256, state_hash(&State::initial()));

        let (_, prior) = incremental(
            &model,
            projection(),
            "fixture",
            &room,
            &events[..1],
            None,
            encode,
        )
        .unwrap();
        assert!(
            current_signal(&model, "fixture", &room, &events, Some(&prior))
                .unwrap()
                .is_none()
        );
        let (expected, cache) = incremental(
            &model,
            projection(),
            "fixture",
            &room,
            &events,
            Some(&prior),
            encode,
        )
        .unwrap();
        assert_eq!(
            current_signal(&model, "fixture", &room, &events, Some(&cache)).unwrap(),
            Some(expected)
        );
    }

    #[test]
    fn memory_ranker_reads_only_an_exact_checkpoint_and_never_replays_a_miss() {
        let model = synthetic_model();
        let mut events = [event(0, "mint"), event(1, "basil")];
        events[0].scope.conversation = "other".into();
        let (expected, cache) = incremental(
            &model,
            projection(),
            "fixture",
            &room(),
            &events,
            None,
            encode,
        )
        .unwrap();
        let frozen = frozen_ranking(&model, "fixture", &room(), &events, &cache, true).unwrap();
        assert_eq!(frozen.state.affect, expected.affect);
        assert_eq!(frozen.state.change, expected.change);
        assert!(frozen.vector(&events[0].id, "mint").is_none());
        assert!(frozen.vector(&events[1].id, "basil").is_some());
        assert!(frozen.vector(&events[1].id, "changed").is_none());
        assert!(frozen_ranking(&model, "other", &room(), &events, &cache, true).is_none());
        assert!(frozen_ranking(&model, "fixture", &room(), &events[..1], &cache, true).is_none());
        events[0].text = "corrected".into();
        assert!(frozen_ranking(&model, "fixture", &room(), &events, &cache, true).is_none());
    }

    #[test]
    fn oversized_derived_history_is_never_partially_cached() {
        let unit: Arc<[f32]> = encode("mint").unwrap().into();
        let mut history = History::default();
        for sequence in 1..=MAX_ROWS + 1 {
            history.commit(sequence as u64, Arc::clone(&unit));
        }
        let snapshot = Snapshot {
            state: State::initial(),
            history,
            change: [0.; 8],
            recalled: 0,
        };
        assert!(snapshot.encode(MAX_ROWS + 1, &[0; 32]).is_empty());
    }

    #[test]
    fn opaque_platform_keys_do_not_affect_the_trajectory() {
        let model = synthetic_model();
        let mut events = [event(0, "mint"), event(1, "basil")];
        let expected = run(&model, projection(), &room(), &events, None, encode)
            .unwrap()
            .0;
        events[0].id = "chat/first key\t ".into();
        events[1].id = "chat/second\nkey".into();
        assert_eq!(
            run(&model, projection(), &room(), &events, None, encode)
                .unwrap()
                .0,
            expected
        );
    }

    #[test]
    fn malformed_streams_and_encoding_failures_cannot_produce_a_partial_readout() {
        let run = |scope: &Scope, events: &[PersonalityEvent]| {
            observe(
                scope,
                events,
                &InferenceConfig::default(),
                projection(),
                encode,
                |_| Ok(()),
            )
        };
        let a = event(0, "mint");
        assert!(run(&room(), &[]).is_err());
        assert!(run(&room(), &[a.clone(), a.clone()]).is_err());
        assert!(run(&room(), &[event(1, "basil"), a.clone()]).is_err());
        assert!(run(&room(), &[event(0, &"x".repeat(text::MAX_TEXT_BYTES + 1))]).is_err());
        assert!(
            run(
                &Scope {
                    account: String::new(),
                    ..room()
                },
                &[a]
            )
            .is_err()
        );
        let mut consumed = 0;
        let result = observe(
            &room(),
            &[event(0, "mint"), event(1, "basil")],
            &InferenceConfig::default(),
            projection(),
            |text| {
                if text == "basil" {
                    Ok(vec![f32::NAN; 384])
                } else {
                    encode(text)
                }
            },
            |_| {
                consumed += 1;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(consumed, 1);
    }
}
