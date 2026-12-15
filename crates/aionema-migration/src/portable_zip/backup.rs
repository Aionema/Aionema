//! Bound the central directory before zip allocates per-member metadata.
//! The reader only accepts single-disk WebUI backups with no SFX prefix.
use super::*;
use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom, Write};

const DIRECTORY_LIMIT: u64 = 96 * 1024 * 1024;
const FILE_LIMIT: u64 = 100_000;
pub(super) const DATABASE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 8 * 1024 * 1024 * 1024;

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
    if !(1..=FILE_LIMIT).contains(&count)
        || size > DIRECTORY_LIMIT
        || size < count * 46
        || start.checked_add(size) != Some(end)
    {
        return Err(bad("invalid or oversized backup ZIP directory"));
    }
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
    Ok((count as usize, start))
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
        let members = inventory(&mut zip, count, EXPANDED_LIMIT, DATABASE_LIMIT)?;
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
        let data = read_bounded(self.zip.by_name(name)?, size)?;
        if data.len() as u64 != size {
            return Err(Error::Zip);
        }
        Ok(data)
    }

    /// The output path is fixed inside a private directory. Never extract
    /// any member under its own name or buffer an entire database.
    pub fn database(&mut self) -> Result<(tempfile::TempDir, String)> {
        let expected = self.members[crate::instance::DATABASE];
        let mut input = self
            .zip
            .by_name(crate::instance::DATABASE)?
            .take(expected + 1);
        let dir = crate::birth::private_dir()?;
        let mut db = File::create(dir.path().join("snapshot.db"))?;
        let mut digest = Sha256::new();
        let mut written = 0u64;
        let mut chunk = vec![0; 256 * 1024];
        loop {
            let count = input.read(&mut chunk)?;
            if count == 0 {
                break;
            }
            written += count as u64;
            if written > expected {
                return Err(Error::Zip);
            }
            db.write_all(&chunk[..count])?;
            digest.update(&chunk[..count]);
        }
        if written != expected {
            return Err(Error::Zip);
        }
        db.flush()?;
        Ok((dir, format!("{:x}", digest.finalize())))
    }
}
