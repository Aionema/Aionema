//! First-run intake of a MaiBot WebUI backup. The HTTP upload selects the
//! current persona and scoped database records. Unscoped media stays outside
//! the review ledger and the operator's confirmed Life.
use super::*;
use aionema_life::{BirthProfile, Grant, Scope};
use aionema_runtime::{
    Clock, Gate,
    store::{Ledger, Lifecycle, archive::Decision},
};
use transfer::{Mapping, Route};

pub const UPLOAD_LIMIT: usize = 128 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 512 * 1024 * 1024;
const MAX_ROOMS: usize = 1024;
pub const STREAM_LIMIT: u64 = 4 * 1024 * 1024 * 1024;
const MESSAGE_LIMIT: usize = 10_000;

mod upload;
pub use upload::Upload;

/// Restrict the directory itself before SQLite creates the database and
/// any transient journal files. The archive never supplies a local path.
pub(crate) fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("aionema-intake-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir()
}

/// Aggregate projections only. Never return message text, source IDs, arbitrary
/// manifest values or archived configuration fields to the setup page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub sha256: String,
    pub maibot_version: Option<String>,
    pub suggested_name: Option<String>,
    pub persona: bool,
    pub rooms: usize,
    pub groups: usize,
    pub direct: usize,
    pub imported: usize,
    pub archived: usize,
    pub pending_review: usize,
    pub skipped: usize,
    pub truncated: bool,
    pub message_limit: usize,
    pub messages_total: usize,
    pub messages_scanned: usize,
    pub media_skipped: usize,
}

/// The reviewed selection is immutable and travels only within this process.
pub struct Reviewed {
    source: Intake,
    routes: BTreeMap<String, Route>,
    grants: Vec<Grant>,
    summary: Summary,
}

fn name(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value.chars().count() <= 64 && !value.chars().any(char::is_control))
        .then(|| value.to_owned())
}

fn version(value: &str) -> Option<String> {
    let number = value.strip_prefix('v').unwrap_or(value);
    (number.len() <= 40
        && number.split('.').count() == 3
        && number
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
    .then(|| value.to_owned())
}

/// A small, already-buffered input. The first-run HTTP route uses [Upload]
/// and never forwards an entire archive to this convenience function.
pub fn inspect(bytes: &[u8], studio: Scope, clock: &impl Clock) -> Result<Reviewed> {
    if bytes.len() > UPLOAD_LIMIT || !bytes.starts_with(b"PK") {
        return Err(bad("expected a MaiBot WebUI ZIP of at most 128 MiB"));
    }
    if studio.platform != "console" || studio.audience != Audience::Group {
        return Err(bad("a local group workspace is required"));
    }
    let mut archive = portable_zip::Archive::open(bytes)?;
    if archive.members.values().sum::<u64>() > EXPANDED_LIMIT {
        return Err(bad("expanded backup exceeds 512 MiB"));
    }
    let manifest: Value = serde_json::from_slice(&archive.read("manifest.json", 2 * 1024 * 1024)?)?;
    if manifest["format"] != "maibot-data-archive" || manifest["format_version"] != 1 {
        return Err(bad("expected a MaiBot WebUI data backup, format version 1"));
    }
    let (nickname, profile) = if archive.members.contains_key("config/bot_config.toml") {
        let config = archive.read("config/bot_config.toml", 2 * 1024 * 1024)?;
        exchange::birth_config(&config)
    } else {
        (None, None)
    };
    let source = backup::scan_birth(archive, sha(bytes), &manifest)?;
    let scanned = source
        .entries
        .iter()
        .filter(|row| row.item.category == "legacy-message")
        .count();
    let window = instance::Window {
        total: scanned,
        scanned,
        limit: 50_000,
        truncated: false,
    };
    assemble(source, nickname, profile, studio, clock, window, 0)
}

fn assemble(
    mut source: Intake,
    nickname: Option<String>,
    profile: Option<Entry>,
    studio: Scope,
    clock: &impl Clock,
    window: instance::Window,
    media_skipped: usize,
) -> Result<Reviewed> {
    if studio.platform != "console" || studio.audience != Audience::Group {
        return Err(bad("a local group workspace is required"));
    }
    let suggested_name = nickname
        .as_deref()
        .and_then(name)
        .or_else(|| name(profile.as_ref()?.item.metadata["selected_profile"].as_str()?));
    let mut summary = Summary {
        sha256: source.source.sha256.clone(),
        maibot_version: version(bundle::string(&source.source.manifest, "maibot_version")),
        message_limit: window.limit,
        messages_total: window.total,
        messages_scanned: window.scanned,
        truncated: window.truncated,
        media_skipped,
        suggested_name,
        persona: profile.is_some(),
        ..Summary::default()
    };
    // The intake need not retain any inventory-only file names, manifest
    // extension fields, or raw ZIP contents during the confirmation window.
    source.source.notes.clear();
    source.source.components.clear();
    source.source.manifest = json!({"database":source.source.manifest["database"]});
    let mut grants = vec![Grant {
        scope: studio.clone(),
        can_send: true,
    }];
    let mut routes = BTreeMap::new();
    if let Some(persona) = profile {
        routes.insert(
            "persona-library".to_string(),
            Route {
                source_audience: Audience::Group,
                to: studio.clone(),
                actors: BTreeMap::new(),
            },
        );
        source.entries.push(persona);
    }
    let mut origins = BTreeMap::new();
    for row in &source.entries {
        if let [origin] = row.origins.as_slice() {
            if let Some(audience) = &origin.audience {
                if row.unresolved.is_empty() && origin.key.starts_with("chat/") {
                    origins.insert(origin.key.clone(), audience.clone());
                }
            }
        }
    }
    if origins.len() > MAX_ROOMS {
        return Err(bad("backup exceeds 1024 local source conversations"));
    }
    for (key, audience) in origins {
        let label = match audience {
            Audience::Group => {
                summary.groups += 1;
                format!("MaiBot · Group {}", summary.groups)
            }
            Audience::Direct => {
                summary.direct += 1;
                format!("MaiBot · Direct {}", summary.direct)
            }
        };
        let to = Scope {
            audience: audience.clone(),
            conversation: label,
            ..studio.clone()
        };
        grants.push(Grant {
            scope: to.clone(),
            can_send: true,
        });
        routes.insert(
            key,
            Route {
                source_audience: audience,
                to,
                actors: BTreeMap::new(),
            },
        );
    }
    summary.rooms = summary.groups + summary.direct;
    let mut reviewed = Reviewed {
        source,
        routes,
        grants,
        summary,
    };
    let temp = crate::birth::private_dir()?;
    let mut draft = Ledger::create(
        temp.path().join("preview.db"),
        reviewed.profile("Preview"),
        clock,
        Gate::Relevant,
    )?;
    reviewed.summary = reviewed.replay(&mut draft, clock)?;
    if !reviewed.summary.persona && reviewed.summary.imported + reviewed.summary.archived == 0 {
        return Err(bad(
            "this backup contains no supported persona or scoped records",
        ));
    }
    Ok(reviewed)
}

impl Reviewed {
    pub fn summary(&self) -> &Summary {
        &self.summary
    }

    pub fn profile(&self, name: &str) -> BirthProfile {
        BirthProfile {
            name: name.into(),
            source: "maibot/webui-v1".into(),
            grants: self.grants.clone(),
        }
    }

    /// The caller publishes this private staging ledger only after success.
    pub fn install(&self, db: &mut Ledger, clock: &impl Clock) -> Result<()> {
        if self.replay(db, clock)? != self.summary {
            return Err(bad("backup review changed"));
        }
        Ok(())
    }

    fn replay(&self, db: &mut Ledger, clock: &impl Clock) -> Result<Summary> {
        let snapshot = db.snapshot()?;
        if snapshot.lifecycle() != Lifecycle::Staged
            || snapshot.revision() != 1
            || snapshot.birth().profile != self.profile(&snapshot.birth().profile.name)
        {
            return Err(bad("backup setup requires a fresh staged life"));
        }
        let map = Mapping {
            life: snapshot.birth().life_id,
            namespace: format!("maibot-birth-{}", self.summary.sha256),
            routes: self.routes.clone(),
            only: None,
            exclude: BTreeSet::new(),
            birth_persona: self
                .summary
                .persona
                .then(|| "persona-config/current".into()),
        };
        let prepared = transfer::prepare(&self.source, &map)?;
        let plan = db.preview_import(&prepared.batch)?;
        let impact = db.apply_import(&prepared.batch, &prepared.images, &plan.receipt, clock)?;
        let mut summary = Summary {
            imported: 0,
            archived: 0,
            pending_review: 0,
            skipped: prepared.omitted.len(),
            ..self.summary.clone()
        };
        for (row, result) in prepared.batch.items.iter().zip(&impact.results) {
            match result.decision {
                Decision::Add => summary.imported += 1,
                Decision::Archive if row.item.persona.is_none() => {
                    summary.archived += 1;
                    summary.pending_review += usize::from(row.item.status == Status::PendingReview);
                }
                Decision::Archive => {}
                _ => summary.skipped += 1,
            }
        }
        Ok(summary)
    }
}

#[cfg(test)]
mod tests;
