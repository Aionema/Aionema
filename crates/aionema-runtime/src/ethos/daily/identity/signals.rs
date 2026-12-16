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

pub(super) fn inspect<T>(
    (model, binding): (&Ethos5M, &str),
    scope: &Scope,
    events: &[PersonalityEvent],
    reflections: &[Reflection],
    bytes: Option<&Checkpoint>,
    access: Access<'_>,
    read: impl FnOnce(Signals<'_>) -> T,
) -> Result<T> {
    let allowed = match access.status {
        Status::Unavailable | Status::Rebuilding => false,
        Status::Newborn => events.is_empty() && reflections.is_empty(),
        Status::Frozen => !events.is_empty(),
        Status::Controlled => !reflections.is_empty(),
    };
    if !allowed
        || !scope.is_complete()
        || access.watermark < 0
        || access.identity_version < 0
        || !tag(access.policy_version, 256)
    {
        return Ok(read(Signals::hidden(access)));
    }
    let (state, change) = if access.status == Status::Newborn {
        (State::initial(), [0.; 8])
    } else {
        let Some(s) = bytes.and_then(|b| checked(model, binding, scope, events, reflections, b))
        else {
            return Ok(read(Signals::hidden(access)));
        };
        (s.state, s.change)
    };
    let z = model.readout(&state)?;
    let mut latest = [0.; 16];
    latest[..8].copy_from_slice(&affect(model, &z)?);
    latest[8..].copy_from_slice(&change);
    let mut sha = Sha256::new();
    sha.update(SCHEMA);
    sha.update(prefix(binding, scope, events, reflections)?);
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
        Some(&z),
        Some(&latest),
    ];
    Ok(read(Signals {
        schema: SCHEMA,
        access,
        mask: tokens.map(|v| v.is_some()),
        tokens,
        last_reflection_revision: last.map(|r| r.revision),
        dependencies_sha256: Some(&dependencies),
    }))
}
