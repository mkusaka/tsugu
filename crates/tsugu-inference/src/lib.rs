//! Offline GGUF inference with isolated, request-scoped KV caches.
#![forbid(unsafe_code)]

mod decoder;
mod gguf;
mod tokenizer;
use decoder::{Cache, Decoder};
use std::io::Read;
use std::path::Path;
use tokenizer::Tokenizer;

type Result<T> = std::result::Result<T, String>;

pub struct Model {
    tokenizer: Tokenizer,
    decoder: Decoder,
}

impl Model {
    /// No network, downloads or implicit model selection.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let mut file = std::fs::File::open(path).map_err(|_| "cannot open model")?;
        let info = file.metadata().map_err(|_| "cannot stat model")?;
        if !info.is_file() || info.len() > 8 << 30 {
            return Err("expected a model file up to 8 GiB".into());
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(info.len() as usize)
            .map_err(|_| "insufficient memory")?;
        file.by_ref()
            .take(info.len())
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read model")?;
        Self::from_bytes(bytes)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        let mut file = gguf::File::parse(bytes.into())?;
        let tokenizer = Tokenizer::new(&mut file)?;
        let decoder = Decoder::new(&mut file, tokenizer.pieces.len())?;
        Ok(Self { tokenizer, decoder })
    }

    pub fn complete(
        &self,
        prefix: &str,
        suffix: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<String> {
        let mut text = String::new();
        self.stream(prefix, suffix, limit, cancel, |chunk| text.push_str(chunk))?;
        Ok(text)
    }

    /// Emit only complete UTF-8 fragments, even with a byte-level tokenizer.
    pub fn stream(
        &self,
        prefix: &str,
        suffix: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
        mut emit: impl FnMut(&str),
    ) -> Result<()> {
        if limit == 0 {
            return Ok(());
        }
        if cancel() {
            return Err("cancelled".into());
        }
        let mut ids = Vec::new();
        let max = self.decoder.window;
        let limit = limit.min(max / 2);
        let budget = max - limit;
        let mut left = self.tokenizer.encode(tail(prefix, max * 4));
        if !suffix.is_empty() {
            let [pre, suf, mid] = self.tokenizer.fim.ok_or("model lacks FIM tokens")?;
            let mut right = self.tokenizer.encode(head(suffix, max * 4));
            let available = budget.checked_sub(3).ok_or("short context")?;
            right.truncate((available / 2).max(available.saturating_sub(left.len())));
            ids.push(pre);
            ids.extend_from_slice(&left[left.len().saturating_sub(available - right.len())..]);
            ids.push(suf);
            ids.extend(right);
            ids.push(mid);
        } else {
            if left.is_empty() {
                left.push(self.tokenizer.bos.ok_or("empty prompt")?);
            }
            ids.extend_from_slice(&left[left.len().saturating_sub(budget)..]);
        }
        let mut cache = Cache::default();
        let mut scores = self.prefill(&ids, &mut cache, cancel)?;
        let mut bytes = Vec::new();
        for step in 0..limit {
            if cancel() {
                return Err("cancelled".into());
            }
            let id = scores
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .ok_or("no tokens")?
                .0;
            let piece = &self.tokenizer.pieces[id];
            if id == self.tokenizer.eos
                || self.tokenizer.fim.is_some_and(|m| m.contains(&id))
                || piece.is_empty()
            {
                break;
            }
            bytes.extend_from_slice(piece);
            match std::str::from_utf8(&bytes) {
                Ok(chunk) => {
                    emit(chunk);
                    bytes.clear();
                }
                Err(error) if error.error_len().is_none() => {}
                Err(_) => return Err("invalid generated UTF-8".into()),
            }
            if step + 1 < limit {
                scores = self.decoder.step(id, &mut cache, true, cancel)?;
            }
        }
        Ok(())
    }

    fn prefill(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        let mut chunks = ids.chunks(32).peekable();
        while let Some(chunk) = chunks.next() {
            let last = chunks.peek().is_none();
            let output = self.decoder.batch(chunk, cache, last, cancel)?;
            if last {
                return Ok(output);
            }
        }
        Err("empty prompt".into())
    }

    pub fn convert(
        &self,
        context: &str,
        reading: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<String> {
        self.complete(&prompt(context, reading)?, "", limit, cancel)
    }

    /// Teacher-forced log likelihood, including EOS. All alternatives share
    /// a single prompt pass. Rewind cache lengths instead of copying tensors.
    pub fn rerank(
        &self,
        context: &str,
        reading: &str,
        candidates: &[String],
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<String>> {
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        if cancel() {
            return Err("cancelled".into());
        }
        let ids = self.tokenizer.encode(&prompt(context, reading)?);
        if ids.len() >= self.decoder.window {
            return Err("prompt too long".into());
        }
        let mut cache = Cache::default();
        let initial = self.prefill(&ids, &mut cache, cancel)?;
        let partition = logsumexp(&initial);
        let mut ranked = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            if cancel() {
                return Err("cancelled".into());
            }
            if candidate.is_empty() || candidate.len() > 4096 {
                return Err("invalid candidate".into());
            }
            let tokens = self.tokenizer.encode(candidate);
            cache.rewind(ids.len());
            let mut score = initial[tokens[0]] - partition;
            for (index, &token) in tokens.iter().enumerate() {
                let logits = self.decoder.step(token, &mut cache, true, cancel)?;
                let next = tokens.get(index + 1).copied().unwrap_or(self.tokenizer.eos);
                score += logits[next] - logsumexp(&logits);
            }
            ranked.push((score, candidate));
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(ranked.into_iter().map(|(_, s)| s.clone()).collect())
    }
}

fn logsumexp(logits: &[f32]) -> f32 {
    let m = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    m + logits.iter().map(|v| (v - m).exp()).sum::<f32>().ln()
}
fn tail(text: &str, n: usize) -> &str {
    let mut i = text.len().saturating_sub(n);
    while !text.is_char_boundary(i) {
        i += 1;
    }
    &text[i..]
}
fn head(text: &str, n: usize) -> &str {
    let mut i = text.len().min(n);
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    &text[..i]
}
fn prompt(context: &str, reading: &str) -> Result<String> {
    if reading.is_empty() || reading.len() > 4096 {
        return Err("invalid reading".into());
    }
    let mut s = String::new();
    if !context.is_empty() {
        s.push('\u{ee02}');
        s.push_str(tail(context, 192));
    }
    s.push('\u{ee00}');
    for c in reading.chars() {
        s.push(if ('ぁ'..='ゖ').contains(&c) {
            char::from_u32(c as u32 + 0x60).unwrap()
        } else {
            c
        });
    }
    s.push('\u{ee01}');
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_boundary_and_prompt() {
        assert_eq!(tail("aあb", 3), "b");
        assert_eq!(head("aあb", 3), "a");
        assert_eq!(
            prompt("X", "つぐ").unwrap(),
            "\u{ee02}X\u{ee00}ツグ\u{ee01}"
        );
        assert_eq!(prompt("", "ぱ").unwrap(), "\u{ee00}パ\u{ee01}");
    }
    #[test]
    fn stable_log_probabilities() {
        assert!((logsumexp(&[1000.0, 1000.0]) - 1000.0 - std::f32::consts::LN_2).abs() < 1e-4);
    }
}

#[cfg(test)]
mod reference {
    use super::*;

    // Expected raw argmax logits from tests/reference.py. No weights in CI.
    #[test]
    #[ignore = "requires TSUGU_ZENZ_V2 and the original zenz-v2-Q5_K_M GGUF"]
    fn zenz_v2_numpy_equivalence() {
        verify(
            "TSUGU_ZENZ_V2",
            &[15.109647, 23.570213, 21.493107, 15.680029],
        );
    }
    #[test]
    #[ignore = "requires TSUGU_ZENZ_V1 and the original zenz-v1 Q8_0 GGUF"]
    fn zenz_v1_numpy_equivalence() {
        verify("TSUGU_ZENZ_V1", &[17.64611, 22.927025, 26.113811, 19.85929]);
    }
    fn verify(name: &str, expected: &[f32]) {
        let model = Model::load(std::env::var_os(name).expect("model not configured")).unwrap();
        let ids = model.tokenizer.encode(&prompt("", "にほんご").unwrap());
        let mut cache = Cache::default();
        let mut logits = model.prefill(&ids, &mut cache, &|| false).unwrap();
        for (i, (&token, score)) in [304, 358, 698, 3].iter().zip(expected).enumerate() {
            let best = logits
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            assert_eq!(best.0, token);
            println!("token {token}, reference {score:.6}, actual {:.6}", best.1);
            assert!((best.1 - score).abs() < 0.001);
            if i + 1 < expected.len() {
                logits = model
                    .decoder
                    .step(token, &mut cache, true, &|| false)
                    .unwrap();
            }
        }
        assert_eq!(
            model
                .convert("", "きょうはいいてんきです", 24, &|| false)
                .unwrap(),
            "今日はいい天気です"
        );
        assert_eq!(
            model.convert("", "へんかん", 24, &|| false).unwrap(),
            "変換"
        );
    }
}
