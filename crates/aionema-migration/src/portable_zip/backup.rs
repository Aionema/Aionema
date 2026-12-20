//! Validate the physical directory before zip allocates per-member metadata.
//! The reader only accepts single-disk WebUI backups with no SFX prefix.
use super::*;
use crate::backup::{ROLLBACK, WAL};
use crate::instance::DATABASE;
use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom, Write};
use std::path::Path;

fn directory(reader: &mut BufReader<File>) -> Result<(usize, u64)> {
    let len = reader.seek(SeekFrom::End(0))?;
    let tail = len.min(65_535 + 22);
    reader.seek(SeekFrom::Start(len - tail))?;
    let mut bytes = vec![0; tail as usize];
    reader.read_exact(&mut bytes)?;
    let end = bytes.len().checked_sub(22).ok_or(Error::Zip)?;
    let pos = (0..=end)
        .rev()
        .find(|&i| {
            bytes[i..].starts_with(b"PK\x05\x06")
                && number(&bytes, i + 20, 2).ok() == Some((end - i) as u64)
        })
        .ok_or(Error::Zip)?;
    let last = len - tail + pos as u64;
    let mut count = number(&bytes, pos + 10, 2)?;
    let mut size = number(&bytes, pos + 12, 4)?;
    let mut start = number(&bytes, pos + 16, 4)?;
    if number(&bytes, pos + 4, 4)? != 0 || number(&bytes, pos + 8, 2)? != count {
        return Err(Error::Zip);
    }
    let mut end = last;
    if last >= 20 {
        reader.seek(SeekFrom::Start(last - 20))?;
        let mut locator = [0; 20];
        reader.read_exact(&mut locator)?;
        if locator.starts_with(b"PK\x06\x07") {
            if number(&locator, 4, 4)? != 0 || number(&locator, 16, 4)? != 1 {
                return Err(Error::Zip);
            }
            end = number(&locator, 8, 8)?;
            if end.checked_add(56) != Some(last - 20) {
                return Err(Error::Zip);
            }
            reader.seek(SeekFrom::Start(end))?;
            let mut record = [0; 56];
            reader.read_exact(&mut record)?;
            if !record.starts_with(b"PK\x06\x06")
                || number(&record, 4, 8)? != 44
                || number(&record, 16, 8)? != 0
                || number(&record, 24, 8)? != number(&record, 32, 8)?
            {
                return Err(Error::Zip);
            }
            let actual = (
                number(&record, 32, 8)?,
                number(&record, 40, 8)?,
                number(&record, 48, 8)?,
            );
            if (count != u16::MAX as u64 && count != actual.0)
                || (size != u32::MAX as u64 && size != actual.1)
                || (start != u32::MAX as u64 && start != actual.2)
            {
                return Err(Error::Zip);
            }
            (count, size, start) = actual;
        }
    }
    // A real directory needs a 46-byte header and a nonempty name for
    // every member. Check this before converting ZIP64 counts to usize.
    if count == 0 || count > size / 47 || start.checked_add(size) != Some(end) {
        return Err(bad("invalid backup ZIP directory"));
    }
    let count = usize::try_from(count).map_err(|_| Error::Zip)?;
    // Reject malformed lengths before allocating any file comments or extras.
    reader.seek(SeekFrom::Start(start))?;
    for _ in 0..count {
        let mut header = [0; 46];
        reader.read_exact(&mut header)?;
        let name = number(&header, 28, 2)?;
        let extra = number(&header, 30, 2)?;
        let comment = number(&header, 32, 2)?;
        if !header.starts_with(b"PK\x01\x02")
            || !(1..=1024).contains(&name)
            || extra > 4096
            || comment > 4096
            || number(&header, 34, 2)? != 0
        {
            return Err(Error::Zip);
        }
        reader.seek_relative((name + extra + comment) as i64)?;
    }
    if reader.stream_position()? != end {
        return Err(Error::Zip);
    }
    reader.rewind()?;
    Ok((count, start))
}

pub(crate) struct Backup {
    zip: ZipArchive<BufReader<File>>,
    pub members: BTreeMap<String, u64>,
}

impl Backup {
    pub fn open(file: File) -> Result<Self> {
        let mut reader = BufReader::with_capacity(16 * 1024, file);
        let (count, offset) = directory(&mut reader)?;
        let mut zip = ZipArchive::new(reader)?;
        if zip.central_directory_start() != offset {
            return Err(Error::Zip);
        }
        let members = inventory(&mut zip, count, Profile::WebUiBackup)?;
        Ok(Self { zip, members })
    }

    pub fn read(&mut self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let size = *self
            .members
            .get(name)
            .ok_or_else(|| bad("required ZIP member missing"))?;
        if size > limit {
            return Err(bad("member exceeds its data-type limit"));
        }
        let mut data = Vec::new();
        // Keep the buffered path for small, explicitly bounded metadata.
        if size > isize::MAX as u64 {
            return Err(Error::Zip);
        }
        self.copy_member(name, &mut data, None)?;
        Ok(data)
    }

    /// Check the declared length even for Deflate, then continue to EOF so
    /// the ZIP reader checks the CRC. Never write surplus bytes to disk.
    fn copy_member(
        &mut self,
        name: &str,
        out: &mut impl Write,
        mut digest: Option<&mut Sha256>,
    ) -> Result<u64> {
        let expected = *self.members.get(name).ok_or(Error::Zip)?;
        let mut input = self.zip.by_name(name)?;
        let mut remaining = expected;
        let mut chunk = [0; 64 * 1024];
        while remaining != 0 {
            let limit = remaining.min(chunk.len() as u64) as usize;
            let count = input.read(&mut chunk[..limit])?;
            if count == 0 {
                return Err(Error::Zip);
            }
            out.write_all(&chunk[..count])?;
            if let Some(hash) = &mut digest {
                hash.update(&chunk[..count]);
            }
            remaining -= count as u64;
        }
        if input.read(&mut [0])? != 0 {
            return Err(Error::Zip);
        }
        out.flush()?;
        Ok(expected)
    }

    /// The caller chooses a new destination in its own private staging
    /// directory. A failed transfer never replaces or publishes a file.
    pub fn copy_media(
        &mut self,
        name: &str,
        destination: &Path,
        expected_sha256: &str,
    ) -> Result<u64> {
        if !["data/emoji/", "data/image/", "data/images/"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            || expected_sha256.len() != 64
            || !expected_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(bad("invalid backup media reference"));
        }
        let parent = destination
            .parent()
            .ok_or_else(|| bad("missing media staging directory"))?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        let mut digest = Sha256::new();
        let size = self.copy_member(name, file.as_file_mut(), Some(&mut digest))?;
        if !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(expected_sha256) {
            return Err(bad("backup media digest mismatch"));
        }
        file.persist_noclobber(destination).map_err(|e| e.error)?;
        Ok(size)
    }

    /// Use fixed filenames in a private directory. Never restore the shared
    /// memory index from the archive. SQLite builds its own from the WAL.
    pub fn database(&mut self) -> Result<(tempfile::TempDir, String)> {
        if let Some(size) = self.members.get(ROLLBACK) {
            if *size != 0 {
                return Err(bad("backup contains an uncheckpointed rollback journal"));
            }
            self.copy_member(ROLLBACK, &mut std::io::sink(), None)?;
        }
        let dir = crate::birth::private_dir()?;
        let path = dir.path().join("snapshot.db");
        let mut digest = Sha256::new();
        let has_wal = self.members.get(WAL).is_some_and(|size| *size > 0);
        self.copy_member(
            DATABASE,
            &mut File::create_new(&path)?,
            (!has_wal).then_some(&mut digest),
        )?;
        let frames = if has_wal {
            let wal_path = dir.path().join("snapshot.db-wal");
            self.copy_member(WAL, &mut File::create_new(&wal_path)?, None)?;
            Some(wal::active_frames(&path, &wal_path)?)
        } else {
            if self.members.contains_key(WAL) {
                self.copy_member(WAL, &mut std::io::sink(), None)?;
            }
            None
        };
        wal::seal(&path, frames).map_err(|err| match err {
            Error::Sql(_) => bad("could not validate SQLite snapshot"),
            other => other,
        })?;
        // Fingerprint the actual snapshot used to derive every row, including
        // changes that were committed only in the accompanying WAL.
        if has_wal {
            std::io::copy(&mut File::open(path)?, &mut digest)?;
        }
        Ok((dir, format!("{:x}", digest.finalize())))
    }
}

#[cfg(test)]
mod tests;
