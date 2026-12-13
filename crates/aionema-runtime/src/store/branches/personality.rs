//! Optional neural starting points for local children. A fork carries references
//! to explicitly shared evidence, never the parent's cache or provider grant.
use super::*;
use crate::store::personality::continuation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Birth,
    Branch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub mode: Mode,
    pub binding_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub mode: Mode,
    pub binding_sha256: String,
    pub inherited: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Origin {
    generation: i64,
    // Source ids are never exposed as part of a child view. Their content
    // remains bound to console_source_owners and the selected catalog versions.
    ids: Vec<String>,
}

#[derive(Serialize)]
pub struct Options {
    binding_sha256: String,
    observations: usize,
    can_fork: bool,
    required_items: Vec<String>,
}

fn covered(items: &[Learned]) -> BTreeSet<&str> {
    items
        .iter()
        .flat_map(|i| i.evidence.iter().map(String::as_str))
        .collect()
}

fn prefix<'a>(parent: &'a Snapshot, scope: &Scope, binding: &str) -> Result<Vec<&'a str>> {
    let settings = parent.personality(scope)?;
    if settings.binding_sha256.as_deref() != Some(binding)
        || parent.subject.external_profile(scope).is_none()
    {
        return Ok(Vec::new());
    }
    let eligible = continuation::eligible(&parent.subject);
    let observations = parent.subject.life_rows(None);
    // M5 only grants one room of the creator's direct evidence. Never
    // reconstruct a partial proxy for a state that includes other rooms.
    if observations.iter().any(|(event, _)| event.scope != *scope) {
        return Ok(Vec::new());
    }
    if observations
        .iter()
        .any(|(e, _)| !eligible.contains_key(e.id.as_str()))
    {
        return Ok(Vec::new());
    }
    Ok(observations
        .into_iter()
        .map(|(e, _)| e.id.as_str())
        .collect())
}

impl Snapshot {
    /// Suggest a covering selection from the operator's admissible catalog.
    /// The transactional preview independently verifies the selected versions.
    pub fn branch_personality_options(
        &self,
        scope: &Scope,
        items: &[Learned],
        binding: &str,
    ) -> Result<Options> {
        let ids = prefix(self, scope, binding)?;
        let mut missing: BTreeSet<_> = ids.iter().copied().collect();
        let mut required_items = Vec::new();
        for item in items {
            let previous = missing.len();
            for id in &item.evidence {
                missing.remove(id.as_str());
            }
            if previous != missing.len() {
                required_items.push(item.id.clone());
            }
        }
        let can_fork = !ids.is_empty() && missing.is_empty() && required_items.len() <= 64;
        if !can_fork {
            required_items.clear();
        }
        Ok(Options {
            binding_sha256: binding.into(),
            observations: ids.len(),
            can_fork,
            required_items,
        })
    }
}

pub(super) fn select(
    parent: &Snapshot,
    scope: &Scope,
    items: &[Learned],
    requested: Option<&Selection>,
) -> Result<(Option<Summary>, Option<Origin>)> {
    let Some(choice) = requested else {
        return Ok((None, None));
    };
    if !cfg!(feature = "ethos5m")
        || choice.binding_sha256.len() != 64
        || !choice
            .binding_sha256
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(Error::Scope.into());
    }
    let mut origin = Origin {
        generation: 0,
        ids: Vec::new(),
    };
    if choice.mode == Mode::Branch {
        let ids = prefix(parent, scope, &choice.binding_sha256)?;
        let available = covered(items);
        if ids.is_empty() || ids.iter().any(|id| !available.contains(id)) {
            return Err(denied(
                "select all eligible personality sources from the original account",
            ));
        }
        origin.generation = parent.subject.personality_version(scope);
        origin.ids = ids.into_iter().map(str::to_owned).collect();
    }
    let summary = Summary {
        mode: choice.mode,
        binding_sha256: choice.binding_sha256.clone(),
        inherited: origin.ids.len(),
        removed: 0,
    };
    Ok((Some(summary), Some(origin)))
}

fn retained(parent: &Snapshot, record: &Record, items: &[Learned]) -> Result<Vec<String>> {
    let (meta, origin) = match (&record.info.personality, &record.origin) {
        (None, None) => return Ok(Vec::new()),
        (Some(meta), Some(origin)) if meta.inherited == origin.ids.len() => (meta, origin),
        _ => return Err(StoreError::Format),
    };
    if meta.mode == Mode::Birth {
        if origin.generation != 0 || !origin.ids.is_empty() || meta.removed != 0 {
            return Err(StoreError::Format);
        }
        return Ok(Vec::new());
    }
    let scope = &record.info.scope;
    if origin.ids.is_empty()
        || parent.lifecycle() == Lifecycle::Terminated
        || !parent.subject.grant(scope).is_some_and(|g| g.can_send)
        || !parent.subject.personality_enabled(scope)
        || origin.generation != parent.subject.personality_version(scope)
    {
        return Ok(Vec::new());
    }
    let sources = covered(items);
    let available: BTreeSet<_> = parent
        .subject
        .personality_rows(scope, None)
        .into_iter()
        .map(|(event, _)| event.id.as_str())
        .collect();
    Ok(origin
        .ids
        .iter()
        .filter(|id| sources.contains(id.as_str()) && available.contains(id.as_str()))
        .cloned()
        .collect())
}

pub(super) fn verify(parent: &Snapshot, record: &Record) -> Result<()> {
    if let Some(origin) = &record.origin {
        if retained(parent, record, &record.inherited)? != origin.ids {
            return Err(StoreError::Stale);
        }
    } else if record.info.personality.is_some() {
        return Err(StoreError::Format);
    }
    Ok(())
}

pub(super) fn prune(parent: &Snapshot, record: &mut Record, items: &[Learned]) -> Result<bool> {
    let remaining = retained(parent, record, items)?;
    let Some(origin) = &mut record.origin else {
        return Ok(false);
    };
    if origin.ids == remaining {
        return Ok(false);
    }
    let meta = record.info.personality.as_mut().ok_or(StoreError::Format)?;
    meta.removed += origin.ids.len() - remaining.len();
    meta.inherited = remaining.len();
    origin.ids = remaining;
    Ok(true)
}

#[cfg(feature = "ethos5m")]
mod readout;
#[cfg(feature = "ethos5m")]
pub use readout::{Computed, Input, Report};
