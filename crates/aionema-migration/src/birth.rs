//! Read a complete WebUI backup into a private, content-addressed selection.
//! No application credentials, service bindings or plugin code are imported.
use super::*;
use aionema_life::{BirthProfile, Grant, Scope};
use aionema_runtime::{
    Clock, Gate,
    store::{Ledger, Lifecycle, archive::Decision},
};
use transfer::{Mapping, Route};

pub(crate) mod media;
mod upload;
pub(crate) use media::Media;
pub use upload::Upload;
pub(crate) use upload::webui as is_webui_file;

/// The optional total is zero while a phase has no measurable sequence.
pub type Progress<'a> = dyn FnMut(&'static str, u64, u64) + 'a;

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
    pub life_knowledge: usize,
    pub imported_by_category: BTreeMap<String, usize>,
    pub skipped_by_reason: BTreeMap<String, usize>,
    pub archived_by_reason: BTreeMap<String, usize>,
    pub skipped: usize,
    pub skipped_by_category: BTreeMap<String, usize>,
    pub truncated: bool,
    pub message_limit: usize,
    pub messages_total: usize,
    pub messages_scanned: usize,
    pub media_skipped: usize,
    pub image_records: usize,
    pub emoji_records: usize,
    pub images: usize,
    pub stickers: usize,
    pub thumbnails: usize,
    pub large_originals: usize,
    pub descriptions_only: usize,
    pub metadata_only: usize,
    pub saved_personas: usize,
    pub wal_recovered: bool,
    pub messages_imported: usize,
    pub messages_archived: usize,
    pub media_library: bool,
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

/// Recover the display title of a pre-v2 import without changing its original
/// scope, which is part of every evidence and permission key.
pub fn previous_room_title(scope: &Scope, db: &Ledger) -> Result<Option<String>> {
    if scope.platform != "console" || scope.account != "local" {
        return Ok(None);
    }
    if scope.audience == Audience::Group && scope.conversation == "MaiBot · Media" {
        return Ok(Some("媒体库".into()));
    }
    let prefix = match scope.audience {
        Audience::Group => "MaiBot · Group ",
        Audience::Direct => "MaiBot · Direct ",
    };
    let Some(rest) = scope.conversation.strip_prefix(prefix) else {
        return Ok(None);
    };
    let (index, label) = rest.split_once(" · ").unwrap_or((rest, ""));
    if index.parse::<usize>().is_err() {
        return Ok(None);
    }
    if let Some(title) = instance::room_name(label) {
        return Ok(Some(title));
    }
    let mut fallback = None;
    for entry in db.archive_history(scope, 0, 100)? {
        let data = &entry.item.metadata;
        if entry.item.category != "legacy-message" {
            continue;
        }
        let id = match scope.audience {
            Audience::Group => "group_id",
            Audience::Direct if data["direction"] != "outbound" => "user_id",
            _ => continue,
        };
        if let Some(title) = instance::chat_title(&scope.audience, data) {
            return Ok(Some(title));
        }
        fallback = fallback.or_else(|| instance::room_name(crate::bundle::string(data, id)));
    }
    Ok(fallback.or_else(|| Some(index.into())))
}

/// Convenience adapter for callers that already own the bytes.
pub fn inspect(bytes: &[u8], studio: Scope, clock: &impl Clock) -> Result<Reviewed> {
    let mut upload = Upload::new()?;
    upload.push(bytes)?;
    upload.inspect(studio, clock)
}

fn assemble(
    mut source: Intake,
    studio: Scope,
    clock: &impl Clock,
    mut summary: Summary,
    progress: &mut Progress<'_>,
) -> Result<Reviewed> {
    if studio.platform != "console" || studio.audience != Audience::Group {
        return Err(bad("a local group workspace is required"));
    }
    source = source.for_chat_import();
    source.source.notes.clear();
    source.source.components.clear();
    let names = source.source.manifest["rooms"].take();
    source.source.manifest = json!({"database":source.source.manifest["database"]});
    let mut grants = vec![Grant {
        scope: studio.clone(),
        can_send: true,
    }];
    let mut routes = BTreeMap::new();
    if source
        .entries
        .iter()
        .any(|e| e.origins.iter().any(|o| o.key == "persona-library"))
    {
        routes.insert(
            "persona-library".into(),
            Route {
                source_audience: Audience::Group,
                to: studio.clone(),
                actors: BTreeMap::new(),
            },
        );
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
    let mut occupied = std::collections::HashSet::from([
        studio.clone(),
        Scope {
            conversation: "媒体库".into(),
            ..studio.clone()
        },
    ]);
    for (key, audience) in origins {
        match audience {
            Audience::Group => summary.groups += 1,
            Audience::Direct => summary.direct += 1,
        }
        let source: [String; 6] = serde_json::from_str(
            key.strip_prefix("chat/")
                .ok_or(bad("invalid chat source"))?,
        )
        .map_err(|_| bad("invalid chat source"))?;
        let title = names
            .get(&key)
            .and_then(Value::as_str)
            .and_then(name)
            .unwrap_or_else(|| source[5].clone());
        let mut to = Scope {
            audience: audience.clone(),
            conversation: title,
            ..studio.clone()
        };
        // Same-name rooms keep separate identities without decorating their titles.
        if !occupied.insert(to.clone()) {
            to.account = format!("local-{}", &sha(key.as_bytes())[..24]);
            if !occupied.insert(to.clone()) {
                return Err(bad("duplicate imported chat identity"));
            }
        }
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
    if summary.image_records + summary.emoji_records != 0 {
        let to = Scope {
            conversation: "媒体库".into(),
            ..studio.clone()
        };
        grants.push(Grant {
            scope: to.clone(),
            can_send: true,
        });
        routes.insert(
            media::LIBRARY.into(),
            Route {
                source_audience: Audience::Group,
                to,
                actors: BTreeMap::new(),
            },
        );
        summary.media_library = true;
    }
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
    reviewed.summary = reviewed.replay(&mut draft, clock, true, progress)?;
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
            source: "maibot/webui-v2".into(),
            grants: self.grants.clone(),
        }
    }

    /// The caller publishes this private staging ledger only after success.
    pub fn install(&self, db: &mut Ledger, clock: &impl Clock) -> Result<()> {
        self.install_with_progress(db, clock, &mut |_, _, _| {})
    }
    pub fn install_with_progress(
        &self,
        db: &mut Ledger,
        clock: &impl Clock,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        if self.replay(db, clock, false, progress)? != self.summary {
            return Err(bad("backup review changed"));
        }
        Ok(())
    }

    fn replay(
        &self,
        db: &mut Ledger,
        clock: &impl Clock,
        review: bool,
        progress: &mut Progress<'_>,
    ) -> Result<Summary> {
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
        progress("mapping", 0, 0);
        let prepared = transfer::prepare(&self.source, &map)?;
        let plan = db.preview_import(&prepared.batch)?;
        let stage = if review { "replay" } else { "write" };
        let impact = db.apply_import_streamed(
            &prepared.batch,
            &mut |id| self.source.load_image(id),
            &plan.receipt,
            None,
            clock,
            &mut |done, total| {
                if done == total {
                    progress("index", 0, 0)
                } else {
                    progress(stage, done as u64, total as u64)
                }
            },
        )?;
        let mut summary = Summary {
            imported: 0,
            messages_imported: 0,
            messages_archived: 0,
            archived: 0,
            pending_review: 0,
            skipped: prepared.omitted.len(),
            skipped_by_category: BTreeMap::new(),
            ..self.summary.clone()
        };
        let omitted: BTreeMap<_, _> = prepared
            .omitted
            .iter()
            .map(|o| (o.key.as_str(), o.reason))
            .collect();
        let mut count_skipped = |category: &str| {
            *summary
                .skipped_by_category
                .entry(category.to_owned())
                .or_default() += 1;
        };
        summary.imported_by_category.clear();
        summary.skipped_by_reason.clear();
        summary.archived_by_reason.clear();
        summary.life_knowledge = 0;
        for entry in &self.source.entries {
            if let Some(&reason) = omitted.get(entry.item.key.as_str()) {
                let reason = if reason == "unresolved_source_reference" {
                    entry.unresolved.first().map_or(reason, String::as_str)
                } else {
                    reason
                };
                *summary
                    .skipped_by_reason
                    .entry(reason.to_owned())
                    .or_default() += 1;
                count_skipped(&entry.item.category);
            }
        }
        for (row, result) in prepared.batch.items.iter().zip(&impact.results) {
            if row.item.category == "legacy-message" {
                summary.messages_imported += usize::from(result.decision == Decision::Add);
                summary.messages_archived += usize::from(result.decision == Decision::Archive);
            }
            match result.decision {
                Decision::Add => {
                    summary.imported += 1;
                    *summary
                        .imported_by_category
                        .entry(row.item.category.clone())
                        .or_default() += 1;
                    summary.life_knowledge +=
                        usize::from(row.item.metadata["life_knowledge"] == true);
                }
                Decision::Archive if row.item.persona.is_none() => {
                    summary.archived += 1;
                    let data = &row.item.metadata;
                    let reason = if data["duplicate_of"].is_string() {
                        "duplicate_learning"
                    } else if data["archived"] == 1 || data["archived"] == true {
                        "already_archived"
                    } else if row.item.category == "legacy-jargon"
                        && (data["is_jargon"] == 0 || data["is_jargon"] == false)
                    {
                        "not_jargon"
                    } else {
                        "source_only"
                    };
                    *summary
                        .archived_by_reason
                        .entry(reason.to_owned())
                        .or_default() += 1;
                    summary.pending_review += usize::from(row.item.status == Status::PendingReview);
                }
                Decision::Archive => {}
                _ => {
                    summary.skipped += 1;
                    *summary
                        .skipped_by_reason
                        .entry("conflict_or_duplicate".into())
                        .or_default() += 1;
                    count_skipped(&row.item.category);
                }
            }
        }
        Ok(summary)
    }
}

#[cfg(test)]
mod tests;
