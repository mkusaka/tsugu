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
    fn cblas_sgemv(
        layout: i32,
        trans: i32,
        rows: i32,
        cols: i32,
        alpha: f32,
        matrix: *const f32,
        stride: i32,
        input: *const f32,
        input_stride: i32,
        beta: f32,
        output: *mut f32,
        output_stride: i32,
    );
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
        if m == 1 {
            // A single decoded token is a matrix-vector product. Weights
            // are n rows of k floats, with unit vector strides.
            cblas_sgemv(
                ROW_MAJOR,
                NO_TRANS,
                n,
                k,
                1.0,
                weights.as_ptr(),
                k,
                tokens.as_ptr(),
                1,
                0.0,
                out.as_mut_ptr(),
                1,
            );
            return Some(out);
        }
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

/// Listen for memory pressure on a global dispatch queue. No polling or
/// retained user context. Keep the returned source alive for the daemon.
#[cfg(feature = "pressure")]
pub fn monitor_pressure(
    notify: extern "C" fn(*mut std::ffi::c_void),
) -> dispatch2::DispatchRetained<dispatch2::DispatchSource> {
    use dispatch2::DispatchObject;
    let source = pressure_source(notify);
    source.activate();
    source
}

// The registration and cancellation handlers must be set before activation.
#[cfg(feature = "pressure")]
fn pressure_source(
    notify: extern "C" fn(*mut std::ffi::c_void),
) -> dispatch2::DispatchRetained<dispatch2::DispatchSource> {
    use dispatch2::{dispatch_source_memorypressure_flags_t as Flags, DispatchSource};
    let mask = Flags::DISPATCH_MEMORYPRESSURE_WARN.0 | Flags::DISPATCH_MEMORYPRESSURE_CRITICAL.0;
    // SAFETY: The system provides a process-lifetime source type. Memory
    // pressure takes a zero handle and a bitmask of dispatch pressure flags.
    // No Rust pointer is passed to the asynchronous callback.
    let source = unsafe {
        DispatchSource::new(
            std::ptr::addr_of!(dispatch2::_dispatch_source_type_memorypressure).cast_mut(),
            0,
            mask as usize,
            None,
        )
    };
    source.set_event_handler_f(notify);
    source
}

#[cfg(all(test, feature = "pressure"))]
#[test]
fn pressure_source_registers_warning_and_critical_then_cancels() {
    use dispatch2::{dispatch_source_memorypressure_flags_t as Flags, DispatchObject};
    use std::{
        ffi::c_void,
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };

    static REGISTERED: AtomicBool = AtomicBool::new(false);
    static CANCELLED: AtomicBool = AtomicBool::new(false);
    extern "C" fn registered(_: *mut c_void) {
        REGISTERED.store(true, Ordering::Release);
    }
    extern "C" fn cancelled(_: *mut c_void) {
        CANCELLED.store(true, Ordering::Release);
    }
    extern "C" fn ignore_pressure(_: *mut c_void) {}
    fn wait_for(flag: &AtomicBool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !flag.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "dispatch source timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    // Exercise the actual system registration without changing memory
    // pressure for the host or depending on a warning being delivered.
    let source = pressure_source(ignore_pressure);
    source.set_registration_handler_f(registered);
    source.set_cancel_handler_f(cancelled);
    source.activate();
    wait_for(&REGISTERED);
    assert_eq!(
        source.mask(),
        (Flags::DISPATCH_MEMORYPRESSURE_WARN.0 | Flags::DISPATCH_MEMORYPRESSURE_CRITICAL.0)
            as usize
    );
    source.cancel();
    wait_for(&CANCELLED);
    assert_ne!(source.testcancel(), 0);
}
