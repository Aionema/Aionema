//! First-use only. All network locations, limits and byte identities are
//! embedded. Reuse the anonymous HTTPS transport used by the frozen encoder.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

pub(in crate::web) const REPO: &str = "Kohaku2580/Aionema-MemoryRanker4M";
pub(in crate::web) const REVISION: &str = "8bc9bb6d5794337277d5e595d12158d1cdfc75d4";
pub(in crate::web) const SIZE: usize = 36_221_031;
pub(in crate::web) const DIGEST: &str =
    "3f1086aae24bae405ad6b3810e3a3a015c5c69f46b7ad3bad16f13fbd8eb85f2";

pub(in crate::web) fn available() -> bool {
    hex(REVISION, 40) && hex(DIGEST, 64)
}
pub(in crate::web) fn fetch(progress: impl Fn(u64)) -> Result<Vec<u8>, String> {
    if !available() {
        return Err(Failure::Manifest.message());
    }
    let path = Url::parse(&format!(
        "https://huggingface.co/{REPO}/resolve/{REVISION}/ranker4m.zip"
    ))
    .map_err(|_| Failure::Manifest.message())?;
    retrieve(&mut network::Hub::default(), &path, SIZE, DIGEST, progress).map_err(Failure::message)
}

fn retrieve(
    source: &mut impl Fetch,
    url: &Url,
    size: usize,
    digest: &str,
    progress: impl Fn(u64),
) -> Checked<Vec<u8>> {
    if !(1..=64 << 20).contains(&size) || !hex(digest, 64) {
        return Err(Failure::Manifest);
    }
    let mut buffer = vec![0; 64 << 10];
    for attempt in 0..3 {
        progress(0);
        let once = (|| {
            let mut reader = source.get(url, size as u64)?.take(size as u64 + 1);
            let mut bytes = Vec::with_capacity(size);
            let mut sha = Sha256::new();
            loop {
                let read = reader.read(&mut buffer).map_err(|_| Failure::Network)?;
                if read == 0 {
                    break;
                }
                if bytes.len() + read > size {
                    return Err(Failure::Integrity);
                }
                bytes.extend_from_slice(&buffer[..read]);
                sha.update(&buffer[..read]);
                progress(bytes.len() as u64);
            }
            if bytes.len() != size || format!("{:x}", sha.finalize()) != digest {
                return Err(Failure::Integrity);
            }
            Ok(bytes)
        })();
        match once {
            Err(Failure::Network | Failure::Status(408 | 429 | 500..=599)) if attempt < 2 => {
                source.backoff(attempt)
            }
            other => return other,
        }
    }
    Err(Failure::Network)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::Cursor};
    struct Offline {
        data: Vec<u8>,
        attempts: usize,
    }
    impl Fetch for Offline {
        fn get(&mut self, _: &Url, _: u64) -> Checked<Box<dyn Read>> {
            self.attempts += 1;
            if self.attempts == 1 {
                return Err(Failure::Network);
            }
            Ok(Box::new(Cursor::new(self.data.clone())))
        }
        fn backoff(&self, _: u32) {}
    }
    #[test]
    fn offline_stream_is_bounded_and_pinned() {
        let path = Url::parse("https://offline.invalid/fixture").unwrap();
        let data = b"synthetic bundle";
        let hash = format!("{:x}", Sha256::digest(data));
        let mut source = Offline {
            data: data.to_vec(),
            attempts: 0,
        };
        let count = Cell::new(0);
        assert_eq!(
            retrieve(&mut source, &path, data.len(), &hash, |n| count.set(n)).unwrap(),
            data
        );
        assert_eq!((source.attempts, count.get()), (2, data.len() as u64));
        for n in [data.len() - 1, data.len() + 1] {
            assert_eq!(
                retrieve(&mut source, &path, n, &hash, |_| {}),
                Err(Failure::Integrity)
            );
        }
        assert_eq!(
            retrieve(&mut source, &path, data.len(), &"0".repeat(64), |_| {}),
            Err(Failure::Integrity)
        );
    }
}
