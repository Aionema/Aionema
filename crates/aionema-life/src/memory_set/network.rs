//! Row-major FP32 layers with separate [output, input] projections.
use super::*;
use ndarray::{ArrayView1, ArrayView2, Axis, concatenate, s};

pub(super) struct Encoded {
    pub h: Matrix,
    pub logits: Vec<[f32; 4]>,
}

pub(super) type Observer<'a> = dyn FnMut(&'static str, &Matrix) -> Result<()> + 'a;

fn checked(m: Matrix) -> Result<Matrix> {
    require(m.iter().all(|v| v.is_finite()), "non-finite set activation")?;
    Ok(m)
}

fn silu(mut m: Matrix) -> Matrix {
    m.mapv_inplace(|v| v * sigmoid(v));
    m
}

fn mask(m: &mut Matrix, enabled: &[bool]) {
    for (mut row, &on) in m.rows_mut().into_iter().zip(enabled) {
        if !on {
            row.fill(0.);
        }
    }
}

pub(super) fn pack(batch: &[Input]) -> Matrix {
    let count = batch.iter().map(|a| a.valid.len()).sum::<usize>();
    let mut x = Vec::with_capacity(count * 1584);
    for a in batch {
        for i in 0..a.valid.len() {
            x.extend_from_slice(&a.q);
            x.extend_from_slice(&a.v[i]);
            x.extend(a.q.iter().zip(&a.v[i]).map(|(q, v)| q * v));
            x.extend(a.q.iter().zip(&a.v[i]).map(|(q, v)| (q - v).abs()));
            x.extend_from_slice(&a.f[i]);
            x.extend(a.known[i].iter().copied().map(f32::from));
        }
    }
    Matrix::from_shape_vec((count, 1584), x).expect("validated features")
}

impl Model {
    fn linear(&self, name: &str, x: &Matrix) -> Result<Matrix> {
        let layer = &self.layers[name];
        let w = &layer.weight;
        let mut y = if w.len() >= 16_384 && x.nrows() <= 4096 && x.nrows() * w.len() <= (1 << 30) {
            x.as_slice()
                .zip(w.as_slice())
                .and_then(|(input, weight)| {
                    crate::compute::linear(input, weight, w.ncols(), w.nrows())
                })
                .and_then(|data| Matrix::from_shape_vec((x.nrows(), w.nrows()), data).ok())
        } else {
            None
        }
        .unwrap_or_else(|| x.dot(&w.t()));
        y += &ArrayView1::from(&layer.bias);
        checked(y)
    }

    fn norm(&self, name: &str, x: &Matrix) -> Result<Matrix> {
        let layer = &self.layers[name];
        let weight = layer.weight.row(0);
        let mut y = x.clone();
        for mut row in y.rows_mut() {
            let mean = row.sum() / (row.len() as f32);
            let var = row.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / (row.len() as f32);
            require(var.is_finite(), "non-finite normalization variance")?;
            let scale = 1. / (var + 1e-5).sqrt();
            for (j, v) in row.iter_mut().enumerate() {
                *v = (*v - mean) * scale * weight[j] + layer.bias[j];
            }
        }
        checked(y)
    }

    pub(super) fn mlp(&self, name: &str, x: &Matrix) -> Result<Matrix> {
        let first = silu(self.linear(&format!("{name}.0"), x)?);
        self.linear(&format!("{name}.2"), &first)
    }

    pub(super) fn project(&self, batch: &[Input]) -> Result<(Matrix, Matrix)> {
        for input in batch {
            input.validate()?;
        }
        let x = pack(batch);
        if x.nrows() == 0 {
            return Ok((Matrix::zeros((0, WIDTH)), Matrix::zeros((0, 24))));
        }
        let first = silu(self.norm("input.1", &self.linear("input.0", &x)?)?);
        let mut h = silu(self.norm("input.5", &self.linear("input.4", &first)?)?);
        let valid: Vec<bool> = batch.iter().flat_map(|a| a.valid.iter().copied()).collect();
        mask(&mut h, &valid);
        let edges: Vec<f32> = batch
            .iter()
            .flat_map(|a| &a.rel)
            .flatten()
            .flatten()
            .copied()
            .collect();
        let r = Matrix::from_shape_vec((edges.len() / 32, 32), edges).expect("validated relations");
        Ok((h, self.mlp("relation", &r)?))
    }

    fn attend(
        &self,
        name: &str,
        query: &Matrix,
        context: &Matrix,
        visible: impl Fn(usize, usize) -> bool,
        bias: Option<ArrayView2<'_, f32>>,
    ) -> Result<Matrix> {
        let project =
            |kind: &str, input: &Matrix| self.linear(&format!("{name}.attention.{kind}"), input);
        let q = project("q", query)?;
        let k = project("k", context)?;
        let v = project("v", context)?;
        let mut heads = Matrix::zeros(query.dim());
        let mut enabled = vec![false; query.nrows()];
        let mut scores = [0f32; MAX_CANDIDATES];
        for i in 0..q.nrows() {
            let keys: Vec<_> = (0..k.nrows()).filter(|&j| visible(i, j)).collect();
            if keys.is_empty() {
                continue;
            }
            enabled[i] = true;
            for head in 0..8 {
                let c = head * 32;
                let query = q.slice(s![i, c..c + 32]);
                let mut max = f32::NEG_INFINITY;
                for &j in &keys {
                    let b = bias.as_ref().map_or(0., |m| m[(i * k.nrows() + j, head)]);
                    let score = query.dot(&k.slice(s![j, c..c + 32])) / (32f32).sqrt() + b;
                    scores[j] = score;
                    max = max.max(score);
                }
                let mut sum = 0.;
                for &j in &keys {
                    scores[j] = (scores[j] - max).exp();
                    sum += scores[j];
                }
                for &j in &keys {
                    let w = scores[j] / sum;
                    let values = v.slice(s![j, c..c + 32]);
                    heads.slice_mut(s![i, c..c + 32]).scaled_add(w, &values);
                }
            }
        }
        let mut out = project("o", &heads)?;
        // An empty row does not receive even the output projection's bias.
        mask(&mut out, &enabled);
        Ok(out)
    }

    fn cross(
        &self,
        name: &str,
        query: &Matrix,
        context: &Matrix,
        rows: &[bool],
        keys: &[bool],
    ) -> Result<Matrix> {
        let q = self.norm(&format!("{name}.query_norm"), query)?;
        let k = self.norm(&format!("{name}.context_norm"), context)?;
        let mut result = self.attend(name, &q, &k, |i, j| rows[i] && keys[j], None)?;
        result += query;
        mask(&mut result, rows);
        checked(result)
    }

    pub(super) fn encode(
        &self,
        a: &Input,
        mut h: Matrix,
        bias: ArrayView2<'_, f32>,
        mut observer: Option<&mut Observer<'_>>,
    ) -> Result<Encoded> {
        let mut tap = |key: &'static str, m: &Matrix| match observer.as_deref_mut() {
            Some(f) => f(key, m),
            None => Ok(()),
        };
        let n = h.nrows();
        tap("h0", &h)?;
        for (l, key) in ["h1", "h2", "h3"].into_iter().enumerate() {
            let name = format!("blocks.{l}");
            let u = self.norm(&format!("{name}.norm1"), &h)?;
            let b = bias.slice(s![.., l * 8..l * 8 + 8]);
            h += &self.attend(
                &name,
                &u,
                &u,
                |i, j| a.valid[i] && a.valid[j] && a.visible[i][j],
                Some(b),
            )?;
            mask(&mut h, &a.valid);
            let y = self.norm(&format!("{name}.norm2"), &h)?;
            h += &self.mlp(&format!("{name}.ff"), &y)?;
            mask(&mut h, &a.valid);
            tap(key, &h)?;
        }
        let mut h = self.norm("final_norm", &h)?;
        mask(&mut h, &a.valid);
        tap("H", &h)?;
        let mut base = self.linear("base", &h)?;
        mask(&mut base, &a.valid);
        let active = a.person_ok && a.pattern.count_ones() >= 2 && a.valid.contains(&true);
        let available = a.state_mask.map(|v| v && active);
        let mut p0 = Matrix::zeros((6, WIDTH));
        let mut start = 0;
        for (i, width) in STATE_WIDTHS.into_iter().enumerate() {
            if available[i] {
                let state =
                    Matrix::from_shape_vec((1, width), a.state[start..start + width].to_vec())
                        .expect("validated state");
                let p = self.linear(&format!("project.{i}"), &state)?;
                p0.row_mut(i).assign(&p.row(0));
            }
            start += width;
        }
        tap("p0", &p0)?;
        let past = Matrix::from_shape_fn((n, 9), |(i, j)| a.past[i][j]);
        let mut u = self.linear("past", &past)?;
        for (i, mut row) in u.rows_mut().into_iter().enumerate() {
            if a.past[i][8] == 0. {
                row.fill(0.);
            }
        }
        u += &h;
        let p1 = self.cross("read_set", &p0, &u, &available, &a.valid)?;
        tap("p1", &p1)?;
        let z = self.cross("read_person", &u, &p1, &a.valid, &available)?;
        tap("z", &z)?;
        let personal = self.mlp("personal", &concatenate![Axis(1), h, z])?;
        let logits = (0..n)
            .map(|i| {
                [
                    base[(i, 0)],
                    base[(i, 1)],
                    base[(i, 2)],
                    if active && a.valid[i] {
                        personal[(i, 0)]
                    } else {
                        0.
                    },
                ]
            })
            .collect();
        Ok(Encoded { h, logits })
    }
}
