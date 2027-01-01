//! Exercise the same shapes and independent f64 oracle on every host.
//! Call Apple kernels directly so a CPU fallback cannot satisfy their tests.
use super::projection_tests::{fixture, reference_row, tokens};
use super::*;

// Quantized weights use multiple blocks per row at zenz and Qwen widths.
// Dense checkpoint layouts also need to work at non-vector-aligned widths.
const SHAPES: [(u64, usize); 13] = [
    (6, 256),
    (8, 256),
    (12, 256),
    (13, 256),
    (14, 256),
    (0, 33),
    (1, 29),
    (30, 257),
    (6, 896),
    (8, 768),
    (12, 768),
    (13, 768),
    (14, 768),
];

fn compare(matrix: &Matrix, inputs: &[Vec<f32>], actual: &[f32]) {
    assert_eq!(actual.len(), matrix.rows * inputs.len());
    for row in 0..matrix.rows {
        let weights = reference_row(matrix, row);
        for (t, input) in inputs.iter().enumerate() {
            let reference = weights
                .iter()
                .zip(input)
                .map(|(w, x)| f64::from(*w) * f64::from(*x))
                .sum::<f64>();
            let value = actual[t * matrix.rows + row];
            assert!(
                (reference - f64::from(value)).abs() < 0.001,
                "type {} cols {} token {t} row {row}: {reference} vs {value}",
                matrix.kind,
                matrix.cols
            );
        }
    }
}

#[test]
fn packed_and_prepared_match_f64_reference() {
    for (kind, cols, rows, count) in SHAPES
        .into_iter()
        .map(|(kind, cols)| (kind, cols, 17, 32))
        .chain([(6, 4864, 216, 5)])
    {
        let matrix = fixture(kind, cols, rows);
        let mut prepared = matrix.clone();
        prepared.expand(usize::MAX).unwrap();
        let batch = tokens(cols, count);
        for inputs in [&batch[..1], &batch[..4], &batch[..]] {
            compare(&matrix, inputs, &matrix.batch(inputs).concat());
            compare(&matrix, inputs, &prepared.batch(inputs).concat());
        }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
#[test]
fn prepared_sgemv_matches_packed_f64_reference() {
    for (kind, cols) in SHAPES {
        let packed = fixture(kind, cols, 517);
        let mut prepared = packed.clone();
        prepared.expand(usize::MAX).unwrap();
        let Source::Prepared(weights) = &prepared.data else {
            unreachable!()
        };
        let batch = tokens(cols, 5);
        for token in &batch {
            let inputs = std::slice::from_ref(token);
            let output = tsugu_apple::project(token, weights, cols).unwrap();
            compare(&packed, inputs, &output);
            compare(&packed, inputs, &prepared.mul(token));
            assert_eq!(prepared.batch(inputs), [prepared.mul(token)]);
        }
        let output = tsugu_apple::project(&batch.concat(), weights, cols).unwrap();
        compare(&packed, &batch, &output);
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
#[test]
fn accelerate_matches_f64_reference() {
    // 517 rows cross the 512-row cap. With 4864 columns the 4 MiB
    // decoded-weight limit cuts the tile to 215 rows, leaving one row.
    for (kind, cols, rows) in SHAPES
        .into_iter()
        .map(|(kind, cols)| (kind, cols, 517))
        .chain([(6, 4864, 216)])
    {
        let matrix = fixture(kind, cols, rows);
        let batch = tokens(cols, 5);
        for inputs in [&batch[..1], &batch[..]] {
            compare(
                &matrix,
                inputs,
                &matrix.accelerated(inputs).unwrap().concat(),
            );
        }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
#[test]
fn accelerate_rejects_incomplete_rows() {
    for (input, weights, cols) in [(1, 1, 0), (0, 4, 2), (2, 0, 2), (3, 4, 2), (2, 3, 2)] {
        assert!(tsugu_apple::project(&vec![0.; input], &vec![0.; weights], cols).is_none());
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
#[test]
fn metal_rejects_invalid_layouts_before_dispatch() {
    use tsugu_apple::PackedMatrix;
    for (kind, cols) in SHAPES {
        let matrix = fixture(kind, cols, 1);
        let bytes = matrix.bytes(0);
        if matches!(kind, 0 | 1 | 30) {
            assert!(PackedMatrix::new(bytes, kind, cols, 1).is_none());
            continue;
        }
        for (width, rows) in [(0, 1), (cols, 0), (cols - 1, 1), (cols, usize::MAX)] {
            assert!(PackedMatrix::new(bytes, kind, width, rows).is_none());
        }
        assert!(PackedMatrix::new(&bytes[1..], kind, cols, 1).is_none());
        assert!(PackedMatrix::new(&[bytes, &[0]].concat(), kind, cols, 1).is_none());
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
#[test]
fn metal_matches_f64_reference_if_device_available() {
    use tsugu_apple::PackedMatrix;
    if !PackedMatrix::device_available() {
        eprintln!("No Metal device. Shader comparison skipped.");
        return;
    }
    for (kind, cols) in SHAPES {
        if matches!(kind, 0 | 1 | 30) {
            continue;
        }
        let matrix = fixture(kind, cols, 517);
        let Source::Memory(data) = &matrix.data else {
            unreachable!()
        };
        let gpu =
            PackedMatrix::new(data, kind, cols, matrix.rows).expect("Metal kernel unavailable");
        let batch = tokens(cols, 33);
        let flat = batch.concat();
        for size in [0, cols - 1, cols + 1, 33 * cols] {
            assert!(gpu.project(&flat[..size]).is_none());
        }
        for count in [1, 5, 32] {
            compare(
                &matrix,
                &batch[..count],
                &gpu.project(&flat[..count * cols]).unwrap(),
            );
        }
    }
}
