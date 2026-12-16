use super::*;
use crate::ethos::text::tests::projection;
use aionema_life::ethos::{PARAMETERS, Tensor};

#[test]
fn causal_replay_advances_once_per_observation_and_never_grants_identity() {
    let model = Ethos5M::from_tensors(
        PARAMETERS
            .iter()
            .map(|p| {
                let mut values = vec![0.; p.shape.iter().product()];
                if p.name == "identity.bias_ih" {
                    values.fill(1.);
                }
                (
                    p.name.into(),
                    Tensor {
                        shape: p.shape.to_vec(),
                        values,
                    },
                )
            })
            .collect(),
    )
    .unwrap();
    let scope = Scope {
        platform: "offline".into(),
        account: "synthetic".into(),
        audience: Audience::Group,
        conversation: "test".into(),
        topic: None,
    };
    let e = |at, id| Observation {
        at,
        id,
        text: "plant",
    };
    let events = [e(0, "a"), e(2, "b")];
    let mut calls = 0;
    let result = replay(&model, projection(), &scope, &events, e(3, "query"), |_| {
        calls += 1;
        let mut v = vec![0.; 384];
        v[0] = 1.;
        Ok(v.into())
    })
    .unwrap();
    assert_eq!(calls, 3);
    assert_eq!(result.state.pattern(), 55);
    assert_eq!(result.changes.len(), 2);
    assert!(!result.changes.contains_key("query"));
    assert!(
        replay(
            &model,
            projection(),
            &scope,
            &events,
            e(1, "query"),
            |_| panic!("future row reached the encoder")
        )
        .is_err()
    );
}
