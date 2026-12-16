//! Host-only read lease. Nothing in this module can encode, advance or publish.
use super::*;

const SCHEMA: &str = "aionema-personality-signals-v1";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Status {
    Newborn,
    Frozen,
    Controlled,
    Unavailable,
    Rebuilding,
}

#[derive(Clone, Copy)]
pub(crate) struct Access<'a> {
    pub watermark: i64,
    pub identity_version: i64,
    pub policy_version: &'a str,
    pub status: Status,
}

/// Six borrowed tokens in the order f, a, p, i, z, affect || change.
/// Provenance and availability are separate from numerical values. The
/// plastic matrix is never exposed. No Debug or serialization implementation.
pub(crate) struct Signals<'a> {
    pub schema: &'static str,
    pub access: Access<'a>,
    pub mask: [bool; 6],
    pub tokens: [Option<&'a [f32]>; 6],
    pub last_reflection_revision: Option<i64>,
    pub dependencies_sha256: Option<&'a str>,
}

impl<'a> Signals<'a> {
    fn hidden(mut access: Access<'a>) -> Self {
        if access.status != Status::Rebuilding {
            access.status = Status::Unavailable;
        }
        Self {
            schema: SCHEMA,
            access,
            mask: [false; 6],
            tokens: [None; 6],
            last_reflection_revision: None,
            dependencies_sha256: None,
        }
    }
}

fn permitted(
    binding: &str,
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    access: Access<'_>,
) -> bool {
    let allowed = match access.status {
        Status::Unavailable | Status::Rebuilding => false,
        Status::Newborn => events.is_empty() && reflections.is_empty() && !seed::derived(binding),
        Status::Frozen => !events.is_empty() || seed::derived(binding),
        Status::Controlled => !reflections.is_empty(),
    };
    allowed
        && scope.is_complete()
        && access.watermark >= 0
        && access.identity_version >= 0
        && tag(access.policy_version, 256)
}

pub(super) fn inspect<T>(
    (model, binding): (&Ethos5M, &str),
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: Option<&Checkpoint>,
    access: Access<'_>,
    read: impl FnOnce(Signals<'_>) -> T,
) -> Result<T> {
    if !permitted(binding, scope, events, reflections, access) {
        return Ok(read(Signals::hidden(access)));
    }
    let (state, change, digest) = if access.status == Status::Newborn {
        (
            State::initial(),
            [0.; 8],
            prefix(binding, scope, events, reflections)?,
        )
    } else {
        let Some((s, digest)) =
            bytes.and_then(|b| checked_prefix(model, binding, scope, events, reflections, b))
        else {
            return Ok(read(Signals::hidden(access)));
        };
        (s.state, s.change, digest)
    };
    let values = readings(model, &state, change)?;
    Ok(project(&state, &values, digest, reflections, access, read))
}

/// Produce both views on a single read lease. A missing, stale or mismatched
/// trajectory returns neither a vector cache nor an identity projection.
pub(crate) fn with_frozen_signals<T>(
    (model, binding): (&Ethos5M, &str),
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: &Checkpoint,
    access: Access<'_>,
    read: impl FnOnce(Signals<'_>) -> T,
) -> Option<(Frozen, T)> {
    if !permitted(binding, scope, events, reflections, access) {
        return None;
    }
    let (snapshot, digest) = checked_prefix(model, binding, scope, events, reflections, bytes)?;
    let frozen = freeze(model, scope, events, &snapshot, true)?;
    let value = project(
        &snapshot.state,
        &frozen.state,
        digest,
        reflections,
        access,
        read,
    );
    Some((frozen, value))
}

fn project<T>(
    state: &State,
    values: &aionema_life::recall_features::Signals,
    digest: [u8; 32],
    reflections: &[Reflection],
    access: Access<'_>,
    read: impl FnOnce(Signals<'_>) -> T,
) -> T {
    let mut latest = [0.; 16];
    latest[..8].copy_from_slice(&values.affect);
    latest[8..].copy_from_slice(&values.change);
    let mut sha = Sha256::new();
    sha.update(SCHEMA);
    sha.update(digest);
    sha.update(access.watermark.to_le_bytes());
    sha.update(access.identity_version.to_le_bytes());
    sha.update(access.policy_version);
    let dependencies = format!("{:x}", sha.finalize());
    let last = reflections.last();
    let tokens: [Option<&[f32]>; 6] = [
        Some(&state.f),
        Some(&state.a),
        Some(&state.p),
        last.map(|_| state.i.as_slice()),
        Some(&values.z),
        Some(&latest),
    ];
    read(Signals {
        schema: SCHEMA,
        access,
        mask: tokens.map(|v| v.is_some()),
        tokens,
        last_reflection_revision: last.map(|r| r.revision),
        dependencies_sha256: Some(&dependencies),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ethos::{
        daily::tests::{encode, event, room, synthetic_model},
        text::tests::projection,
    };

    #[test]
    fn ranking_and_inspection_share_the_exact_prefix_and_decode_once() {
        let model = synthetic_model();
        let source = (&model, "fixture");
        let scope = room();
        let mut events = [event(0, "mint"), event(1, "sage"), event(2, "basil")];
        events[1].scope.conversation = "other".into();
        let grant = Reflection {
            id: "grant".into(),
            anchor: events[0].id.clone(),
            at: events[0].at + 300,
            scope: scope.clone(),
            text: "I offer help.".into(),
            evidence_sha256: "a".repeat(64),
            policy_version: "test".into(),
            revision: 6,
            authority_revision: 3,
            cap: 0.0005,
        };
        let collect = |s: Signals<'_>| {
            (
                s.mask,
                s.last_reflection_revision,
                s.dependencies_sha256.unwrap().to_owned(),
                s.tokens
                    .map(|t| t.map(|v| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>())),
            )
        };
        for grants in [&[][..], std::slice::from_ref(&grant)] {
            let access = Access {
                watermark: 7,
                identity_version: 6,
                policy_version: "test",
                status: if grants.is_empty() {
                    Status::Frozen
                } else {
                    Status::Controlled
                },
            };
            let out = compute(
                (&model, projection()),
                source.1,
                &scope,
                &events,
                grants,
                None,
                encode,
            )
            .unwrap();
            let bytes = &out.checkpoint;
            let expected = inspect(
                source,
                &scope,
                &events,
                grants,
                Some(bytes),
                access,
                collect,
            )
            .unwrap();
            DECODES.with(|n| n.set(0));
            let (frozen, signals) =
                with_frozen_signals(source, &scope, &events, grants, bytes, access, collect)
                    .unwrap();
            assert_eq!(DECODES.with(|n| n.get()), 1);
            assert_eq!(signals, expected);
            assert_eq!(signals.0[3], !grants.is_empty());
            assert_eq!(frozen.state.affect, out.readout.affect);
            assert_eq!(frozen.state.change, out.readout.change);
            assert!(frozen.vector(&events[0].id, "mint").is_some());
            assert!(frozen.vector(&events[1].id, "sage").is_none());
            assert!(frozen.vector(&events[2].id, "basil").is_some());
            for status in [Status::Unavailable, Status::Rebuilding] {
                assert!(
                    with_frozen_signals(
                        source,
                        &scope,
                        &events,
                        grants,
                        bytes,
                        Access { status, ..access },
                        |_| panic!("withheld signal was exposed")
                    )
                    .is_none()
                );
            }
            assert!(
                with_frozen_signals(
                    source,
                    &scope,
                    &events[..2],
                    grants,
                    bytes,
                    access,
                    |_| panic!("stale prefix was exposed")
                )
                .is_none()
            );
        }
    }
}
