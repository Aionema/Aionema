//! Evaluation-mode BERT with absolute positions, single-sequence attention and post-LayerNorm.
use super::weights::{Matrix, Weights, WordTable};
use super::{HEADS, INTERMEDIATE, LAYERS, MAX_TOKENS, POSITIONS, WIDTH};
use crate::ethos::{Error, Result};
use ndarray::{Array1, Array2, Axis, s};

const HEAD_WIDTH: usize = WIDTH / HEADS;
const NORM_EPS: f32 = 1e-12;

pub(super) struct Bert {
    words: WordTable,
    positions: Matrix,
    token_types: Matrix,
    norm: LayerNorm,
    blocks: Vec<Block>,
}

impl Bert {
    pub(super) fn load(bytes: Vec<u8>) -> Result<Self> {
        let mut weights = Weights::open(bytes)?;
        weights.check_positions()?;
        let positions =
            weights.matrix("embeddings.position_embeddings.weight", POSITIONS, WIDTH)?;
        let token_types = weights.matrix("embeddings.token_type_embeddings.weight", 2, WIDTH)?;
        let norm = LayerNorm::load(&mut weights, "embeddings.LayerNorm")?;
        // The serialized pooler is part of the ABI. E5 pools the last hidden state itself.
        Affine::load(&mut weights, "pooler.dense", WIDTH, WIDTH)?;
        let blocks = (0..LAYERS)
            .map(|i| Block::load(&mut weights, i))
            .collect::<Result<_>>()?;
        let words = weights.into_words()?;
        Ok(Self {
            words,
            positions,
            token_types,
            norm,
            blocks,
        })
    }

    pub(super) fn forward(&self, ids: &[u32]) -> Result<Vec<f32>> {
        if !(2..=MAX_TOKENS).contains(&ids.len()) {
            return Err(Error::new("invalid E5 token count"));
        }
        let mut x = Array2::zeros((ids.len(), WIDTH));
        let positions = self.positions.view();
        let token_types = self.token_types.view();
        for (i, &id) in ids.iter().enumerate() {
            for (j, value) in self.words.row(id)?.enumerate() {
                x[[i, j]] = value + token_types[[0, j]] + positions[[i, j]];
            }
        }
        self.norm.apply(&mut x)?;
        for block in &self.blocks {
            x = block.forward(x)?;
        }
        // There is no padding. Every input position, including both special tokens,
        // participates in self-attention and in the mean.
        Ok(x.mean_axis(Axis(0))
            .expect("nonempty token sequence")
            .to_vec())
    }
}

struct Affine {
    weight: Matrix,
    bias: Array1<f32>,
}

impl Affine {
    fn load(weights: &mut Weights, name: &str, input: usize, output: usize) -> Result<Self> {
        Ok(Self {
            weight: weights.matrix(&format!("{name}.weight"), output, input)?,
            bias: weights.vector(&format!("{name}.bias"), output)?,
        })
    }

    fn apply(&self, input: &Array2<f32>) -> Array2<f32> {
        let weight = self.weight.view();
        let mut out = input
            .as_slice()
            .zip(weight.as_slice())
            .and_then(|(x, w)| crate::compute::linear(x, w, weight.ncols(), weight.nrows()))
            .and_then(|values| Array2::from_shape_vec((input.nrows(), weight.nrows()), values).ok())
            .unwrap_or_else(|| input.dot(&weight.t()));
        out += &self.bias;
        out
    }
}

struct LayerNorm {
    scale: Array1<f32>,
    bias: Array1<f32>,
}

impl LayerNorm {
    fn load(weights: &mut Weights, name: &str) -> Result<Self> {
        Ok(Self {
            scale: weights.vector(&format!("{name}.weight"), WIDTH)?,
            bias: weights.vector(&format!("{name}.bias"), WIDTH)?,
        })
    }

    fn apply(&self, x: &mut Array2<f32>) -> Result<()> {
        for mut row in x.rows_mut() {
            let mut mean = 0.;
            let mut m2 = 0.;
            for (i, &value) in row.iter().enumerate() {
                let delta = value - mean;
                mean += delta / (i + 1) as f32;
                m2 += delta * (value - mean);
            }
            if !m2.is_finite() {
                return Err(Error::new("non-finite E5 activation"));
            }
            let inv = (m2 / row.len() as f32 + NORM_EPS).sqrt().recip();
            for (j, value) in row.iter_mut().enumerate() {
                *value = (*value - mean) * inv * self.scale[j] + self.bias[j];
                if !value.is_finite() {
                    return Err(Error::new("non-finite E5 layer output"));
                }
            }
        }
        Ok(())
    }
}

struct Block {
    query: Affine,
    key: Affine,
    value: Affine,
    attention: Affine,
    attention_norm: LayerNorm,
    intermediate: Affine,
    output: Affine,
    output_norm: LayerNorm,
}

impl Block {
    fn load(weights: &mut Weights, index: usize) -> Result<Self> {
        let path = |name: &str| format!("encoder.layer.{index}.{name}");
        Ok(Self {
            query: Affine::load(weights, &path("attention.self.query"), WIDTH, WIDTH)?,
            key: Affine::load(weights, &path("attention.self.key"), WIDTH, WIDTH)?,
            value: Affine::load(weights, &path("attention.self.value"), WIDTH, WIDTH)?,
            attention: Affine::load(weights, &path("attention.output.dense"), WIDTH, WIDTH)?,
            attention_norm: LayerNorm::load(weights, &path("attention.output.LayerNorm"))?,
            intermediate: Affine::load(weights, &path("intermediate.dense"), WIDTH, INTERMEDIATE)?,
            output: Affine::load(weights, &path("output.dense"), INTERMEDIATE, WIDTH)?,
            output_norm: LayerNorm::load(weights, &path("output.LayerNorm"))?,
        })
    }

    fn forward(&self, mut x: Array2<f32>) -> Result<Array2<f32>> {
        let context = attention(
            self.query.apply(&x),
            self.key.apply(&x),
            self.value.apply(&x),
        )?;
        x += &self.attention.apply(&context);
        self.attention_norm.apply(&mut x)?;
        let mut hidden = self.intermediate.apply(&x);
        hidden.mapv_inplace(gelu);
        x += &self.output.apply(&hidden);
        self.output_norm.apply(&mut x)?;
        Ok(x)
    }
}

fn gelu(x: f32) -> f32 {
    0.5 * x * (1. + libm::erff(x * std::f32::consts::FRAC_1_SQRT_2))
}

fn attention(mut q: Array2<f32>, k: Array2<f32>, v: Array2<f32>) -> Result<Array2<f32>> {
    let scale = (HEAD_WIDTH as f32).sqrt().recip();
    // Each head has its own token-by-token softmax. Reuse its query columns for
    // the corresponding context after the last read.
    for head in 0..HEADS {
        let span = s![.., head * HEAD_WIDTH..(head + 1) * HEAD_WIDTH];
        let mut scores = q.slice(span).dot(&k.slice(span).t());
        for mut row in scores.rows_mut() {
            let largest = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            row.mapv_inplace(|v| ((v - largest) * scale).exp());
            let sum = row.sum();
            if !sum.is_finite() || sum <= 0. {
                return Err(Error::new("invalid E5 attention distribution"));
            }
            row /= sum;
        }
        ndarray::linalg::general_mat_mul(1., &scores, &v.slice(span), 0., &mut q.slice_mut(span));
    }
    Ok(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ndarray::array;

    #[test]
    fn fp32_dense_gelu_and_post_norm_follow_the_fixed_architecture() {
        let layer = Affine {
            weight: Matrix::Decoded(array![[1., 2., 3.], [-1., 1., 0.]]),
            bias: array![-1., 3.],
        };
        assert_eq!(
            layer.apply(&array![[1., 2., 3.], [2., 1., 1.]]),
            array![[13., 4.], [6., 2.]]
        );
        assert!((gelu(1.) - 0.8413447).abs() < 1e-7);
        assert!((gelu(-1.) + 0.15865526).abs() < 1e-7);
        let norm = LayerNorm {
            scale: array![1., 2.],
            bias: array![0., 1.],
        };
        let mut data = array![[7., 7.], [-1e-6, 1e-6]];
        norm.apply(&mut data).unwrap();
        assert_eq!(data.row(0), array![0., 1.]);
        assert!((data[[1, 0]] + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((data[[1, 1]] - 1. - std::f32::consts::SQRT_2).abs() < 1e-6);
        assert!(norm.apply(&mut array![[f32::INFINITY, 0.]]).is_err());
    }

    #[test]
    fn unavailable_backend_reuses_the_cpu_projection_and_bias() {
        use crate::compute::{GpuBackend, GpuError, with_backend};
        #[cfg(target_os = "macos")]
        let unavailable = GpuBackend::Cuda;
        #[cfg(not(target_os = "macos"))]
        let unavailable = GpuBackend::Mps;
        let layer = Affine {
            weight: Matrix::Decoded(array![[1., 2.], [3., 4.]]),
            bias: array![-1., 1.],
        };
        let (output, report) = with_backend(true, unavailable, || layer.apply(&array![[2., 3.]]));
        assert_eq!(output, array![[7., 19.]]);
        assert_eq!(report.gpu_ops, 0);
        assert_eq!(report.fallback, Some(GpuError::Unsupported));
    }

    #[test]
    #[ignore = "requires a local GPU"]
    fn gpu_block_preserves_synthetic_e5_output() {
        let affine = |input, output| Affine {
            weight: Matrix::Decoded(Array2::from_shape_fn((output, input), |(i, j)| {
                ((i * 3 + j * 7) % 17) as f32 / 1024. - 0.007
            })),
            bias: Array1::from_elem(output, 0.001),
        };
        let norm = || LayerNorm {
            scale: Array1::ones(WIDTH),
            bias: Array1::zeros(WIDTH),
        };
        let block = Block {
            query: affine(WIDTH, WIDTH),
            key: affine(WIDTH, WIDTH),
            value: affine(WIDTH, WIDTH),
            attention: affine(WIDTH, WIDTH),
            attention_norm: norm(),
            intermediate: affine(WIDTH, INTERMEDIATE),
            output: affine(INTERMEDIATE, WIDTH),
            output_norm: norm(),
        };
        let x = Array2::from_shape_fn((5, WIDTH), |(i, j)| ((i + j * 3) % 13) as f32 / 16. - 0.25);
        let cpu = block.forward(x.clone()).unwrap();
        let (gpu, report) = crate::compute::with_device(true, || block.forward(x).unwrap());
        assert_eq!(report.fallback, None);
        assert_eq!(report.gpu_ops, 6);
        for (a, b) in cpu.iter().zip(gpu.iter()) {
            assert!((a - b).abs() < 1e-4);
        }
    }

    #[test]
    fn attention_is_bidirectional_and_each_head_has_its_own_stable_softmax() {
        let mut q = Array2::zeros((2, WIDTH));
        let mut k = q.clone();
        let mut v = q.clone();
        // Exactly representable logits. The first head's scaled gap is sqrt(2).
        q[[0, 0]] = 1.;
        k[[0, 0]] = 1024.;
        k[[1, 0]] = 1032.;
        v[[1, 0]] = 1.;
        v[[1, HEAD_WIDTH]] = 2.;
        let out = attention(q.clone(), k.clone(), v.clone()).unwrap();
        assert!((out[[0, 0]] - 0.8044297).abs() < 1e-6);
        assert_eq!(out[[1, 0]], 0.5);
        assert_eq!(out[[0, HEAD_WIDTH]], 1.);
        q[[1, 0]] = f32::NAN;
        assert!(attention(q, k, v).is_err());
    }
}
