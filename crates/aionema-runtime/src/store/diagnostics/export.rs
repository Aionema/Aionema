//! Explicit diagnostic downloads. Neither evidence permits nor raw provider
//! captures are exportable. Only previously redacted, still authorized bodies
//! may accompany the same metadata shown in the console.
use super::*;
use std::io::Write;

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Jsonl,
    Text,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    All,
    Error,
    Info,
    Developer,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogExport {
    life: LifeId,
    version: i64,
    #[serde(default)]
    kind: Kind,
    role: Option<String>,
    /// The exact rows visible at selection time, or all retained calls.
    ids: Option<Vec<i64>>,
    #[serde(default)]
    pub include_bodies: bool,
    #[serde(default)]
    pub format: LogFormat,
}

const ROLES: &[&str] = &[
    "planner",
    "learner",
    "replyer",
    "group_review",
    "tool",
    "vision",
    "embedding",
    "token_count",
];

#[derive(Deserialize, Serialize)]
struct Metadata {
    at_ms: i64,
    group: String,
    role: String,
    provider: String,
    model: String,
    status: Option<u16>,
    duration_ms: u64,
    ok: bool,
    reason: Option<String>,
}

#[derive(Serialize)]
struct Record {
    id: i64,
    #[serde(flatten)]
    meta: Metadata,
    has_bodies: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response: Option<String>,
}

impl Record {
    fn write(&self, out: &mut impl Write, format: LogFormat, stamp: &str) -> Result<()> {
        match format {
            LogFormat::Jsonl => {
                serde_json::to_writer(&mut *out, self)?;
                writeln!(out)?;
            }
            LogFormat::Text => {
                let m = &self.meta;
                write!(
                    out,
                    "{} [{}] #{} chain={} role={} provider={} model={} duration={}ms",
                    stamp,
                    if m.ok { "INFO" } else { "ERROR" },
                    self.id,
                    m.group,
                    m.role,
                    m.provider,
                    m.model,
                    m.duration_ms
                )?;
                if let Some(status) = m.status {
                    write!(out, " status={status}")?;
                }
                if let Some(reason) = &m.reason {
                    write!(out, " reason={reason}")?;
                }
                writeln!(out)?;
                for (label, body) in [("Request", &self.request), ("Response", &self.response)] {
                    if let Some(body) = body {
                        writeln!(out, "  {label}:")?;
                        for line in body.lines() {
                            writeln!(out, "    {line}")?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

impl Ledger {
    /// Write calls in capture order to private staging storage. The host must
    /// verify ownership for body exports and recheck the login before release.
    pub fn write_log_export(
        &mut self,
        query: &LogExport,
        who: &editor::EditorIdentity,
        out: &mut impl Write,
        clock: &impl Clock,
    ) -> Result<u64> {
        let role = query.role.as_deref().unwrap_or("all");
        if !matches!(role, "all" | "other") && !ROLES.contains(&role)
            || query
                .ids
                .as_ref()
                .is_some_and(|v| v.len() > 100 || v.iter().any(|id| *id < 1))
        {
            return Err(Error::InvalidEvent.into());
        }
        // Keep disk I/O outside a writer transaction. The end check below
        // rejects changes of Life, retention, grants and source generation.
        let tx = self.connection.unchecked_transaction()?;
        let data_version: i64 = tx.pragma_query_value(None, "data_version", |r| r.get(0))?;
        let state = Self::read(&tx)?;
        if state.is_shadow() || state.lifecycle() == Lifecycle::Terminated {
            return Err(Error::Scope.into());
        }
        let policy = read(&tx, state.birth().life_id)?;
        if policy.life != query.life || policy.version != query.version {
            return Err(StoreError::Stale);
        }
        let now = floor(&tx, clock.now().max(state.committed_at))?;
        if query.include_bodies {
            if policy.level != Level::Developer {
                return Err(Error::Scope.into());
            }
            state.active()?;
            editor::life_operator(&tx, &state, who, now)?;
        }
        let cutoff = now.saturating_sub(i64::from(policy.days) * DAY);
        let mut count = 0;
        let mut first = None;
        let mut body_ids = Vec::new();
        {
            let selection = if query.ids.is_some() {
                " AND id IN (SELECT value FROM json_each(?2))"
            } else {
                ""
            };
            let mut stmt = tx.prepare(&format!(
                "SELECT id,meta,permit,strftime('%Y-%m-%dT%H:%M:%fZ',at_ms/1000.0,'unixepoch')
                 FROM diagnostic_calls WHERE at_ms>?1{selection} ORDER BY id"
            ))?;
            let mut bodies = tx.prepare("SELECT body FROM diagnostic_calls WHERE id=?1")?;
            let ids = serde_json::to_string(&query.ids)?;
            let mut rows = if query.ids.is_some() {
                stmt.query(params![cutoff, ids])?
            } else {
                stmt.query([cutoff])?
            };
            // Adjacent calls from one chain share the same admission proof.
            let mut checked: Option<(String, bool)> = None;
            while let Some(row) = rows.next()? {
                let meta: Metadata = serde_json::from_str(&row.get::<_, String>(1)?)?;
                let tag = if ROLES.contains(&meta.role.as_str()) {
                    &meta.role
                } else {
                    "other"
                };
                if role != "all" && tag != role
                    || matches!(query.kind, Kind::Info) && !meta.ok
                    || matches!(query.kind, Kind::Error) && meta.ok
                {
                    continue;
                }
                let visible = match row.get::<_, Option<String>>(2)? {
                    None => false,
                    Some(proof) => match &checked {
                        Some((previous, valid)) if *previous == proof => *valid,
                        _ => {
                            let valid = evidence::current(&tx, &state, &policy, &proof);
                            checked = Some((proof, valid));
                            valid
                        }
                    },
                };
                if matches!(query.kind, Kind::Developer) && !visible {
                    continue;
                }
                let id = row.get::<_, i64>(0)?;
                let (request, response) = if query.include_bodies && visible {
                    body_ids.push(id);
                    let body: String = bodies.query_row([id], |r| r.get(0))?;
                    serde_json::from_str(&body)?
                } else {
                    (None, None)
                };
                let record = Record {
                    id,
                    meta,
                    has_bodies: visible,
                    request,
                    response,
                };
                record.write(out, query.format, &row.get::<_, String>(3)?)?;
                first.get_or_insert(id);
                count += 1;
            }
        }
        drop(state);
        tx.commit()?;
        out.flush()?;
        let current = self.log_settings(clock)?;
        if current != policy {
            return Err(StoreError::Stale);
        }
        let tx = self.connection.unchecked_transaction()?;
        // A read can expire independently of policy changes, even for one
        // call in the middle of the file. Recheck the exported proofs if
        // another connection committed while the file was being prepared.
        if !body_ids.is_empty()
            && tx.pragma_query_value(None, "data_version", |r| r.get::<_, i64>(0))? != data_version
        {
            let state = Self::read(&tx)?;
            if state.birth().life_id != policy.life || read(&tx, policy.life)? != policy {
                return Err(StoreError::Stale);
            }
            let mut verify = tx.prepare(
                "SELECT DISTINCT c.permit FROM json_each(?1) i
                 LEFT JOIN diagnostic_calls c ON c.id=i.value",
            )?;
            for chunk in body_ids.chunks(256) {
                let mut proofs = verify.query([serde_json::to_string(chunk)?])?;
                while let Some(row) = proofs.next()? {
                    let proof: Option<String> = row.get(0)?;
                    if !proof.is_some_and(|p| evidence::current(&tx, &state, &policy, &p)) {
                        return Err(StoreError::Stale);
                    }
                }
            }
        }
        // Expiry and size pruning both remove a prefix of captured calls.
        if let Some(first) = first {
            let retained: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM diagnostic_calls WHERE id=?1)",
                [first],
                |r| r.get(0),
            )?;
            if !retained {
                return Err(StoreError::Stale);
            }
        }
        tx.commit()?;
        Ok(count)
    }
}
