//! Resolve scope and evidence before replaying a review on an isolated copy of the destination.
use super::*;
use aionema_life::{LifeId, Scope};
use aionema_memory::archive::Placed;
use aionema_runtime::{
    Clock,
    store::{
        Ledger,
        archive::{Batch, IdentityMode, Impact, Lineage, digest},
    },
};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// The operator identifies the audience even when the file only contains an opaque chat ID.
    pub source_audience: Audience,
    pub to: Scope,
    #[serde(default)]
    pub actors: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub life: LifeId,
    pub namespace: String,
    #[serde(default)]
    pub routes: BTreeMap<String, Route>,
    /// None selects the complete intake; an empty list selects no items.
    pub only: Option<BTreeSet<String>>,
    #[serde(default)]
    pub exclude: BTreeSet<String>,
    /// The selected persona may seed a life still in its native staged birth.
    pub birth_persona: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct Omitted {
    pub key: String,
    pub reason: &'static str,
}
pub struct Prepared {
    pub batch: Batch,
    pub omitted: Vec<Omitted>,
    pub images: BTreeMap<String, Vec<u8>>,
}
#[derive(Serialize)]
pub struct Review {
    pub impact: Impact,
    pub omitted: Vec<Omitted>,
    pub isolated_replay: bool,
}
fn collect_needed(map: &Mapping, by_key: &BTreeMap<&str, &Entry>) -> Result<BTreeSet<String>> {
    if map
        .exclude
        .iter()
        .chain(map.only.iter().flatten())
        .any(|k| !by_key.contains_key(k.as_str()))
    {
        return Err(bad("selection refers to an unknown item"));
    }
    let Some(only) = &map.only else {
        return Ok(by_key.keys().map(|s| (*s).to_string()).collect());
    };
    let mut keys = BTreeSet::new();
    let mut queue = only.iter().cloned().collect::<Vec<_>>();
    while let Some(k) = queue.pop() {
        if map.exclude.contains(&k) || !keys.insert(k.clone()) {
            continue;
        }
        if let Some(row) = by_key.get(k.as_str()) {
            queue.extend(row.item.parents.iter().cloned());
        }
    }
    Ok(keys)
}
fn scope_for<'a>(
    origins: &BTreeMap<String, Option<Audience>>,
    map: &'a Mapping,
) -> std::result::Result<&'a Route, &'static str> {
    if origins.is_empty() {
        return Err("unknown_source_scope");
    }
    if origins.len() != 1 {
        return Err("multiple_source_scopes");
    }
    let (key, audience) = origins.first_key_value().expect("one source");
    let route = map.routes.get(key).ok_or("unmapped_source")?;
    if audience
        .as_ref()
        .is_some_and(|a| a != &route.source_audience)
        || route.to.audience != route.source_audience
    {
        return Err("audience_mismatch");
    }
    Ok(route)
}
pub fn prepare(source: &Intake, map: &Mapping) -> Result<Prepared> {
    let mut by_key = BTreeMap::new();
    let mut known = BTreeSet::new();
    for row in &source.entries {
        if by_key.insert(row.item.key.as_str(), row).is_some() {
            return Err(bad("duplicate source object"));
        }
        known.extend(row.origins.iter().map(|v| &v.key));
    }
    if map.routes.keys().any(|key| !known.contains(key)) {
        return Err(bad("mapping names an absent source scope"));
    }
    for r in map.routes.values() {
        if r.actors
            .iter()
            .any(|(a, b)| a.trim().is_empty() || b.trim().is_empty())
        {
            return Err(bad("invalid actor mapping"));
        }
    }
    let mut mapped_rooms = BTreeSet::new();
    for (origin, r) in &map.routes {
        if r.source_audience == r.to.audience
            && (origin.starts_with("chat/") || origin.starts_with("target/"))
            && !mapped_rooms.insert(serde_json::to_string(&r.to)?)
        {
            return Err(bad(
                "separate source conversations require separate destination rooms",
            ));
        }
    }
    let mut omitted = vec![];
    let mut items = vec![];
    let mut images = BTreeMap::new();
    let needed = collect_needed(map, &by_key)?;
    let mut children = BTreeMap::<&str, Vec<&str>>::new();
    let mut degrees = BTreeMap::<&str, usize>::new();
    // Stable topological order keeps the original message chronology,
    // including the difference between row 2 and row 10.
    let order: BTreeMap<_, _> = source
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.item.key.as_str(), i))
        .collect();
    let mut ready = BTreeSet::new();
    for (&k, e) in &by_key {
        let mut degree = 0;
        for p in &e.item.parents {
            if by_key.contains_key(p.as_str()) {
                degree += 1;
                children.entry(p).or_default().push(k);
            }
        }
        if degree == 0 {
            ready.insert((order[k], k));
        }
        degrees.insert(k, degree);
    }
    let mut placed = BTreeMap::<&str, BTreeMap<String, Option<Audience>>>::new();
    let mut visited = BTreeSet::new();
    while let Some((_, k)) = ready.pop_first() {
        visited.insert(k);
        let row = by_key[k];
        if let Some(list) = children.get(k) {
            for child in list {
                let n = degrees.get_mut(child).expect("known dependent");
                *n -= 1;
                if *n == 0 {
                    ready.insert((order[child], *child));
                }
            }
        }
        let mut sources = BTreeMap::new();
        let mut reason = None;
        for o in &row.origins {
            sources.insert(o.key.clone(), o.audience.clone());
        }
        for p in &row.item.parents {
            let Some(origins) = placed.get(p.as_str()) else {
                reason = Some("missing_or_excluded_evidence");
                break;
            };
            for (id, aud) in origins {
                let target = sources.entry(id.clone()).or_default();
                if target.is_some() && aud.is_some() && target != aud {
                    reason = Some("audience_mismatch");
                }
                if target.is_none() {
                    *target = aud.clone();
                }
            }
        }
        let route = scope_for(&sources, map);
        let reason = if !needed.contains(k) || map.exclude.contains(k) {
            Some("not_selected")
        } else if !row.unresolved.is_empty() {
            Some("unresolved_source_reference")
        } else {
            reason.or_else(|| route.as_ref().err().copied())
        };
        if let Some(reason) = reason {
            omitted.push(Omitted {
                key: k.into(),
                reason,
            });
            continue;
        }
        let route = route.expect("validated route");
        if let Some(h) = row
            .item
            .image
            .as_ref()
            .filter(|_| row.item.status.available())
        {
            if !source.has_image(h) {
                return Err(bad("selected image unavailable"));
            }
            if source.images.contains_key(h) && !images.contains_key(h) {
                let bytes = source
                    .images
                    .get(h)
                    .ok_or_else(|| bad("selected image unavailable"))?;
                images.insert(h.clone(), bytes.clone());
            }
        }
        let mapped_actor = row
            .item
            .actor
            .as_ref()
            .and_then(|a| route.actors.get(a))
            .cloned();
        items.push(Placed {
            scope: route.to.clone(),
            item: row.item.clone(),
            mapped_actor,
        });
        placed.insert(k, sources);
    }
    for k in by_key.keys().filter(|k| !visited.contains(**k)) {
        omitted.push(Omitted {
            key: (*k).to_owned(),
            reason: "cyclic_or_dependent_record",
        });
    }
    omitted.sort_by(|a, b| a.key.cmp(&b.key));
    let mut files = vec![source.source.sha256.clone()];
    if let Some(component) = source.source.manifest["database"]["sha256"].as_str() {
        if component.len() != 64 || !component.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad("invalid source database digest"));
        }
        if component != source.source.sha256 {
            files.push(component.to_owned());
        }
    }
    let batch = Batch {
        namespace: map.namespace.clone(),
        sources: files,
        selection: digest(&(map, &omitted))?,
        items,
        genesis: map.birth_persona.clone(),
        lineage: map.birth_persona.as_ref().map(|_| Lineage {
            mode: IdentityMode::Birth,
            source: map.namespace.clone(),
        }),
    };
    Ok(Prepared {
        batch,
        omitted,
        images,
    })
}
fn check_destination(db: &Ledger, map: &Mapping) -> Result<()> {
    if db.snapshot()?.birth().life_id != map.life {
        return Err(bad("mapping belongs to a different life"));
    }
    Ok(())
}
pub fn review(path: &Path, source: &Intake, map: &Mapping, clock: &impl Clock) -> Result<Review> {
    review_with_progress(path, source, map, clock, &mut |_, _| {})
}

pub fn review_with_progress(
    path: &Path,
    source: &Intake,
    map: &Mapping,
    clock: &impl Clock,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Review> {
    let prepared = prepare(source, map)?;
    let native = Ledger::open_read_only(path)?;
    check_destination(&native, map)?;
    let dir = tempfile::tempdir()?;
    let copy = dir.path().join("stage.db");
    consistent_copy(path, &copy)?;
    let mut staged = Ledger::open(&copy)?;
    check_destination(&staged, map)?;
    let impact = staged.preview_import(&prepared.batch)?;
    staged.apply_import_streamed(
        &prepared.batch,
        &mut |id| source.load_image(id),
        &impact.receipt,
        None,
        clock,
        progress,
    )?;
    Ok(Review {
        impact,
        omitted: prepared.omitted,
        isolated_replay: true,
    })
}

pub(crate) fn consistent_copy(path: &Path, copy: &Path) -> Result<()> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    // SQLite's backup API includes committed WAL pages and holds a consistent read snapshot.
    let tx = conn.unchecked_transaction()?;
    let _: i64 = tx.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
    let mut dest = rusqlite::Connection::open(copy)?;
    rusqlite::backup::Backup::new(&tx, &mut dest)?.run_to_completion(
        256,
        std::time::Duration::from_millis(1),
        None,
    )?;
    tx.commit()?;
    Ok(())
}
pub fn apply(
    path: &Path,
    source: &Intake,
    map: &Mapping,
    receipt: &str,
    clock: &impl Clock,
) -> Result<Review> {
    let prepared = prepare(source, map)?;
    let native = Ledger::open_read_only(path)?;
    check_destination(&native, map)?;
    native.verify_import_receipt(&prepared.batch, receipt)?;
    drop(native);
    let mut db = Ledger::open(path)?;
    check_destination(&db, map)?;
    let impact = db.apply_import_streamed(
        &prepared.batch,
        &mut |id| source.load_image(id),
        receipt,
        None,
        clock,
        &mut |_, _| {},
    )?;
    Ok(Review {
        impact,
        omitted: prepared.omitted,
        isolated_replay: false,
    })
}
