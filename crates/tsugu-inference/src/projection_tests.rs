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

fn shift_q5(block: &[u8; 22]) -> [f32; 32] {
    let d = half(block);
    let upper = u32::from_le_bytes(block[2..6].try_into().unwrap());
    let mut out = [0.0; 32];
    for i in 0..16 {
        let pair = block[i + 6];
        let first = (pair & 15) | ((((upper >> i) & 1) as u8) << 4);
        let second = (pair >> 4) | ((((upper >> (16 + i)) & 1) as u8) << 4);
        out[i] = (first as f32 - 16.0) * d;
        out[i + 16] = (second as f32 - 16.0) * d;
    }
    out
}

#[test]
fn q5_high_bits_match_shift_reference_in_all_planes() {
    for plane in 0..4 {
        for byte in 0..=255u8 {
            let mut block = [0u8; 22];
            block[..2].copy_from_slice(&0xb400u16.to_le_bytes());
            block[2 + plane] = byte;
            for (i, pair) in block[6..].iter_mut().enumerate() {
                *pair = (i as u8).wrapping_mul(29).wrapping_add(byte);
            }
            let expected = shift_q5(&block);
            assert_eq!(
                decode_q5(&block).map(f32::to_bits),
                expected.map(f32::to_bits)
            );
        }
    }
}

#[cfg(feature = "probes")]
#[test]
#[ignore = "serial Q5_0 unpack comparison, run optimized"]
fn benchmark_q5_unpack() {
    use std::{hint::black_box, time::Instant};
    let matrix = fixture(6, 896, 4864);
    let mut row = vec![0.; matrix.cols];
    let mut samples = [Vec::new(), Vec::new()];
    for trial in 0..31 {
        for arm in [trial % 2, 1 - trial % 2] {
            let start = Instant::now();
            for i in 0..matrix.rows {
                let bytes = black_box(matrix.bytes(i));
                for (target, block) in row
                    .as_chunks_mut::<32>()
                    .0
                    .iter_mut()
                    .zip(bytes.as_chunks::<22>().0)
                {
                    *target = if arm == 0 {
                        shift_q5(block)
                    } else {
                        decode_q5(block)
                    };
                }
                black_box(&row);
            }
            samples[arm].push(start.elapsed().as_micros());
        }
    }
    let [old, new] = samples.map(|mut t| {
        t.sort_unstable();
        t[15]
    });
    println!("Q5_0 unpack 4864x896 median_us={old} -> {new}");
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
                    .flat_map(shift_q5)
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
                        reference_k(block, out);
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
            let got = matrix.cpu_prefill(&x);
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
            assert_eq!(original(&matrix, &x), matrix.cpu_prefill(&x));
            let mut samples = [Vec::new(), Vec::new()];
            for i in 0..15 {
                for idx in [i % 2, 1 - i % 2] {
                    let start = Instant::now();
                    let out = if idx == 0 {
                        original(black_box(&matrix), &x)
                    } else {
                        black_box(&matrix).cpu_prefill(&x)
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

fn original_k(bytes: &[u8], x: &[f32], block_size: usize) -> f32 {
    let mut sum = [0.0; 8];
    let mut weights = [0.0; 256];
    for (b, values) in bytes.chunks_exact(block_size).zip(x.as_chunks::<256>().0) {
        reference_k(b, &mut weights);
        for (w, v) in weights
            .as_chunks::<8>()
            .0
            .iter()
            .zip(values.as_chunks::<8>().0)
        {
            for i in 0..8 {
                sum[i] += w[i] * v[i];
            }
        }
    }
    sum.iter().sum()
}

fn single_token(matrix: &Matrix, x: &[f32], baseline: bool) -> Vec<f32> {
    let size = matrix.stride / (matrix.cols / 256);
    (0..matrix.rows)
        .map(|i| {
            let bytes = matrix.bytes(i);
            match (matrix.kind, baseline) {
                (8, true) => grouped_q8(bytes, x),
                (8, false) => unrolled_q8(bytes, x),
                (_, true) => original_k(bytes, x, size),
                (_, false) => dot_k(bytes, x, size),
            }
        })
        .collect()
}

#[test]
fn cpu_decode_matches_original_reduction() {
    for kind in [8, 12, 13, 14] {
        for cols in [256, 768, 2048] {
            let matrix = fixture(kind, cols, 23);
            for x in tokens(cols, 3) {
                assert_eq!(
                    single_token(&matrix, &x, true),
                    single_token(&matrix, &x, false),
                    "kind={kind} cols={cols}"
                );
            }
        }
    }
}

#[cfg(feature = "probes")]
#[test]
#[ignore = "manual serial CPU dot comparison, run optimized"]
fn benchmark_decode() {
    use std::{hint::black_box, time::Instant};
    println!(
        "Q8 grouped -> unrolled, selected={}",
        if cfg!(target_arch = "aarch64") {
            "grouped"
        } else {
            "unrolled"
        }
    );
    for kind in [8, 12, 13, 14] {
        let matrix = fixture(kind, 768, 3072);
        let x = tokens(768, 1).pop().unwrap();
        assert_eq!(
            single_token(&matrix, &x, true),
            single_token(&matrix, &x, false)
        );
        let mut samples = [Vec::new(), Vec::new()];
        for i in 0..31 {
            for idx in [i % 2, 1 - i % 2] {
                let start = Instant::now();
                black_box(single_token(black_box(&matrix), black_box(&x), idx == 0));
                samples[idx].push(start.elapsed().as_micros());
            }
        }
        let [old, new] = samples.map(|mut v| {
            v.sort_unstable();
            v[15]
        });
        let ratio = old as f64 / new as f64;
        println!("kind={kind} 3072x768 median_us={old} -> {new} ({ratio:.2}x)");
    }
}

#[test]
fn grouped_projection_preserves_each_token_bitwise() {
    // Exercise complete groups and every remainder. A non-multiple
    // of eight uses the general row path, including its scalar tail.
    for cols in [31, 32, 248, 256, 263, 768, 896, 4864] {
        let row = tokens(cols, 1).pop().unwrap();
        let inputs = tokens(cols, 32);
        for count in 1..=32 {
            let mut expected = vec![0.0; count];
            let mut actual = vec![0.0; count];
            project_row(&row, &inputs[..count], &mut expected);
            Prompt::new(&inputs[..count], cols).project(&row, &mut actual);
            assert!(
                actual
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "cols={cols} tokens={count}"
            );
        }
    }
}

#[test]
fn short_parallel_prompts_skip_serial_packing() {
    let x = tokens(768, 12);
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            for count in [3, 4, 10, 11, 12] {
                let prompt = Prompt::new(&x[..count], 768);
                let packed = count >= 12 || (threads == 1 && count >= 4);
                assert_eq!(!prompt.blocks.is_empty(), packed);
                let mut got = vec![0.0; count];
                let mut expected = vec![0.0; count];
                prompt.project(&x[0], &mut got);
                project_row(&x[0], &x[..count], &mut expected);
                assert!(got
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits()));
            }
        });
    }
}

#[cfg(feature = "probes")]
#[test]
#[ignore = "serial prompt packing comparison, run optimized"]
fn benchmark_prompt_packing() {
    use std::{hint::black_box, time::Instant};

    // Include the cost of packing once per matrix. Exclude weight decoding,
    // thread scheduling, and the identical output transpose from both arms.
    for (cols, rows, count) in [
        (768, 2304, 16),
        (768, 3072, 12),
        (3072, 768, 17),
        (896, 4864, 24),
        (4864, 896, 32),
    ] {
        let weights = tokens(cols, rows);
        let x = tokens(cols, count);
        let mut y = vec![0.; count];
        let mut samples = [Vec::new(), Vec::new()];
        for i in 0..=15 {
            for arm in [i % 2, 1 - i % 2] {
                let start = Instant::now();
                if arm == 0 {
                    for row in &weights {
                        project_prompt(row, &x, black_box(&mut y));
                    }
                } else {
                    let prompt = Prompt::new(&x, cols);
                    for row in &weights {
                        prompt.project(row, black_box(&mut y));
                    }
                }
                if i > 0 {
                    samples[arm].push(start.elapsed().as_micros());
                }
            }
        }
        let [old, new] = samples.map(|mut v| {
            v.sort_unstable();
            v[7]
        });
        println!("{rows}x{cols} batch={count} median_us={old} -> {new}");
    }
}

fn reference_k(b: &[u8], out: &mut [f32; 256]) {
    if b.len() == 210 {
        let d = half(&b[208..]);
        for (g, group) in out.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            let scale = d * b[192 + g] as i8 as f32;
            let lo = (g / 8) * 64 + (g % 4) * 16;
            let hi = 128 + (g / 8) * 32 + (g % 2) * 16;
            let low = &b[lo..lo + 16];
            let high = &b[hi..hi + 16];
            for j in 0..16 {
                let l = (low[j] >> ((g / 4 % 2) * 4)) & 15;
                let h = (high[j] >> (g / 2 % 4 * 2)) & 3;
                group[j] = scale * (((h << 4) | l) as f32 - 32.0);
            }
        }
    } else {
        let d = half(b);
        let m = half(&b[2..]);
        let scales = &b[4..16];
        let is_five = b.len() == 176;
        for (g, group) in out.as_chunks_mut::<32>().0.iter_mut().enumerate() {
            let (scale, offset) = if g < 4 {
                (scales[g] & 63, scales[g + 4] & 63)
            } else {
                (
                    (scales[g + 4] & 15) | ((scales[g - 4] >> 6) << 4),
                    (scales[g + 4] >> 4) | ((scales[g] >> 6) << 4),
                )
            };
            let base = b.len() - 128 + (g / 2) * 32;
            let low = &b[base..base + 32];
            let high = &b[16..48];
            for j in 0..32 {
                let lo = (low[j] >> ((g % 2) * 4)) & 15;
                let hi = if is_five {
                    ((high[j] >> g) & 1) << 4
                } else {
                    0
                };
                group[j] = (d * scale as f32) * (lo | hi) as f32 - m * offset as f32;
            }
        }
    }
}

#[test]
fn k_unpack_preserves_all_weight_bits() {
    for size in [144, 176, 210] {
        let mut data = vec![0; size];
        let mut expected = [0.; 256];
        let mut actual = [0.; 256];
        for seed in 0..256 {
            for (i, byte) in data.iter_mut().enumerate() {
                *byte = (i * 91 + seed + i / 3) as u8;
            }
            if size == 210 {
                data[208..].copy_from_slice(&0x3800u16.to_le_bytes());
            } else {
                data[..4].copy_from_slice(&[0, 56, 0, 48]);
            }
            reference_k(&data, &mut expected);
            decode_k(&data, &mut actual);
            assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
        }
    }
}

#[cfg(feature = "probes")]
#[test]
#[ignore = "serial K-quant unpack comparison, run optimized"]
fn benchmark_k_unpack() {
    use std::{hint::black_box, time::Instant};
    for size in [144, 176, 210] {
        let data: Vec<_> = (0..8192 * size)
            .map(|i| ((i * 13 + i / 17) % 253) as u8)
            .collect();
        let mut row = [0.; 256];
        let mut samples = [Vec::new(), Vec::new()];
        for trial in 0..31 {
            for arm in [trial % 2, 1 - trial % 2] {
                let start = Instant::now();
                for block in data.chunks_exact(size) {
                    if arm == 0 {
                        reference_k(black_box(block), &mut row);
                    } else {
                        decode_k(black_box(block), &mut row);
                    }
                    black_box(&row);
                }
                samples[arm].push(start.elapsed().as_micros());
            }
        }
        let [old, new] = samples.map(|mut v| {
            v.sort_unstable();
            v[15]
        });
        println!("bytes={size} unpack_median_us old={old} new={new}");
    }
}
