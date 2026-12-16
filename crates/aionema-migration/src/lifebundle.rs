//! Portable native life archives. ZIP members are verified inputs, never output paths.
//! Both versions contain two compact JSON documents in the native serializer's field order.
//! An optional v2 personality replay index belongs to the validated life payload.
//! SHA-256 checks internal consistency. The file is neither encrypted nor authenticated.
use super::{Result, bad, portable_zip, read_bounded, sha};
use aionema_life::LifeId;
use aionema_runtime::store::{
    Ledger, Lifecycle, StoreError,
    archive::digest,
    life_archive::{ArchiveInfo, NativeArchive, RestoreStatus, ValidatedArchive},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Cursor, ErrorKind, Write},
    path::{Path, PathBuf},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const FORMAT: &str = "aionema-lifebundle";
const PROFILE: &str = "life-continuation";
const MANIFEST: &str = "manifest.json";
const PAYLOAD: &str = "life.json";
pub const MAX_MANIFEST: u64 = 512 * 1024;
pub const MAX_PAYLOAD: u64 = portable_zip::MAX_MEMBER;
pub const MAX_BUNDLE_BYTES: u64 = MAX_PAYLOAD + 2 * MAX_MANIFEST;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Members {
    #[serde(rename = "life.json")]
    pub life: Member,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub version: u16,
    pub profile: String,
    pub archive: ArchiveInfo,
    pub members: Members,
}

impl Manifest {
    fn check_profile(&self) -> Result<()> {
        let rooms = self.archive.counts.get("personality_rooms").copied();
        if self.format != FORMAT
            || self.profile != PROFILE
            || !matches!(
                (
                    self.version,
                    rooms,
                    self.archive.counts.get("identity_updates").copied()
                ),
                (1, None, None)
                    | (2, Some(1..), None)
                    | (3, None, Some(0))
                    | (3, Some(1..), Some(_))
            )
        {
            return Err(bad(
                "unsupported native life archive format, version or profile",
            ));
        }
        Ok(())
    }

    /// Total uncompressed bytes in the two canonical JSON members.
    pub fn expanded_size(&self) -> Result<u64> {
        self.members
            .life
            .size
            .checked_add(serde_json::to_vec(self)?.len() as u64)
            .ok_or_else(|| bad("native life archive size overflow"))
    }
}

/// Validated input retained while a host selects the destination for this identity.
pub struct ValidatedBundle {
    manifest: Manifest,
    archive: ValidatedArchive,
}

impl ValidatedBundle {
    pub fn life(&self) -> LifeId {
        self.manifest.archive.life
    }

    /// Install the exact snapshot inspected by the caller, without reopening the input.
    pub fn install(self, data: &Path) -> Result<RestoreReport> {
        restore_decoded(self.manifest, &self.archive, data)
    }
}

#[derive(Debug, Serialize)]
pub struct RestoreReport {
    /// Top-level state describes the destination after the operation.
    pub life: LifeId,
    pub revision: i64,
    pub committed_at: i64,
    pub lifecycle: Lifecycle,
    pub shadow: bool,
    /// True only when this operation installed a new native ledger.
    pub restored: bool,
    pub disposition: Disposition,
    pub data_directory: PathBuf,
    pub ledger: PathBuf,
    /// The incoming file's summary. A preserved destination can have a different revision.
    pub manifest: Manifest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Restored,
    Advanced,
    Preserved,
}

impl From<RestoreStatus> for Disposition {
    fn from(status: RestoreStatus) -> Self {
        match status {
            RestoreStatus::Restored => Self::Restored,
            RestoreStatus::Advanced => Self::Advanced,
            RestoreStatus::AlreadyPresent | RestoreStatus::KeptLocal => Self::Preserved,
        }
    }
}

/// Encode a single consistent read and return the manifest alongside its ZIP bytes.
pub fn encode(ledger: &Path) -> Result<(Manifest, Vec<u8>)> {
    encode_archive(Ledger::open_read_only(ledger)?.export_life_archive()?)
}

/// Include the eligible personality replay index. Any identity ledger requires v3.
pub fn encode_with_personality(ledger: &Path) -> Result<(Manifest, Vec<u8>)> {
    encode_archive(Ledger::open_read_only(ledger)?.export_life_archive_with_personality()?)
}

fn encode_archive(archive: NativeArchive) -> Result<(Manifest, Vec<u8>)> {
    let payload = serde_json::to_vec(&archive)?;
    if payload.len() as u64 > MAX_PAYLOAD {
        return Err(bad("native life payload exceeds 256 MiB"));
    }
    let manifest = Manifest {
        format: FORMAT.into(),
        version: archive.version(),
        profile: PROFILE.into(),
        archive: archive.info()?,
        members: Members {
            life: Member {
                size: payload.len() as u64,
                sha256: sha(&payload),
            },
        },
    };
    manifest.check_profile()?;
    let metadata = serde_json::to_vec(&manifest)?;
    if metadata.len() as u64 > MAX_MANIFEST {
        return Err(bad("native life manifest exceeds 512 KiB"));
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file(MANIFEST, opts)?;
    zip.write_all(&metadata)?;
    zip.start_file(PAYLOAD, opts)?;
    zip.write_all(&payload)?;
    let bytes = zip.finish()?.into_inner();
    if bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err(bad("native life bundle exceeds the archive size limit"));
    }
    Ok((manifest, bytes))
}

/// Check the container, expansion budget and native snapshot before choosing a destination.
pub fn open_bounded(bytes: &[u8], max_expanded: u64) -> Result<ValidatedBundle> {
    if bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err(bad("native life bundle exceeds the archive size limit"));
    }
    let mut zip = portable_zip::Archive::open_native(bytes)?;
    if zip.members.values().sum::<u64>() > max_expanded {
        return Err(bad("native life archive exceeds the expanded size limit"));
    }
    let metadata = zip.read(MANIFEST, MAX_MANIFEST)?;
    let manifest: Manifest = serde_json::from_slice(&metadata)?;
    manifest.check_profile()?;
    let member = &manifest.members.life;
    if zip.members.get(PAYLOAD) != Some(&member.size) {
        return Err(bad("native life payload size differs from its manifest"));
    }
    let payload = zip.read(PAYLOAD, MAX_PAYLOAD)?;
    if sha(&payload) != member.sha256 {
        return Err(bad(
            "native life payload checksum differs from its manifest",
        ));
    }
    let archive: NativeArchive = serde_json::from_slice(&payload)?;
    drop(payload);
    if archive.version() != manifest.version {
        return Err(bad("native life payload version differs from its manifest"));
    }
    // Re-serialize into a streaming digest to reject ignored fields and duplicate map
    // keys without allocating another copy of a potentially large archive.
    if digest(&archive)? != member.sha256 {
        return Err(bad("non-canonical native life payload"));
    }
    let (info, archive) = archive.validated()?;
    if info != manifest.archive {
        return Err(bad(
            "native life identity or summary differs from its manifest",
        ));
    }
    if serde_json::to_vec(&manifest)? != metadata {
        return Err(bad("non-canonical native life manifest"));
    }
    Ok(ValidatedBundle { manifest, archive })
}

/// Export one consistent native snapshot, excluding machine-local credentials and live handles.
pub fn export_bytes(ledger: &Path) -> Result<Vec<u8>> {
    Ok(encode(ledger)?.1)
}

/// Export a new private file. Existing archives are left intact.
pub fn export_file(ledger: &Path, output: &Path) -> Result<Manifest> {
    persist(output, encode(ledger)?)
}

/// Export one new private file with personality replay explicitly requested.
pub fn export_file_with_personality(ledger: &Path, output: &Path) -> Result<Manifest> {
    persist(output, encode_with_personality(ledger)?)
}

fn persist(output: &Path, (manifest, bytes): (Manifest, Vec<u8>)) -> Result<Manifest> {
    let dir = parent_dir(output);
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(output).map_err(|e| {
        if e.error.kind() == ErrorKind::AlreadyExists {
            bad("archive output already exists")
        } else {
            e.error.into()
        }
    })?;
    sync_directory(dir)?;
    Ok(manifest)
}

/// Validate the container and native archive without installing a ledger.
pub fn inspect_bytes(bytes: &[u8]) -> Result<Manifest> {
    inspect_bytes_bounded(bytes, MAX_PAYLOAD + MAX_MANIFEST)
}

/// Apply a caller-supplied bound to the sum of expanded ZIP member sizes.
pub fn inspect_bytes_bounded(bytes: &[u8], max_expanded: u64) -> Result<Manifest> {
    Ok(open_bounded(bytes, max_expanded)?.manifest)
}

pub fn inspect_file(path: &Path) -> Result<Manifest> {
    inspect_bytes(&read_file(path)?)
}

/// Validate and install the archive in one operation. A proven successor may advance a pristine copy.
pub fn restore_bytes(bytes: &[u8], data: &Path) -> Result<RestoreReport> {
    restore_bytes_bounded(bytes, data, MAX_PAYLOAD + MAX_MANIFEST)
}

/// Validate the same expanded size limit at the installation boundary.
pub fn restore_bytes_bounded(
    bytes: &[u8],
    data: &Path,
    max_expanded: u64,
) -> Result<RestoreReport> {
    open_bounded(bytes, max_expanded)?.install(data)
}

fn restore_decoded(
    manifest: Manifest,
    archive: &ValidatedArchive,
    data: &Path,
) -> Result<RestoreReport> {
    prepare_directory(data)?;
    let data_directory = data.canonicalize()?;
    let ledger = data_directory.join("life.db");
    let disposition = if existing_life(&ledger, manifest.archive.life)? {
        archive.restore(&ledger)?.into()
    } else {
        restore_new(&data_directory, &ledger, archive, manifest.archive.life)?
    };
    let installed = Ledger::open_read_only(&ledger)?.snapshot()?;
    if installed.birth().life_id != manifest.archive.life {
        return Err(bad("destination already belongs to a different life"));
    }
    Ok(RestoreReport {
        life: installed.birth().life_id,
        revision: installed.revision(),
        committed_at: installed.committed_at(),
        lifecycle: installed.lifecycle(),
        shadow: installed.is_shadow(),
        restored: disposition == Disposition::Restored,
        disposition,
        data_directory,
        ledger,
        manifest,
    })
}

pub fn restore_file(path: &Path, data: &Path) -> Result<RestoreReport> {
    restore_bytes(&read_file(path)?, data)
}

/// Choose a local default from the validated identity and install the archive in one operation.
pub fn restore_file_default(path: &Path) -> Result<RestoreReport> {
    let bundle = open_bounded(&read_file(path)?, MAX_PAYLOAD + MAX_MANIFEST)?;
    let root = std::env::current_dir()?.join("aionema-restored");
    prepare_directory(&root)?;
    let data = root.join(bundle.life().to_string());
    bundle.install(&data)
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    let metadata = path.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_BUNDLE_BYTES {
        return Err(bad(
            "expected a regular native life archive within the size limit",
        ));
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(bad("expected a regular native life archive"));
    }
    read_bounded(file, MAX_BUNDLE_BYTES)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn prepare_directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    let directory = fs::symlink_metadata(path)?;
    if !directory.is_dir() {
        return Err(bad("native life destination must be a real data directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if directory.permissions().mode() & 0o022 != 0 {
            return Err(bad(
                "life data directory must be writable only by its owner",
            ));
        }
    }
    Ok(())
}

/// Check the ledger and its SQLite sidecars before opening a local restoration.
pub fn checked_ledger_path(ledger: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(ledger) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Err(bad("existing destination ledger must be a regular file"));
    }
    for suffix in ["life.db-journal", "life.db-wal", "life.db-shm"] {
        match fs::symlink_metadata(ledger.with_file_name(suffix)) {
            Ok(meta) if !meta.is_file() => {
                return Err(bad("existing database sidecar must be a regular file"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

fn existing_life(ledger: &Path, expected: LifeId) -> Result<bool> {
    if !checked_ledger_path(ledger)? {
        return Ok(false);
    }
    let db = match Ledger::open_read_only(ledger) {
        // A crash mid-transaction can leave a hot journal. SQLite must complete
        // its own rollback before even a read-only identity check can succeed.
        Err(StoreError::Sql(rusqlite::Error::SqliteFailure(code, _)))
            if matches!(
                code.extended_code,
                rusqlite::ffi::SQLITE_READONLY_ROLLBACK | rusqlite::ffi::SQLITE_READONLY_RECOVERY
            ) =>
        {
            use rusqlite::OpenFlags;
            let recovery = rusqlite::Connection::open_with_flags(
                ledger,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            recovery.query_row("PRAGMA user_version", [], |_| Ok(()))?;
            drop(recovery);
            Ledger::open_read_only(ledger)?
        }
        result => result?,
    };
    let snapshot = db.snapshot()?;
    if snapshot.birth().life_id != expected {
        return Err(bad("destination already belongs to a different life"));
    }
    Ok(true)
}

fn restore_new(
    dir: &Path,
    ledger: &Path,
    archive: &ValidatedArchive,
    expected: LifeId,
) -> Result<Disposition> {
    for member in [
        "life.db-wal",
        "life.db-shm",
        "life.db-journal",
        "console.db",
        "console.db-wal",
        "console.db-shm",
        "console.db-journal",
    ] {
        match fs::symlink_metadata(dir.join(member)) {
            Ok(_) if existing_life(ledger, expected)? => {
                return Ok(archive.restore(ledger)?.into());
            }
            Ok(_) => return Err(bad("destination contains settings or an unfinished ledger")),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    let temporary = tempfile::NamedTempFile::new_in(dir)?;
    if !matches!(archive.restore(temporary.path())?, RestoreStatus::Restored) {
        return Err(bad(
            "native life restore did not install the empty staging ledger",
        ));
    }
    // Close the restored database as a standalone main file before the atomic publish.
    let copy = rusqlite::Connection::open(temporary.path())?;
    let journal: String = copy.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
    if journal != "delete" {
        return Err(bad("could not seal the restored native ledger"));
    }
    drop(copy);
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(ledger) {
        Ok(_) => {
            sync_directory(dir)?;
            sync_directory(parent_dir(dir))?;
            Ok(Disposition::Restored)
        }
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
            if existing_life(ledger, expected)? {
                Ok(archive.restore(ledger)?.into())
            } else {
                Err(error.error.into())
            }
        }
        Err(error) => Err(error.error.into()),
    }
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
