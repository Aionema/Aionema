//! A compact recurrent state and immutable ordered E5 row pages. The ledger
//! binds the entire page manifest to an authorized prefix before decoding it.

use super::*;

pub(crate) const STATE_LEN: usize = BASE;
#[cfg(not(test))]
const PAGE_ROWS: usize = 256;
// Force segment transitions in small synthetic traces. No live database
// or encoder is needed to exercise a boundary, a corrupt page or a replay.
#[cfg(test)]
const PAGE_ROWS: usize = 2;
pub(crate) const PAGE_BYTES: usize = PAGE_ROWS * ROW_BYTES;

#[cfg_attr(test, derive(Debug))]
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Page {
    pub(crate) payload: Arc<[u8]>,
    pub(crate) digest: [u8; 32],
}

impl Page {
    pub(crate) fn new(index: usize, payload: &[u8]) -> Option<Self> {
        if payload.is_empty() || payload.len() > PAGE_BYTES || payload.len() % ROW_BYTES != 0 {
            return None;
        }
        let mut h = Sha256::new();
        h.update(b"aionema-daily-e5-page-v1\0");
        h.update((index as u64).to_le_bytes());
        h.update(payload);
        Some(Self {
            payload: payload.into(),
            digest: h.finalize().into(),
        })
    }
}

#[cfg_attr(test, derive(Debug))]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Checkpoint {
    /// An exact v3/v4 state without inline rows, or an old inline cache.
    pub(crate) state: Vec<u8>,
    pub(crate) pages: Vec<Page>,
}

pub(super) fn write_row(out: &mut Vec<u8>, sequence: u64, unit: &[f32]) {
    out.extend_from_slice(&sequence.to_le_bytes());
    for x in unit {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

impl Checkpoint {
    pub(crate) fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    pub(crate) fn row_limit(events: usize) -> usize {
        events.div_ceil(PAGE_ROWS)
    }

    pub(super) fn frames(&self) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(
            self.state.get(HEADER - 8..HEADER)?.try_into().ok()?,
        ))
        .ok()
    }

    /// The caller can only pass a prefix which was decoded successfully
    /// against these inputs. Never reserialize completed pages on an append.
    pub(super) fn encode(
        snapshot: &Snapshot,
        magic: &[u8; 8],
        count: usize,
        prefix: &[u8],
        previous: Option<&Self>,
    ) -> Result<Self> {
        let state = snapshot.encode_as(magic, count, prefix, false);
        require(state.len() == BASE, "cannot encode daily state")?;
        let mut pages = Vec::new();
        if let Some(old) = previous {
            pages.extend(
                old.pages
                    .iter()
                    .take_while(|p| p.payload.len() == PAGE_BYTES)
                    .cloned(),
            );
        }
        let mut tail = Vec::new();
        for (sequence, unit) in snapshot.history.rows().skip(pages.len() * PAGE_ROWS) {
            write_row(&mut tail, sequence, unit);
            if tail.len() == PAGE_BYTES {
                pages.push(
                    Page::new(pages.len(), &tail).ok_or(Error::Invalid("invalid daily page"))?,
                );
                tail.clear();
            }
        }
        if !tail.is_empty() {
            pages.push(Page::new(pages.len(), &tail).ok_or(Error::Invalid("invalid daily tail"))?);
        }
        Ok(Self { state, pages })
    }

    pub(super) fn decode(
        &self,
        model: &Ethos5M,
        events: &[PersonalityEvent],
        reflections: &[identity::Reflection],
        prefix: &[u8],
    ) -> Option<Snapshot> {
        let mut snapshot =
            Snapshot::decode_prefix(&self.state, model, events, reflections, prefix)?;
        if self.pages.is_empty() {
            return Some(snapshot);
        }
        if self.state.len() != BASE || self.pages.len() > Self::row_limit(events.len()) {
            return None;
        }
        let mut last = 0;
        for (i, page) in self.pages.iter().enumerate() {
            if i + 1 < self.pages.len() && page.payload.len() != PAGE_BYTES {
                return None;
            }
            Snapshot::append_rows(&mut snapshot.history, events, &page.payload, &mut last)?;
        }
        Some(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{encode, event, room, synthetic_model};
    use super::*;
    use text::tests::projection;

    const BINDING: &str = "synthetic-paged-history";

    #[test]
    fn exact_retrieval_and_reflections_reuse_all_complete_pages_and_only_encode_the_suffix() {
        let model = synthetic_model();
        let mut events: Vec<_> = (0..10)
            .map(|i| event(i, ["mint", "sage", "basil"][i % 3]))
            .collect();
        events[2].scope.conversation = "other".into();
        events[3].text.clear();
        let grant = identity::Reflection {
            id: "self-review".into(),
            anchor: events[8].id.clone(),
            at: events[8].at + 50,
            scope: room(),
            text: "I prepare a hint.".into(),
            evidence_sha256: "a".repeat(64),
            policy_version: "synthetic-v1".into(),
            revision: 10,
            authority_revision: 2,
            cap: 0.0005,
        };
        let grants = [grant];
        let step = |n, ticks, cache: Option<&Checkpoint>, expected_text: Option<&str>| {
            let mut calls = 0;
            let out = identity::compute(
                (&model, projection()),
                BINDING,
                &room(),
                &events[..n],
                &grants[..ticks],
                cache,
                |body| {
                    if let Some(expected) = expected_text {
                        assert_eq!(body, expected);
                    }
                    calls += 1;
                    encode(body)
                },
            )
            .unwrap();
            if expected_text.is_some() {
                assert_eq!(calls, 1);
            }
            out
        };
        let a = step(8, 0, None, None);
        assert_eq!(a.checkpoint.state.len(), STATE_LEN);
        assert_eq!(a.checkpoint.pages.len(), 4);
        let b = step(9, 0, Some(&a.checkpoint), Some("basil"));
        assert_eq!(b.checkpoint, step(9, 0, None, None).checkpoint);
        assert!(Arc::ptr_eq(
            &a.checkpoint.pages[0].payload,
            &b.checkpoint.pages[0].payload
        ));
        let c = step(9, 1, Some(&b.checkpoint), Some("I prepare a hint."));
        assert_eq!(c.checkpoint.pages, b.checkpoint.pages);
        assert_eq!(c.transitions.len(), 1);
        let d = step(10, 1, Some(&c.checkpoint), Some("mint"));
        assert_eq!(d.readout.recalled, 4);
        assert!(d.transitions.is_empty());
        let uninterrupted = step(10, 1, None, None);
        assert_eq!(d.readout, uninterrupted.readout);
        assert_eq!(d.checkpoint, uninterrupted.checkpoint);
        let prefix = &c.checkpoint.state[MAGIC.len()..HEADER - 8];
        let restored = c
            .checkpoint
            .decode(&model, &events[..9], &grants, prefix)
            .unwrap();
        let old = Checkpoint {
            state: restored.encode_as(identity::MAGIC, 10, prefix, true),
            pages: Vec::new(),
        };
        let upgraded = step(10, 1, Some(&old), Some("mint"));
        assert_eq!(upgraded.checkpoint, uninterrupted.checkpoint);
        assert!(upgraded.transitions.is_empty());
        let ranking = identity::frozen_ranking(
            &model,
            BINDING,
            &room(),
            &events,
            &grants,
            &d.checkpoint,
            true,
        )
        .unwrap();
        assert!(ranking.vector(&events[0].id, "mint").is_some());
        assert!(ranking.vector(&events[2].id, "basil").is_none());
        assert!(ranking.vector(&events[3].id, "").is_none());
        assert!(ranking.vector(&events[9].id, "mint").is_some());
        // A syntactically valid page with overlapping sequence ordinals
        // invalidates the entire saved trajectory, including the identity.
        let mut broken = c.checkpoint.clone();
        broken.pages[1] = Page::new(1, &broken.pages[0].payload).unwrap();
        let repaired = step(10, 1, Some(&broken), None);
        assert_eq!(repaired.transitions.len(), 1);
        assert_eq!(repaired.checkpoint, uninterrupted.checkpoint);
    }

    #[test]
    fn an_inline_v3_checkpoint_promotes_without_reencoding_the_prefix() {
        let model = synthetic_model();
        let events: Vec<_> = (0..6)
            .map(|i| event(i, if i == 5 { "basil" } else { "mint" }))
            .collect();
        let (_, state) = incremental(
            &model,
            projection(),
            BINDING,
            &room(),
            &events[..4],
            None,
            encode,
        )
        .unwrap();
        let old = Checkpoint {
            state,
            pages: vec![],
        };
        let mut calls = Vec::new();
        let page = identity::compute(
            (&model, projection()),
            BINDING,
            &room(),
            &events,
            &[],
            Some(&old),
            |body| {
                calls.push(body.to_owned());
                encode(body)
            },
        )
        .unwrap();
        assert_eq!(calls, ["mint", "basil"]);
        assert_eq!(page.checkpoint.pages.len(), 3);
        assert_eq!(page.checkpoint.state.len(), STATE_LEN);
        let cold = identity::compute(
            (&model, projection()),
            BINDING,
            &room(),
            &events,
            &[],
            None,
            encode,
        )
        .unwrap();
        assert_eq!(page.checkpoint, cold.checkpoint);
        assert_eq!(page.readout, cold.readout);
    }
}
