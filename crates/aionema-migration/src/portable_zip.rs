//! Bounded inspection of archive members. Member names are never filesystem destinations.
use super::{Error, Result, bad, read_bounded};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use zip::{CompressionMethod, ZipArchive};

const MAX_MEMBERS: usize = 4096;
pub const MAX_MEMBER: u64 = 256 * 1024 * 1024;
const MAX_TOTAL: u64 = 1024 * 1024 * 1024;
fn number(bytes: &[u8], start: usize, width: usize) -> Result<u64> {
    let s = bytes
        .get(start..start.checked_add(width).ok_or(Error::Zip)?)
        .ok_or(Error::Zip)?;
    let mut word = [0u8; 8];
    word[..width].copy_from_slice(s);
    Ok(u64::from_le_bytes(word))
}
fn member_count(bytes: &[u8]) -> Result<usize> {
    let end = bytes.len().checked_sub(22).ok_or(Error::Zip)?;
    let at = (end.saturating_sub(65535)..=end)
        .rev()
        .find(|&i| {
            bytes[i..].starts_with(b"PK\x05\x06")
                && number(bytes, i + 20, 2).ok() == Some((end - i) as u64)
        })
        .ok_or(Error::Zip)?;
    let mut count = number(bytes, at + 10, 2)?;
    if count == 65535 || number(bytes, at + 16, 4)? == u32::MAX as u64 {
        let locator = at.checked_sub(20).ok_or(Error::Zip)?;
        if !bytes[locator..].starts_with(b"PK\x06\x07") {
            return Err(Error::Zip);
        }
        let record = usize::try_from(number(bytes, locator + 8, 8)?).map_err(|_| Error::Zip)?;
        if !bytes
            .get(record..)
            .is_some_and(|s| s.starts_with(b"PK\x06\x06"))
        {
            return Err(Error::Zip);
        }
        count = number(bytes, record.checked_add(32).ok_or(Error::Zip)?, 8)?;
    }
    if count == 0 || count > MAX_MEMBERS as u64 {
        return Err(bad("invalid ZIP member count"));
    }
    Ok(count as usize)
}
pub(crate) mod backup;
mod wal;

enum Profile {
    Buffered,
    WebUiBackup,
}

fn inventory<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    count: usize,
    profile: Profile,
) -> Result<BTreeMap<String, u64>> {
    if zip.len() != count || zip.offset() != 0 {
        return Err(bad("ambiguous ZIP member directory"));
    }
    let mut members = BTreeMap::new();
    let mut sum = 0u64;
    let mut ranges = Vec::with_capacity(count);
    let central = zip.central_directory_start();
    for i in 0..count {
        let item = zip.by_index_raw(i)?;
        let name = std::str::from_utf8(item.name_raw())
            .map_err(|_| bad("unsupported member name encoding"))?;
        let path = name.strip_suffix('/').unwrap_or(name);
        if path.is_empty()
            || path.len() > 1024
            || path.contains(['\\', ':'])
            || path.chars().any(char::is_control)
            || path.split('/').any(|p| matches!(p, "" | "." | ".."))
            || item.is_symlink()
            || (item.is_dir() && item.size() != 0)
            || (!item.is_dir() && item.unix_mode().is_some_and(|m| m & 0o170000 == 0o040000))
            || item.encrypted()
            || item
                .unix_mode()
                .is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000 | 0o040000))
        {
            return Err(bad("unsupported archive member type or name"));
        }
        if !matches!(
            item.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err(bad("unsupported ZIP compression"));
        }
        if matches!(profile, Profile::Buffered) && item.size() > MAX_MEMBER {
            return Err(bad("ZIP member exceeds the supported size"));
        }
        if matches!(profile, Profile::WebUiBackup)
            && (item.name() != name
                || (item.compression() == CompressionMethod::Stored
                    && item.compressed_size() != item.size()))
        {
            return Err(bad("ambiguous backup ZIP member"));
        }
        let end = item
            .data_start()
            .and_then(|offset| offset.checked_add(item.compressed_size()))
            .ok_or(Error::Zip)?;
        if end > central || item.header_start() >= end {
            return Err(Error::Zip);
        }
        ranges.push((item.header_start(), end));
        sum = sum.checked_add(item.size()).ok_or(Error::Zip)?;
        if matches!(profile, Profile::Buffered) && sum > MAX_TOTAL {
            return Err(bad("ZIP members exceed the expansion limit"));
        }
        if !item.is_dir() && members.insert(name.into(), item.size()).is_some() {
            return Err(bad("duplicate ZIP member"));
        }
    }
    // Include each local header. Sorting keeps the overlap check O(n log n)
    // even for backups with tens of thousands of unrelated media files.
    ranges.sort_unstable();
    if matches!(profile, Profile::WebUiBackup) && ranges.first().is_none_or(|r| r.0 != 0) {
        return Err(bad("unsupported backup ZIP prefix"));
    }
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(bad("overlapping archive members"));
    }
    Ok(members)
}

pub struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    pub members: BTreeMap<String, u64>,
}
impl<'a> Archive<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self> {
        Self::open_counted(bytes, member_count(bytes)?)
    }

    fn open_counted(bytes: &'a [u8], count: usize) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        let members = inventory(&mut zip, count, Profile::Buffered)?;
        Ok(Self { zip, members })
    }
    /// Native V1 uses two regular entries with complete, matching local headers.
    /// Keep this stricter profile separate from legacy and third-party ZIPs.
    pub(crate) fn open_native(bytes: &'a [u8]) -> Result<Self> {
        let count = member_count(bytes)?;
        if count != 2 {
            return Err(bad("native life archive has unexpected ZIP entries"));
        }
        let mut archive = Self::open_counted(bytes, count)?;
        if archive.members.len() != count {
            return Err(bad("native life archive expects regular ZIP files"));
        }
        let mut ranges = [(0, 0); 2];
        for (i, range) in ranges.iter_mut().enumerate() {
            let file = archive.zip.by_index_raw(i)?;
            if file
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o040000)
            {
                return Err(bad("native life archive expects regular ZIP files"));
            }
            // zip reads names and sizes from the central directory. The seekable
            // native writer also records them alongside each compressed member.
            let header = |at: u64| {
                bytes
                    .get(usize::try_from(at).map_err(|_| Error::Zip)?..)
                    .ok_or(Error::Zip)
            };
            let local = header(file.header_start())?;
            let central = header(file.central_header_start())?;
            // Only UTF-8 and Deflate level hints are used. Compare the shared
            // fields from general-purpose flags through filename length.
            const ALLOWED_FLAGS: u64 = (1 << 11) | (3 << 1);
            if number(local, 6, 2)? & !ALLOWED_FLAGS != 0
                || local.get(6..28) != central.get(8..30)
                || local.get(30..30 + file.name_raw().len()) != Some(file.name_raw())
            {
                return Err(bad("native life ZIP headers disagree"));
            }
            *range = (
                file.header_start(),
                file.data_start()
                    .and_then(|start| start.checked_add(file.compressed_size()))
                    .ok_or(Error::Zip)?,
            );
        }
        ranges.sort_unstable();
        if ranges[0].0 != 0
            || ranges[0].1 != ranges[1].0
            || ranges[1].1 != archive.zip.central_directory_start()
        {
            return Err(bad("native life archive contains unlisted ZIP data"));
        }
        Ok(archive)
    }
    pub fn read(&mut self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let expected = *self
            .members
            .get(name)
            .ok_or_else(|| bad("required ZIP member missing"))?;
        if expected > limit {
            return Err(bad("member exceeds its data-type limit"));
        }
        let data = read_bounded(self.zip.by_name(name)?, expected)?;
        if data.len() as u64 != expected {
            return Err(bad("truncated archive member"));
        }
        Ok(data)
    }
    pub fn hash(&mut self, name: &str) -> Result<String> {
        let expected = *self.members.get(name).ok_or(Error::Zip)?;
        let entry = self.zip.by_name(name)?;
        let mut src = entry.take(expected + 1);
        let mut digest = Sha256::new();
        if std::io::copy(&mut src, &mut digest)? != expected {
            return Err(bad("member length disagrees with its directory"));
        }
        Ok(format!("{:x}", digest.finalize()))
    }
}
