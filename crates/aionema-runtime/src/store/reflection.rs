//! Durable, cancellable reflection work. The host owns the declared layer and
//! checks every citation against an authorized, versioned source before commit.

use super::*;
use crate::{ModelCall, TokenQuote};
use aionema_life::Scope;
pub use aionema_memory::reflection::{
    CheckedPassage, Citation, Input, Kind, Layer, Material, Passage,
};
use aionema_memory::reflection::{IndexEntry, SourceVersion};
use std::time::Instant;

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE reflections(scope TEXT NOT NULL,id TEXT NOT NULL,spec TEXT NOT NULL,versions TEXT NOT NULL,
        basis TEXT NOT NULL,phase TEXT NOT NULL,ticket TEXT,report TEXT,PRIMARY KEY(scope,id));
        CREATE TABLE erased_sources(fingerprint TEXT PRIMARY KEY,recorded INTEGER NOT NULL); PRAGMA user_version=6;")?;
    Ok(())
}
pub(super) fn invalidate(tx: &Transaction<'_>, source: &str) -> Result<()> {
    tx.execute(
        "UPDATE reflections SET phase='invalidated',ticket=NULL,report=NULL WHERE EXISTS
      (SELECT 1 FROM json_each(reflections.basis) WHERE value=?1)",
        [source],
    )?;
    Ok(())
}
pub(super) fn invalidate_item(tx: &Transaction<'_>, scope: &Scope, id: &str) -> Result<()> {
    tx.execute("UPDATE reflections SET phase='invalidated',ticket=NULL,report=NULL WHERE scope=?1 AND EXISTS
        (SELECT 1 FROM json_each(reflections.spec,'$.objects') WHERE value=?2)",params![serde_json::to_string(scope)?,id])?;
    Ok(())
}
fn phase(s: &Snapshot, scope: &Scope) -> Result<()> {
    if !matches!(s.lifecycle, Lifecycle::Active | Lifecycle::Sleeping) {
        return Err(StoreError::Inactive);
    }
    if s.subject.grant(scope).is_none() {
        return Err(Error::Scope.into());
    }
    Ok(())
}
fn bad(msg: &'static str) -> StoreError {
    StoreError::Research(msg)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spec {
    pub id: String,
    pub kind: Kind,
    pub objects: Vec<String>,
    pub topic: String,
    pub max_passages: usize,
    pub expires_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub job: String,
    pub kind: Kind,
    pub scope: Scope,
    pub passages: Vec<CheckedPassage>,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub worker_elapsed_us: u64,
    pub provider: String,
    pub model: Option<ModelCall>,
    pub source_revision: i64,
}
pub trait Reflector {
    /// True only for trusted offline processing without a model service.
    fn local_only(&self) -> bool {
        false
    }
    fn name(&self) -> &str;
    fn quote(&self, _: &Input) -> std::result::Result<TokenQuote, String> {
        Err("reflection provider has no verified token counter".into())
    }
    fn generate(
        &mut self,
        input: &Input,
    ) -> std::result::Result<(Vec<Passage>, Option<ModelCall>), String>;
}

fn materialize(s: &Snapshot, scope: &Scope, spec: &Spec) -> Result<Input> {
    let catalog = s.catalog(scope);
    let materials = spec
        .objects
        .iter()
        .map(|id| {
            let v = catalog
                .iter()
                .find(|r| r.id == *id)
                .ok_or_else(|| bad("reflection source is unavailable"))?;
            Ok(Material {
                scope: scope.clone(),
                id: v.id.clone(),
                label: v.label.clone(),
                text: v.detail.clone(),
                version: v.version,
                at: v.at,
                basis: v.basis,
                evidence: v.evidence.clone(),
            })
        })
        .collect::<Result<_>>()?;
    Ok(Input {
        scope: scope.clone(),
        kind: spec.kind,
        topic: spec.topic.clone(),
        limit: spec.max_passages,
        materials,
    })
}
fn versions(input: &Input) -> Vec<u64> {
    input.materials.iter().map(|m| m.version).collect()
}
struct Job {
    spec: Spec,
    versions: Vec<u64>,
    phase: String,
    ticket: Option<String>,
    report: Option<Report>,
}
fn job(db: &Connection, scope: &str, id: &str) -> Result<Job> {
    let row = db
        .query_row(
            "SELECT spec,versions,phase,ticket,report FROM reflections WHERE scope=?1 AND id=?2",
            params![scope, id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| bad("unknown reflection job"))?;
    Ok(Job {
        spec: serde_json::from_str(&row.0)?,
        versions: serde_json::from_str(&row.1)?,
        phase: row.2,
        ticket: row.3,
        report: row.4.as_deref().map(serde_json::from_str).transpose()?,
    })
}

impl Ledger {
    pub fn queue_reflection(
        &mut self,
        scope: &Scope,
        spec: Spec,
        clock: &impl Clock,
    ) -> Result<()> {
        if spec.id.trim().is_empty()
            || spec.id.len() > 200
            || spec.topic.len() > 2048
            || spec.objects.is_empty()
            || spec.objects.len() > 64
            || !(1..=16).contains(&spec.max_passages)
            || spec
                .objects
                .iter()
                .enumerate()
                .any(|(i, k)| spec.objects[..i].contains(k))
        {
            return Err(bad("invalid reflection specification"));
        }
        self.change(clock, "reflection_queue", |tx, s, at| {
            phase(s, scope)?;
            if at >= spec.expires_at {
                return Err(bad("reflection job expired"));
            }
            let key = serde_json::to_string(scope)?;
            let encoded = serde_json::to_string(&spec)?;
            let existing: Option<String> = tx
                .query_row(
                    "SELECT spec FROM reflections WHERE scope=?1 AND id=?2",
                    params![key, spec.id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = existing {
                if old != encoded {
                    return Err(StoreError::Stale);
                }
                return Ok(((), false));
            }
            let input = materialize(s, scope, &spec)?;
            let evidence: Vec<_> = input.materials.iter().flat_map(|m| &m.evidence).collect();
            tx.execute(
                "INSERT INTO reflections VALUES(?1,?2,?3,?4,?5,'queued',NULL,NULL)",
                params![
                    key,
                    spec.id,
                    encoded,
                    serde_json::to_string(&versions(&input))?,
                    serde_json::to_string(&evidence)?
                ],
            )?;
            Ok(((), false))
        })
    }

    pub fn cancel_reflection(&mut self, scope: &Scope, id: &str) -> Result<bool> {
        Ok(self.connection.execute("UPDATE reflections SET phase='cancelled',ticket=NULL,report=NULL WHERE scope=?1 AND id=?2 AND phase IN ('queued','running')",
            params![serde_json::to_string(scope)?,id])?>0)
    }
    pub fn reflection_status(&self, scope: &Scope, id: &str) -> Result<String> {
        Ok(job(&self.connection, &serde_json::to_string(scope)?, id)?.phase)
    }

    pub fn run_reflection(
        &mut self,
        scope: &Scope,
        id: &str,
        clock: &impl Clock,
        provider: &mut impl Reflector,
    ) -> Result<Report> {
        let key = serde_json::to_string(scope)?;
        let existing = job(&self.connection, &key, id)?;
        let snapshot = self.snapshot()?;
        phase(&snapshot, scope)?;
        let input = materialize(&snapshot, scope, &existing.spec);
        if !input
            .as_ref()
            .is_ok_and(|v| versions(v) == existing.versions)
        {
            self.connection.execute(
                "UPDATE reflections SET phase='invalidated',ticket=NULL,report=NULL WHERE scope=?1 AND id=?2 AND phase IN ('queued','running','completed')",
                params![key, id],
            )?;
            return Err(StoreError::Stale);
        }
        let input = input?;
        if let Some(r) = existing.report {
            return Ok(r);
        }
        if existing.phase != "queued" || clock.now() >= existing.spec.expires_at {
            return Err(bad("reflection is inactive or expired"));
        }
        let access = snapshot.source_access(scope)?;
        if !provider.local_only() && access.mode != access::Mode::Active {
            return Err(Error::Scope.into());
        }
        let input_bytes = serde_json::to_vec(&input)?.len() as u64;
        if input_bytes > 256 * 1024 {
            return Err(StoreError::Budget("reflection input bytes"));
        }
        let quote = if snapshot.attention.is_some() {
            Some(provider.quote(&input).map_err(Error::Model)?)
        } else {
            None
        };
        let ticket = Uuid::new_v4().to_string();
        let reservation = self.change(clock, "reflection_admit", |tx, state, at| {
            phase(state, scope)?;
            editor::writable(tx, scope, at)?;
            if state.source_access(scope)? != access
                || at >= existing.spec.expires_at
                || materialize(state, scope, &existing.spec)? != input
            {
                return Err(StoreError::Stale);
            }
            let claimed = tx.execute(
                "UPDATE reflections SET phase='running',ticket=?1
                 WHERE scope=?2 AND id=?3 AND phase='queued'",
                params![ticket, key, id],
            )?;
            if claimed != 1 {
                return Err(bad("reflection was cancelled or already claimed"));
            }
            let amount = if let Some(budget) = &mut state.attention {
                budget.start_background(at)?;
                Some(budget.reserve_background(at, quote.ok_or(StoreError::Stale)?)?)
            } else {
                None
            };
            Ok(((at, amount), state.attention.is_some()))
        })?;
        let started = Instant::now();
        let generated = provider.generate(&input).map_err(Error::Model);
        let elapsed = started.elapsed().as_micros() as u64;
        let usage = generated
            .as_ref()
            .ok()
            .and_then(|(_, m)| m.as_ref())
            .map(|m| m.usage.clone());
        let mismatch = quote.zip(usage.as_ref()).is_some_and(|(q, u)| {
            u.input.is_some_and(|n| n != q.input)
                || u.output.is_some_and(|n| n > q.max_output)
                || u.total
                    .zip(u.input.zip(u.output))
                    .is_some_and(|(t, (i, o))| t < i.saturating_add(o))
                || u.total
                    .is_some_and(|n| n > q.input.saturating_add(q.max_output))
        });
        let result = generated.and_then(|(passages, model)| {
            if mismatch {
                return Err(Error::Model(
                    "reflection usage exceeded or disagreed with the reservation".into(),
                ));
            }
            let checked = input.check(passages).map_err(|e| Error::Model(e.into()))?;
            let output_bytes = serde_json::to_vec(&checked)?.len() as u64;
            Ok(Report {
                job: id.into(),
                kind: input.kind,
                scope: scope.clone(),
                passages: checked,
                input_bytes,
                output_bytes,
                worker_elapsed_us: elapsed,
                provider: provider.name().into(),
                model,
                source_revision: snapshot.revision,
            })
        });
        self.change(clock, "reflection_finish", |tx, s, at| {
            let charged = if let (Some(a), Some(amount)) = (&mut s.attention, reservation.1) {
                a.finish_background(reservation.0, elapsed / 1000);
                let measured = usage.as_ref().and_then(|u| {
                    u.total
                        .zip(u.input.zip(u.output))
                        .map(|(n, (i, o))| n.max(i.saturating_add(o)))
                });
                a.settle_background(
                    reservation.0,
                    amount,
                    measured.map(|actual| if mismatch { actual.max(amount) } else { actual }),
                );
                true
            } else {
                false
            };
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM reflections WHERE scope=?1 AND id=?2)",
                params![key, id],
                |r| r.get(0),
            )?;
            if !exists {
                return Ok((Err(StoreError::Stale), charged));
            }
            let current = job(tx, &key, id)?;
            if current.phase != "running" || current.ticket.as_deref() != Some(&ticket) {
                return Ok((Err(StoreError::Stale), charged));
            }
            let permitted = phase(s, scope).is_ok()
                && s.source_access(scope)? == access
                && !editor::locked(tx, scope, at)?
                && at < existing.spec.expires_at
                && materialize(s, scope, &existing.spec).is_ok_and(|new| new == input);
            let result = if permitted {
                result.map_err(StoreError::Core)
            } else {
                Err(StoreError::Stale)
            };
            let state = if !permitted {
                "invalidated"
            } else if result.is_ok() {
                "completed"
            } else {
                "failed"
            };
            let mut projected = false;
            if let Ok(report) = &result {
                let mut items = Vec::new();
                for passage in report.passages.iter().filter(|p| p.layer == Layer::Extract) {
                    for citation in &passage.citations {
                        if !items.contains(&citation.item) {
                            items.push(citation.item.clone());
                        }
                    }
                }
                if !items.is_empty() {
                    let index = &mut s.subject.extracts;
                    for old in index.iter_mut().filter(|v| v.scope == *scope) {
                        old.items.retain(|id| !items.contains(id));
                    }
                    index.retain(|v| !v.items.is_empty());
                    let sources = input
                        .materials
                        .iter()
                        .map(|m| SourceVersion {
                            item: m.id.clone(),
                            version: m.version,
                            evidence: m.evidence.clone(),
                        })
                        .collect();
                    index.push(IndexEntry {
                        job: id.into(),
                        scope: scope.clone(),
                        items,
                        sources,
                    });
                    projected = true;
                }
            }
            let encoded = result
                .as_ref()
                .ok()
                .map(serde_json::to_string)
                .transpose()?;
            tx.execute(
                "UPDATE reflections SET phase=?1,ticket=NULL,report=?2 WHERE scope=?3 AND id=?4",
                params![state, encoded, key, id],
            )?;
            Ok((result, charged || projected))
        })?
    }

    /// The factual read path returns only verified extracts from still-current sources.
    pub fn reflection_extracts(&self, scope: &Scope, id: &str) -> Result<Vec<CheckedPassage>> {
        let state = self.snapshot()?;
        if state.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        let current = job(&self.connection, &serde_json::to_string(scope)?, id)?;
        if current.phase != "completed"
            || !materialize(&state, scope, &current.spec)
                .is_ok_and(|i| versions(&i) == current.versions)
        {
            return Ok(Vec::new());
        }
        Ok(current
            .report
            .into_iter()
            .flat_map(|r| r.passages)
            .filter(|p| p.layer == Layer::Extract)
            .collect())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct JobView {
    pub id: String,
    pub kind: Kind,
    pub phase: String,
    pub expires_at: i64,
    pub report: Option<Report>,
}
impl Ledger {
    fn expire_reflections(&self, scope: &Scope, at: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE reflections SET phase='expired',ticket=NULL,report=NULL WHERE scope=?1
            AND phase IN ('queued','running') AND json_extract(spec,'$.expires_at')<=?2",
            params![serde_json::to_string(scope)?, at],
        )?;
        Ok(())
    }
    pub fn reflections(&self, scope: &Scope, clock: &impl Clock) -> Result<Vec<JobView>> {
        let s = self.snapshot()?;
        if s.subject.grant(scope).is_none() {
            return Err(Error::Scope.into());
        }
        self.expire_reflections(scope, clock.now())?;
        let key = serde_json::to_string(scope)?;
        let mut q = self
            .connection
            .prepare("SELECT id FROM reflections WHERE scope=?1 ORDER BY rowid DESC")?;
        let ids = q.query_map([&key], |r| r.get::<_, String>(0))?;
        let mut rows = vec![];
        for id in ids {
            let id = id?;
            let mut j = job(&self.connection, &key, &id)?;
            if matches!(j.phase.as_str(), "queued" | "running" | "completed")
                && !materialize(&s, scope, &j.spec).is_ok_and(|i| versions(&i) == j.versions)
            {
                j.phase = "invalidated".into();
                j.report = None;
            }
            rows.push(JobView {
                id,
                kind: j.spec.kind,
                phase: j.phase,
                expires_at: j.spec.expires_at,
                report: j.report,
            });
        }
        Ok(rows)
    }

    /// Drive at most one queued job. No background work is admitted after stopping the life.
    pub fn reflection_tick(
        &mut self,
        scope: &Scope,
        clock: &impl Clock,
        provider: &mut impl Reflector,
    ) -> Result<Option<Report>> {
        phase(&self.snapshot()?, scope)?;
        self.expire_reflections(scope, clock.now())?;
        let key = serde_json::to_string(scope)?;
        let id=self.connection.query_row("SELECT id FROM reflections WHERE scope=?1 AND phase='queued' AND json_extract(spec,'$.expires_at')>?2 ORDER BY rowid LIMIT 1",
            params![key,clock.now()],|r|r.get::<_,String>(0)).optional()?;
        id.map(|id| self.run_reflection(scope, &id, clock, provider))
            .transpose()
    }
}
impl Snapshot {
    pub fn consolidated(&self, scope: &Scope, query: &str) -> Vec<crate::Learned> {
        self.subject.recall_extracts(scope, query)
    }
}

impl Ledger {
    /// An opt-in local maintenance wake consolidates each distinct source set once.
    /// Fenced or failed attempts are never resubmitted just because the host restarts.
    pub fn consolidate_if_changed(
        &mut self,
        scope: &Scope,
        clock: &impl Clock,
    ) -> Result<Option<Report>> {
        use sha2::{Digest, Sha256};
        let snapshot = self.snapshot()?;
        phase(&snapshot, scope)?;
        if snapshot.source_access(scope)?.mode == access::Mode::Disabled {
            return Ok(None);
        }
        let items: Vec<_> = snapshot.catalog(scope).into_iter().take(12).collect();
        if items.is_empty() {
            return Ok(None);
        }
        let inputs: Vec<_> = items
            .iter()
            .map(|v| (&v.id, v.version, &v.evidence))
            .collect();
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(scope, &inputs))?)
        );
        let id = format!("idle-{fingerprint}");
        let state: Option<String> = self
            .connection
            .query_row(
                "SELECT phase FROM reflections WHERE scope=?1 AND id=?2",
                params![serde_json::to_string(scope)?, id],
                |r| r.get(0),
            )
            .optional()?;
        match state.as_deref() {
            Some("queued") => {}
            Some(_) => return Ok(None),
            None => self.queue_reflection(
                scope,
                Spec {
                    id: id.clone(),
                    kind: Kind::Consolidation,
                    objects: items.into_iter().map(|v| v.id).collect(),
                    topic: "Recent evidence and continuing commitments".into(),
                    max_passages: 2,
                    expires_at: clock.now().saturating_add(86_400_000),
                },
                clock,
            )?,
        }
        self.run_reflection(
            scope,
            &id,
            clock,
            &mut super::reflection_rules::RuleReflector::Prioritized,
        )
        .map(Some)
    }
}
