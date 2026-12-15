//! Frozen text and personality input for the independent memory ranker.
//! No action candidates are evaluated and no ledger is advanced here.
use super::*;
use aionema_life::memory_rank::Signals;

/// Reconstruct a synthetic, already authorized sequence in observation order.
/// One transition supplies both the current state and its historical change.
/// The in-memory embedding cache belongs solely to this synthetic export.
pub struct SyntheticPrefix<'a> {
    bundle: &'a Bundle,
    vectors: HashMap<String, Vec<f32>>,
}

impl<'a> SyntheticPrefix<'a> {
    pub fn new(bundle: &'a Bundle) -> Self {
        Self {
            bundle,
            vectors: HashMap::new(),
        }
    }

    pub fn embedding(&mut self, text: &str) -> Result<&[f32]> {
        let key = text.trim();
        require(
            !key.is_empty() && key.len() <= text::MAX_TEXT_BYTES,
            "invalid synthetic text",
        )?;
        if !self.vectors.contains_key(key) {
            require(self.vectors.len() < 65_536, "synthetic encoding cache full")?;
            self.vectors
                .insert(key.into(), self.bundle.encoder.encode(key)?.embedding);
        }
        Ok(&self.vectors[key])
    }

    pub fn replay(&mut self, events: &[PersonalityEvent]) -> Result<Vec<Signals>> {
        require(
            !events.is_empty() && events.len() <= 128,
            "invalid synthetic prefix length",
        )?;
        let bundle = self.bundle;
        let model = bundle.core.model();
        let mut state = State::initial();
        let mut previous = affect(model, &model.readout(&state)?)?;
        let mut result = Vec::with_capacity(events.len());
        walk(
            &events[0].scope,
            events,
            model.config(),
            &bundle.projection,
            None,
            |text| Ok(self.embedding(text)?.to_vec()),
            |frame| {
                let step = model.transition(
                    &state,
                    &frame.x,
                    frame.dt_seconds,
                    Step::Active,
                    frame.caps,
                )?;
                let current = affect(model, &step.z)?;
                let change = std::array::from_fn(|i| current[i] - previous[i]);
                require(
                    change.iter().all(|v| v.is_finite()),
                    "non-finite affect change",
                )?;
                let z = step
                    .z
                    .try_into()
                    .map_err(|_| Error::Invalid("invalid readout width"))?;
                result.push(Signals {
                    z,
                    affect: current,
                    change,
                });
                previous = current;
                state = step.state;
                Ok(())
            },
        )?;
        Ok(result)
    }
}
