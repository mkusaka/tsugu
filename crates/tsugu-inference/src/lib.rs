//! Offline GGUF inference with optional, scope-isolated prefix reuse.
#![forbid(unsafe_code)]

mod checkpoint;
mod decoder;
mod gguf;
#[cfg(test)]
mod speculative;
mod tokenizer;
use decoder::{Cache, Decoder};
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;
use tokenizer::Tokenizer;

type Result<T> = std::result::Result<T, String>;

/// Development-only parser probes. Never instantiate a decoder or read files.
#[cfg(feature = "probes")]
pub mod probes {
    pub fn safetensors(bytes: &[u8]) {
        super::checkpoint::probe(bytes);
    }
    pub fn gguf(bytes: &[u8]) {
        if bytes.len() <= 65536 {
            let _ = super::gguf::File::parse(bytes.to_vec().into());
        }
    }
}

pub struct Model {
    prepared_bytes: usize,
    tokenizer: Tokenizer,
    decoder: Decoder,
    slot: Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    revision: u64,
    entry: Option<Entry>,
}

const PREFILL_TILE: usize = 32;

struct Entry {
    tile: usize,
    scope: String,
    language: String,
    ids: Vec<usize>,
    logits: Vec<f32>,
    cache: Cache,
}

/// Explicitly opt in to a single in-memory prompt cache. Identify the
/// application or document and language separately. Empty keys disable reuse.
pub struct Scoped<'a> {
    model: &'a Model,
    scope: &'a str,
    language: &'a str,
}

impl std::ops::Deref for Scoped<'_> {
    type Target = Model;
    fn deref(&self) -> &Model {
        self.model
    }
}

// The mutex is never held during inference or user callbacks. If another
// request or clear() wins the race, this lease cannot restore stale state.
struct Lease<'a> {
    model: &'a Model,
    revision: Option<u64>,
    entry: Option<Entry>,
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let Some(revision) = self.revision else {
            return;
        };
        let Some(mut entry) = self.entry.take() else {
            return;
        };
        self.model
            .decoder
            .rollback(&mut entry.cache, entry.ids.len());
        if entry.cache.allocated() > 64 << 20 {
            return;
        }
        let mut slot = self.model.slot.lock().unwrap_or_else(|p| p.into_inner());
        if slot.revision == revision {
            slot.entry = Some(entry);
        }
    }
}

impl Model {
    /// No network, downloads or implicit model selection.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let mut file = std::fs::File::open(path).map_err(|_| "cannot open model")?;
        let info = file.metadata().map_err(|_| "cannot stat model")?;
        if !info.is_file() || info.len() > 8 << 30 {
            return Err("expected a model file up to 8 GiB".into());
        }
        if path.extension().is_some_and(|e| e == "safetensors") {
            return Self::from_file(checkpoint::load(path, file, info.len() as usize)?);
        }
        // Never reserve the entire size of an arbitrary file before the
        // header is validated. Keep large GGUF models on the bounded path.
        let size = usize::try_from(info.len()).map_err(|_| "model too large")?;
        let mut bytes = vec![0; size.min(32 << 20)];
        file.read_exact(&mut bytes)
            .map_err(|_| "cannot read model")?;
        if size > bytes.len() {
            let source = gguf::Source::Paged(std::sync::Arc::new(Mutex::new(file)));
            let mut parsed = gguf::File::parse_header(&bytes, source.clone(), size)?;
            if size <= 512 << 20 {
                // After validation, keep smaller packed matrices resident
                // to avoid file reads on every generated token.
                let offset = bytes.len();
                bytes
                    .try_reserve_exact(size - offset)
                    .map_err(|_| "insufficient memory")?;
                bytes.resize(size, 0);
                if let gguf::Source::Paged(handle) = source {
                    handle
                        .lock()
                        .map_err(|_| "file unavailable")?
                        .read_exact(&mut bytes[offset..])
                        .map_err(|_| "cannot read model")?;
                }
                parsed.make_resident(bytes);
            }
            return Self::from_file(parsed);
        }
        Self::from_bytes(bytes)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::from_file(gguf::File::parse(bytes.into())?)
    }
    fn from_file(mut file: gguf::File) -> Result<Self> {
        let tokenizer = Tokenizer::new(&mut file)?;
        let tied = !file.has("output.weight");
        let mut decoder = Decoder::new(&mut file, tokenizer.pieces.len())?;
        drop(file);
        let limit = std::env::var("TSUGU_PREPARE_MIB")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            .min(2048);
        let prepared_bytes =
            if limit > 0 && std::env::var("TSUGU_BACKEND").as_deref() != Ok("metal") {
                decoder.prepare(limit << 20, tied)
            } else {
                0
            };
        Ok(Self {
            prepared_bytes,
            tokenizer,
            decoder,
            slot: Mutex::default(),
        })
    }

    /// Decoded matrix payload, excluding the tokenizer, packed file and KV cache.
    pub fn prepared_bytes(&self) -> usize {
        self.prepared_bytes
    }

    pub fn scoped<'a>(&'a self, scope: &'a str, language: &'a str) -> Scoped<'a> {
        Scoped {
            model: self,
            scope,
            language,
        }
    }

    pub fn complete(
        &self,
        prefix: &str,
        suffix: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<String> {
        self.scoped("", "").complete(prefix, suffix, limit, cancel)
    }
    pub fn stream(
        &self,
        prefix: &str,
        suffix: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
        emit: impl FnMut(&str),
    ) -> Result<()> {
        self.scoped("", "")
            .stream(prefix, suffix, limit, cancel, emit)
    }
    pub fn convert(
        &self,
        context: &str,
        reading: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<String> {
        self.scoped("", "").convert(context, reading, limit, cancel)
    }
    pub fn rerank(
        &self,
        context: &str,
        reading: &str,
        candidates: &[String],
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<String>> {
        self.scoped("", "")
            .rerank(context, reading, candidates, cancel)
    }
}

impl Scoped<'_> {
    /// Invalidate outstanding leases and drop any retained prompt.
    pub fn clear(&self) {
        let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        slot.revision = slot.revision.wrapping_add(1);
        slot.entry = None;
    }

    fn acquire(&self, mut ids: Vec<usize>, cancel: &dyn Fn() -> bool) -> Result<Lease<'_>> {
        let eligible = !self.scope.is_empty()
            && !self.language.is_empty()
            && self.scope.len() <= 512
            && self.language.len() <= 128;
        let (revision, old) = if eligible {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            slot.revision = slot.revision.wrapping_add(1);
            (Some(slot.revision), slot.entry.take())
        } else {
            (None, None)
        };
        let entry = old
            .filter(|e| e.scope == self.scope && e.language == self.language)
            .unwrap_or_else(|| Entry {
                tile: PREFILL_TILE,
                scope: if eligible {
                    self.scope.to_owned()
                } else {
                    String::new()
                },
                language: if eligible {
                    self.language.to_owned()
                } else {
                    String::new()
                },
                ids: Vec::new(),
                logits: Vec::new(),
                cache: Cache::default(),
            });
        let mut lease = Lease {
            model: self.model,
            revision,
            entry: Some(entry),
        };
        let entry = lease.entry.as_mut().unwrap();
        if entry.ids != ids || entry.logits.is_empty() {
            let common = entry
                .ids
                .iter()
                .zip(&ids)
                .take_while(|(a, b)| a == b)
                .count()
                .min(ids.len().saturating_sub(1));
            entry.cache.rewind(common);
            match self.prefill_tiled(&ids[common..], &mut entry.cache, entry.tile, cancel) {
                Ok(logits) => {
                    entry.logits = logits;
                    entry.tile = PREFILL_TILE;
                }
                Err(error) => {
                    // Only complete batches may survive cancellation. Lease::drop
                    // trims partial layers and rejects invalidated generations.
                    if error == "cancelled" {
                        // A request that cannot finish even one new tile
                        // retries with less work per checkpoint. Keep a
                        // productive tile until the whole prompt succeeds.
                        if eligible && entry.cache.len == common {
                            entry.tile = (entry.tile / 2).max(1);
                        }
                        ids.truncate(entry.cache.len);
                        entry.ids = ids;
                        entry.logits.clear();
                    } else {
                        lease.revision = None;
                    }
                    return Err(error);
                }
            }
            entry.ids = ids;
        }
        Ok(lease)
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
        let mut lease = self.acquire(ids, cancel)?;
        let entry = lease.entry.as_mut().unwrap();
        let cache = &mut entry.cache;
        let mut scores = std::borrow::Cow::Borrowed(entry.logits.as_slice());
        let mut bytes = Vec::new();
        let mut pending = String::new();
        let mut generated = 0;
        // Some FIM checkpoints continue past the hole and regenerate the
        // suffix. Hold back only its potential prefix across token boundaries.
        let sentinel = head(suffix, 96);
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
            generated += piece.len();
            if generated > 65536 {
                return Err("output too large".into());
            }
            if cancel() {
                return Err("cancelled".into());
            }
            bytes.extend_from_slice(piece);
            match std::str::from_utf8(&bytes) {
                Ok(chunk) => {
                    if emit_before_suffix(&mut pending, chunk, sentinel, &mut emit) {
                        return Ok(());
                    }
                    bytes.clear();
                }
                Err(error) if error.error_len().is_none() => {}
                Err(_) => return Err("invalid generated UTF-8".into()),
            }
            if step + 1 < limit {
                scores = std::borrow::Cow::Owned(self.decoder.step(id, cache, true, cancel)?);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn prefill(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        self.prefill_tiled(ids, cache, PREFILL_TILE, cancel)
    }

    fn prefill_tiled(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        tile: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        let mut chunks = ids.chunks(tile).peekable();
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
        let prompt_len = ids.len();
        let mut lease = self.acquire(ids, cancel)?;
        let entry = lease.entry.as_mut().unwrap();
        let cache = &mut entry.cache;
        let initial = &entry.logits;
        let partition = logsumexp(initial);
        let mut ranked = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            if cancel() {
                return Err("cancelled".into());
            }
            if candidate.is_empty() || candidate.len() > 4096 {
                return Err("invalid candidate".into());
            }
            let tokens = self.tokenizer.encode(candidate);
            cache.rewind(prompt_len);
            let mut score = initial[tokens[0]] - partition;
            for (index, &token) in tokens.iter().enumerate() {
                let logits = self.decoder.step(token, cache, true, cancel)?;
                let next = tokens.get(index + 1).copied().unwrap_or(self.tokenizer.eos);
                score += logits[next] - logsumexp(&logits);
            }
            if !score.is_finite() {
                return Err("invalid candidate likelihood".into());
            }
            ranked.push((score, candidate));
        }
        if cancel() {
            return Err("cancelled".into());
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(ranked.into_iter().map(|(_, s)| s.clone()).collect())
    }
}

fn emit_before_suffix(
    pending: &mut String,
    chunk: &str,
    sentinel: &str,
    emit: &mut impl FnMut(&str),
) -> bool {
    if sentinel.is_empty() || sentinel.trim().is_empty() {
        emit(chunk);
        return false;
    }
    pending.push_str(chunk);
    if let Some(i) = pending.find(sentinel) {
        if i > 0 {
            emit(&pending[..i]);
        }
        return true;
    }
    let begin = pending.len().saturating_sub(sentinel.len());
    let safe = pending
        .char_indices()
        .find_map(|(i, _)| (i >= begin && sentinel.starts_with(&pending[i..])).then_some(i))
        .unwrap_or(pending.len());
    if safe > 0 {
        emit(&pending[..safe]);
        pending.drain(..safe);
    }
    false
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
    fn fim_does_not_repeat_multibyte_suffix() {
        let mut pending = String::new();
        let mut output = String::new();
        let mut emit = |part: &str| output.push_str(part);
        assert!(!emit_before_suffix(
            &mut pending,
            "ok\n",
            "\n}終",
            &mut emit
        ));
        assert!(!emit_before_suffix(&mut pending, "}", "\n}終", &mut emit));
        assert!(emit_before_suffix(
            &mut pending,
            "終more",
            "\n}終",
            &mut emit
        ));
        assert_eq!(output, "ok");
    }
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
        let mut logits = model
            .scoped("", "")
            .prefill(&ids, &mut cache, &|| false)
            .unwrap();
        let scoped = model.scoped("fixture", "kana");
        for _ in 0..3 {
            assert!(matches!(scoped.acquire(ids.clone(), &|| true), Err(e) if e=="cancelled"));
        }
        {
            let lease = scoped.acquire(ids.clone(), &|| false).unwrap();
            let resumed = &lease.entry.as_ref().unwrap().logits;
            assert_eq!(resumed.len(), logits.len());
            assert!(resumed
                .iter()
                .zip(&logits)
                .all(|(a, b)| (a - b).abs() < 0.001));
        }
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
