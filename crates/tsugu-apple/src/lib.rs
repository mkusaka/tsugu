//! Optional Apple Silicon matrix kernels. This is the only inference crate
//! allowed to perform FFI or read shared Metal buffers.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(feature = "metal")]
mod gpu;
#[cfg(feature = "metal")]
pub use gpu::PackedMatrix;

#[cfg(feature = "accelerate")]
#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn cblas_sgemm(
        layout: i32,
        trans_a: i32,
        trans_b: i32,
        m: i32,
        n: i32,
        k: i32,
        alpha: f32,
        a: *const f32,
        lda: i32,
        b: *const f32,
        ldb: i32,
        beta: f32,
        c: *mut f32,
        ldc: i32,
    );
}

/// Multiply a row-major token batch by transposed row-major weights.
#[cfg(feature = "accelerate")]
pub fn project(tokens: &[f32], weights: &[f32], cols: usize) -> Option<Vec<f32>> {
    if cols == 0
        || tokens.is_empty()
        || weights.is_empty()
        || !tokens.len().is_multiple_of(cols)
        || !weights.len().is_multiple_of(cols)
    {
        return None;
    }
    let m = i32::try_from(tokens.len() / cols).ok()?;
    let n = i32::try_from(weights.len() / cols).ok()?;
    let k = i32::try_from(cols).ok()?;
    let mut out = vec![0.0; (m as usize).checked_mul(n as usize)?];
    const ROW_MAJOR: i32 = 101;
    const NO_TRANS: i32 = 111;
    const TRANS: i32 = 112;
    // SAFETY: Inputs are contiguous m x k and n x k matrices. Integer
    // dimensions were checked, output is a separate m x n allocation.
    unsafe {
        cblas_sgemm(
            ROW_MAJOR,
            NO_TRANS,
            TRANS,
            m,
            n,
            k,
            1.0,
            tokens.as_ptr(),
            k,
            weights.as_ptr(),
            k,
            0.0,
            out.as_mut_ptr(),
            n,
        );
    }
    Some(out)
}
