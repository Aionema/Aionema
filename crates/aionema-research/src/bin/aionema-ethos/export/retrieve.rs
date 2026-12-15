//! Frozen candidate extractor for the workstation dataset. This small, closed
//! corpus has known topic links and speaker accounts. No answer key, judgment,
//! future state or final ranking is used to calculate the seven rank channels.
use super::timeline::{Document, Query, Role};
use aionema_life::memory_rank::{Features, features::Measurements};
use std::collections::BTreeMap;

fn words(text: &str) -> BTreeMap<String, usize> {
    let mut freq = BTreeMap::new();
    let mut word = String::new();
    let mut prior = None;
    for c in text.to_lowercase().chars().chain([' ']) {
        if c.is_ascii_alphanumeric() {
            word.push(c);
        } else if !word.is_empty() {
            *freq.entry(std::mem::take(&mut word)).or_default() += 1;
        }
        if ('一'..='鿿').contains(&c) {
            if let Some(p) = prior {
                *freq.entry(format!("{p}{c}")).or_default() += 1;
            }
            prior = Some(c);
        } else {
            prior = None;
        }
    }
    freq
}

fn bm25(q: &str, docs: &[&Document]) -> Vec<f64> {
    let query = words(q);
    let doc: Vec<_> = docs.iter().map(|d| words(&d.text)).collect();
    let n = doc.len() as f64;
    let average = (doc.iter().flat_map(|d| d.values()).sum::<usize>() as f64 / n).max(1.);
    let weights: Vec<_> = query
        .keys()
        .map(|term| {
            let df = doc.iter().filter(|row| row.contains_key(term)).count() as f64;
            (term, (1. + (n - df + 0.5) / (df + 0.5)).ln())
        })
        .collect();
    doc.iter()
        .map(|row| {
            let norm = 0.25 + 0.75 * (row.values().sum::<usize>() as f64 / average);
            weights
                .iter()
                .filter_map(|(term, weight)| {
                    let tf = *row.get(*term)? as f64;
                    Some(weight * 2.2 * tf / (tf + 1.2 * norm))
                })
                .sum()
        })
        .collect()
}

pub fn extract(
    query: &Query,
    text: &str,
    at: i64,
    q: &[f32],
    docs: &[&Document],
    vectors: &[Vec<f32>],
    active: bool,
) -> Vec<Features> {
    let sparse = bm25(text, docs);
    let mut route = vec![[None; 7]; docs.len()];
    let bit = |v: bool| if v { 1.0 } else { 0.0 };
    for (i, d) in docs.iter().enumerate() {
        let v = &vectors[i];
        let dense = q
            .iter()
            .zip(v)
            .map(|(x, y)| f64::from(*x) * f64::from(*y))
            .sum::<f64>();
        let in_topic = query.topic == Some(d.topic);
        let reference = query.reference == Some(d.role);
        let target = query.actual_target == Some(d.person);
        let day = (at - d.at) as f64 / 86_400_000.;
        let same_episode = matches!(
            d.role,
            Role::Experience | Role::Plan | Role::Delivered | Role::Commitment
        );
        // The small synthetic graph is bipartite (topic, account, source).
        // A seed contributes through its exact neighbors only.
        let graph = bit(in_topic) + bit(target) + 2. * bit(reference);
        route[i] = [
            Some(3. * bit(reference) + bit(target) + bit(text.contains(d.topic))),
            Some(sparse[i]),
            Some(dense),
            Some(bit(same_episode && in_topic) * (1. + dense)),
            Some(graph),
            query.since.map(|s| bit(d.at >= s) / (1. + day)),
            Some(bit(d.role == Role::Image && in_topic) * (1. + sparse[i])),
        ];
    }
    let mut ranks = vec![[None; 7]; docs.len()];
    for c in 0..7 {
        let mut order = vec![];
        for (i, row) in route.iter().enumerate() {
            if let Some(score) = row[c] {
                ranks[i][c] = Some(0);
                if score > 0. {
                    order.push((i, score));
                }
            }
        }
        order.sort_by(|(a, x), (b, y)| {
            y.total_cmp(x)
                .then_with(|| docs[*a].text.cmp(&docs[*b].text))
        });
        for (rank, (i, _)) in order.into_iter().enumerate() {
            ranks[i][c] = Some(rank as u32 + 1);
        }
    }
    docs.iter()
        .enumerate()
        .map(|(i, d)| {
            let age = at.abs_diff(d.at);
            let accessibility = 0.1 + 0.9 * 2.0_f32.powf(-(age as f32) / 2_592_000_000.);
            Measurements {
                ranks: ranks[i],
                same_target: query.actual_target.map(|id| d.person == id),
                same_topic: query.topic.map(|topic| topic == d.topic),
                quoted_ancestor: query.reference == Some(d.role),
                time_match: query.since.map(|s| d.at >= s),
                participated: d.participated,
                shared: d.shared,
                open_goal: d.role == Role::Plan && active,
                commitment: d.role == Role::Commitment,
                latest_revision: d.role == Role::Revision,
                direct_evidence: true,
                conflict: false,
                independent_support: 1,
                age_ms: Some(age),
                importance: d.importance,
                accessibility,
                explicit: query.explicit(),
                original: true,
            }
            .features()
        })
        .collect()
}
