//! Borrow aligned FP32 matrices and decode only the requested word rows.
use super::{POSITIONS, WIDTH, WORDS};
use crate::ethos::{Error, Result, assets, finite};
use ndarray::{Array1, Array2, ArrayView2};
use std::{collections::BTreeMap, ops::Range, sync::Arc};

pub(super) enum Matrix {
    Shared {
        bytes: Arc<Vec<u8>>,
        range: Range<usize>,
        shape: (usize, usize),
    },
    Decoded(Array2<f32>),
}

impl Matrix {
    fn read(
        name: &str,
        bytes: &Arc<Vec<u8>>,
        range: Range<usize>,
        shape: (usize, usize),
    ) -> Result<Self> {
        let data = &bytes[range.clone()];
        if cfg!(target_endian = "little") {
            if let Ok(values) = bytemuck::try_cast_slice::<u8, f32>(data) {
                finite(values, name)?;
                return Ok(Self::Shared {
                    bytes: Arc::clone(bytes),
                    range,
                    shape,
                });
            }
        }
        let values = assets::fp32(name, data)?;
        Array2::from_shape_vec(shape, values)
            .map(Self::Decoded)
            .map_err(|_| Error::new("inconsistent E5 matrix shape"))
    }

    pub(super) fn view(&self) -> ArrayView2<'_, f32> {
        match self {
            // The immutable allocation has the same address and extent checked at load.
            Self::Shared {
                bytes,
                range,
                shape,
            } => ArrayView2::from_shape(*shape, bytemuck::cast_slice(&bytes[range.clone()]))
                .expect("validated E5 matrix dimensions"),
            Self::Decoded(values) => values.view(),
        }
    }
}

pub(super) struct Weights {
    bytes: Arc<Vec<u8>>,
    remaining: BTreeMap<String, (assets::HeaderTensor, Range<usize>)>,
}

impl Weights {
    pub(super) fn open(bytes: Vec<u8>) -> Result<Self> {
        let blocks = assets::tensor_blocks(&bytes)?;
        // tensor_blocks guarantees a complete, contiguous payload in byte order.
        let mut start = bytes.len() - blocks.iter().map(|(_, _, v)| v.len()).sum::<usize>();
        let mut remaining = BTreeMap::new();
        for (name, tensor, data) in blocks {
            let end = start + data.len();
            remaining.insert(name, (tensor, start..end));
            start = end;
        }
        Ok(Self {
            bytes: Arc::new(bytes),
            remaining,
        })
    }

    fn take(&mut self, name: &str, dims: &[usize], dtype: &str) -> Result<Range<usize>> {
        let (header, range) = self
            .remaining
            .remove(name)
            .ok_or_else(|| Error::new(format!("missing E5 tensor: {name}")))?;
        let width = if dtype == "I64" { 8 } else { 4 };
        // Compute extents only from the fixed model constants, never the serialized dimensions.
        if header.shape != dims
            || header.dtype != dtype
            || range.len() != dims.iter().product::<usize>() * width
        {
            return Err(Error::new(format!("incompatible E5 tensor: {name}")));
        }
        Ok(range)
    }

    pub(super) fn vector(&mut self, name: &str, size: usize) -> Result<Array1<f32>> {
        let range = self.take(name, &[size], "F32")?;
        Ok(Array1::from(assets::fp32(name, &self.bytes[range])?))
    }

    pub(super) fn matrix(&mut self, name: &str, rows: usize, cols: usize) -> Result<Matrix> {
        let range = self.take(name, &[rows, cols], "F32")?;
        Matrix::read(name, &self.bytes, range, (rows, cols))
    }

    pub(super) fn check_positions(&mut self) -> Result<()> {
        let extent = self.take("embeddings.position_ids", &[1, POSITIONS], "I64")?;
        if self.bytes[extent]
            .chunks_exact(8)
            .enumerate()
            .any(|(i, bytes)| bytes != (i as i64).to_le_bytes())
        {
            return Err(Error::new("invalid E5 position IDs"));
        }
        Ok(())
    }

    pub(super) fn into_words(mut self) -> Result<WordTable> {
        let range = self.take("embeddings.word_embeddings.weight", &[WORDS, WIDTH], "F32")?;
        if !self.remaining.is_empty() {
            return Err(Error::new("unexpected E5 weights"));
        }
        if self.bytes[range.clone()]
            .chunks_exact(4)
            .any(|v| !decode(v).is_finite())
        {
            return Err(Error::new("non-finite E5 word embedding"));
        }
        // Only the fallback decoder can release bytes beyond the word table.
        if let Some(bytes) = Arc::get_mut(&mut self.bytes) {
            bytes.truncate(range.end);
            bytes.shrink_to_fit();
        }
        Ok(WordTable {
            bytes: self.bytes,
            start: range.start,
        })
    }
}

fn decode(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes.try_into().expect("four-byte FP32 chunk"))
}

pub(super) struct WordTable {
    bytes: Arc<Vec<u8>>,
    start: usize,
}

impl WordTable {
    pub(super) fn row(&self, id: u32) -> Result<impl Iterator<Item = f32> + '_> {
        if id as usize >= WORDS {
            return Err(Error::new("E5 token outside embedding table"));
        }
        let start = self.start + id as usize * WIDTH * 4;
        Ok(self.bytes[start..start + WIDTH * 4]
            .chunks_exact(4)
            .map(decode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn single(name: &str, dims: &[usize], dtype: &str, bytes: &[u8]) -> Weights {
        let header = json!({(name): {
            "shape":dims, "dtype":dtype, "data_offsets":[0, bytes.len()]
        }})
        .to_string();
        let mut file = (header.len() as u64).to_le_bytes().to_vec();
        file.extend_from_slice(header.as_bytes());
        file.extend_from_slice(bytes);
        Weights::open(file).unwrap()
    }

    #[test]
    fn aligned_and_unaligned_payloads_have_identical_values_and_finite_checks() {
        let payload = |offset: usize, last: f32| {
            let mut bytes = vec![0u8; 20];
            let start = bytes.as_ptr().align_offset(align_of::<f32>()) + offset;
            let range = start..start + 16;
            for (dst, value) in bytes[range.clone()]
                .chunks_exact_mut(4)
                .zip([1., 2., -3., last])
            {
                dst.copy_from_slice(&value.to_le_bytes());
            }
            let bytes = Arc::new(bytes);
            let matrix = Matrix::read("test", &bytes, range, (2, 2))?;
            let shared = cfg!(target_endian = "little") && offset == 0;
            assert_eq!(Arc::strong_count(&bytes), if shared { 2 } else { 1 });
            Ok::<_, Error>(matrix)
        };
        for offset in [0, 1] {
            let matrix = payload(offset, 4.).unwrap();
            assert_eq!(matrix.view(), ndarray::array![[1., 2.], [-3., 4.]]);
            assert!(payload(offset, f32::INFINITY).is_err());
        }
    }

    #[test]
    fn tensor_names_shapes_precision_extents_and_finiteness_are_checked() {
        let bytes = 0.25f32.to_le_bytes();
        let mut valid = single("gain", &[1], "F32", &bytes);
        assert_eq!(valid.vector("gain", 1).unwrap()[0], 0.25);
        assert!(valid.vector("gain", 1).is_err());
        assert!(
            single("gain", &[1], "F32", &bytes)
                .vector("bias", 1)
                .is_err()
        );
        assert!(
            single("gain", &[1], "F32", &bytes)
                .matrix("gain", 1, 1)
                .is_err()
        );
        assert!(
            single("gain", &[1], "I32", &bytes)
                .vector("gain", 1)
                .is_err()
        );
        assert!(
            single("gain", &[1], "F32", &bytes[..2])
                .vector("gain", 1)
                .is_err()
        );
        assert!(
            single("gain", &[1], "F32", &f32::NAN.to_le_bytes())
                .vector("gain", 1)
                .is_err()
        );
    }

    #[test]
    fn position_ids_and_word_offsets_are_independent_of_header_length() {
        let mut ids: Vec<_> = (0..POSITIONS as i64).flat_map(i64::to_le_bytes).collect();
        let check = |bytes: &[u8]| {
            single("embeddings.position_ids", &[1, POSITIONS], "I64", bytes).check_positions()
        };
        check(&ids).unwrap();
        ids[8] = 2;
        assert!(check(&ids).is_err());
        let mut bytes = vec![0; 31 + 8 * WIDTH];
        bytes[31 + 4 * WIDTH..31 + 4 * WIDTH + 4].copy_from_slice(&0.5f32.to_le_bytes());
        let words = WordTable {
            bytes: Arc::new(bytes),
            start: 31,
        };
        assert_eq!(words.row(0).unwrap().next(), Some(0.));
        assert_eq!(words.row(1).unwrap().next(), Some(0.5));
        assert!(words.row(WORDS as u32).is_err());
    }
}
