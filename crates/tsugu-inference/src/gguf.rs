//! Bounded, little-endian GGUF reader. Never allocate tensors based on a shape alone.
mod prepared;
use super::Result;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.0.len() {
            return Err("truncated GGUF".into());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn number(&mut self, width: usize) -> Result<u64> {
        let mut v = [0; 8];
        v[..width].copy_from_slice(self.take(width)?);
        Ok(u64::from_le_bytes(v))
    }
    fn count(&mut self, max: usize) -> Result<usize> {
        let v = self.number(8)?;
        if v > max as u64 {
            return Err("GGUF count exceeds limit".into());
        }
        Ok(v as usize)
    }
    fn string(&mut self) -> Result<&'a str> {
        let n = self.count(16 << 20)?;
        std::str::from_utf8(self.take(n)?).map_err(|_| "invalid metadata UTF-8".into())
    }
    fn scalar(&mut self, kind: u64) -> Result<u64> {
        let width = match kind {
            0 | 1 | 7 => 1,
            2 | 3 => 2,
            4..=6 => 4,
            10..=12 => 8,
            _ => return Err("invalid metadata type".into()),
        };
        self.number(width)
    }
}

#[derive(Default)]
pub(crate) struct File {
    pub(crate) numbers: HashMap<String, u64>,
    pub(crate) strings: HashMap<String, String>,
    pub(crate) lists: HashMap<String, Vec<String>>,
    tensors: HashMap<String, Matrix>,
}

impl File {
    pub(crate) fn make_resident(&mut self, bytes: Vec<u8>) {
        let data = Arc::new(bytes);
        for tensor in self.tensors.values_mut() {
            tensor.data = Source::Memory(data.clone());
        }
    }
    // Only called after parse_header checked that all ranges are disjoint
    // and fit the resident file cap. Separate allocations let preparation
    // release packed matrices individually, even with a partial budget.
    pub(crate) fn load_separately(&mut self) -> Result<()> {
        let mut tensors: Vec<_> = self.tensors.values_mut().collect();
        tensors.sort_unstable_by_key(|m| m.start);
        for matrix in tensors {
            *matrix = matrix.tile(0, matrix.rows).ok_or("cannot read tensor")?;
        }
        Ok(())
    }

    pub(crate) fn insert_dense(
        &mut self,
        name: String,
        data: Source,
        start: usize,
        kind: u64,
        rows: usize,
        cols: usize,
    ) -> Result<()> {
        let stride = cols * if kind == 0 { 4 } else { 2 };
        let matrix = Matrix {
            data,
            start,
            cols,
            rows,
            kind,
            stride,
            #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
            gpu: Arc::default(),
        };
        if self.tensors.insert(name, matrix).is_some() {
            return Err("duplicate tensor".into());
        }
        Ok(())
    }
    pub(crate) fn parse(data: Arc<Vec<u8>>) -> Result<Self> {
        Self::parse_header(&data, Source::Memory(data.clone()), data.len())
    }
    pub(crate) fn parse_header(bytes: &[u8], source: Source, size: usize) -> Result<Self> {
        let bounded = &bytes[..bytes.len().min(32 << 20)];
        let mut r = Reader(bounded);
        if r.take(4)? != b"GGUF" || !matches!(r.number(4)?, 2 | 3) {
            return Err("expected GGUF v2/v3".into());
        }
        let nt = r.count(32768)?;
        let nk = r.count(32768)?;
        let mut file = Self::default();
        let mut remaining_strings = 524288usize;
        for _ in 0..nk {
            let key = r.string()?.to_owned();
            match r.number(4)? {
                8 => {
                    file.strings.insert(key, r.string()?.to_owned());
                }
                9 => {
                    let kind = r.number(4)?;
                    let count = r.count(262144)?;
                    if kind == 8 {
                        remaining_strings = remaining_strings
                            .checked_sub(count)
                            .ok_or("too many string entries")?;
                        let mut values = Vec::new();
                        for _ in 0..count {
                            let value = r.string()?;
                            if value.len() > 65536 {
                                return Err("oversized vocabulary entry".into());
                            }
                            values.push(value.to_owned());
                        }
                        file.lists.insert(key, values);
                    } else {
                        for _ in 0..count {
                            r.scalar(kind)?;
                        }
                    }
                }
                kind => {
                    file.numbers.insert(key, r.scalar(kind)?);
                }
            }
        }
        let align = file.numbers.get("general.alignment").copied().unwrap_or(32);
        if !align.is_power_of_two() || align > 65536 {
            return Err("bad alignment".into());
        }
        let mut info = Vec::new();
        for _ in 0..nt {
            let name = r.string()?.to_owned();
            let dims = r.number(4)?;
            if !(1..=2).contains(&dims) {
                return Err("unsupported tensor rank".into());
            }
            let cols = r.count(1 << 20)?;
            let rows = if dims == 2 { r.count(1 << 20)? } else { 1 };
            if cols == 0 || rows == 0 {
                return Err("empty tensor".into());
            }
            let kind = r.number(4)?;
            let stride = match kind {
                0 => cols * 4,
                1 | 30 => cols * 2,
                6 if cols % 32 == 0 => cols / 32 * 22,
                8 if cols % 32 == 0 => cols / 32 * 34,
                12 if cols % 256 == 0 => cols / 256 * 144,
                13 if cols % 256 == 0 => cols / 256 * 176,
                14 if cols % 256 == 0 => cols / 256 * 210,
                _ => return Err(format!("unsupported tensor type {kind}")),
            };
            let offset = r.count(size)?;
            info.push((name, cols, rows, kind, stride, offset));
        }
        let mask = align as usize - 1;
        let base = (bounded.len() - r.0.len() + mask) & !mask;
        let mut intervals = Vec::new();
        for (name, cols, rows, kind, stride, offset) in info {
            let start = base.checked_add(offset).ok_or("bad offset")?;
            let end = stride
                .checked_mul(rows)
                .and_then(|n| start.checked_add(n))
                .ok_or("tensor overflow")?;
            if end > size {
                return Err("truncated tensor".into());
            }
            intervals.push((start, end));
            let matrix = Matrix {
                data: source.clone(),
                start,
                cols,
                rows,
                kind,
                stride,
                #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
                gpu: Arc::default(),
            };
            if file.tensors.insert(name, matrix).is_some() {
                return Err("duplicate tensor".into());
            }
        }
        if intervals.is_empty() {
            return Err("empty tensor table".into());
        }
        intervals.sort_unstable();
        if intervals.windows(2).any(|p| p[0].1 > p[1].0) {
            return Err("overlapping tensors".into());
        }
        Ok(file)
    }
    pub(crate) fn number(&self, name: &str) -> Result<usize> {
        let n = *self
            .numbers
            .get(name)
            .ok_or_else(|| format!("missing {name}"))?;
        if n == 0 || n > 1 << 20 {
            return Err("invalid model dimension".into());
        }
        Ok(n as usize)
    }
    pub(crate) fn float(&self, name: &str, default: f32) -> f32 {
        self.numbers
            .get(name)
            .map(|n| f32::from_bits(*n as u32))
            .unwrap_or(default)
    }
    pub(crate) fn has(&self, name: &str) -> bool {
        self.tensors.contains_key(name)
    }
    pub(crate) fn matrix(&mut self, name: &str, cols: usize, rows: usize) -> Result<Matrix> {
        let w = self
            .tensors
            .remove(name)
            .ok_or_else(|| format!("missing {name}"))?;
        if (w.cols, w.rows) != (cols, rows) {
            return Err(format!("wrong shape: {name}"));
        }
        Ok(w)
    }
    pub(crate) fn vector(&mut self, name: &str, n: usize) -> Result<Vec<f32>> {
        Ok(self.matrix(name, n, 1)?.row(0))
    }
}

#[derive(Clone)]
pub(crate) enum Source {
    Memory(Arc<Vec<u8>>),
    Prepared(Arc<Vec<f32>>),
    Paged(Arc<std::sync::Mutex<std::fs::File>>),
}
#[derive(Clone)]
pub(crate) struct Matrix {
    data: Source,
    start: usize,
    cols: usize,
    rows: usize,
    kind: u64,
    stride: usize,
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
    gpu: Arc<std::sync::OnceLock<Option<tsugu_apple::PackedMatrix>>>,
}

fn half(bytes: &[u8]) -> f32 {
    let bits = u16::from_le_bytes([bytes[0], bytes[1]]) as u32;
    let sign = (bits & 0x8000) << 16;
    let exp = (bits >> 10) & 31;
    let frac = bits & 1023;
    match exp {
        0 => f32::from_bits(sign | (frac as f32 * 5.960_464_5e-8).to_bits()),
        31 => f32::from_bits(sign | 0x7f800000 | (frac << 13)),
        _ => f32::from_bits(sign | ((exp + 112) << 23) | (frac << 13)),
    }
}

impl Matrix {
    // Keep paged reads serial to bound live tiles, and avoid dispatching
    // simultaneous projections to platform-specific backends.
    pub(crate) fn resident_cpu(&self) -> bool {
        !cfg!(all(
            target_os = "macos",
            target_arch = "aarch64",
            any(feature = "metal", feature = "accelerate")
        )) && !matches!(self.data, Source::Paged(_))
    }

    fn bytes(&self, i: usize) -> &[u8] {
        let begin = self.start + i * self.stride;
        let Source::Memory(data) = &self.data else {
            unreachable!("expected resident tile")
        };
        &data[begin..begin + self.stride]
    }
    // Use bounded positional reads for dense checkpoints. A truncated or
    // unavailable tile poisons the projection. The decoder rejects nonfinite
    // logits and the caller can fall back without accepting partial scores.
    fn tile(&self, first: usize, rows: usize) -> Option<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let Source::Paged(handle) = &self.data else {
            return None;
        };
        let len = self.stride.checked_mul(rows)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        bytes.resize(len, 0);
        {
            let mut file = handle.lock().ok()?;
            file.seek(SeekFrom::Start((self.start + self.stride * first) as u64))
                .ok()?;
            file.read_exact(&mut bytes).ok()?;
        }
        Some(Self {
            data: Source::Memory(Arc::new(bytes)),
            start: 0,
            rows,
            // Each page covers different weights and must own its own
            // compiled buffer, even though all pages share one file.
            #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
            gpu: Arc::default(),
            ..self.clone()
        })
    }

    pub(crate) fn row(&self, i: usize) -> Vec<f32> {
        if matches!(self.data, Source::Paged(_)) {
            return self
                .tile(i, 1)
                .map_or_else(|| vec![f32::NAN; self.cols], |tile| tile.row(0));
        }
        let mut row = vec![0.0; self.cols];
        self.decode_into(i, &mut row);
        row
    }

    // Every supported format writes all columns. In particular, each Q8_0
    // input block contributes exactly 32 f32s, with no iterator growth.
    fn decode_into(&self, i: usize, out: &mut [f32]) {
        debug_assert_eq!(out.len(), self.cols);
        if let Source::Prepared(values) = &self.data {
            out.copy_from_slice(&values[i * self.cols..(i + 1) * self.cols]);
            return;
        }
        let bytes = self.bytes(i);
        match self.kind {
            0 => {
                for (y, v) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
                    *y = f32::from_le_bytes(*v);
                }
            }
            1 => {
                for (y, v) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
                    *y = half(v);
                }
            }
            30 => {
                for (y, v) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
                    *y = f32::from_le_bytes([0, 0, v[0], v[1]]);
                }
            }
            6 => {
                for (y, v) in out
                    .as_chunks_mut::<32>()
                    .0
                    .iter_mut()
                    .zip(bytes.as_chunks::<22>().0)
                {
                    *y = decode_q5(v);
                }
            }
            8 => {
                for (y, v) in out
                    .as_chunks_mut::<32>()
                    .0
                    .iter_mut()
                    .zip(bytes.as_chunks::<34>().0)
                {
                    let scale = half(v);
                    for (dest, &q) in y.iter_mut().zip(&v[2..]) {
                        *dest = scale * q as i8 as f32;
                    }
                }
            }
            12..=14 => {
                let block_size = self.stride / (self.cols / 256);
                for (y, v) in out
                    .as_chunks_mut::<256>()
                    .0
                    .iter_mut()
                    .zip(bytes.chunks_exact(block_size))
                {
                    decode_k(v, y);
                }
            }
            _ => unreachable!("unsupported tensor format rejected by loader"),
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
    fn gpu(&self) -> Option<&tsugu_apple::PackedMatrix> {
        if self.rows * self.cols < 262144
            || std::env::var("TSUGU_BACKEND").as_deref() != Ok("metal")
        {
            return None;
        }
        let Source::Memory(data) = &self.data else {
            return None;
        };
        self.gpu
            .get_or_init(|| {
                tsugu_apple::PackedMatrix::new(
                    &data[self.start..self.start + self.rows * self.stride],
                    self.kind,
                    self.cols,
                    self.rows,
                )
            })
            .as_ref()
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    fn accelerated(&self, x: &[Vec<f32>]) -> Option<Vec<Vec<f32>>> {
        let tokens = x.concat();
        let mut results = vec![Vec::with_capacity(self.rows); x.len()];
        // Cap transient decoded weights at roughly 4 MiB per call.
        let tile_rows = ((1 << 20) / self.cols).clamp(1, 512);
        let mut tile = Vec::with_capacity(tile_rows * self.cols);
        for start in (0..self.rows).step_by(tile_rows) {
            let end = (start + tile_rows).min(self.rows);
            tile.resize((end - start) * self.cols, 0.0);
            for (i, row) in tile.chunks_exact_mut(self.cols).enumerate() {
                self.decode_into(start + i, row);
            }
            let batch = tsugu_apple::project(&tokens, &tile, self.cols)?;
            for (out, token) in results.iter_mut().zip(batch.chunks_exact(end - start)) {
                out.extend_from_slice(token);
            }
        }
        Some(results)
    }

    // Packed inference owns one decoded row per worker. Prepared matrices
    // have already been expanded within the load-time budget.
    pub(crate) fn batch(&self, x: &[Vec<f32>]) -> Vec<Vec<f32>> {
        if let Source::Prepared(values) = &self.data {
            return prepared::project(values, self.cols, x);
        }
        if matches!(self.data, Source::Paged(_)) {
            let mut result = vec![Vec::with_capacity(self.rows); x.len()];
            let rows = ((16 << 20) / self.stride).max(1);
            for start in (0..self.rows).step_by(rows) {
                let count = rows.min(self.rows - start);
                let Some(tile) = self.tile(start, count) else {
                    return vec![vec![f32::NAN; self.rows]; x.len()];
                };
                for (out, part) in result.iter_mut().zip(tile.batch(x)) {
                    out.extend(part);
                }
            }
            return result;
        }
        if x.len() == 1 {
            return vec![self.mul(&x[0])];
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
        if let Some(values) = self.gpu().and_then(|m| m.project(&x.concat())) {
            #[cfg(all(test, feature = "probes"))]
            crate::backend_parity::projected(x.len());
            return values
                .chunks_exact(self.rows)
                .map(<[f32]>::to_vec)
                .collect();
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
        if x.len() >= 4
            && self.rows * self.cols >= 262144
            && std::env::var("TSUGU_BACKEND").as_deref() == Ok("accelerate")
        {
            if let Some(out) = self.accelerated(x) {
                return out;
            }
        }
        self.cpu_prefill(x)
    }

    // The CPU A/B probe must not dispatch to BLAS or Metal. Those routines
    // use different reduction orders and have separate f64 reference tests.
    fn cpu_prefill(&self, x: &[Vec<f32>]) -> Vec<Vec<f32>> {
        debug_assert!(matches!(self.data, Source::Memory(_)) && x.len() > 1);
        let prompt = Prompt::new(x, self.cols);
        let mut transposed = vec![0.0; self.rows * x.len()];
        transposed
            .par_chunks_exact_mut(x.len())
            .with_min_len(64)
            .enumerate()
            .for_each_init(
                || vec![0.0; self.cols],
                |row, (i, out)| {
                    self.decode_into(i, row);
                    prompt.project(row, out);
                },
            );
        let mut output = vec![vec![0.0; self.rows]; x.len()];
        for (i, row) in transposed.chunks_exact(x.len()).enumerate() {
            for (column, &value) in output.iter_mut().zip(row) {
                column[i] = value;
            }
        }
        output
    }

    // Poll on the caller's thread between file reads. Resident matrices
    // retain one parallel dispatch, including Metal and prepared BLAS paths.
    pub(crate) fn logits(&self, x: &[f32], cancel: &dyn Fn() -> bool) -> Result<Vec<f32>> {
        if !matches!(self.data, Source::Paged(_)) {
            return Ok(self.mul(x));
        }
        self.paged_logits(x, ((16 << 20) / self.stride).max(1), cancel)
    }

    fn paged_logits(&self, x: &[f32], rows: usize, cancel: &dyn Fn() -> bool) -> Result<Vec<f32>> {
        let mut scores = Vec::with_capacity(self.rows);
        for first in (0..self.rows).step_by(rows) {
            if first != 0 && cancel() {
                return Err("cancelled".into());
            }
            let count = rows.min(self.rows - first);
            let tile = self.tile(first, count).ok_or("invalid logits")?;
            scores.extend(tile.mul(x));
        }
        Ok(scores)
    }

    pub(crate) fn mul(&self, x: &[f32]) -> Vec<f32> {
        debug_assert_eq!(x.len(), self.cols);
        if let Source::Prepared(values) = &self.data {
            return prepared::project_one(values, self.cols, x);
        }
        if matches!(self.data, Source::Paged(_)) {
            return self.batch(&[x.to_vec()]).pop().unwrap();
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
        if let Some(values) = self.gpu().and_then(|m| m.project(x)) {
            #[cfg(all(test, feature = "probes"))]
            crate::backend_parity::projected(1);
            return values;
        }
        let dot = |i| {
            let b = self.bytes(i);
            match self.kind {
                6 => dot_q5(b, x),
                8 => dot_q8(b, x),
                12..=14 => dot_k(b, x, self.stride / (self.cols / 256)),
                0 => b
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(x)
                    .map(|(v, x)| f32::from_le_bytes(*v) * x)
                    .sum(),
                1 => b
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(x)
                    .map(|(v, x)| half(v) * x)
                    .sum(),
                _ => b
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(x)
                    .map(|(v, x)| f32::from_le_bytes([0, 0, v[0], v[1]]) * x)
                    .sum(),
            }
        };
        if self.rows * self.cols >= 262144 {
            (0..self.rows)
                .into_par_iter()
                .with_min_len(64)
                .map(dot)
                .collect()
        } else {
            (0..self.rows).map(dot).collect()
        }
    }
}

// Lay out the same eight lanes of four prompt tokens consecutively. Each
// worker can then load both weights and inputs in a single forward pass.
// Pack just once per projection, shared across all output rows.
struct Prompt<'a> {
    tokens: &'a [Vec<f32>],
    blocks: Vec<[[f32; 8]; 4]>,
}

impl<'a> Prompt<'a> {
    fn new(tokens: &'a [Vec<f32>], cols: usize) -> Self {
        debug_assert!(tokens.iter().all(|t| t.len() == cols));
        let mut blocks = Vec::new();
        // Preparing four lanes is serial work. Short, parallel prompts
        // showed no consistent gain, so keep their direct row kernel.
        if cols >= 256
            && cols.is_multiple_of(8)
            && tokens.len() >= 4
            && (tokens.len() >= 12 || rayon::current_num_threads() == 1)
        {
            blocks.reserve_exact((tokens.len() / 4) * (cols / 8));
            for group in tokens.as_chunks::<4>().0 {
                let [a, b, c, d] = group.each_ref().map(|t| t.as_chunks::<8>().0);
                blocks.extend(
                    a.iter()
                        .zip(b)
                        .zip(c)
                        .zip(d)
                        .map(|(((&a, &b), &c), &d)| [a, b, c, d]),
                );
            }
        }
        Self { tokens, blocks }
    }

    // Keep a single vectorizable loop for both prepared and packed weights.
    #[inline(never)]
    #[allow(clippy::needless_range_loop)]
    fn project(&self, row: &[f32], out: &mut [f32]) {
        if self.blocks.is_empty() {
            return project_prompt(row, self.tokens, out);
        }
        let weights = row.as_chunks::<8>().0;
        for (k, group) in self.blocks.chunks_exact(weights.len()).enumerate() {
            let mut sum = [[0.0; 8]; 4];
            for (w, input) in weights.iter().zip(group) {
                for t in 0..4 {
                    for j in 0..8 {
                        sum[t][j] += w[j] * input[t][j];
                    }
                }
            }
            for t in 0..4 {
                out[k * 4 + t] = sum[t].iter().sum::<f32>() + 0.0;
            }
        }
        let end = self.tokens.len() / 4 * 4;
        if end != self.tokens.len() {
            project_prompt(row, &self.tokens[end..], &mut out[end..]);
        }
    }
}

// Share each weight vector among three independent dot products. Keep
// the eight original accumulation lanes per token and the final +0.0
// from the empty remainder. Narrow fixtures still use the general loop.
// Explicit fixed-size indices let the compiler vectorize the inner loop.
#[allow(clippy::needless_range_loop)]
fn project_prompt(row: &[f32], tokens: &[Vec<f32>], out: &mut [f32]) {
    let (weights, tail) = row.as_chunks::<8>();
    if tokens.len() < 3 || !tail.is_empty() {
        return project_row(row, tokens, out);
    }
    let (groups, rest) = tokens.as_chunks::<3>();
    for (k, group) in groups.iter().enumerate() {
        let input = group.each_ref().map(|v| v.as_chunks::<8>().0);
        let mut sum = [[0.0; 8]; 3];
        let count = weights
            .len()
            .min(input[0].len())
            .min(input[1].len())
            .min(input[2].len());
        for i in 0..count {
            for t in 0..3 {
                for j in 0..8 {
                    sum[t][j] += weights[i][j] * input[t][i][j];
                }
            }
        }
        for t in 0..3 {
            out[k * 3 + t] = sum[t].iter().sum::<f32>() + 0.0;
        }
    }
    if !rest.is_empty() {
        project_row(row, rest, &mut out[groups.len() * 3..])
    }
}

// Keep the same lane order as the original projection, including
// partial groups in narrow matrices used by the reference fixtures.
fn project_row(row: &[f32], tokens: &[impl AsRef<[f32]>], out: &mut [f32]) {
    let (weights, tail) = row.as_chunks::<8>();
    for (value, token) in out.iter_mut().zip(tokens) {
        let mut lanes = [0.0; 8];
        let (inputs, rest) = token.as_ref().as_chunks::<8>();
        for (w, v) in weights.iter().zip(inputs) {
            for j in 0..8 {
                lanes[j] += w[j] * v[j];
            }
        }
        *value = lanes.iter().sum::<f32>() + tail.iter().zip(rest).map(|(a, b)| a * b).sum::<f32>();
    }
}

// GGML Q5_0 stores the fifth bit of each weight in a separate 32-bit
// plane. Expand a byte at a time so the hot loop has no variable shifts.
const Q5_HIGH: [[u8; 8]; 256] = {
    let mut table = [[0; 8]; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut lane = 0;
        while lane < 8 {
            table[byte][lane] = (((byte >> lane) & 1) << 4) as u8;
            lane += 1;
        }
        byte += 1;
    }
    table
};

fn decode_q5(block: &[u8; 22]) -> [f32; 32] {
    let d = half(block);
    let mut out = [0.0; 32];
    for group in 0..2 {
        let low = Q5_HIGH[block[2 + group] as usize];
        let high = Q5_HIGH[block[4 + group] as usize];
        for lane in 0..8 {
            let i = group * 8 + lane;
            let pair = block[i + 6];
            out[i] = (((pair & 15) | low[lane]) as f32 - 16.0) * d;
            out[i + 16] = (((pair >> 4) | high[lane]) as f32 - 16.0) * d;
        }
    }
    out
}

fn dot_q5(bytes: &[u8], x: &[f32]) -> f32 {
    let mut sum = [0.0; 8];
    for (block, values) in bytes.as_chunks::<22>().0.iter().zip(x.as_chunks::<32>().0) {
        let w = decode_q5(block);
        for (a, b) in w.as_chunks::<8>().0.iter().zip(values.as_chunks::<8>().0) {
            for i in 0..8 {
                sum[i] += a[i] * b[i];
            }
        }
    }
    sum.iter().sum()
}

// The grouped loop vectorizes better on Apple Silicon. Keep the same
// accumulation order in both kernels and compare them in benchmark_decode.
#[cfg(target_arch = "aarch64")]
use self::grouped_q8 as dot_q8;
#[cfg(not(target_arch = "aarch64"))]
use self::unrolled_q8 as dot_q8;

#[cfg(any(test, target_arch = "aarch64"))]
fn grouped_q8(bytes: &[u8], x: &[f32]) -> f32 {
    let mut sum = [0.0; 8];
    for (b, a) in bytes
        .as_chunks::<34>()
        .0
        .iter()
        .zip(x.as_chunks::<32>().0.iter())
    {
        let mut partial = [0.0; 8];
        for (w, v) in b[2..]
            .as_chunks::<8>()
            .0
            .iter()
            .zip(a.as_chunks::<8>().0.iter())
        {
            for j in 0..8 {
                partial[j] += w[j] as i8 as f32 * v[j];
            }
        }
        let d = half(b);
        for j in 0..8 {
            sum[j] += partial[j] * d;
        }
    }
    sum.iter().sum()
}

#[cfg(any(test, not(target_arch = "aarch64")))]
fn unrolled_q8(bytes: &[u8], x: &[f32]) -> f32 {
    let mut sum = [0.0; 8];
    for (b, a) in bytes.as_chunks::<34>().0.iter().zip(x.as_chunks::<32>().0) {
        let d = half(b);
        for i in 0..8 {
            let partial = (0.0 + b[2 + i] as i8 as f32 * a[i])
                + b[10 + i] as i8 as f32 * a[8 + i]
                + b[18 + i] as i8 as f32 * a[16 + i]
                + b[26 + i] as i8 as f32 * a[24 + i];
            sum[i] += partial * d;
        }
    }
    sum.iter().sum()
}

// GGML superblocks store 256 weights. The packing differs for 4/5 and 6 bits.
fn decode_k(b: &[u8], out: &mut [f32; 256]) {
    match b.len() {
        144 => decode_superblock::<144>(b.try_into().unwrap(), out),
        176 => decode_superblock::<176>(b.try_into().unwrap(), out),
        210 => decode_superblock::<210>(b.try_into().unwrap(), out),
        _ => unreachable!(),
    }
}
fn decode_superblock<const N: usize>(b: &[u8; N], out: &mut [f32; 256]) {
    let packed = unpack_k_bits(b);
    if N == 210 {
        let d = half(&b[208..]);
        for (g, group) in out.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            let scale = d * b[192 + g] as i8 as f32;
            for j in 0..16 {
                group[j] = scale * (packed[g * 16 + j] as f32 - 32.);
            }
        }
    } else {
        let d = half(b);
        let m = half(&b[2..]);
        let scales = &b[4..16];
        for (g, group) in out.as_chunks_mut::<32>().0.iter_mut().enumerate() {
            let (scale, offset) = if g < 4 {
                (scales[g] & 63, scales[g + 4] & 63)
            } else {
                (
                    (scales[g + 4] & 15) | ((scales[g - 4] >> 6) << 4),
                    (scales[g + 4] >> 4) | ((scales[g] >> 6) << 4),
                )
            };

            for j in 0..32 {
                group[j] = (d * scale as f32) * packed[g * 32 + j] as f32 - m * offset as f32;
            }
        }
    }
}

// Expand both nibbles from each source byte in a single pass. This keeps
// bit-plane extraction independent of the per-group scale conversion.
#[inline]
fn unpack_k_bits<const N: usize>(b: &[u8; N]) -> [u8; 256] {
    if N == 210 {
        let mut unpacked = [0u8; 256];
        for (half, out) in unpacked.as_chunks_mut::<128>().0.iter_mut().enumerate() {
            let low = &b[half * 64..half * 64 + 64];
            let high = &b[128 + half * 32..128 + half * 32 + 32];
            for j in 0..32 {
                out[j] = (low[j] & 15) | ((high[j] & 3) << 4);
                out[j + 32] = (low[j + 32] & 15) | ((high[j] & 12) << 2);
                out[j + 64] = (low[j] >> 4) | (high[j] & 48);
                out[j + 96] = (low[j + 32] >> 4) | ((high[j] & 192) >> 2);
            }
        }
        unpacked
    } else {
        let mut unpacked = [0u8; 256];
        for (pair, out) in unpacked.as_chunks_mut::<64>().0.iter_mut().enumerate() {
            let base = N - 128 + 32 * pair;
            for j in 0..32 {
                let high = if N == 176 { b[16 + j] >> (2 * pair) } else { 0 };
                out[j] = (b[base + j] & 15) | ((high & 1) << 4);
                out[j + 32] = (b[base + j] >> 4) | ((high & 2) << 3);
            }
        }
        unpacked
    }
}

// Fuse superblock unpacking and projection, keeping one group live at
// a time. Specialize the bit layout outside the row loop.
fn dot_k(bytes: &[u8], x: &[f32], block_size: usize) -> f32 {
    match block_size {
        144 => dot_superblocks::<144>(bytes, x),
        176 => dot_superblocks::<176>(bytes, x),
        210 => dot_superblocks::<210>(bytes, x),
        _ => unreachable!(),
    }
}

fn dot_superblocks<const N: usize>(bytes: &[u8], x: &[f32]) -> f32 {
    let mut sum = [0.0; 8];
    for (b, values) in bytes.as_chunks::<N>().0.iter().zip(x.as_chunks::<256>().0) {
        if N == 210 {
            let d = half(&b[208..]);

            let unpacked = unpack_k_bits(b);
            for (g, v) in values.as_chunks::<16>().0.iter().enumerate() {
                let scale = d * b[192 + g] as i8 as f32;

                let mut q = [0.0; 16];
                for j in 0..16 {
                    q[j] = scale * (unpacked[16 * g + j] as f32 - 32.0);
                }
                for k in [0, 8] {
                    for j in 0..8 {
                        sum[j] += q[k + j] * v[k + j];
                    }
                }
            }
        } else {
            let d = half(b);
            let m = half(&b[2..]);
            let scales = &b[4..16];

            let unpacked = unpack_k_bits(b);
            for (g, v) in values.as_chunks::<32>().0.iter().enumerate() {
                let (scale, offset) = if g < 4 {
                    (scales[g] & 63, scales[g + 4] & 63)
                } else {
                    (
                        (scales[g + 4] & 15) | ((scales[g - 4] >> 6) << 4),
                        (scales[g + 4] >> 4) | ((scales[g] >> 6) << 4),
                    )
                };

                let mut q = [0.0; 32];
                for j in 0..32 {
                    q[j] = (d * scale as f32) * unpacked[32 * g + j] as f32 - m * offset as f32;
                }
                for k in [0, 8, 16, 24] {
                    for j in 0..8 {
                        sum[j] += q[k + j] * v[k + j];
                    }
                }
            }
        }
    }
    sum.iter().sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_huge_token_array_before_allocation() {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.extend(1u64.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.extend(9u32.to_le_bytes());
        bytes.extend(8u32.to_le_bytes());
        bytes.extend(262145u64.to_le_bytes());
        assert!(matches!(File::parse(bytes.into()),Err(e) if e.contains("count exceeds")));
    }
    #[test]
    fn half_precision_boundaries() {
        assert_eq!(half(&[0, 60]), 1.0);
        assert_eq!(half(&[0, 192]), -2.0);
        assert_eq!(half(&[1, 0]), 2f32.powi(-24));
        assert!(half(&[0, 124]).is_infinite());
    }
    #[test]
    fn q8_matches_dequantized_reference() {
        let mut data = vec![0, 60];
        data.extend((-16i8..16i8).map(|n| n as u8));
        let x: Vec<_> = (0..32).map(|n| n as f32).collect();
        let reference: f32 = (-16..16).zip(&x).map(|(w, a)| w as f32 * a).sum();
        assert_eq!(dot_q8(&data, &x), reference);
    }
}

#[cfg(all(
    test,
    target_os = "macos",
    target_arch = "aarch64",
    any(feature = "metal", feature = "accelerate")
))]
mod apple_tests {
    use super::*;

    // Include enough rows to cross a partial Accelerate tile boundary. Choose
    // exact binary scales so differences only reflect floating-point reduction.
    fn fixture(kind: u64) -> Matrix {
        let (size, width) = match kind {
            6 => (22, 32),
            8 => (34, 32),
            12 => (144, 256),
            13 => (176, 256),
            14 => (210, 256),
            _ => unreachable!(),
        };
        let cols = 256;
        let rows = 517;
        let stride = cols / width * size;
        let mut data: Vec<u8> = (0..rows * stride)
            .map(|i| ((i * 37 + i / 19) % 251) as u8)
            .collect();
        for block in data.chunks_exact_mut(size) {
            let offset = if kind == 14 { 208 } else { 0 };
            block[offset..offset + 2].copy_from_slice(&0x1800u16.to_le_bytes());
            if matches!(kind, 12 | 13) {
                block[2..4].copy_from_slice(&0x1c00u16.to_le_bytes());
            }
        }
        Matrix {
            data: Source::Memory(Arc::new(data)),
            start: 0,
            cols,
            rows,
            kind,
            stride,
            #[cfg(feature = "metal")]
            gpu: Arc::default(),
        }
    }

    fn tokens() -> Vec<Vec<f32>> {
        (0..5)
            .map(|t| {
                (0..256)
                    .map(|i| ((i * 11 + t) % 23) as f32 / 23.0 - 0.5)
                    .collect()
            })
            .collect()
    }
    fn compare(matrix: &Matrix, inputs: &[Vec<f32>], actual: &[f32]) {
        assert_eq!(actual.len(), matrix.rows * inputs.len());
        for (token, output) in inputs.iter().zip(actual.chunks_exact(matrix.rows)) {
            for (i, &value) in output.iter().enumerate() {
                let reference = matrix
                    .row(i)
                    .iter()
                    .zip(token)
                    .map(|(w, x)| f64::from(*w) * f64::from(*x))
                    .sum::<f64>();
                assert!(
                    (reference - value as f64).abs() < 0.001,
                    "type {} row {i}: {reference} vs {value}",
                    matrix.kind
                );
            }
        }
    }
    #[cfg(feature = "accelerate")]
    #[test]
    fn prepared_sgemv_matches_packed_f64_reference() {
        let batch = tokens();
        for kind in [6, 8, 12, 13, 14] {
            let packed = fixture(kind);
            let mut prepared = packed.clone();
            prepared.expand(usize::MAX).unwrap();
            let Source::Prepared(weights) = &prepared.data else {
                unreachable!()
            };
            for token in &batch {
                let inputs = std::slice::from_ref(token);
                // Exercise SGEMV even if the configured runtime backend is CPU.
                let output = tsugu_apple::project(token, weights, packed.cols).unwrap();
                compare(&packed, inputs, &output);
                compare(&packed, inputs, &prepared.mul(token));
                assert_eq!(prepared.batch(inputs), [prepared.mul(token)]);
            }
        }
    }

    #[cfg(feature = "accelerate")]
    #[test]
    fn accelerate_matches_f64_reference() {
        let batch = tokens();
        for kind in [6, 8, 12, 13, 14] {
            let matrix = fixture(kind);
            compare(
                &matrix,
                &batch[..1],
                &matrix.accelerated(&batch[..1]).unwrap().concat(),
            );
            compare(
                &matrix,
                &batch,
                &matrix.accelerated(&batch).unwrap().concat(),
            );
        }
    }
    #[cfg(feature = "metal")]
    #[test]
    fn metal_matches_f64_reference_if_device_available() {
        if !tsugu_apple::PackedMatrix::device_available() {
            eprintln!("No Metal device. Shader comparison skipped.");
            return;
        }
        let batch = tokens();
        for kind in [6, 8, 12, 13, 14] {
            let matrix = fixture(kind);
            let Source::Memory(data) = &matrix.data else {
                unreachable!()
            };
            let gpu = tsugu_apple::PackedMatrix::new(data, kind, matrix.cols, matrix.rows)
                .expect("Metal kernel unavailable");
            compare(&matrix, &batch, &gpu.project(&batch.concat()).unwrap());
        }
    }
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod projection_tests;
