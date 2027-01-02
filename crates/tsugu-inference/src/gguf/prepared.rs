//! Optional load-time expansion of resident weight matrices. Never read an
//! entire paged checkpoint or allocate above the caller's byte budget.
use super::{Matrix, Source};
use rayon::prelude::*;
use std::sync::Arc;

impl Matrix {
    // Expanded weights use the same eight accumulation lanes for
    // singleton and batched CPU projection, even when columns are odd.
    pub(crate) fn prepared_cpu(&self) -> bool {
        self.resident_cpu() && matches!(self.data, Source::Prepared(_))
    }

    // Independent embeddings need only the selected rows at inference.
    // Keep expanding tables that would otherwise pin a whole packed file.
    pub(crate) fn expand_lookup(&mut self, remaining: usize) -> Option<usize> {
        if matches!(&self.data, Source::Memory(bytes)
            if self.start == 0 && bytes.len() == self.rows * self.stride)
        {
            return None;
        }
        self.expand(remaining)
    }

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

pub(super) fn project(weights: &[f32], cols: usize, tokens: &[Vec<f32>]) -> Vec<Vec<f32>> {
    if let [token] = tokens {
        return vec![project_one(weights, cols, token)];
    }
    let rows = weights.len() / cols;
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    if std::env::var("TSUGU_BACKEND").as_deref() == Ok("accelerate") {
        let flat = tokens.concat();
        if let Some(values) = tsugu_apple::project(&flat, weights, cols) {
            #[cfg(all(test, feature = "probes"))]
            crate::backend_parity::projected(tokens.len());
            return values.chunks_exact(rows).map(<[f32]>::to_vec).collect();
        }
    }
    let prompt = super::Prompt::new(tokens, cols);
    let mut out = vec![0.0; rows * tokens.len()];
    out.par_chunks_exact_mut(tokens.len())
        .with_min_len(64)
        .zip(weights.par_chunks_exact(cols))
        .for_each(|(target, row)| prompt.project(row, target));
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
        // The first two rows fit, but the last row extends past EOF.
        let truncated = short.tensors.get("short").unwrap();
        assert_eq!(
            truncated
                .paged_logits(&[1.; 4], 2, &mut Vec::new(), &|| true)
                .unwrap_err(),
            "cancelled"
        );
        assert_eq!(
            truncated
                .paged_logits(&[1.; 4], 2, &mut Vec::new(), &|| false)
                .unwrap_err(),
            "invalid logits"
        );
        let matrix = &f.tensors["projection"];
        let mut partial = Vec::new();
        for n in 1..3 {
            assert_eq!(
                matrix
                    .paged_logits(&[1.; 4], 1, &mut partial, &|| true)
                    .unwrap_err(),
                "cancelled"
            );
            assert_eq!(partial.len(), n);
        }
        matrix
            .paged_logits(&[1.; 4], 1, &mut partial, &|| true)
            .unwrap();
        assert_eq!(partial, [14., 30., 46.]);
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
        assert_eq!(token.expand_lookup(usize::MAX), None);
        assert!(matches!(token.data, Source::Memory(_)));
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
        // A lookup from a larger packed allocation still uses its budget.
        let mut shared = token.clone();
        assert_eq!(shared.expand_lookup(47), None);
        assert_eq!(shared.expand_lookup(48), Some(48));
        assert_eq!(shared.row(0), token.row(0));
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
