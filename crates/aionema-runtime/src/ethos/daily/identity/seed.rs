//! A Life-wide persona is a private initial condition. It never acquires
//! an observation ID, author, receipt, retrieval row or identity grant.
use super::*;

const DOMAIN: &str = "aionema-persona-seed-v1:";

/// This key is internal to the recurrent prefix. The model's actual asset
/// binding remains unchanged for consent, grant checks and old archives.
pub(crate) struct Seed {
    text: Option<String>,
    binding: String,
}

pub(super) fn derived(binding: &str) -> bool {
    binding.starts_with(DOMAIN)
}

impl Seed {
    pub(crate) fn new(binding: &str, text: Option<&str>) -> Result<Self> {
        require(
            text.is_none_or(|value| value.len() <= 4096),
            "initial persona exceeds 4096 bytes",
        )?;
        let text = text.map(str::trim).filter(|s| !s.is_empty());
        let binding = if let Some(value) = text {
            let mut sha = Sha256::new();
            sha.update(DOMAIN);
            sha.update((binding.len() as u64).to_le_bytes());
            sha.update(binding);
            sha.update(value);
            format!("{DOMAIN}{:x}", sha.finalize())
        } else {
            binding.to_owned()
        };
        Ok(Self {
            text: text.map(str::to_owned),
            binding,
        })
    }

    pub(crate) fn present(&self) -> bool {
        self.text.is_some()
    }
    pub(crate) fn binding(&self) -> &str {
        &self.binding
    }

    /// The zero clock is independent of every room. TextEvent supplies the
    /// frozen feature layout, but no ordinary observation is synthesized.
    pub(super) fn snapshot(
        &self,
        model: &Ethos5M,
        projection: &MemoryProjection,
        scope: &Scope,
        encode: &mut impl FnMut(&str) -> Result<Vec<f32>>,
    ) -> Result<Snapshot> {
        let raw = self
            .text
            .as_deref()
            .ok_or(Error::Invalid("missing initial persona"))?;
        let mut frame = TextEvent {
            id: "initial-persona".into(),
            sequence: 0,
            kind: TextKind::SelfReport,
            dt_seconds: 0.,
            metadata: EventMetadata::default(),
            text: String::new(),
            remember: false,
        }
        .frame(scope, model.config())?;
        let unit = text::semantic(raw, encode)?;
        let history = History::default();
        history.fill(&mut frame, scope, &unit, projection)?;
        require(
            frame.x[408] == 1. && frame.x[409] == 0. && frame.caps[1] == 0.,
            "invalid initial persona features",
        )?;
        let initial = State::initial();
        let state = model
            .transition(&initial, &frame.x, 0., Step::Active, frame.caps)?
            .state;
        model.validate_state(&state)?;
        require(
            state
                .i
                .iter()
                .zip(&initial.i)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "persona changed the identity vector",
        )?;
        // This is the baseline. The first observed change is measured from it.
        Ok(Snapshot {
            state,
            history,
            change: [0.; 8],
            recalled: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ethos::{
        daily::tests::{encode, event, room, synthetic_model},
        text::tests::projection,
    };

    #[test]
    fn one_private_initial_condition_never_becomes_an_observation_or_identity_grant() {
        let model = synthetic_model();
        let seed = Seed::new("fixture", Some("initial personality")).unwrap();
        let ordinary = Seed::new("fixture", None).unwrap();
        assert_eq!(
            ordinary.binding(),
            Seed::new("fixture", Some(" \t")).unwrap().binding()
        );
        assert_ne!(
            seed.binding(),
            Seed::new("other", Some("initial personality"))
                .unwrap()
                .binding()
        );
        assert!(Seed::new("fixture", Some(&"界".repeat(1366))).is_err());
        let build = |s: &Seed, events: &[PersonalityEvent], prev: Option<&Checkpoint>| {
            let mut seen = Vec::new();
            let out = seeded(
                (&model, projection()),
                s,
                &room(),
                events,
                &[],
                prev,
                |text| {
                    seen.push(text.to_owned());
                    encode(text)
                },
            )
            .unwrap();
            (out, seen)
        };
        let (initial, calls) = build(&seed, &[], None);
        assert_eq!(calls, ["initial personality"]);
        assert_eq!(initial.readout.observations, 0);
        assert_eq!(initial.readout.change, [0.; 8]);
        assert_eq!(initial.readout.recalled, 0);
        assert_eq!(initial.checkpoint.frames(), Some(0));
        assert!(initial.checkpoint.pages.is_empty() && initial.transitions.is_empty());
        assert_ne!(initial.readout.state_sha256, state_hash(&State::initial()));
        assert!(
            checked(
                &model,
                ordinary.binding(),
                &room(),
                &[],
                &[],
                &initial.checkpoint
            )
            .is_none()
        );
        let (reused, calls) = build(&seed, &[], Some(&initial.checkpoint));
        assert!(calls.is_empty());
        assert_eq!(reused.checkpoint, initial.checkpoint);
        let events = [event(0, "mint"), event(1, "basil")];
        let (one, calls) = build(&seed, &events[..1], Some(&initial.checkpoint));
        assert_eq!(calls, ["mint"]);
        assert_eq!(one.readout.observations, 1);
        assert_eq!(one.readout.recalled, 0);
        let diff: [f32; 8] =
            std::array::from_fn(|i| one.readout.affect[i] - initial.readout.affect[i]);
        assert_eq!(one.readout.change, diff);
        let (more, calls) = build(&seed, &events, Some(&one.checkpoint));
        assert_eq!(calls, ["basil"]);
        assert_eq!(more.readout.recalled, 1);
        assert_eq!(more.checkpoint, build(&seed, &events, None).0.checkpoint);
        let s = checked(
            &model,
            seed.binding(),
            &room(),
            &events,
            &[],
            &more.checkpoint,
        )
        .unwrap();
        assert!(s.state.i.iter().all(|v| v.to_bits() == 0));
        assert_eq!(
            s.history.rows().map(|(seq, _)| seq).collect::<Vec<_>>(),
            [1, 2]
        );
        let changed = Seed::new("fixture", Some("updated personality")).unwrap();
        assert!(
            checked(
                &model,
                changed.binding(),
                &room(),
                &events,
                &[],
                &more.checkpoint
            )
            .is_none()
        );
        let (rebuilt, calls) = build(&changed, &events, Some(&one.checkpoint));
        assert_eq!(calls, ["updated personality", "mint", "basil"]);
        assert_eq!(
            rebuilt.checkpoint,
            build(&changed, &events, None).0.checkpoint
        );
        let (clean, calls) = build(&ordinary, &events, Some(&one.checkpoint));
        assert_eq!(calls, ["mint", "basil"]);
        assert_eq!(
            clean.checkpoint,
            compute(
                (&model, projection()),
                "fixture",
                &room(),
                &events,
                &[],
                None,
                encode
            )
            .unwrap()
            .checkpoint
        );
    }

    #[test]
    fn seeded_reflection_cache_and_frozen_projection_share_an_exact_prefix() {
        let model = synthetic_model();
        let seed = Seed::new("fixture", Some("initial personality")).unwrap();
        let events = [event(0, "mint"), event(1, "basil")];
        let reflection = Reflection {
            id: "reflection-1".into(),
            anchor: events[0].id.clone(),
            at: events[0].at + 300,
            scope: room(),
            text: "prepared in advance".into(),
            evidence_sha256: "a".repeat(64),
            policy_version: "v1".into(),
            revision: 1,
            authority_revision: 1,
            cap: 0.0005,
        };
        let grants = [reflection];
        let run =
            |rows: &[PersonalityEvent], grants: &[Reflection], before: Option<&Checkpoint>| {
                seeded(
                    (&model, projection()),
                    &seed,
                    &room(),
                    rows,
                    grants,
                    before,
                    encode,
                )
                .unwrap()
            };
        let first = run(&events[..1], &[], None);
        let after = run(&events[..1], &grants, Some(&first.checkpoint));
        assert_eq!(
            after.transitions[0].before_sha256,
            first.readout.state_sha256
        );
        assert_eq!(after.transitions[0].dt_seconds, 0.3);
        assert!(after.transitions[0].identity_delta_l2 > 0.);
        let extended = run(&events, &grants, Some(&after.checkpoint));
        assert_eq!(extended.checkpoint, run(&events, &grants, None).checkpoint);
        assert_eq!(extended.readout.observations, 2);
        let reverted = run(&events, &[], Some(&after.checkpoint));
        assert_eq!(reverted.checkpoint, run(&events, &[], None).checkpoint);
        let base = run(&[], &[], None);
        let access = Access {
            watermark: 4,
            identity_version: 0,
            policy_version: "v1",
            status: Status::Frozen,
        };
        let (cache, mask) = with_frozen_signals(
            (&model, seed.binding()),
            &room(),
            &[],
            &[],
            &base.checkpoint,
            access,
            |s| s.mask,
        )
        .unwrap();
        assert_eq!(mask, [true, true, true, false, true, true]);
        assert_eq!(cache.state.affect, base.readout.affect);
        assert!(
            cache
                .vector("initial-persona", "initial personality")
                .is_none()
        );
        assert!(
            with_frozen_signals(
                (&model, "fixture"),
                &room(),
                &[],
                &[],
                &base.checkpoint,
                access,
                |_| ()
            )
            .is_none()
        );
    }

    #[test]
    #[ignore = "requires local AIONEMA_ETHOS_BUNDLE and AIONEMA_ETHOS_E5"]
    fn real_encoder_initializes_a_distinct_baseline_without_writing_identity() {
        use std::path::Path;
        let bundle = Bundle::open(
            Path::new(&std::env::var_os("AIONEMA_ETHOS_BUNDLE").unwrap()),
            Path::new(&std::env::var_os("AIONEMA_ETHOS_E5").unwrap()),
        )
        .unwrap();
        let binding = &bundle.descriptor.binding_sha256;
        let first = Seed::new(
            binding,
            Some("I enjoy mapping the night sky and teaching astronomy."),
        )
        .unwrap();
        let other = Seed::new(binding, Some("我喜欢烹饪，也爱在清晨去河边散步。")).unwrap();
        let base = advance(&bundle, &room(), &[], &[], None, &first).unwrap();
        let alternative = advance(&bundle, &room(), &[], &[], None, &other).unwrap();
        assert_ne!(base.readout.state_sha256, alternative.readout.state_sha256);
        assert_ne!(base.readout.affect, alternative.readout.affect);
        assert!(cached_signal(&bundle, &room(), &[], &[], &base.checkpoint, &other).is_none());
        let events = [event(0, "Welcome!"), event(1, "How are you?")];
        let one = advance(
            &bundle,
            &room(),
            &events[..1],
            &[],
            Some(&base.checkpoint),
            &first,
        )
        .unwrap();
        assert_eq!(one.readout.recalled, 0);
        let warm = advance(
            &bundle,
            &room(),
            &events,
            &[],
            Some(&one.checkpoint),
            &first,
        )
        .unwrap();
        let cold = advance(&bundle, &room(), &events, &[], None, &first).unwrap();
        assert_eq!(warm.checkpoint, cold.checkpoint);
        let s = checked(
            bundle.core.model(),
            first.binding(),
            &room(),
            &events,
            &[],
            &warm.checkpoint,
        )
        .unwrap();
        assert!(s.state.i.iter().all(|x| x.to_bits() == 0));
        assert_eq!(s.history.rows().len(), 2);
    }
}
