//! A/B comparisons with the original allocating prompt projection.
use super::*;

fn fixture(kind: u64, cols: usize, rows: usize) -> Matrix {
    let (size, width) = match kind {
        0 => (4, 1),
        1 | 30 => (2, 1),
        6 => (22, 32),
        8 => (34, 32),
        12 => (144, 256),
        13 => (176, 256),
        14 => (210, 256),
        _ => unreachable!(),
    };
    let stride = cols / width * size;
    let mut data: Vec<u8> = (0..rows * stride)
        .map(|i| ((i * 37 + i / 19) % 251) as u8)
        .collect();
    for (i, b) in data.chunks_exact_mut(size).enumerate() {
        let f = (i % 19) as f32 * 0.25 - 1.0;
        match kind {
            0 => b.copy_from_slice(&f.to_le_bytes()),
            1 => b.copy_from_slice(&(0x3400u16 + (i % 1000) as u16).to_le_bytes()),
            30 => b.copy_from_slice(&f.to_le_bytes()[2..]),
            _ => {
                let offset = if kind == 14 { 208 } else { 0 };
                b[offset..offset + 2].copy_from_slice(&0x1800u16.to_le_bytes());
                if matches!(kind, 12 | 13) {
                    b[2..4].copy_from_slice(&0x1c00u16.to_le_bytes());
                }
            }
        }
    }
    Matrix {
        data: Source::Memory(Arc::new(data)),
        start: 0,
        cols,
        rows,
        kind,
        stride,
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
        gpu: Arc::default(),
    }
}

fn tokens(cols: usize, count: usize) -> Vec<Vec<f32>> {
    (0..count)
        .map(|t| {
            (0..cols)
                .map(|i| ((i * 11 + t) % 23) as f32 / 23.0 - 0.5)
                .collect()
        })
        .collect()
}

fn original(matrix: &Matrix, x: &[Vec<f32>]) -> Vec<Vec<f32>> {
    let mut transposed = vec![0.0; matrix.rows * x.len()];
    transposed
        .par_chunks_exact_mut(x.len())
        .with_min_len(64)
        .enumerate()
        .for_each(|(i, out)| {
            let bytes = matrix.bytes(i);
            let row: Vec<f32> = match matrix.kind {
                0 => bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|v| f32::from_le_bytes(*v))
                    .collect(),
                1 => bytes.as_chunks::<2>().0.iter().map(|v| half(v)).collect(),
                30 => bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|v| f32::from_le_bytes([0, 0, v[0], v[1]]))
                    .collect(),
                6 => bytes
                    .as_chunks::<22>()
                    .0
                    .iter()
                    .flat_map(decode_q5)
                    .collect(),
                8 => bytes
                    .as_chunks::<34>()
                    .0
                    .iter()
                    .flat_map(|block| {
                        let scale = half(block);
                        block[2..].iter().map(move |&v| scale * v as i8 as f32)
                    })
                    .collect(),
                _ => {
                    let mut result = vec![0.0; matrix.cols];
                    let size = matrix.stride / (matrix.cols / 256);
                    for (block, out) in bytes
                        .chunks_exact(size)
                        .zip(result.as_chunks_mut::<256>().0)
                    {
                        decode_k(block, out);
                    }
                    result
                }
            };
            for (value, token) in out.iter_mut().zip(x) {
                let mut lanes = [0.0; 8];
                let (weights, tail) = row.as_chunks::<8>();
                let (inputs, rest) = token.as_chunks::<8>();
                for (a, b) in weights.iter().zip(inputs) {
                    for j in 0..8 {
                        lanes[j] += a[j] * b[j];
                    }
                }
                *value = lanes.iter().sum::<f32>()
                    + tail.iter().zip(rest).map(|(a, b)| a * b).sum::<f32>();
            }
        });
    let mut output = vec![vec![0.0; matrix.rows]; x.len()];
    for (i, row) in transposed.chunks_exact(x.len()).enumerate() {
        for (column, &value) in output.iter_mut().zip(row) {
            column[i] = value;
        }
    }
    output
}

#[test]
fn cpu_prefill_matches_allocating_kernel() {
    for (kind, cols) in [
        (0, 29),
        (1, 17),
        (30, 33),
        (6, 96),
        (8, 128),
        (12, 256),
        (13, 512),
        (14, 768),
    ] {
        let matrix = fixture(kind, cols, 23);
        for count in [2, 3, 4, 5, 7, 8, 13, 32] {
            let x = tokens(cols, count);
            let expected = original(&matrix, &x);
            let got = matrix.batch(&x);
            assert_eq!(expected, got, "kind={kind} batch={count}");
        }
    }
}

#[cfg(feature = "probes")]
#[test]
#[ignore = "manual CPU projection comparison, run optimized"]
fn benchmark_prefill() {
    use std::hint::black_box;
    use std::time::Instant;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let shapes = [
        (8, 768, 2304, 12),
        (13, 768, 3072, 12),
        (14, 768, 2304, 12),
        (6, 896, 4864, 24),
        (30, 896, 4864, 24),
    ];
    for (kind, cols, rows, count) in shapes {
        let matrix = fixture(kind, cols, rows);
        let x = tokens(cols, count);
        let [old, new] = pool.install(|| {
            assert_eq!(original(&matrix, &x), matrix.batch(&x));
            let mut samples = [Vec::new(), Vec::new()];
            for i in 0..15 {
                for idx in [i % 2, 1 - i % 2] {
                    let start = Instant::now();
                    let out = if idx == 0 {
                        original(black_box(&matrix), &x)
                    } else {
                        black_box(&matrix).batch(&x)
                    };
                    black_box(out);
                    samples[idx].push(start.elapsed().as_micros());
                }
            }
            samples.map(|mut v| {
                v.sort_unstable();
                v[7]
            })
        });
        let ratio = old as f64 / new as f64;
        println!("kind={kind} {rows}x{cols} tokens={count} median_us={old} -> {new} ({ratio:.2}x)");
    }
}
