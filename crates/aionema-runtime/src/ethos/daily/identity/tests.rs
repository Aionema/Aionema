//! Synthetic identity grant and cache contracts. No live weights or ledger.
use super::super::tests::{encode, event, model_with_identity_bias, room, synthetic_model};
use super::*;
use crate::ethos::{Mode, text::tests::projection};

const BINDING: &str = "synthetic-identity-v1";

fn grant(anchor: &PersonalityEvent, revision: i64) -> Reflection {
    Reflection {
        id: format!("reflection-{revision}"),
        anchor: anchor.id.clone(),
        at: anchor.at + 500,
        scope: anchor.scope.clone(),
        text: "I prepare prompts before group activities.".into(),
        evidence_sha256: format!("{revision:064x}"),
        policy_version: "synthetic-policy-v1".into(),
        revision,
        authority_revision: 3,
        cap: 0.0005,
    }
}

fn replay(
    model: &Ethos5M,
    events: &[PersonalityEvent],
    grants: &[Reflection],
    prior: Option<&Checkpoint>,
) -> Outcome {
    compute(
        (model, projection()),
        BINDING,
        &room(),
        events,
        grants,
        prior,
        encode,
    )
    .unwrap()
}

#[test]
fn ordinary_checkpoint_promotes_once_and_a_later_observation_preserves_identity_bits() {
    let model = synthetic_model();
    let events = [event(0, "mint"), event(1, "basil")];
    let first = &events[..1];
    let grants = [grant(&events[0], 4)];
    let base = replay(&model, first, &[], None);
    let old = incremental(&model, projection(), BINDING, &room(), first, None, encode).unwrap();
    assert_eq!(base.readout, old.0);
    let restored = checked(&model, BINDING, &room(), first, &[], &base.checkpoint).unwrap();
    assert_eq!(restored.encode(first.len(), &old.1[8..40]), old.1);
    assert!(base.checkpoint.state.starts_with(super::super::MAGIC));
    let reflected = compute(
        (&model, projection()),
        BINDING,
        &room(),
        first,
        &grants,
        Some(&base.checkpoint),
        |text| {
            assert_eq!(text, grants[0].text);
            encode(text)
        },
    )
    .unwrap();
    assert!(reflected.checkpoint.state.starts_with(MAGIC));
    assert_eq!(reflected.transitions.len(), 1);
    let receipt = &reflected.transitions[0];
    assert_eq!(receipt.id, grants[0].id);
    assert_eq!(receipt.dt_seconds, 0.5);
    assert_eq!(receipt.caps, [0.03, 0.0005, 1.]);
    assert_eq!(receipt.before_sha256, base.readout.state_sha256);
    assert_eq!(receipt.after_sha256, reflected.readout.state_sha256);
    assert!(receipt.identity_delta_l2 > 0. && receipt.identity_delta_l2 <= 0.0005);
    assert_eq!(reflected.readout.recalled, 1);
    assert!(
        checked_snapshot(&model, BINDING, &room(), first, &reflected.checkpoint.state).is_none()
    );
    let resumed = compute(
        (&model, projection()),
        BINDING,
        &room(),
        &events,
        &grants,
        Some(&reflected.checkpoint),
        |text| {
            assert_eq!(text, "basil");
            encode(text)
        },
    )
    .unwrap();
    let direct = replay(&model, &events, &grants, None);
    assert!(resumed.transitions.is_empty());
    assert_eq!(resumed.readout, direct.readout);
    assert_eq!(resumed.checkpoint, direct.checkpoint);
    let identity = |rows: &[PersonalityEvent], bytes: &Checkpoint| {
        checked(&model, BINDING, &room(), rows, &grants, bytes)
            .unwrap()
            .state
            .i
            .into_iter()
            .map(f32::to_bits)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        identity(first, &reflected.checkpoint),
        identity(&events, &direct.checkpoint)
    );
}

#[test]
fn self_ticks_use_the_prior_room_projection_without_becoming_ordinary_history() {
    let model = synthetic_model();
    let mut events = [event(0, "mint"), event(1, "basil"), event(2, "sage")];
    events[1].scope.conversation = "other".into();
    let mut grants = [grant(&events[0], 1), grant(&events[0], 2)];
    grants[1].scope = events[1].scope.clone();
    let frames = sequence(&model, &room(), &events, &grants).unwrap();
    let mut deltas = Vec::new();
    let (_, history) = walk_frames(
        &room(),
        frames.into_iter(),
        model.config(),
        projection(),
        None,
        encode,
        |frame, source| {
            deltas.push(frame.dt_seconds);
            assert_eq!(frame.x.len(), 512);
            match source {
                Source::Observation(_) => {
                    assert_eq!(frame.mode, Mode::Active);
                    assert_eq!(frame.caps[1], 0.);
                    assert!(frame.evidence.is_none());
                }
                Source::Reflection(r) => {
                    assert_eq!(frame.mode, Mode::SelfReflection);
                    assert_eq!(frame.evidence.as_ref(), Some(&r.evidence_sha256));
                    assert_eq!((frame.x[387], frame.x[399], frame.x[408]), (1., 1., 1.));
                    assert_eq!(frame.x[409], f32::from(r.scope == room()));
                    assert_eq!(frame.x[448..].iter().any(|&v| v != 0.), r.scope == room());
                }
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(deltas, [0., 0.5, 0., 0.75, 1.25]);
    assert_eq!(
        history.rows().map(|(seq, _)| seq).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    let out = replay(&model, &events, &grants, None);
    let partial = replay(&model, &events[..1], &grants[..1], None);
    let resumed = replay(&model, &events, &grants, Some(&partial.checkpoint));
    assert_eq!(resumed.checkpoint, out.checkpoint);
    assert_eq!(resumed.transitions.len(), 1);
    assert_eq!(resumed.transitions[0].id, grants[1].id);
    assert_eq!(out.readout.recalled, 1);
    let frozen = frozen_ranking(
        &model,
        BINDING,
        &room(),
        &events,
        &grants,
        &out.checkpoint,
        true,
    )
    .unwrap();
    assert_eq!(frozen.state.affect, out.readout.affect);
    assert_eq!(frozen.state.change, out.readout.change);
    assert!(frozen.vector(&events[2].id, "sage").is_some());
    assert!(frozen.vector(&events[1].id, "basil").is_none());
    assert!(frozen.vector(&grants[0].id, &grants[0].text).is_none());
}

#[test]
fn removing_a_middle_grant_or_observation_rebuilds_every_state_from_the_surviving_prefix() {
    let model = synthetic_model();
    let events = [
        event(0, "mint"),
        event(1, "sage"),
        event(2, "basil"),
        event(3, "dill"),
    ];
    let grants = [
        grant(&events[0], 1),
        grant(&events[1], 2),
        grant(&events[2], 3),
    ];
    let old = replay(&model, &events[..3], &grants, None);
    let retained = [grants[0].clone(), grants[2].clone()];
    let clean = replay(&model, &events, &retained, None);
    let repaired = replay(&model, &events, &retained, Some(&old.checkpoint));
    assert_eq!(repaired.checkpoint, clean.checkpoint);
    assert_ne!(
        repaired.readout.state_sha256,
        replay(&model, &events, &grants, None).readout.state_sha256
    );
    let shorter = [events[0].clone(), events[2].clone(), events[3].clone()];
    let erased = replay(&model, &shorter, &retained, Some(&old.checkpoint));
    assert_eq!(
        erased.checkpoint,
        replay(&model, &shorter, &retained, None).checkpoint
    );
    assert!(sequence(&model, &room(), &shorter, &grants).is_err());
    let restored = replay(&model, &events, &[], Some(&old.checkpoint));
    assert_eq!(
        restored.checkpoint,
        replay(&model, &events, &[], None).checkpoint
    );
}

#[test]
fn the_entire_grant_is_bound_to_the_prefix_and_invalid_frames_never_return_partial_state() {
    let model = synthetic_model();
    let events = [event(0, "mint"), event(1, "basil")];
    let grant = grant(&events[0], 5);
    let grants = std::slice::from_ref(&grant);
    let out = replay(&model, &events, grants, None);
    // A forged identity larger than the total authorized cap is rejected
    // even if the cache checksum is recomputed.
    let mut forged = out.checkpoint.clone();
    let start = HEADER + (384 + 128 + 320) * 4;
    forged.state[start..start + 4].copy_from_slice(&0.01f32.to_le_bytes());
    let (body, checksum) = forged.state.split_at_mut(out.checkpoint.state.len() - 32);
    checksum.copy_from_slice(&Sha256::digest(body));
    assert!(checked(&model, BINDING, &room(), &events, grants, &forged).is_none());
    let mutations: &[fn(&mut Reflection)] = &[
        |r| r.id.push('x'),
        |r| r.anchor.push('x'),
        |r| r.at += 1,
        |r| r.scope.conversation.push('x'),
        |r| r.text.push('x'),
        |r| r.evidence_sha256 = "b".repeat(64),
        |r| r.policy_version.push('x'),
        |r| r.revision += 1,
        |r| r.authority_revision += 1,
        |r| r.cap *= 0.5,
    ];
    for change in mutations {
        let mut r = grant.clone();
        change(&mut r);
        assert!(checked(&model, BINDING, &room(), &events, &[r], &out.checkpoint).is_none());
    }
    assert!(checked(&model, "other", &room(), &events, grants, &out.checkpoint).is_none());
    assert!(checked(&model, BINDING, &room(), &events, &[], &out.checkpoint).is_none());
    let invalid: &[fn(&mut Reflection)] = &[
        |r| r.id = r.anchor.clone(),
        |r| r.anchor.clear(),
        |r| r.at -= 501,
        |r| r.at += 751,
        |r| r.text.clear(),
        |r| r.scope.account.clear(),
        |r| r.evidence_sha256.clear(),
        |r| r.policy_version.clear(),
        |r| r.revision = 0,
        |r| r.authority_revision = -1,
        |r| r.cap = f32::NAN,
        |r| r.cap = 0.,
        |r| r.cap = 0.0051,
    ];
    for change in invalid {
        let mut r = grant.clone();
        change(&mut r);
        assert!(
            compute(
                (&model, projection()),
                BINDING,
                &room(),
                &events,
                &[r],
                None,
                encode
            )
            .is_err()
        );
    }
    assert!(sequence(&model, &room(), &events, &[grant.clone(), grant]).is_err());
}

fn access(status: Status) -> Access<'static> {
    Access {
        watermark: 27,
        identity_version: 4,
        policy_version: "synthetic-policy-v1",
        status,
    }
}

fn hidden(view: Signals<'_>) {
    assert!(matches!(
        view.access.status,
        Status::Unavailable | Status::Rebuilding
    ));
    assert_eq!(view.mask, [false; 6]);
    assert!(view.tokens.iter().all(Option::is_none));
    assert!(view.dependencies_sha256.is_none());
    assert!(view.last_reflection_revision.is_none());
}

#[test]
fn read_lease_tracks_provenance_even_when_the_approved_transition_has_zero_displacement() {
    let model = model_with_identity_bias(0.);
    let source = (&model, BINDING);
    let scope = room();
    let events = [event(0, "mint")];
    let grants = [grant(&events[0], 4)];
    let base = replay(&model, &events, &[], None);
    let approved = replay(&model, &events, &grants, Some(&base.checkpoint));
    let bytes = Some(&approved.checkpoint);
    assert_eq!(approved.transitions[0].identity_delta_l2, 0.);
    assert_ne!(base.readout.state_sha256, approved.readout.state_sha256);

    let no_identity = |v: Signals<'_>| {
        assert_eq!(v.mask, [true, true, true, false, true, true]);
        assert!(v.tokens[3].is_none());
        assert_eq!(v.last_reflection_revision, None);
        v.access.status
    };
    assert_eq!(
        signals::inspect(
            source,
            &scope,
            &[],
            &[],
            None,
            access(Status::Newborn),
            no_identity
        )
        .unwrap(),
        Status::Newborn
    );
    assert_eq!(
        signals::inspect(
            source,
            &scope,
            &events,
            &[],
            Some(&base.checkpoint),
            access(Status::Frozen),
            no_identity
        )
        .unwrap(),
        Status::Frozen
    );
    let inspect = |access| {
        signals::inspect(source, &scope, &events, &grants, bytes, access, |v| {
            assert_eq!(v.schema, "aionema-personality-signals-v1");
            assert_eq!(v.mask, [true; 6]);
            assert_eq!(
                v.tokens.map(|t| t.unwrap().len()),
                [384, 128, 320, 192, 384, 16]
            );
            assert!(v.tokens[3].unwrap().iter().all(|&x| x == 0.));
            assert_eq!(v.tokens[5].unwrap()[..8], approved.readout.affect);
            assert_eq!(v.tokens[5].unwrap()[8..], approved.readout.change);
            assert_eq!(v.last_reflection_revision, Some(4));
            assert_eq!(v.access.status, access.status);
            v.dependencies_sha256.unwrap().to_owned()
        })
        .unwrap()
    };
    let stamp = access(Status::Controlled);
    let fingerprint = inspect(stamp);
    assert_eq!(fingerprint, inspect(access(Status::Frozen)));
    assert_ne!(
        fingerprint,
        inspect(Access {
            watermark: 28,
            ..stamp
        })
    );
    assert_ne!(
        fingerprint,
        inspect(Access {
            identity_version: 5,
            ..stamp
        })
    );
    assert_ne!(
        fingerprint,
        inspect(Access {
            policy_version: "new",
            ..stamp
        })
    );
    assert_eq!(
        fingerprint,
        "8a26ed4544d2b8f18265f0877f9084dd5876d0514d6d9b00e3d2b80a65cda796"
    );

    for status in [Status::Unavailable, Status::Rebuilding, Status::Newborn] {
        signals::inspect(
            source,
            &scope,
            &events,
            &grants,
            bytes,
            access(status),
            hidden,
        )
        .unwrap();
    }
    signals::inspect(source, &scope, &events, &grants, None, stamp, hidden).unwrap();
    signals::inspect(
        source,
        &scope,
        &events,
        &grants,
        Some(&base.checkpoint),
        stamp,
        hidden,
    )
    .unwrap();
    signals::inspect(
        source,
        &scope,
        &events,
        &[],
        bytes,
        access(Status::Frozen),
        hidden,
    )
    .unwrap();
}
