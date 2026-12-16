//! Never unpack into the requested destination. Publish the entire verified
//! directory in one no-replacement move on the destination filesystem.
use super::*;
use tempfile::{Builder, TempDir};

const UNSAFE: &str =
    "choose a new ranker directory under a private, existing parent outside the frozen bundles";

pub(super) fn destination(path: &Path, core: &Path, e5: &Path) -> Result<PathBuf> {
    let name = path.file_name().ok_or(UNSAFE)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() {
        return Err(UNSAFE.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err(UNSAFE.into());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(UNSAFE.into());
        }
    }
    let parent = parent.canonicalize()?;
    if parent.starts_with(core.canonicalize()?) || parent.starts_with(e5.canonicalize()?) {
        return Err(UNSAFE.into());
    }
    let target = parent.join(name);
    match fs::symlink_metadata(&target) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(target),
        _ => Err(UNSAFE.into()),
    }
}

pub(super) fn private(target: Option<&Path>) -> Result<TempDir> {
    let mut builder = Builder::new();
    builder.prefix(".aionema-ranker-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(match target {
        Some(path) => builder.tempdir_in(path.parent().ok_or(UNSAFE)?)?,
        None => builder.tempdir()?,
    })
}

pub(super) fn write(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(dir.join(name))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
pub(super) fn publish(stage: TempDir, target: &Path) -> Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};
    let parent = File::open(target.parent().ok_or(UNSAFE)?)?;
    File::open(stage.path())?.sync_all()?;
    renameat_with(
        &parent,
        stage.path().file_name().ok_or(UNSAFE)?,
        &parent,
        target.file_name().ok_or(UNSAFE)?,
        RenameFlags::NOREPLACE,
    )
    .map_err(std::io::Error::from)?;
    // The old random path is no longer ours to clean up.
    let _ = stage.keep();
    parent.sync_all()?;
    Ok(())
}

#[cfg(windows)]
pub(super) fn publish(stage: TempDir, target: &Path) -> Result<()> {
    // The source is always a whole directory. Windows does not permit a
    // directory rename to replace another directory or a regular file.
    fs::rename(stage.path(), target)?;
    let _ = stage.keep();
    Ok(())
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android"
)))]
pub(super) fn publish(_stage: TempDir, _target: &Path) -> Result<()> {
    Err("atomic ranker installation is not supported on this platform".into())
}
