//! Small seekable ZIP32 profile used by the workstation zipfile command.
//! Only flat regular members with complete matching headers are accepted.
//! All output names come from a static allow-list, never from a ZIP path.

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
use flate2::{Decompress, FlushDecompress, Status};
use std::collections::BTreeMap;

const INVALID: &str = "invalid or unsupported ranker ZIP envelope";
const INTEGRITY: &str = "ranker ZIP member failed size, stream or CRC verification";
const FILES: [(&str, usize); 8] = [
    ("manifest.json", 4 << 10),
    ("features.json", 16 << 10),
    ("model.json", 128 << 10),
    ("calibration.json", 64 << 10),
    ("training_config.json", 256 << 10),
    ("ranker.onnx", 19 << 20),
    ("ranker.safetensors", 17 << 20),
    ("golden.json", 24 << 20),
];
type Members = BTreeMap<&'static str, Vec<u8>>;

pub(super) fn unpack(bytes: &[u8]) -> Result<Members> {
    decode(bytes, &FILES)
}

fn take<'a>(input: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (head, rest) = input.split_at_checked(len).ok_or(INVALID)?;
    *input = rest;
    Ok(head)
}

// Callers have already taken the complete fixed-width header.
fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from(word(bytes, at)) | (u32::from(word(bytes, at + 2)) << 16)
}

fn decode(bytes: &[u8], profile: &[(&'static str, usize)]) -> Result<Members> {
    let end = bytes.len().checked_sub(22).ok_or(INVALID)?;
    let trailer = &bytes[end..];
    if !trailer.starts_with(b"PK\x05\x06")
        || dword(trailer, 4) != 0
        || usize::from(word(trailer, 8)) != profile.len()
        || usize::from(word(trailer, 10)) != profile.len()
        || word(trailer, 20) != 0
    {
        return Err(INVALID.into());
    }
    let start = dword(trailer, 16) as usize;
    let mut directory = bytes.get(start..end).ok_or(INVALID)?;
    if directory.len() != dword(trailer, 12) as usize {
        return Err(INVALID.into());
    }
    let mut members = Members::new();
    let mut spans = Vec::with_capacity(profile.len());
    for _ in 0..profile.len() {
        let header = take(&mut directory, 46)?;
        let flags = word(header, 8);
        let method = word(header, 10);
        let attributes = dword(header, 38);
        // No encryption, streaming descriptors, split volumes, ZIP64,
        // alternate names, extra fields, comments, links or device entries.
        if !header.starts_with(b"PK\x01\x02")
            || !matches!(header[5], 0 | 3)
            || !matches!(word(header, 6), 10 | 20)
            || !matches!(method, 0 | 8)
            || flags & !0x0806 != 0
            || (method == 0 && flags & 6 != 0)
            || header[30..36] != [0; 6]
            || !matches!((attributes >> 16) & 0o170000, 0 | 0o100000)
            || attributes & 0x0418 != 0
        {
            return Err(INVALID.into());
        }
        let name = take(&mut directory, usize::from(word(header, 28)))?;
        let &(fixed, limit) = profile
            .iter()
            .find(|(n, _)| n.as_bytes() == name)
            .ok_or(INVALID)?;
        let compressed = dword(header, 20) as usize;
        let size = dword(header, 24) as usize;
        if members.contains_key(fixed) || size == 0 || size > limit || compressed == 0 {
            return Err(INVALID.into());
        }
        let offset = dword(header, 42) as usize;
        let mut local = bytes.get(offset..start).ok_or(INVALID)?;
        let prefix = take(&mut local, 30)?;
        if !prefix.starts_with(b"PK\x03\x04")
            || prefix[4..30] != header[6..32]
            || take(&mut local, name.len())? != name
        {
            return Err(INVALID.into());
        }
        let data = take(&mut local, compressed)?;
        spans.push((offset, start - local.len()));
        let body = if method == 0 {
            if compressed != size {
                return Err(INTEGRITY.into());
            }
            data.to_vec()
        } else {
            // Reserve exactly one overflow byte and insist the whole compressed
            // stream was consumed. A valid prefix followed by junk is invalid.
            let mut out = vec![0; size + 1];
            let mut stream = Decompress::new(false);
            if stream
                .decompress(data, &mut out, FlushDecompress::Finish)
                .map_err(|_| INTEGRITY)?
                != Status::StreamEnd
                || stream.total_in() != compressed as u64
                || stream.total_out() != size as u64
            {
                return Err(INTEGRITY.into());
            }
            out.truncate(size);
            out
        };
        if crc32fast::hash(&body) != dword(header, 16) {
            return Err(INTEGRITY.into());
        }
        members.insert(fixed, body);
    }
    spans.sort_unstable();
    let mut cursor = 0;
    for (begin, finish) in spans {
        if cursor != begin {
            return Err(INVALID.into());
        }
        cursor = finish;
    }
    if cursor != start || !directory.is_empty() || members.len() != profile.len() {
        return Err(INVALID.into());
    }
    Ok(members)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;

    // Exercise the same parser with ordinary text members only. This fixture
    // cannot satisfy the production allow-list or impersonate ranker weights.
    const TEXT: [(&str, usize); 2] = [("a.txt", 64), ("b.txt", 64)];

    fn pack(names: [&str; 2], trailing: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut central = Vec::new();
        for (i, name) in names.into_iter().enumerate() {
            let text = b"synthetic plain text";
            let method: u16 = if i == 0 { 0 } else { 8 };
            let mut payload = if method == 0 {
                text.to_vec()
            } else {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(text).unwrap();
                encoder.finish().unwrap()
            };
            if trailing && method == 8 {
                payload.push(0);
            }
            let mut shared = vec![];
            for value in [20, 0, method, 0, 0] {
                shared.extend(value.to_le_bytes());
            }
            for value in [
                crc32fast::hash(text),
                payload.len() as u32,
                text.len() as u32,
            ] {
                shared.extend(value.to_le_bytes());
            }
            shared.extend((name.len() as u16).to_le_bytes());
            shared.extend([0; 2]);
            central.extend(b"PK\x01\x02");
            central.extend([20, if i == 0 { 0 } else { 3 }]);
            central.extend(&shared);
            central.extend([0; 6]);
            central.extend((0o100600u32 << 16).to_le_bytes());
            central.extend((bytes.len() as u32).to_le_bytes());
            central.extend(name.as_bytes());
            bytes.extend(b"PK\x03\x04");
            bytes.extend(&shared);
            bytes.extend(name.as_bytes());
            bytes.extend(payload);
        }
        let offset = bytes.len() as u32;
        bytes.extend(&central);
        bytes.extend(b"PK\x05\x06");
        bytes.extend([0; 4]);
        bytes.extend([2, 0, 2, 0]);
        bytes.extend((central.len() as u32).to_le_bytes());
        bytes.extend(offset.to_le_bytes());
        bytes.extend([0; 2]);
        bytes
    }

    #[test]
    fn stored_and_deflated_text_have_exact_lengths_and_crc() {
        let bytes = pack(["a.txt", "b.txt"], false);
        let files = decode(&bytes, &TEXT).unwrap();
        assert_eq!(files["a.txt"], b"synthetic plain text");
        assert_eq!(files["a.txt"], files["b.txt"]);
        assert!(unpack(&bytes).is_err());
        let mut bad_crc = bytes.clone();
        bad_crc[35] ^= 1;
        assert!(decode(&bad_crc, &TEXT).is_err());
        assert!(decode(&bytes, &[("a.txt", 64), ("b.txt", 1)]).is_err());
        assert!(decode(&pack(["a.txt", "b.txt"], true), &TEXT).is_err());
    }

    #[test]
    fn reject_duplicates_traversal_extra_bytes_links_and_encryption() {
        for names in [
            ["a.txt", "a.txt"],
            ["a.txt", "../b.txt"],
            ["a.txt", "b.txt/"],
            ["A.txt", "b.txt"],
        ] {
            assert!(decode(&pack(names, false), &TEXT).is_err());
        }
        let bytes = pack(["a.txt", "b.txt"], false);
        let at = dword(&bytes, bytes.len() - 6) as usize;
        for offset in [
            0,
            30,
            at + 30,
            at + 32,
            at + 42,
            bytes.len() - 14,
            bytes.len() - 12,
            bytes.len() - 2,
        ] {
            let mut damaged = bytes.clone();
            damaged[offset] ^= 1;
            assert!(decode(&damaged, &TEXT).is_err());
        }
        for flag in [1, 8, 0x40] {
            let mut altered = bytes.clone();
            altered[6] = flag;
            altered[at + 8] = flag;
            assert!(decode(&altered, &TEXT).is_err());
        }
        let mut link = bytes.clone();
        link[at + 38..at + 42].copy_from_slice(&(0o120777_u32 << 16).to_le_bytes());
        assert!(decode(&link, &TEXT).is_err());
        let mut prefixed = vec![0];
        prefixed.extend(&bytes);
        assert!(decode(&prefixed, &TEXT).is_err());
        let mut suffix = bytes;
        suffix.push(0);
        assert!(decode(&suffix, &TEXT).is_err());
    }
}
