//! Bounded, little-endian GGUF reader. Never allocate tensors based on a shape alone.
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
    pub(crate) fn parse(data: Arc<Vec<u8>>) -> Result<Self> {
        let mut r = Reader(&data);
        if r.take(4)? != b"GGUF" || !matches!(r.number(4)?, 2 | 3) {
            return Err("expected GGUF v2/v3".into());
        }
        let nt = r.count(32768)?;
        let nk = r.count(32768)?;
        let mut file = Self::default();
        for _ in 0..nk {
            let key = r.string()?.to_owned();
            match r.number(4)? {
                8 => {
                    file.strings.insert(key, r.string()?.to_owned());
                }
                9 => {
                    let kind = r.number(4)?;
                    let count = r.count(1 << 22)?;
                    if kind == 8 {
                        let mut values = Vec::new();
                        for _ in 0..count {
                            values.push(r.string()?.to_owned());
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
            let offset = r.count(data.len())?;
            info.push((name, cols, rows, kind, stride, offset));
        }
        let mask = align as usize - 1;
        let base = (data.len() - r.0.len() + mask) & !mask;
        let mut intervals = Vec::new();
        for (name, cols, rows, kind, stride, offset) in info {
            let start = base.checked_add(offset).ok_or("bad offset")?;
            let end = stride
                .checked_mul(rows)
                .and_then(|n| start.checked_add(n))
                .ok_or("tensor overflow")?;
            if end > data.len() {
                return Err("truncated tensor".into());
            }
            intervals.push((start, end));
            let matrix = Matrix {
                data: data.clone(),
                start,
                cols,
                rows,
                kind,
                stride,
            };
            if file.tensors.insert(name, matrix).is_some() {
                return Err("duplicate tensor".into());
            }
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
pub(crate) struct Matrix {
    data: Arc<Vec<u8>>,
    start: usize,
    cols: usize,
    rows: usize,
    kind: u64,
    stride: usize,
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
    fn bytes(&self, i: usize) -> &[u8] {
        let begin = self.start + i * self.stride;
        &self.data[begin..begin + self.stride]
    }
    pub(crate) fn row(&self, i: usize) -> Vec<f32> {
        let b = self.bytes(i);
        match self.kind {
            0 => b
                .as_chunks::<4>()
                .0
                .iter()
                .map(|v| f32::from_le_bytes(*v))
                .collect(),
            1 => b.as_chunks::<2>().0.iter().map(|v| half(v)).collect(),
            30 => b
                .as_chunks::<2>()
                .0
                .iter()
                .map(|v| f32::from_le_bytes([0, 0, v[0], v[1]]))
                .collect(),
            6 => b.as_chunks::<22>().0.iter().flat_map(decode_q5).collect(),
            12..=14 => {
                let mut result = vec![0.0; self.cols];
                let block_size = self.stride / (self.cols / 256);
                for (b, out) in b
                    .chunks_exact(block_size)
                    .zip(result.as_chunks_mut::<256>().0)
                {
                    decode_k(b, out);
                }
                result
            }
            _ => b
                .as_chunks::<34>()
                .0
                .iter()
                .flat_map(|block| {
                    let scale = half(block);
                    block[2..].iter().map(move |&v| scale * v as i8 as f32)
                })
                .collect(),
        }
    }
    // Decode each row just once per prompt tile. Never expand the whole
    // model to floats. A worker only owns one decoded row at a time.
    pub(crate) fn batch(&self, x: &[Vec<f32>]) -> Vec<Vec<f32>> {
        if x.len() == 1 {
            return vec![self.mul(&x[0])];
        }
        let mut transposed = vec![0.0; self.rows * x.len()];
        transposed
            .par_chunks_exact_mut(x.len())
            .with_min_len(64)
            .enumerate()
            .for_each(|(i, out)| {
                let row = self.row(i);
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
        let mut output = vec![vec![0.0; self.rows]; x.len()];
        for (i, row) in transposed.chunks_exact(x.len()).enumerate() {
            for (column, &value) in output.iter_mut().zip(row) {
                column[i] = value;
            }
        }
        output
    }
    pub(crate) fn mul(&self, x: &[f32]) -> Vec<f32> {
        debug_assert_eq!(x.len(), self.cols);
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

fn decode_q5(block: &[u8; 22]) -> [f32; 32] {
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

// Eight independent accumulators break the reduction dependency chain and
// expose contiguous loads to LLVM's vectorizer. Keep the weights compressed.
fn dot_q8(bytes: &[u8], x: &[f32]) -> f32 {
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

// GGML superblocks store 256 weights. The packing differs for 4/5 and 6 bits.
fn decode_k(b: &[u8], out: &mut [f32; 256]) {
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

fn dot_k(bytes: &[u8], x: &[f32], block_size: usize) -> f32 {
    let mut sum = [0.0; 8];
    let mut weights = [0.0; 256];
    for (b, values) in bytes.chunks_exact(block_size).zip(x.as_chunks::<256>().0) {
        decode_k(b, &mut weights);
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

#[cfg(test)]
mod tests {
    use super::*;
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
