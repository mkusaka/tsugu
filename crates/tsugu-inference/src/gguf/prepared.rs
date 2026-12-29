//! Optional load-time expansion of resident weight matrices. Never read an
//! entire paged checkpoint or allocate above the caller's byte budget.
use super::{Matrix, Source};
use rayon::prelude::*;
use std::sync::Arc;

impl Matrix {
    pub(crate) fn expand(&mut self, remaining: usize) -> Option<usize> {
        let count = self.rows.checked_mul(self.cols)?;
        let used = count.checked_mul(size_of::<f32>())?;
        if used > remaining || !matches!(self.data, Source::Memory(_)) {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(count).ok()?;
        data.resize(count, 0.0);
        data.par_chunks_exact_mut(self.cols)
            .with_min_len(64)
            .enumerate()
            .for_each(|(i, row)| self.decode_into(i, row));
        self.data = Source::Prepared(Arc::new(data));
        Some(used)
    }
}

// Decode borrows the input and gives the BLAS output directly to the
// caller. Flattening and splitting are needed only for batched SGEMM.
pub(super) fn project_one(weights: &[f32], cols: usize, token: &[f32]) -> Vec<f32> {
    debug_assert_eq!(token.len(), cols);
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    if std::env::var("TSUGU_BACKEND").as_deref() == Ok("accelerate") {
        if let Some(values) = tsugu_apple::project(token, weights, cols) {
            return values;
        }
    }
    let mut output = vec![0.0; weights.len() / cols];
    output
        .par_chunks_exact_mut(1)
        .with_min_len(64)
        .zip(weights.par_chunks_exact(cols))
        .for_each(|(target, row)| super::project_row(row, &[token], target));
    output
}

pub(super) fn project(weights: &[f32], cols: usize, tokens: &[Vec<f32>]) -> Vec<Vec<f32>> {
    if let [token] = tokens {
        return vec![project_one(weights, cols, token)];
    }
    let rows = weights.len() / cols;
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    if std::env::var("TSUGU_BACKEND").as_deref() == Ok("accelerate") {
        let flat = tokens.concat();
        if let Some(values) = tsugu_apple::project(&flat, weights, cols) {
            return values.chunks_exact(rows).map(<[f32]>::to_vec).collect();
        }
    }
    let mut out = vec![0.0; rows * tokens.len()];
    out.par_chunks_exact_mut(tokens.len())
        .with_min_len(64)
        .zip(weights.par_chunks_exact(cols))
        .for_each(|(target, row)| super::project_row(row, tokens, target));
    let mut answer = vec![vec![0.0; rows]; tokens.len()];
    for (i, scores) in out.chunks_exact(tokens.len()).enumerate() {
        for (dest, score) in answer.iter_mut().zip(scores) {
            dest[i] = *score;
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expansion_obeys_cap_and_preserves_tied_weights() {
        let bytes: Vec<u8> = (0..24).flat_map(|v| (v as f32).to_le_bytes()).collect();
        let mut f = super::super::File::default();
        for (key, start) in [("blk.0.weight", 0), ("token_embd.weight", 48)] {
            f.insert_dense(
                key.to_owned(),
                Source::Memory(Arc::new(bytes.clone())),
                start,
                0,
                3,
                4,
            )
            .unwrap();
        }
        let mut token = f.matrix("token_embd.weight", 4, 3).unwrap();
        assert_eq!(token.expand(47), None);
        assert_eq!(token.expand(48), Some(48));
        assert!(matches!(token.data, Source::Prepared(_)));
        assert_eq!(token.row(0), [12., 13., 14., 15.]);
        let x = vec![1., 2., 3., 4.];
        assert_eq!(token.mul(&x), [140., 180., 220.]);
        assert_eq!(token.batch(std::slice::from_ref(&x)), [token.mul(&x)]);
        assert_eq!(
            token.clone().batch(&[x.clone(), x]),
            vec![vec![140., 180., 220.]; 2]
        );
        assert_eq!(token.expand(48), None);
    }
}
