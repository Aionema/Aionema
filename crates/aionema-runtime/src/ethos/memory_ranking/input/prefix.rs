//! Pure replay of an authorized, synthetic millisecond timeline. Each group
//! starts from birth. The same-room embedding cache stores no dynamic state.
use super::*;
use crate::ethos::text::{EventMetadata, History, TextEvent, TextKind};
use aionema_life::{
    Audience, Scope,
    ethos::{Ethos5M, State as Neural, Step, assets::MemoryProjection, e5::Bundle},
};
use std::sync::Arc;

pub struct Observation<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub at: i64,
}

pub struct Replay {
    pub state: State,
    pub changes: BTreeMap<String, [f32; 8]>,
}

/// Create one cache per permitted source partition. Never mix live, private,
/// sealed and training material in the same scope.
pub struct Prefix<'a> {
    bundle: &'a Bundle,
    scope: Scope,
    vectors: BTreeMap<String, Arc<[f32]>>,
}

impl<'a> Prefix<'a> {
    pub fn new(bundle: &'a Bundle, scope: &str) -> Result<Self> {
        require(
            !scope.trim().is_empty() && scope.len() <= 256,
            "invalid offline scope",
        )?;
        Ok(Self {
            bundle,
            scope: Scope {
                platform: "offline".into(),
                account: "synthetic".into(),
                audience: Audience::Group,
                conversation: scope.into(),
                topic: None,
            },
            vectors: BTreeMap::new(),
        })
    }
    pub fn embedding(&mut self, text: &str) -> Result<Arc<[f32]>> {
        let key = text.trim();
        require(
            !key.is_empty() && key.chars().count() <= 16_384,
            "invalid E5 text length",
        )?;
        if let Some(v) = self.vectors.get(key) {
            return Ok(v.clone());
        }
        let v: Arc<[f32]> = unit(&self.bundle.encoder.encode(key)?.embedding)?.into();
        if self.vectors.len() >= 16_384 {
            self.vectors.clear();
        }
        self.vectors.insert(key.into(), v.clone());
        Ok(v)
    }

    /// The current query participates exactly once, after all prior rows.
    /// No identity permission exists in the source timeline protocol.
    pub fn replay(&mut self, events: &[Observation<'_>], query: Observation<'_>) -> Result<Replay> {
        let bundle = self.bundle;
        let scope = self.scope.clone();
        replay(
            bundle.core.model(),
            &bundle.projection,
            &scope,
            events,
            query,
            |s| self.embedding(s),
        )
    }
}

fn replay(
    model: &Ethos5M,
    projection: &MemoryProjection,
    scope: &Scope,
    events: &[Observation<'_>],
    query: Observation<'_>,
    mut encode: impl FnMut(&str) -> Result<Arc<[f32]>>,
) -> Result<Replay> {
    require(
        events.len() <= 16_384 && query.at > 0,
        "invalid source timeline",
    )?;
    let mut ids = BTreeSet::new();
    let mut previous = None;
    for e in events.iter().chain([&query]) {
        require(
            !e.id.is_empty()
                && ids.insert(e.id)
                && !e.text.trim().is_empty()
                && e.at >= 0
                && previous.is_none_or(|t| t < e.at),
            "invalid or future observation",
        )?;
        previous = Some(e.at);
    }
    let mut state = Neural::initial();
    let mut history = History::default();
    let mut changes = BTreeMap::new();
    let mut before = model.affect_readout(&model.readout(&state)?)?;
    let mut at = events.first().unwrap_or(&query).at;
    for (i, e) in events.iter().chain([&query]).enumerate() {
        let sequence = i as u64 + 1;
        let mut frame = TextEvent {
            id: format!("observation-{sequence}"),
            sequence,
            kind: TextKind::Observation,
            text: String::new(),
            dt_seconds: (e.at.abs_diff(at) as f64 / 1000.) as f32,
            metadata: EventMetadata {
                group_chat: Some(1.),
                private_chat: Some(0.),
                reply_to_self: Some(0.),
                ..Default::default()
            },
            remember: true,
        }
        .frame(scope, model.config())?;
        let vector = encode(e.text)?;
        history.fill(&mut frame, scope, &vector, projection)?;
        let step =
            model.transition(&state, &frame.x, frame.dt_seconds, Step::Active, frame.caps)?;
        state = step.state;
        let affect = model.affect_readout(&step.z)?;
        let change: [f32; 8] = std::array::from_fn(|j| affect[j] - before[j]);
        if i == events.len() {
            let mut last = [0.; 16];
            last[..8].copy_from_slice(&affect);
            last[8..].copy_from_slice(&change);
            let projected = State::project([
                Some(&state.f),
                Some(&state.a),
                Some(&state.p),
                None,
                Some(&step.z),
                Some(&last),
            ])?;
            return Ok(Replay {
                state: projected,
                changes,
            });
        }
        history.commit(sequence, vector);
        changes.insert(e.id.into(), change);
        before = affect;
        at = e.at;
    }
    Err(Error::Invalid("missing query observation"))
}

#[cfg(test)]
mod tests;
