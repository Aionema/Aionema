//! A private resumable staging tree. Only the final publication makes a model visible.
use super::{Asset, Checked, Failure, Pins};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

const MARKER: &str = ".aionema-hub-v1";
const LOCK: &str = ".aionema-hub.lock";

fn inspect(path: &Path) -> Checked<Option<Metadata>> {
    let m = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Failure::Storage),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes junctions and other reparse points, even when reported as directories.
        if m.file_attributes() & 0x400 != 0 {
            return Err(Failure::UnsafePath);
        }
    }
    if m.is_symlink() || !(m.is_file() || m.is_dir()) {
        return Err(Failure::UnsafePath);
    }
    Ok(Some(m))
}

#[cfg(unix)]
fn directory_fd(path: &Path) -> Checked<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::path::Component;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut fd = open("/", flags, Mode::empty()).map_err(|_| Failure::Storage)?;
    for part in path.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                fd = openat(&fd, name, flags, Mode::empty()).map_err(|_| Failure::UnsafePath)?;
            }
            _ => return Err(Failure::UnsafePath),
        }
    }
    Ok(fd)
}

fn mkdir(path: &Path) -> Checked<()> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, mkdirat};
        let parent = directory_fd(path.parent().ok_or(Failure::UnsafePath)?)?;
        mkdirat(
            parent,
            path.file_name().ok_or(Failure::UnsafePath)?,
            Mode::from_bits_truncate(0o700),
        )
        .map_err(|_| Failure::Storage)
    }
    #[cfg(not(unix))]
    fs::create_dir(path).map_err(|_| Failure::Storage)
}

fn directory(path: &Path, create: bool) -> Checked<bool> {
    match inspect(path)? {
        Some(m) if m.is_dir() => Ok(true),
        Some(_) => Err(Failure::UnsafePath),
        None if create => {
            if mkdir(path).is_err() && !directory(path, false)? {
                return Err(Failure::Storage);
            }
            Ok(true)
        }
        None => Ok(false),
    }
}

pub(super) fn models(data: &Path, create: bool) -> Checked<Option<PathBuf>> {
    let root = std::path::absolute(data).map_err(|_| Failure::UnsafePath)?;
    // macOS exposes these system aliases in paths returned by temp_dir().
    #[cfg(target_os = "macos")]
    let root = if root.starts_with("/var") || root.starts_with("/tmp") {
        Path::new("/private").join(root.strip_prefix("/").map_err(|_| Failure::UnsafePath)?)
    } else {
        root
    };
    if root
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Failure::UnsafePath);
    }
    let path = root.join("models");
    for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !directory(dir, create && dir == path)? {
            return Ok(None);
        }
    }
    Ok(Some(path))
}

fn create_file(path: &Path) -> Checked<File> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, openat};
        let parent = directory_fd(path.parent().ok_or(Failure::UnsafePath)?)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        openat(
            parent,
            path.file_name().ok_or(Failure::UnsafePath)?,
            flags,
            Mode::from_bits_truncate(0o600),
        )
        .map(File::from)
        .map_err(|_| Failure::Storage)
    }
    #[cfg(not(unix))]
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| Failure::Storage)
}

fn read_file(path: &Path) -> Checked<File> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, openat};
        let parent = directory_fd(path.parent().ok_or(Failure::UnsafePath)?)?;
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        File::from(
            openat(
                parent,
                path.file_name().ok_or(Failure::UnsafePath)?,
                flags,
                Mode::empty(),
            )
            .map_err(|_| Failure::UnsafePath)?,
        )
    };
    #[cfg(not(unix))]
    let file = {
        let mut opts = fs::OpenOptions::new();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        opts.open(path).map_err(|_| Failure::Storage)?
    };
    if !file.metadata().map_err(|_| Failure::Storage)?.is_file() {
        return Err(Failure::UnsafePath);
    }
    Ok(file)
}

// A private staging file is never consumed before the full tree is verified.
// On volumes without hard links, reserve a new name and sync it before unlinking.
#[cfg(any(test, not(any(target_os = "linux", target_vendor = "apple"))))]
fn copy_new(from: &Path, to: &Path) -> Checked<()> {
    let mut source = read_file(from)?;
    let mut destination = create_file(to)?;
    std::io::copy(&mut source, &mut destination)
        .and_then(|_| destination.sync_all())
        .map_err(|_| Failure::Storage)
}

#[cfg(test)]
#[test]
fn copy_fallback_never_replaces_an_existing_destination() {
    let temp = tempfile::tempdir().unwrap();
    let models = models(temp.path(), true).unwrap().unwrap();
    let input = models.join("source");
    let output = models.join("destination");
    fs::write(&input, b"verified").unwrap();
    copy_new(&input, &output).unwrap();
    fs::write(&input, b"later").unwrap();
    assert!(copy_new(&input, &output).is_err());
    assert_eq!(fs::read(output).unwrap(), b"verified");
    assert_eq!(fs::read(input).unwrap(), b"later");
}

fn move_new(from: &Path, to: &Path) -> Checked<()> {
    if inspect(to)?.is_some() {
        return Err(Failure::Conflict);
    }
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    {
        use rustix::fs::{RenameFlags, renameat_with};
        let src = directory_fd(from.parent().ok_or(Failure::UnsafePath)?)?;
        let dst = directory_fd(to.parent().ok_or(Failure::UnsafePath)?)?;
        renameat_with(
            src,
            from.file_name().ok_or(Failure::UnsafePath)?,
            dst,
            to.file_name().ok_or(Failure::UnsafePath)?,
            RenameFlags::NOREPLACE,
        )
        .map_err(|_| Failure::Storage)
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    {
        // Windows rename can replace a regular file. A hard-link insertion
        // fails atomically if another writer has claimed that name.
        if inspect(from)?.is_some_and(|meta| meta.is_file()) {
            if fs::hard_link(from, to).is_err() {
                copy_new(from, to)?;
            }
            fs::remove_file(from).map_err(|_| Failure::Storage)
        } else {
            fs::rename(from, to).map_err(|_| Failure::Storage)
        }
    }
}

/// A SQLite write reservation on an empty, dedicated file is released even after a crash.
/// This connection never executes DDL or writes application data.
pub(super) fn lock(models: &Path) -> Checked<Connection> {
    let path = models.join(LOCK);
    if inspect(&path)?.is_none() {
        let _ = create_file(&path);
    }
    if !inspect(&path)?.is_some_and(|m| m.is_file() && m.len() == 0) {
        return Err(Failure::Conflict);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        if inspect(&models.join(format!("{LOCK}{suffix}")))?.is_some() {
            return Err(Failure::Conflict);
        }
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| Failure::Storage)?;
    conn.busy_timeout(Duration::ZERO)
        .map_err(|_| Failure::Storage)?;
    conn.execute_batch("PRAGMA journal_mode=MEMORY; BEGIN IMMEDIATE")
        .map_err(|_| Failure::Busy)?;
    Ok(conn)
}

fn member(root: &Path, file: &Asset, create: bool) -> Checked<Option<PathBuf>> {
    let mut path = root.to_path_buf();
    for part in file.path.split('/') {
        if !directory(&path, create)? {
            return Ok(None);
        }
        path.push(part);
    }
    Ok(Some(path))
}

fn matches(path: &Path, file: &Asset) -> Checked<bool> {
    let Some(meta) = inspect(path)? else {
        return Ok(false);
    };
    if !meta.is_file() {
        return Err(Failure::UnsafePath);
    }
    if meta.len() != file.bytes {
        return Ok(false);
    }
    let mut sha = Sha256::new();
    let mut reader = read_file(path)?.take(file.bytes + 1);
    let count = std::io::copy(&mut reader, &mut sha).map_err(|_| Failure::Storage)?;
    Ok(count == file.bytes && format!("{:x}", sha.finalize()) == file.sha256)
}

fn complete(root: &Path, pins: &Pins) -> Checked<bool> {
    for file in &pins.files {
        let Some(path) = member(root, file, false)? else {
            return Ok(false);
        };
        if !matches(&path, file)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn lookup<T>(
    data: &Path,
    pins: &Pins,
    load: impl Fn(&Path) -> Checked<T>,
) -> Checked<Option<T>> {
    let Some(base) = models(data, false)? else {
        return Ok(None);
    };
    let root = base.join(pins.directory());
    if complete(&root, pins)? {
        load(&root).map(Some)
    } else {
        Ok(None)
    }
}

// An installation which has not been marked by this release may be read if
// complete, but never moved or repaired. Unknown members also stop a repair.
fn owned(root: &Path, pins: &Pins) -> Checked<()> {
    let marker = root.join(MARKER);
    if !inspect(&marker)?.is_some_and(|m| m.is_file() && m.len() == 40) {
        return Err(Failure::Conflict);
    }
    let mut revision = [0; 40];
    read_file(&marker)?
        .read_exact(&mut revision)
        .map_err(|_| Failure::Storage)?;
    if revision != pins.ethos_revision.as_bytes() {
        return Err(Failure::Conflict);
    }
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir).map_err(|_| Failure::Storage)? {
            let path = item.map_err(|_| Failure::Storage)?.path();
            let meta = inspect(&path)?.ok_or(Failure::Storage)?;
            if path == marker {
                continue;
            }
            if meta.is_dir()
                && pins
                    .files
                    .iter()
                    .any(|file| root.join(&file.path).starts_with(&path))
            {
                pending.push(path);
            } else if !meta.is_file()
                || !pins.files.iter().any(|file| root.join(&file.path) == path)
            {
                return Err(Failure::Conflict);
            }
        }
    }
    Ok(())
}

pub(super) struct Stage {
    models: PathBuf,
    partial: PathBuf,
    installed: PathBuf,
    repairing: bool,
}

fn spare(root: &Path) -> PathBuf {
    root.join(format!(".aionema-preserved-{}", Uuid::new_v4().simple()))
}

impl Stage {
    pub(super) fn begin(models: PathBuf, pins: &Pins) -> Checked<Self> {
        let name = pins.directory();
        let installed = models.join(&name);
        let partial = models.join(format!(".{name}.partial"));
        let repairing = directory(&installed, false)?;
        if repairing {
            owned(&installed, pins)?;
        }
        if directory(&partial, false)? {
            owned(&partial, pins)?;
        } else {
            let fresh = models.join(format!(".aionema-stage-{}", Uuid::new_v4().simple()));
            mkdir(&fresh)?;
            let mut marker = create_file(&fresh.join(MARKER))?;
            marker
                .write_all(pins.ethos_revision.as_bytes())
                .and_then(|_| marker.sync_all())
                .map_err(|_| Failure::Storage)?;
            drop(marker);
            move_new(&fresh, &partial)?;
        }
        Ok(Self {
            models,
            partial,
            installed,
            repairing,
        })
    }

    pub(super) fn reuse(&self, file: &Asset, earlier: Option<&Asset>) -> Checked<bool> {
        let path = member(&self.partial, file, true)?.ok_or(Failure::Storage)?;
        if matches(&path, file)? {
            return Ok(true);
        }
        if inspect(&path)?.is_some() {
            move_new(&path, &spare(&self.models))?;
        }
        // Some projection and schema files occur in both manifests. Copy
        // verified bytes, not links, so the two trees remain independent.
        if let Some(earlier) = earlier {
            let path = member(&self.partial, earlier, false)?.ok_or(Failure::UnsafePath)?;
            self.store(file, &mut read_file(&path)?, &mut |_| {})?;
            return Ok(true);
        }
        if self.repairing {
            if let Some(old) = member(&self.installed, file, false)? {
                if matches(&old, file)? {
                    self.store(file, &mut read_file(&old)?, &mut |_| {})?;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn store(
        &self,
        file: &Asset,
        stream: &mut dyn Read,
        progress: &mut impl FnMut(u64),
    ) -> Checked<()> {
        let temporary = self
            .models
            .join(format!(".aionema-{}.part", Uuid::new_v4().simple()));
        let mut output = create_file(&temporary)?;
        let result = (|| {
            let mut buffer = vec![0; 128 * 1024];
            let mut sha = Sha256::new();
            let mut received = 0;
            loop {
                let limit = (file.bytes - received + 1).min(buffer.len() as u64) as usize;
                let count = stream
                    .read(&mut buffer[..limit])
                    .map_err(|_| Failure::Network)?;
                if count == 0 {
                    break;
                }
                received += count as u64;
                if received > file.bytes {
                    return Err(Failure::Integrity);
                }
                sha.update(&buffer[..count]);
                output
                    .write_all(&buffer[..count])
                    .map_err(|_| Failure::Storage)?;
                progress(received);
            }
            if received != file.bytes || format!("{:x}", sha.finalize()) != file.sha256 {
                return Err(Failure::Integrity);
            }
            output.sync_all().map_err(|_| Failure::Storage)?;
            drop(output);
            let path = member(&self.partial, file, false)?.ok_or(Failure::UnsafePath)?;
            move_new(&temporary, &path)
        })();
        if result.is_err() {
            // Only this call's unpublished random file may be discarded.
            #[cfg(unix)]
            if let (Ok(parent), Some(name)) = (directory_fd(&self.models), temporary.file_name()) {
                let _ = rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::empty());
            }
            #[cfg(not(unix))]
            let _ = fs::remove_file(temporary);
        }
        result
    }

    pub(super) fn publish<T>(&self, pins: &Pins, load: impl Fn(&Path) -> Checked<T>) -> Checked<T> {
        owned(&self.partial, pins)?;
        if !complete(&self.partial, pins)? {
            return Err(Failure::Integrity);
        }
        let bundle = load(&self.partial)?;
        if self.repairing {
            owned(&self.installed, pins)?;
            let preserved = spare(&self.models);
            #[cfg(any(target_os = "linux", target_vendor = "apple"))]
            {
                use rustix::fs::{RenameFlags, renameat_with};
                let parent = directory_fd(&self.models)?;
                renameat_with(
                    &parent,
                    self.partial.file_name().ok_or(Failure::UnsafePath)?,
                    &parent,
                    self.installed.file_name().ok_or(Failure::UnsafePath)?,
                    RenameFlags::EXCHANGE,
                )
                .map_err(|_| Failure::Storage)?;
                // The new bundle is live. If moving the damaged tree fails,
                // leave it in staging. It cannot be used without revalidation.
                let _ = move_new(&self.partial, &preserved);
            }
            #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
            {
                move_new(&self.installed, &preserved)?;
                if let Err(failure) = move_new(&self.partial, &self.installed) {
                    let _ = move_new(&preserved, &self.installed);
                    return Err(failure);
                }
            }
        } else {
            move_new(&self.partial, &self.installed)?;
        }
        Ok(bundle)
    }
}
