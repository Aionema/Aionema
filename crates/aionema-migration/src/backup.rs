//! Inspect a WebUI archive without restoring an installation or opening its credentials and plugins.
use super::*;
use crate::{bundle::string, portable_zip::Archive};

const PARTS: [&str; 4] = ["config", "data", "plugins", "logs"];
const MEDIA_LIMIT: u64 = 8 * 1024 * 1024;
pub(super) const WAL: &str = "data/MaiBot.db-wal";
pub(super) const ROLLBACK: &str = "data/MaiBot.db-journal";
const JOURNALS: [&str; 2] = [WAL, ROLLBACK];
fn open_journal() -> Error {
    bad(
        "unsealed MaiBot database: stop the writer, checkpoint and export a complete offline snapshot",
    )
}

pub(super) fn append(
    out: &mut Intake,
    keys: &mut BTreeSet<String>,
    child: Intake,
    name: &str,
) -> Result<()> {
    for mut e in child.entries {
        if !keys.insert(e.item.key.clone()) {
            return Err(bad(
                "overlapping backup inputs; inspect the constituent files separately",
            ));
        }
        // Instance row identity and revision fingerprints are independent of their container.
        if name != instance::DATABASE {
            if e.item.metadata.is_null() {
                e.item.metadata = json!({});
            }
            e.item.metadata["backup_member"] = json!({"path":name,"sha256":child.source.sha256});
        }
        out.entries.push(e);
    }
    out.images.extend(child.images);
    out.source.notes.extend(child.source.notes);
    out.source.components.push(name.into());
    Ok(())
}

type Parts = BTreeMap<String, (u64, u64)>;

pub(super) fn inventory(members: &BTreeMap<String, u64>, manifest: &Value) -> Result<Parts> {
    if manifest["format_version"] != 1 {
        return Err(bad("unsupported WebUI backup version"));
    }
    let included: Vec<String> = serde_json::from_value(manifest["included"].clone())
        .map_err(|_| bad("invalid backup parts"))?;
    let mut parts: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for p in &included {
        if !PARTS.contains(&p.as_str()) || parts.insert(p.clone(), (0, 0)).is_some() {
            return Err(bad("invalid or duplicate backup part"));
        }
    }
    if members.get(ROLLBACK).is_some_and(|size| *size > 0)
        || (members.get(WAL).is_some_and(|size| *size > 0)
            && !members.contains_key(instance::DATABASE))
    {
        return Err(open_journal());
    }
    for (name, size) in members {
        if name == "manifest.json" {
            continue;
        }
        let (part, _) = name
            .split_once('/')
            .ok_or_else(|| bad("unexpected top-level backup file"))?;
        let stats = parts
            .get_mut(part)
            .ok_or_else(|| bad("undeclared backup part"))?;
        stats.0 = stats.0.checked_add(1).ok_or(Error::Zip)?;
        stats.1 = stats.1.checked_add(*size).ok_or(Error::Zip)?;
    }
    for (p, (count, bytes)) in &parts {
        if manifest["parts"][p]["file_count"].as_u64() != Some(*count)
            || manifest["parts"][p]["total_bytes"].as_u64() != Some(*bytes)
        {
            return Err(bad("backup part sizes disagree with manifest"));
        }
    }
    Ok(parts)
}

pub(super) fn scan(
    archive: Archive<'_>,
    hash: String,
    manifest: &Value,
    max_rows: usize,
) -> Result<Intake> {
    scan_parts(archive, hash, manifest, max_rows, true)
}

fn scan_parts(
    mut archive: Archive<'_>,
    hash: String,
    manifest: &Value,
    max_rows: usize,
    include_exchanges: bool,
) -> Result<Intake> {
    // Only the file-backed WebUI reader replays WAL frames. Never let the
    // buffered adapters interpret an uncheckpointed main file on its own.
    for name in JOURNALS {
        if let Some(size) = archive.members.get(name) {
            if *size != 0 {
                return Err(open_journal());
            }
            archive.read(name, 0)?;
        }
    }
    let parts = inventory(&archive.members, manifest)?;
    let included = &manifest["included"];
    let mut out = Intake::new(hash, "maibot-data-archive", 1);
    let mut keys = BTreeSet::new();
    let mut resources = BTreeSet::new();
    let mut db_hash = None;
    if archive.members.contains_key(instance::DATABASE) {
        let db = archive.read(instance::DATABASE, crate::portable_zip::MAX_MEMBER)?;
        let current = manifest["maibot_version"]
            .as_str()
            .is_some_and(|v| matches!(v, "1.4.9" | "v1.4.9"));
        let child = instance::scan(&db, current, max_rows, |name| {
            if !archive.members.contains_key(name) {
                return Ok(None);
            }
            resources.insert(name.to_owned());
            archive.read(name, MEDIA_LIMIT).map(Some)
        })?;
        db_hash = Some(child.source.sha256.clone());
        append(&mut out, &mut keys, child, instance::DATABASE)?;
    }
    if db_hash.is_none() {
        out.note("primary_database_not_supplied", instance::DATABASE);
    }
    let mut skipped = BTreeMap::<String, usize>::new();
    for name in archive.members.keys().cloned().collect::<Vec<_>>() {
        if name == "manifest.json" {
            continue;
        }
        let (part, relative) = name
            .split_once('/')
            .ok_or_else(|| bad("unexpected top-level backup file"))?;
        if name == instance::DATABASE || resources.contains(&name) || !include_exchanges {
            continue;
        }
        let kind = if name == "config/bot_config.toml" {
            Some("persona")
        } else if part == "data" && relative.ends_with(".amembundle") {
            Some("bundle")
        } else {
            None
        };
        let Some(kind) = kind else {
            let group = match part {
                "plugins" => "plugins",
                "logs" => "logs",
                "config" => "other_config",
                _ if relative.ends_with(".db")
                    || relative.ends_with(".sqlite")
                    || relative.ends_with("-wal") =>
                {
                    "database_or_journal"
                }
                _ => "other_data",
            };
            *skipped.entry(group.into()).or_default() += 1;
            continue;
        };
        let bytes = archive.read(
            &name,
            if kind == "persona" {
                32 * 1024 * 1024
            } else {
                crate::portable_zip::MAX_MEMBER
            },
        )?;
        let child = if kind == "bundle" {
            let mut nested = Archive::open(&bytes)?;
            let child_manifest: Value =
                serde_json::from_slice(&nested.read("manifest.json", 2 * 1024 * 1024)?)?;
            if child_manifest["format"] != "a-memorix-memory-bundle" {
                return Err(bad("nested file is not a memory bundle"));
            }
            drop(nested);
            crate::bundle::scan(&bytes, sha(&bytes))?
        } else {
            crate::inspect("bot_config.toml", &bytes)?
        };
        append(&mut out, &mut keys, child, &name)?;
    }
    for (part, n) in skipped {
        out.note("inventory_only", &format!("{part} ({n})"));
    }
    out.source.manifest = json!({"maibot_version":string(manifest,"maibot_version"),"included":included,"inventory":parts,"created_at":manifest["created_at"]});
    if let Some(h) = db_hash {
        out.source.manifest["database"] =
            json!({"path":instance::DATABASE,"sha256":h,"snapshot":"sealed"});
    }
    Ok(out)
}

// Only the primary database, selected configuration and referenced media are opened. Every
// component is checked before use, including intermediate directories and SQLite sidecars.
fn source_member(root: &Path, relative: &str) -> Result<Option<std::fs::Metadata>> {
    let mut path = root.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if meta.file_type().is_symlink() || parts.peek().is_some() && !meta.is_dir() {
            return Err(bad("linked or invalid path in offline instance"));
        }
        if parts.peek().is_none() {
            if !meta.is_file() {
                return Err(bad("instance member must be a regular file"));
            }
            return Ok(Some(meta));
        }
    }
    Err(bad("invalid instance member"))
}
pub(super) fn local_read(root: &Path, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    let Some(before) = source_member(root, name)? else {
        return Ok(None);
    };
    if before.len() > limit {
        return Err(bad("instance member exceeds its data-type limit"));
    }
    let file = std::fs::File::open(root.join(name))?;
    if !file.metadata()?.is_file() {
        return Err(bad("instance member must be a regular file"));
    }
    let value = read_bounded(file, limit)?;
    let after =
        source_member(root, name)?.ok_or_else(|| bad("instance changed during inspection"))?;
    if value.len() as u64 != before.len()
        || before.len() != after.len()
        || before.modified()? != after.modified()?
    {
        return Err(bad("instance changed during inspection"));
    }
    Ok(Some(value))
}
fn sealed(root: &Path) -> Result<()> {
    for name in JOURNALS {
        if source_member(root, name)?.is_some_and(|m| m.len() > 0) {
            return Err(open_journal());
        }
    }
    Ok(())
}
fn copy_database(root: &Path, mut sink: impl std::io::Write) -> Result<String> {
    use sha2::{Digest, Sha256};
    let size = source_member(root, instance::DATABASE)?
        .ok_or_else(|| bad("instance is missing data/MaiBot.db"))?
        .len();
    let mut file = std::fs::File::open(root.join(instance::DATABASE))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let mut bytes = 0u64;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes = bytes
            .checked_add(n as u64)
            .ok_or_else(|| bad("instance changed during inspection"))?;
        if bytes > size {
            return Err(bad("instance changed during inspection"));
        }
        hash.update(&buffer[..n]);
        sink.write_all(&buffer[..n])?;
    }
    if bytes != size {
        return Err(bad("instance changed during inspection"));
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn directory(root: &Path) -> Result<Intake> {
    if std::fs::symlink_metadata(root)?.file_type().is_symlink() {
        return Err(bad("linked instance directory"));
    }
    sealed(root)?;
    let dir = birth::private_dir()?;
    let mut hashes = BTreeMap::new();
    let db_hash = copy_database(
        root,
        std::fs::File::create_new(dir.path().join("snapshot.db"))?,
    )?;
    hashes.insert(instance::DATABASE.to_owned(), db_hash.clone());
    let (mut out, _) = instance::scan_private(dir, db_hash.clone(), true, usize::MAX)?;
    out.source.format = "maibot-instance-directory".into();
    out.source.components.push(instance::DATABASE.into());
    let name = "config/bot_config.toml";
    if let Some(config) = local_read(root, name, 32 * 1024 * 1024)? {
        hashes.insert(name.into(), sha(&config));
        out.entries.extend(exchange::birth_config(&config).1);
        out.source.components.push(name.into());
    }
    birth::media::stage(
        birth::media::Files::Directory(root, &mut hashes),
        &mut out,
        &mut birth::Summary::default(),
        &mut |_, _, _| {},
    )?;
    sealed(root)?;
    if copy_database(root, std::io::sink())? != db_hash {
        return Err(bad("instance changed during inspection"));
    }
    sealed(root)?;
    out.source.sha256 = sha(&serde_json::to_vec(&hashes)?);
    out.source.manifest["database"] =
        json!({"path":instance::DATABASE,"sha256":db_hash,"snapshot":"sealed"});
    out.source.manifest["component_digests"] = json!(hashes);
    out.note("directory_coverage","primary SQLite database, selected persona and referenced image files; other paths are outside this adapter");
    Ok(out)
}
