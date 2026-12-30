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
            #[cfg(all(test, feature = "probes"))]
            crate::backend_parity::projected(1);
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

// Split only the output dimension. No partial dot products or changes to
// token order. Keep this opt-in because Accelerate can be threaded itself.
#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
fn split_batch(flat: &[f32], weights: &[f32], cols: usize) -> Option<Vec<Vec<f32>>> {
    let rows = weights.len() / cols;
    let count = flat.len() / cols;
    let workers = rayon::current_num_threads().min(4);
    if workers < 2 || weights.len() < 524_288 || count < 4 {
        return None;
    }
    let tile = rows.div_ceil(workers).next_multiple_of(32);
    let pieces: Option<Vec<_>> = weights
        .par_chunks(tile * cols)
        .map(|part| tsugu_apple::project(flat, part, cols))
        .collect();
    let mut output: Vec<_> = (0..count).map(|_| Vec::with_capacity(rows)).collect();
    for part in pieces? {
        for (token, data) in output.iter_mut().zip(part.chunks_exact(part.len() / count)) {
            token.extend_from_slice(data);
        }
    }
    Some(output)
}

pub(super) fn project(weights: &[f32], cols: usize, tokens: &[Vec<f32>]) -> Vec<Vec<f32>> {
    if let [token] = tokens {
        return vec![project_one(weights, cols, token)];
    }
    let rows = weights.len() / cols;
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    if std::env::var("TSUGU_BACKEND").as_deref() == Ok("accelerate") {
        let flat = tokens.concat();
        if std::env::var("TSUGU_SPLIT_BATCH").as_deref() == Ok("1") {
            if let Some(output) = split_batch(&flat, weights, cols) {
                #[cfg(all(test, feature = "probes"))]
                crate::backend_parity::projected(tokens.len());
                return output;
            }
        }
        if let Some(values) = tsugu_apple::project(&flat, weights, cols) {
            #[cfg(all(test, feature = "probes"))]
            crate::backend_parity::projected(tokens.len());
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
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    fn split_batch_preserves_tail_rows_and_token_order() {
        let cols = 1024;
        let rows = 547;
        let inputs: Vec<_> = (0..5 * cols).map(|i| (i % 11) as f32).collect();
        let weights: Vec<_> = (0..rows * cols).map(|i| (i % 17) as f32).collect();
        let reference = tsugu_apple::project(&inputs, &weights, cols).unwrap();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let split = pool.install(|| split_batch(&inputs, &weights, cols).unwrap());
        assert_eq!(split.len(), 5);
        assert!(split.iter().all(|token| token.len() == rows));
        assert_eq!(split.concat(), reference);
    }

    #[test]
    fn partial_preparation_releases_only_expanded_packed_storage() {
        use std::io::Write;
        use std::sync::Mutex;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("tsugu-packed-{}-{nonce}", std::process::id()));
        let mut handle = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let bytes: Vec<u8> = (0..28).flat_map(|v| (v as f32).to_le_bytes()).collect();
        handle.write_all(&bytes).unwrap();
        let source = Source::Paged(Arc::new(Mutex::new(handle)));
        let mut f = super::super::File::default();
        for (key, start) in [("token", 64), ("projection", 8)] {
            f.insert_dense(key.to_owned(), source.clone(), start, 0, 3, 4)
                .unwrap();
        }
        let mut short = super::super::File::default();
        short
            .insert_dense("short".to_owned(), source.clone(), 80, 0, 3, 4)
            .unwrap();
        assert!(short.load_separately().is_err());
        drop(short);
        drop(source);
        f.load_separately().unwrap();
        std::fs::remove_file(path).unwrap();
        let mut projection = f.matrix("projection", 4, 3).unwrap();
        let mut token = f.matrix("token", 4, 3).unwrap();
        let Source::Memory(ref packed) = projection.data else {
            panic!()
        };
        assert_eq!(packed.len(), 48);
        let weak = Arc::downgrade(packed);
        assert_eq!(projection.row(0), [2., 3., 4., 5.]);
        assert_eq!(projection.expand(48), Some(48));
        assert!(weak.upgrade().is_none());
        assert_eq!(token.expand(0), None);
        assert_eq!(token.row(2), [24., 25., 26., 27.]);
        assert_eq!(projection.mul(&[1.; 4]), [14., 30., 46.]);
    }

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
