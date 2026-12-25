//! Operator-confirmed offline continuity for a sealed MaiBot instance.
use super::{BTreeMap, BTreeSet, Error, Intake, Result, bad, inspect_file, transfer};
use aionema_life::{BirthProfile, LifeId, Scope};
use aionema_runtime::{
    Clock, Gate,
    store::{
        Ledger,
        archive::{Decision, IdentityMode, ItemResult, Lineage, digest},
        continuity::{Advance, Registration},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const REVIEW_MS: i64 = 15 * 60 * 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declaration {
    pub deployment: String,
    pub source_id: String,
    /// The local operator asserts their identity and how they identified the source.
    pub operator: String,
    pub evidence: String,
    /// A non-decreasing operator-attested version of the sealed source snapshot.
    pub watermark: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    /// Display name selected when the stable source is first registered.
    pub name: Option<String>,
    #[serde(default)]
    pub routes: BTreeMap<String, transfer::Route>,
    pub only: Option<BTreeSet<String>>,
    #[serde(default)]
    pub exclude: BTreeSet<String>,
}

#[derive(Serialize)]
pub struct Report {
    pub life: Option<LifeId>,
    pub new_registration: bool,
    pub source_key: String,
    pub data_directory: PathBuf,
    pub ledger: PathBuf,
    pub registration: Registration,
    pub advance: Advance,
    pub previous_watermark: Option<u64>,
    pub receipt: String,
    pub expires_at_ms: i64,
    pub results: Vec<ItemResult>,
    pub omitted: Vec<transfer::Omitted>,
    pub blocked: bool,
    pub replayed: bool,
    pub isolated_replay: bool,
}

struct Request {
    root: PathBuf,
    source_path: String,
    key: String,
    intake: Intake,
    snapshot_sha256: String,
    registration: Registration,
    watermark: u64,
    mapping: Mapping,
}

fn validate_declaration(declaration: &Declaration) -> Result<()> {
    for (value, limit) in [
        (&declaration.deployment, 256),
        (&declaration.source_id, 256),
        (&declaration.operator, 160),
        (&declaration.evidence, 1024),
    ] {
        if value.is_empty()
            || value.len() > limit
            || value.trim() != value
            || value.chars().any(char::is_control)
        {
            return Err(bad(
                "supply a deployment, stable source ID, operator and evidence",
            ));
        }
    }
    Ok(())
}

fn selected_scopes(items: &[aionema_memory::archive::Placed]) -> Result<Vec<Scope>> {
    let mut scopes = BTreeMap::new();
    for row in items {
        scopes.insert(serde_json::to_string(&row.scope)?, row.scope.clone());
    }
    Ok(scopes.into_values().collect())
}

fn snapshot_digest(source: &Intake) -> Result<String> {
    let database = &source.source.manifest["database"];
    let sha256 = database["sha256"]
        .as_str()
        .filter(|_| database["snapshot"] == "sealed")
        .ok_or_else(|| bad("continuity requires a sealed MaiBot instance directory or backup ZIP with its primary database"))?;
    let records: BTreeMap<_, _> = source
        .entries
        .iter()
        .map(|entry| (&entry.item.key, entry))
        .collect();
    // Both adapters identify the primary database and its supported records. Outer ZIP
    // metadata may differ while the source snapshot and its authorized payload stay equal.
    Ok(digest(&(
        "maibot-continuity-snapshot-v1",
        sha256,
        records,
        source.media_ids(),
    ))?)
}

impl Request {
    fn data_directory(&self) -> PathBuf {
        self.root.join(&self.key)
    }

    fn ledger_path(&self) -> PathBuf {
        self.data_directory().join("life.db")
    }

    fn open_staging(&self, path: &Path, clock: &impl Clock) -> Result<(Ledger, bool)> {
        let official = self.ledger_path();
        validate_private_directory(&self.data_directory())?;
        if regular_ledger_exists(&official)? {
            transfer::consistent_copy(&official, path)?;
            return Ok((Ledger::open(path)?, false));
        }
        let name = self
            .mapping
            .name
            .clone()
            .ok_or_else(|| bad("first registration requires a name in the mapping"))?;
        let profile = BirthProfile {
            name,
            source: format!("maibot-continuity/{}", self.key),
            grants: Vec::new(),
        };
        Ok((
            Ledger::create_shadow(
                path,
                profile,
                clock,
                Gate::Relevant,
                self.registration.clone(),
            )?,
            true,
        ))
    }

    fn run(&self, confirmation: Option<&str>, clock: &impl Clock) -> Result<Report> {
        let stage = tempfile::tempdir()?;
        let stage_path = stage.path().join("life.db");
        let (mut staged, first) = self.open_staging(&stage_path, clock)?;
        let status = staged
            .continuity_status()?
            .ok_or_else(|| bad("custody ledger has no continuity registration"))?;
        let snapshot = staged.snapshot()?;
        if status.registration.source_key()? != self.key
            || status.life != snapshot.birth().life_id
            || !snapshot.is_shadow()
        {
            return Err(bad("custody ledger belongs to a different source"));
        }
        if self
            .mapping
            .name
            .as_ref()
            .is_some_and(|name| name != &snapshot.birth().profile.name)
        {
            return Err(bad("registered life has a different display name"));
        }
        let life = snapshot.birth().life_id;
        let revision = snapshot.revision();
        let mapping = transfer::Mapping {
            life,
            namespace: self.key.clone(),
            routes: self.mapping.routes.clone(),
            only: self.mapping.only.clone(),
            exclude: self.mapping.exclude.clone(),
            birth_persona: None,
        };
        let transfer::Prepared {
            mut batch, omitted, ..
        } = transfer::prepare(&self.intake, &mapping)?;
        // The isolated continuity experiment models what the original instance
        // received. Its receipt audit is independent of normal chat imports.
        for row in &mut batch.items {
            if row.item.category == "legacy-message"
                && row.item.metadata["receipt_evidence"] != "received"
                && row.item.status == aionema_memory::archive::Status::Active
            {
                row.item.status = aionema_memory::archive::Status::PendingReview;
                if let Some(fields) = row.item.metadata.as_object_mut() {
                    fields.remove("imported_history");
                }
            }
        }
        batch.lineage = Some(Lineage {
            mode: IdentityMode::Continue,
            source: self.key.clone(),
        });
        // The confirmation of a first registration is independent of the random ID
        // issued to its temporary ledger. The inner receipt still verifies that ledger.
        batch.selection = digest(&(&self.mapping, &omitted))?;
        let advance = Advance {
            watermark: self.watermark,
            source_sha256: self.intake.source.sha256.clone(),
            snapshot_sha256: self.snapshot_sha256.clone(),
            source_path: self.source_path.clone(),
            operator: self.registration.operator.clone(),
            evidence: self.registration.evidence.clone(),
            new_scopes: selected_scopes(&batch.items)?
                .into_iter()
                .filter(|scope| !snapshot.grants().iter().any(|grant| &grant.scope == scope))
                .collect(),
        };
        let preview = staged.preview_continuity(revision, &advance, &batch)?;
        let blocked = preview.results.iter().any(|result| {
            matches!(
                result.decision,
                Decision::Conflict | Decision::MissingEvidence
            )
        });
        if !blocked {
            staged.apply_continuity_streamed(
                revision,
                &advance,
                &batch,
                &mut |id| self.intake.load_image(id),
                &preview.receipt,
                clock,
            )?;
        }
        drop(staged);

        let at = clock.now();
        let (issued, supplied) = match confirmation {
            Some(value) => {
                let (timestamp, receipt) = value.split_once('.').ok_or_else(stale)?;
                let issued = timestamp.parse::<i64>().map_err(|_| stale())?;
                if issued > at || at.saturating_sub(issued) > REVIEW_MS {
                    return Err(stale());
                }
                (issued, Some(receipt))
            }
            None => (at, None),
        };
        let previous_watermark = status.latest.as_ref().map(|value| value.watermark);
        let receipt = digest(&(
            "aionema-offline-continuity-review-v1",
            issued,
            &self.root,
            &status.registration,
            (!first).then_some((life, revision, &status.latest)),
            &advance,
            &preview.batch_sha256,
            &preview.results,
        ))?;
        let impact = match supplied {
            Some(supplied) if supplied != receipt => return Err(stale()),
            Some(_) if blocked => {
                return Err(bad("continuity review contains unresolved conflicts"));
            }
            Some(_) if first => {
                self.publish(&stage_path)?;
                preview
            }
            Some(_) => {
                // Native revision and receipt checks run again in the authority's transaction.
                let path = self.ledger_path();
                if !regular_ledger_exists(&path)? {
                    return Err(stale());
                }
                let mut native = Ledger::open(path)?;
                native.apply_continuity_streamed(
                    revision,
                    &advance,
                    &batch,
                    &mut |id| self.intake.load_image(id),
                    &preview.receipt,
                    clock,
                )?
            }
            None => preview,
        };
        Ok(Report {
            life: (!first || supplied.is_some()).then_some(life),
            new_registration: first,
            source_key: self.key.clone(),
            data_directory: self.data_directory(),
            ledger: self.ledger_path(),
            registration: status.registration,
            advance,
            previous_watermark,
            receipt: format!("{issued}.{receipt}"),
            expires_at_ms: issued.saturating_add(REVIEW_MS),
            results: impact.results,
            omitted,
            blocked,
            replayed: impact.replayed,
            isolated_replay: confirmation.is_none() && !blocked,
        })
    }

    fn publish(&self, stage: &Path) -> Result<()> {
        let data = self.data_directory();
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&data) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        validate_private_directory(&data)?;
        let temporary = tempfile::NamedTempFile::new_in(&data)?;
        transfer::consistent_copy(stage, temporary.path())?;
        // Publish a standalone main file, without any staged SQLite sidecars.
        let copy = rusqlite::Connection::open(temporary.path())?;
        let journal: String = copy.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
        if journal != "delete" {
            return Err(bad("could not seal the staging database"));
        }
        drop(copy);
        temporary.as_file().sync_all()?;
        temporary
            .persist_noclobber(self.ledger_path())
            .map_err(|error| match error.error.kind() {
                ErrorKind::AlreadyExists => stale(),
                _ => Error::Io(error.error),
            })?;
        #[cfg(unix)]
        {
            fs::File::open(&data)?.sync_all()?;
            fs::File::open(&self.root)?.sync_all()?;
        }
        Ok(())
    }
}

fn validate_private_directory(path: &Path) -> Result<()> {
    let directory = match fs::symlink_metadata(path) {
        Ok(directory) => directory,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !directory.is_dir() {
        return Err(bad("custody must use a real per-source directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if directory.permissions().mode() & 0o077 != 0 {
            return Err(bad("per-source custody directory must be private"));
        }
    }
    Ok(())
}

fn regular_ledger_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(bad("custody ledger must be a regular file")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn stale() -> Error {
    bad("continuity review is stale or expired; run continuity-plan again")
}

pub fn run(
    custody: &Path,
    source: &Path,
    declaration: Declaration,
    mapping: Mapping,
    confirmation: Option<&str>,
    clock: &impl Clock,
) -> Result<Report> {
    validate_declaration(&declaration)?;
    let root = custody.canonicalize()?;
    if !root.is_dir() {
        return Err(bad("custody must be an existing local directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if root.metadata()?.permissions().mode() & 0o022 != 0 {
            return Err(bad("custody must be writable only by its owner"));
        }
    }
    if source.symlink_metadata()?.file_type().is_symlink() {
        return Err(bad("continuity requires an unlinked source artifact"));
    }
    let source_path = source.canonicalize()?;
    if source_path.is_dir() && root.starts_with(&source_path) {
        return Err(bad("custody must be outside the sealed source directory"));
    }
    let intake = inspect_file(&source_path)?;
    let source_path = source_path
        .into_os_string()
        .into_string()
        .map_err(|_| bad("source path is not UTF-8"))?;
    let registration = Registration {
        deployment: declaration.deployment,
        source_id: declaration.source_id,
        operator: declaration.operator,
        evidence: declaration.evidence,
        initial_sha256: intake.source.sha256.clone(),
    };
    let request = Request {
        key: registration.source_key()?,
        snapshot_sha256: snapshot_digest(&intake)?,
        source_path,
        intake,
        root,
        registration,
        watermark: declaration.watermark,
        mapping,
    };
    request.run(confirmation, clock)
}
