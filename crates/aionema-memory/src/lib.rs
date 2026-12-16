//! Scoped, versioned statements with their original evidence.

pub mod archive;
pub mod identity;
pub mod knowledge;
pub mod learning;
pub mod long_term;
pub mod reflection;
pub mod vector;

use aionema_life::Scope;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Observation,
    SelfReport,
    ThirdPartyClaim,
    ResearchEdit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    pub scope: Scope,
    pub key: String,
    pub value: String,
    pub event: String,
    pub speaker: String,
    pub source: SourceKind,
    pub valid_from: Option<i64>,
    pub recorded_at: i64,
    pub version: u64,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MemoryError {
    #[error("the referenced version is no longer current")]
    Conflict,
    #[error("a correction requires the original speaker in the same scope")]
    WrongSpeaker,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    versions: Vec<Fact>,
}

impl Memory {
    /// Retained assertions in recording order, including superseded evidence.
    pub fn versions(&self) -> impl Iterator<Item = &Fact> {
        self.versions.iter()
    }

    /// Erase the full assertion history of an affected key. Removing the
    /// most recent revision must not make its superseded assertion current.
    pub fn erase_lineage(&mut self, scope: &Scope, event: &str) -> Vec<String> {
        let keys: std::collections::BTreeSet<_> = self
            .versions
            .iter()
            .filter(|v| v.scope == *scope && v.event == event)
            .map(|v| v.key.clone())
            .collect();
        let mut removed = vec![];
        self.versions.retain(|v| {
            if v.scope == *scope && keys.contains(&v.key) {
                removed.push(v.event.clone());
                false
            } else {
                true
            }
        });
        removed
    }
    /// Event ids are unique within a Life. Erase every version of each
    /// affected assertion in one pass, without touching another scope's key.
    pub fn erase_sources(&mut self, roots: &std::collections::BTreeSet<String>) -> Vec<String> {
        let mut keys = std::collections::HashMap::<Scope, std::collections::HashSet<String>>::new();
        for row in &self.versions {
            if roots.contains(&row.event) {
                keys.entry(row.scope.clone())
                    .or_default()
                    .insert(row.key.clone());
            }
        }
        let mut removed = Vec::new();
        self.versions.retain(|fact| {
            if keys
                .get(&fact.scope)
                .is_some_and(|set| set.contains(&fact.key))
            {
                removed.push(fact.event.clone());
                false
            } else {
                true
            }
        });
        removed
    }
    pub fn current(&self, scope: &Scope, key: &str) -> Option<&Fact> {
        self.versions
            .iter()
            .rev()
            .find(|f| f.scope == *scope && f.key == key)
    }

    /// Reconstruct the applicable assertion using only information recorded by
    /// `known_at`. An unknown effective date stays available in the catalog.
    pub fn as_of(&self, scope: &Scope, key: &str, valid_at: i64, known_at: i64) -> Option<&Fact> {
        self.versions
            .iter()
            .rev()
            .filter(|f| f.scope == *scope && f.key == key && f.recorded_at <= known_at)
            .take_while(|f| f.valid_from.is_some())
            .find(|f| f.valid_from.is_some_and(|t| t <= valid_at))
    }

    pub fn catalog<'a>(&'a self, scope: &'a Scope) -> impl Iterator<Item = &'a Fact> {
        self.versions.iter().filter(move |f| f.scope == *scope)
    }

    /// The caller authenticates the speaker and supplies the host recording time.
    /// The owner assigns the revision after checking the referenced evidence.
    pub fn record(&mut self, mut fact: Fact, replaces: Option<&str>) -> Result<(), MemoryError> {
        let current = self.current(&fact.scope, &fact.key);
        if current.map(|f| f.event.as_str()) != replaces {
            return Err(MemoryError::Conflict);
        }
        if current.is_some_and(|f| f.speaker != fact.speaker) {
            return Err(MemoryError::WrongSpeaker);
        }
        fact.version = current.map_or(1, |f| f.version + 1);
        self.versions.push(fact);
        Ok(())
    }
}
