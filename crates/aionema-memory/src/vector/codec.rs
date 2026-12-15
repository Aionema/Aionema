//! Versioned local snapshot. CRC-32C detects accidental corruption. A host
//! accepting untrusted files must authenticate the surrounding archive.
use super::{Index, Result, Space, Stamp, State, VectorError::Corrupt, dot, norm, quantize};

const MAGIC: &[u8] = b"AIONVEC\x01";

const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut x = i as u32;
        let mut j = 0;
        while j < 8 {
            x = (x >> 1) ^ if x & 1 == 0 { 0 } else { 0x82f63b78 };
            j += 1;
        }
        table[i] = x;
        i += 1;
    }
    table
};

fn checksum(bytes: impl Iterator<Item = u8>) -> u32 {
    !bytes.fold(!0u32, |acc, b| CRC[(acc as u8 ^ b) as usize] ^ (acc >> 8))
}

pub(super) fn fingerprint(values: &[f32]) -> u32 {
    checksum(values.iter().flat_map(|x| x.to_le_bytes()))
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (data, rest) = input.split_at_checked(n).ok_or(Corrupt)?;
    *input = rest;
    Ok(data)
}

impl Index {
    /// Persist the complete partition, including graph topology and revocation floors.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check(self.space(), self.stamp())?;
        let mut bytes = MAGIC.to_vec();
        bytes.extend(0u64.to_le_bytes());
        let start = bytes.len();
        serde_json::to_writer(&mut bytes, &self.state).map_err(|_| Corrupt)?;
        let size = (bytes.len() - start) as u64;
        bytes[MAGIC.len()..start].copy_from_slice(&size.to_le_bytes());
        for segment in &self.state.segments {
            for entry in &segment.rows {
                bytes.extend(entry.raw.iter().flat_map(|x| x.to_le_bytes()));
                bytes.extend(entry.code.iter().map(|&x| x as u8));
            }
        }
        bytes.extend(checksum(bytes.iter().copied()).to_le_bytes());
        Ok(bytes)
    }

    /// Check the entire snapshot before exposing any row. Supply the expected
    /// space and stamp from the host ledger, never from the unverified blob.
    pub fn decode(space: &Space, stamp: Stamp, bytes: &[u8]) -> Result<Self> {
        let (mut input, crc) = bytes.split_at(bytes.len().checked_sub(4).ok_or(Corrupt)?);
        if checksum(input.iter().copied()).to_le_bytes() != crc
            || take(&mut input, MAGIC.len())? != MAGIC
        {
            return Err(Corrupt);
        }
        let length = u64::from_le_bytes(take(&mut input, 8)?.try_into().map_err(|_| Corrupt)?);
        let header = take(&mut input, length.try_into().map_err(|_| Corrupt)?)?;
        let mut state: State = serde_json::from_slice(header).map_err(|_| Corrupt)?;
        let mut index = Self::new(state.space.clone(), state.stamp)?;
        index.check(space, stamp)?;
        if state.stamp != stamp {
            return Err(super::VectorError::Conflict);
        }
        let d = space.dimensions;
        for (s, segment) in state.segments.iter_mut().enumerate() {
            if segment
                .graph
                .as_ref()
                .is_some_and(|g| !g.valid(segment.rows.len()))
            {
                return Err(Corrupt);
            }
            for (i, row) in segment.rows.iter_mut().enumerate() {
                if index.locations.insert(row.id.clone(), (s, i)).is_some()
                    || state
                        .revoked
                        .get(&row.id)
                        .is_some_and(|&v| row.version <= v)
                    || row.external && !segment.quantized
                {
                    return Err(Corrupt);
                }
                if !row.external {
                    row.raw = take(&mut input, d * 4)?
                        .chunks_exact(4)
                        .map(|x| f32::from_le_bytes(x.try_into().expect("four-byte chunk")))
                        .collect();
                    row.length = norm(&row.raw, d).map_err(|_| Corrupt)?;
                    if fingerprint(&row.raw) != row.checksum {
                        return Err(Corrupt);
                    }
                }
                if segment.quantized {
                    row.code = take(&mut input, d)?.iter().map(|&x| x as i8).collect();
                    if row.code.iter().map(|x| x.unsigned_abs()).max() != Some(127)
                        || (!row.external && quantize(&row.raw) != row.code)
                    {
                        return Err(Corrupt);
                    }
                    row.length = dot(&row.code, &row.code).sqrt();
                }
            }
        }
        if !input.is_empty() {
            return Err(Corrupt);
        }
        index.state = state;
        Ok(index)
    }
}
