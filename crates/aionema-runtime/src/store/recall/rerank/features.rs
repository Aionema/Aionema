//! Signals come only from the current host-approved shortlist. Reuse the
//! lexical tokenizer and the already authorized dense lane. No model calls.
use super::{BTreeMap, Channels, MemoryRecord, Policy, RecallRequest, RecordRef, Weights};
use crate::store::recall::sparse::text;
use aionema_memory::long_term::{
    Channel,
    policy::{self, Disclosure, Exclusion},
};
use std::collections::{BTreeSet, HashMap};

struct Candidate {
    key: RecordRef,
    length: f64,
    terms: Vec<(usize, f64, f64)>,
    matched: u128,
    vocabulary: BTreeSet<String>,
    semantic: Option<f64>,
    channels: f64,
}

fn shortlist(
    request: &RecallRequest,
    records: &[MemoryRecord],
    channels: &Channels,
    policy: &Policy,
    query: &text::Query,
) -> Option<Vec<Candidate>> {
    // Reuse the exact admission, parent closure, graph path and RRF gates.
    // The host checks its clock separately. Evaluate the immutable prefix at
    // its knowledge instant without advancing the Life or recording a mention.
    let window = policy::select(
        request,
        &request.authority,
        records,
        channels,
        policy,
        request.known_at,
    )
    .ok()?;
    let terms: HashMap<_, _> = query
        .terms
        .iter()
        .enumerate()
        .map(|(i, (key, _))| (key.as_str(), i))
        .collect();
    let mut out = Vec::new();
    for row in window.trace.candidates {
        let signal = policy.signals.get(&row.key)?;
        let gate = window.scores.get(&row.key)?;
        if gate.protected
            || signal.mismatch
            || !matches!(
                gate.excluded,
                None | Some(Exclusion::Budget | Exclusion::Duplicate)
            )
        {
            continue;
        }
        let summary = match &signal.disclosure {
            Disclosure::Approved(s) | Disclosure::Hint(s)
                if !s.trim().is_empty() && s.len() <= 8192 =>
            {
                s
            }
            _ => continue,
        };
        // A hint licenses just its approved abstraction, even for local DF.
        let (stream, length) = text::document(std::iter::once(summary));
        if !query.admits(&stream) {
            continue;
        }
        let mut frequencies = vec![(0u32, 0u32); terms.len()];
        let mut vocabulary = BTreeSet::new();
        for word in stream.split_ascii_whitespace() {
            if vocabulary.len() < 128 && word != "|" && !word.starts_with('n') {
                vocabulary.insert(word.to_string());
            }
            if let Some(&i) = terms.get(word) {
                frequencies[i].0 += 1
            } else if let Some(&i) = word.strip_prefix('n').and_then(|t| terms.get(t)) {
                frequencies[i].1 += 1
            }
        }
        let mut matched = 0u128;
        let mut hits = Vec::new();
        for (i, (tf, negated)) in frequencies.into_iter().enumerate() {
            if tf == 0 {
                continue;
            }
            let aligned = if query.terms[i].1 {
                negated
            } else {
                tf.checked_sub(negated)?
            };
            if aligned > 0 {
                matched |= 1u128 << i
            }
            hits.push((i, f64::from(tf), f64::from(aligned) / f64::from(tf)));
        }
        let dense = Channel::Dense as usize;
        let semantic = if row.ranks[dense].is_some_and(|rank| rank > 0) {
            channels[dense]
                .as_ref()?
                .iter()
                .find(|h| h.key == row.key && h.strength.is_none_or(|v| v <= 10000))
                .and_then(|h| h.strength)
                .map(|v| f64::from(v) / 10000.)
        } else {
            None
        };
        let lanes = row.ranks.iter().flatten();
        let support = lanes.clone().filter(|&&rank| rank > 0).count() as f64 / lanes.count() as f64;
        out.push(Candidate {
            key: row.key,
            length: length as f64,
            terms: hits,
            matched,
            vocabulary,
            semantic,
            channels: support,
        });
    }
    (!out.is_empty()).then_some(out)
}

// Measure the fraction of query terms corroborated by the three closest
// distinct term sets. A repeated verbatim match cannot vote for itself.
fn neighbors(row: &Candidate, rows: &[Candidate], width: f64) -> Option<f64> {
    let mut closest = Vec::new();
    for peer in rows {
        if row.key == peer.key || peer.vocabulary.is_empty() || peer.vocabulary == row.vocabulary {
            continue;
        }
        let overlap = row.vocabulary.intersection(&peer.vocabulary).count();
        let union = row.vocabulary.len() + peer.vocabulary.len() - overlap;
        closest.push((overlap as f64 / union as f64, peer));
    }
    if closest.is_empty() {
        return None;
    }
    closest.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.key.cmp(&b.1.key)));
    let mut seen = BTreeSet::new();
    let common = closest
        .iter()
        .filter(|(distance, other)| *distance > 0. && seen.insert(&other.vocabulary))
        .take(3)
        .fold(0u128, |bits, (_, other)| {
            bits | (other.matched & row.matched)
        });
    Some(f64::from(common.count_ones()) / width)
}

fn linear(weights: &Weights, signals: [Option<f64>; 5]) -> Option<u16> {
    let mut total = 0.;
    let mut sum = 0.;
    for (weight, signal) in weights.values().into_iter().zip(signals) {
        if let Some(value) = signal {
            if !(0.0..=1.0).contains(&value) {
                return None;
            }
            total += f64::from(weight);
            sum += f64::from(weight) * value;
        }
    }
    // A missing semantic lane is distinct from measured zero similarity.
    (total > 0.).then(|| (10000. * sum / total).round().min(10000.) as u16)
}

pub(super) fn rank(
    weights: &Weights,
    request: &RecallRequest,
    records: &[MemoryRecord],
    channels: &Channels,
    policy: &Policy,
) -> Option<BTreeMap<RecordRef, u16>> {
    let query = text::Query::parse(&request.query).ok()?;
    if !(1..=128).contains(&query.terms.len()) {
        return None;
    }
    let rows = shortlist(request, records, channels, policy, &query)?;
    let n = rows.len() as f64;
    let average = rows.iter().map(|r| r.length).sum::<f64>() / n;
    let width = query.terms.len() as f64;
    let mut df = vec![0.; query.terms.len()];
    for row in &rows {
        for &(i, _, _) in &row.terms {
            df[i] += 1.;
        }
    }
    let idf: Vec<_> = df
        .into_iter()
        .map(|f| ((n - f + 0.5) / (f + 0.5)).ln_1p())
        .collect();
    let mut out = BTreeMap::new();
    for row in &rows {
        let k = 1.2 * (0.25 + 0.75 * row.length / average);
        let bm25 = row
            .terms
            .iter()
            .map(|&(i, tf, aligned)| idf[i] * tf * 2.2 / (tf + k) * (0.2 + 0.8 * aligned))
            .sum::<f64>();
        let coverage = f64::from(row.matched.count_ones()) / width;
        let signals = [
            Some(bm25 / (1. + bm25)),
            row.semantic,
            Some(coverage),
            neighbors(row, &rows, width),
            Some(row.channels),
        ];
        if let Some(score) = linear(weights, signals) {
            out.insert(row.key.clone(), score);
        }
    }
    Some(out)
}
