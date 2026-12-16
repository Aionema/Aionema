//! Split connected components, never individual rewrites. Keys and normalized
//! text are used for isolation only, never provided as model features.
use super::*;
use std::collections::HashMap;

struct Components(Vec<usize>);
impl Components {
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let a = self.root(a);
        let b = self.root(b);
        self.0[a.max(b)] = a.min(b);
    }
}

// Stable bottom-k character shingles. Ignore punctuation, speaker aliases,
// case and ordering. The cap bounds comparisons for meeting transcripts.
fn signature(g: &Group) -> Vec<u64> {
    let mut grams = BTreeSet::new();
    for event in &g.events {
        let v: Vec<_> = event
            .text
            .chars()
            .flat_map(char::to_lowercase)
            .filter(|c| c.is_alphanumeric())
            .map(u64::from)
            .collect();
        for window in v.windows(5.min(v.len()).max(1)) {
            let h = window.iter().fold(0xcbf29ce484222325u64, |h, v| {
                (h ^ v).wrapping_mul(0x100000001b3)
            });
            grams.insert(h);
            if grams.len() > 2048 {
                grams.pop_last();
            }
        }
    }
    grams.into_iter().collect()
}

fn similar(a: &[u64], b: &[u64]) -> bool {
    if 100 * a.len().min(b.len()) < 88 * a.len().max(b.len()) {
        return false;
    }
    let needed = (88 * (a.len() + b.len())).div_ceil(188);
    let (mut i, mut j, mut shared) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if shared + (a.len() - i).min(b.len() - j) < needed {
            return false;
        }
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
                shared += 1;
            }
        }
    }
    shared * 100 >= 88 * (a.len() + b.len() - shared)
}

fn paired(a: &Group, b: &Group) -> bool {
    let choices = |g: &Group| {
        g.events
            .iter()
            .filter(|e| e.candidate)
            .map(|e| (e.id.clone(), e.text.clone(), e.at, e.revision))
            .collect::<Vec<_>>()
    };
    a.query == b.query
        && a.query_entities == b.query_entities
        && a.family_id == b.family_id
        && a.scope == b.scope
        && choices(a) == choices(b)
        && a.events
            .iter()
            .filter(|e| !e.candidate)
            .map(|e| &e.text)
            .ne(b.events.iter().filter(|e| !e.candidate).map(|e| &e.text))
}

pub(super) fn assign(groups: &mut [Group], check: bool) -> Result<Value> {
    if groups.is_empty() {
        return Err(bad("empty source package"));
    }
    let mut sets = Components((0..groups.len()).collect());
    let mut ids = BTreeSet::new();
    let mut evidence = HashMap::new();
    let mut near_joins = 0;
    let mut seen = HashMap::new();
    let mut pairs = BTreeMap::<_, Vec<_>>::new();
    let mut histories = HashMap::new();
    let mut templates = HashMap::new();
    let mut postings = HashMap::<u64, Vec<usize>>::new();
    let mut signatures = HashMap::<usize, Vec<u64>>::new();
    for (i, g) in groups.iter().enumerate() {
        if !ids.insert(&g.group_id) {
            return Err(bad("duplicate source group"));
        }
        // Eligibility may differ by query. The same source event may never
        // change its identity, revision, speaker, time or underlying content.
        for e in &g.events {
            let identity = (
                &g.scope,
                &e.source_ref,
                e.revision,
                e.at,
                &e.speaker,
                &e.text,
                &e.entities,
                &e.episode,
                &e.fact,
                &e.goal,
            );
            if evidence
                .insert(&e.id, identity)
                .is_some_and(|prior| prior != identity)
            {
                return Err(bad("conflicting source event version"));
            }
        }
        for (kind, key) in [(0, &g.family_id), (1, &g.scope), (2, &g.query_ref)]
            .into_iter()
            .chain(
                g.events
                    .iter()
                    .flat_map(|e| [(3, &e.id), (4, &e.source_ref)]),
            )
        {
            if let Some(other) = seen.insert((kind, key), i) {
                sets.join(other, i);
            }
        }
        if let Some(template) = timeline::template(g) {
            if let Some(other) = templates.insert(template, i) {
                sets.join(other, i);
            }
        }
        if let Some(pair) = &g.pair_id {
            pairs.entry(pair).or_default().push(i);
        }
        let mut hash = Sha256::new();
        for e in &g.events {
            hash.update(e.text.as_bytes());
            hash.update([0]);
        }
        if let Some(other) = histories.insert(hash.finalize(), i) {
            sets.join(other, i);
            continue;
        }
        let sig = signature(g);
        let mut checked = BTreeSet::new();
        // A shared prefix token is necessary for Jaccard >= 0.88.
        for gram in sig.iter().take(1 + sig.len() * 12 / 100) {
            let list = postings.entry(*gram).or_default();
            for &other in list.iter() {
                if checked.insert(other)
                    && sets.root(other) != sets.root(i)
                    && similar(&sig, &signatures[&other])
                {
                    near_joins += 1;
                    sets.join(i, other);
                }
            }
            list.push(i);
        }
        signatures.insert(i, sig);
    }
    for members in pairs.into_values() {
        if members.len() != 2 || !paired(&groups[members[0]], &groups[members[1]]) {
            return Err(bad(
                "counterfactual pair does not preserve the candidate pool",
            ));
        }
        sets.join(members[0], members[1]);
    }
    let mut roots = BTreeMap::<_, String>::new();
    for (i, g) in groups.iter().enumerate() {
        let key = roots
            .entry(sets.root(i))
            .or_insert_with(|| g.family_id.clone());
        if &g.family_id < key {
            *key = g.family_id.clone();
        }
    }
    // Pin bilingual variants of each project template to one partition.
    // Components spanning templates inherit a single conservative split.
    let mut pinned = BTreeMap::<_, usize>::new();
    for (template, group) in templates {
        let rank = match template {
            2 => 3,
            6 => 2,
            4 | 8 => 1,
            _ => 0,
        };
        let slot = pinned.entry(sets.root(group)).or_default();
        *slot = (*slot).max(rank);
    }
    for (i, g) in groups.iter_mut().enumerate() {
        let digest = Sha256::digest(format!("set-split-v1/{}", &roots[&sets.root(i)]));
        let generated = match u16::from_be_bytes([digest[0], digest[1]]) % 100 {
            0..=79 => "train",
            80..=89 => "dev",
            90..=94 => "calibration",
            _ => "sealed",
        };
        let split = pinned.get(&sets.root(i)).map_or(generated, |&rank| {
            ["train", "dev", "calibration", "sealed"][rank]
        });
        if check && g.split != split {
            return Err(bad("family or near-duplicate split mismatch"));
        }
        g.split = split.into();
    }
    Ok(
        json!({"components":roots.len(),"near_duplicate_joins":near_joins,
        "distinct_ordered_histories":histories.len(),"groups":groups.len()}),
    )
}
