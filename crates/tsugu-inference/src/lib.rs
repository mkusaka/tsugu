//! Offline GGUF inference with optional, scope-isolated prefix reuse.
#![forbid(unsafe_code)]

#[cfg(all(test, feature = "probes"))]
mod backend_parity;
mod checkpoint;
#[cfg(all(test, feature = "probes"))]
mod cpu_probe;
mod decoder;
mod gguf;
#[cfg(all(test, feature = "probes"))]
mod ranking_tests;
#[cfg(test)]
mod speculative;
mod tokenizer;
use decoder::{Cache, Decoder};
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;
use tokenizer::Tokenizer;

type Result<T> = std::result::Result<T, String>;

#[cfg(feature = "probes")]
mod test_gguf;

/// Development-only parser probes and fixtures. Never instantiate a decoder or read files.
#[cfg(feature = "probes")]
pub mod probes {
    pub use super::test_gguf::fixture as tiny_gguf;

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
    kana_prompt: KanaPrompt,
    marker: Option<decoder::KanaMarker>,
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
const MAX_RANKED_PATHS: usize = 32;
const MAX_RANKED_TOKENS: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decode<'a> {
    Completion,
    Conversion(&'a [String]),
    Offer,
}

// One suspended depth-first traversal. Rows are in traversal order.
// Each depth counts committed candidate KV positions before its next token.
struct Ranking {
    rows: Vec<(Vec<usize>, usize, f32)>,
}

struct Entry {
    tile: usize,
    scope: String,
    language: String,
    ids: Vec<usize>,
    logits: Vec<f32>,
    // Shared normalization for the first token of every candidate.
    partition: Option<f32>,
    // Greedy decisions for the exact prompt, bounded by the model window.
    // A confidence-gated abstention cannot be replayed as a normal token.
    gated: bool,
    decisions: Vec<Option<usize>>,
    // Ranking overwrites generated KV. Only complete greedy requests may
    // replay these IDs without extending their discarded KV positions.
    ranked_greedy: Vec<usize>,
    // Running teacher-forced score for an uninterrupted greedy path.
    greedy_score: Option<f32>,
    // Exact cumulative scores along the first 24 greedy decisions.
    greedy_sums: Vec<f32>,
    // Only completed teacher-forced paths, including EOS. The key is the
    // token sequence, not its position in a particular dictionary list.
    likelihoods: std::collections::HashMap<Vec<usize>, f32>,
    ranking: Option<Ranking>,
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
        // Ranking and greedy generation use the same trailing KV positions.
        // Only the active branch may retain positions beyond the prompt.
        let committed = entry.ids.len()
            + entry.ranking.as_ref().map_or_else(
                || entry.decisions.len().saturating_sub(1),
                |ranking| ranking.rows[0].1,
            );
        if committed > entry.cache.len || std::thread::panicking() {
            return;
        }
        self.model.decoder.rollback(&mut entry.cache, committed);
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
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".safetensors.index.json"))
        {
            return Self::from_file(checkpoint::indexed(path, file)?);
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
            if size <= 512 << 20 && Self::prepare_budget() > 0 {
                // Do not let an unexpanded token table retain a whole GGUF.
                drop(bytes);
                parsed.load_separately()?;
            } else if size <= 512 << 20 {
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
    fn prepare_budget() -> usize {
        let limit = std::env::var("TSUGU_PREPARE_MIB")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            .min(2048);
        if limit > 0 && std::env::var("TSUGU_BACKEND").as_deref() != Ok("metal") {
            limit << 20
        } else {
            0
        }
    }
    fn from_file(mut file: gguf::File) -> Result<Self> {
        let kana_prompt = KanaPrompt::detect(
            file.strings.get("general.architecture").map(String::as_str),
            file.strings.get("general.name").map(String::as_str),
        );
        let prepare_marker = kana_prompt == KanaPrompt::ZenzV2
            && file.number("gpt2.feed_forward_length").ok() == Some(3072);
        let tokenizer = Tokenizer::new(&mut file)?;
        let tied = !file.has("output.weight");
        let mut decoder = Decoder::new(&mut file, tokenizer.pieces.len())?;
        drop(file);
        let limit = Self::prepare_budget();
        let prepared_bytes = if limit > 0 {
            decoder.prepare(limit, tied)
        } else {
            0
        };
        let marker = if prepare_marker {
            decoder.kana_marker(tokenizer.encode(KANA_START))
        } else {
            None
        };
        Ok(Self {
            marker,
            prepared_bytes,
            kana_prompt,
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
        let mut entry = old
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
                partition: None,
                gated: false,
                decisions: Vec::new(),
                ranked_greedy: Vec::new(),
                greedy_score: None,
                greedy_sums: Vec::new(),
                likelihoods: Default::default(),
                ranking: None,
                cache: Cache::default(),
            });
        if eligible
            && entry.ids.is_empty()
            && !entry.cache.interrupted()
            && entry.tile == PREFILL_TILE
        {
            if let Some(seed) = self.marker.as_ref().and_then(|marker| marker.seed(&ids)) {
                (entry.ids, entry.cache) = seed;
            }
        }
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
            entry.decisions.clear();
            entry.greedy_score = None;
            entry.greedy_sums.clear();
            entry.partition = None;
            entry.likelihoods.clear();
            entry.ranked_greedy.clear();
            if entry.ranking.take().is_some() || !entry.logits.is_empty() {
                // A completed prompt may have a partly decoded output token.
                // Never reinterpret that residual as a new prompt tile.
                self.decoder.discard_tail(&mut entry.cache, common);
            } else {
                self.decoder.rollback(&mut entry.cache, common);
            }
            entry.cache.checkpoint = eligible;
            let result = self.prefill_tiled(&ids[common..], &mut entry.cache, entry.tile, cancel);
            entry.cache.checkpoint = false;
            match result {
                Ok(logits) => {
                    entry.logits = logits;
                    entry.tile = PREFILL_TILE;
                }
                Err(error) => {
                    // Committed IDs cover complete batches only. An interrupted
                    // tile keeps separate IDs and its last verified residual.
                    if error == "cancelled" {
                        // A request that cannot finish even one new tile
                        // retries with less work per checkpoint. Keep a
                        // productive tile until the whole prompt succeeds.
                        if eligible && entry.cache.len == common && !entry.cache.interrupted() {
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
        self.stream_until(prefix, suffix, limit, cancel, |piece| {
            emit(piece);
            false
        })
    }

    /// Like stream, but the consumer can finish successfully at a complete
    /// UTF-8 fragment by returning true. A cancellation remains an error.
    pub fn stream_until(
        &self,
        prefix: &str,
        suffix: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
        emit: impl FnMut(&str) -> bool,
    ) -> Result<()> {
        self.generate(prefix, suffix, limit, cancel, Decode::Completion, emit)
    }

    fn generate(
        &self,
        prefix: &str,
        suffix: &str,
        limit: usize,
        cancel: &dyn Fn() -> bool,
        mode: Decode<'_>,
        mut emit: impl FnMut(&str) -> bool,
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
        // Some FIM checkpoints continue past the hole and regenerate the
        // suffix. Hold back only its potential prefix across token boundaries.
        let sentinel = head(suffix, 96);
        let mut pending = String::new();
        self.decode_tokens(ids, limit, cancel, mode, |chunk| {
            let mut finished = false;
            let suffix_found = emit_before_suffix(&mut pending, chunk, sentinel, &mut |part| {
                finished = emit(part);
            });
            suffix_found || finished
        })
        .map(|_| ())
    }

    // The first decision is already known. Verify a proposed continuation
    // in one causal batch. At a mismatch the model's decision remains valid,
    // but no later row or KV position can be trusted.
    fn verify_continuation(
        &self,
        candidates: &[String],
        first: usize,
        remaining: usize,
        cache: &mut Cache,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<(usize, f32)>> {
        if candidates.is_empty()
            || self.tokenizer.pieces.len() != 6000
            || !self.decoder.prepared_ranking()
        {
            return Ok(Vec::new());
        }
        let Some(draft) = candidates
            .iter()
            .take(8)
            .filter(|s| !s.is_empty() && s.len() <= 4096)
            .map(|s| self.tokenizer.encode(s))
            .find(|ids| ids.len() > 1 && ids[0] == first)
        else {
            return Ok(Vec::new());
        };
        let draft = &draft[..draft.len().min(8).min(remaining)];
        let base = cache.len;
        let rows = self.decoder.ranking_rows(draft, cache, cancel)?;
        let mut verified = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            let next = row
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0;
            verified.push((next, row[next] - logsumexp(row)));
            if next == self.tokenizer.eos || draft.get(i + 1) != Some(&next) {
                break;
            }
        }
        cache.rewind(base + verified.len());
        Ok(verified)
    }

    // True means an explicit EOS after complete UTF-8. A stream may keep its
    // partial result on other stops, but a kana offer must discard it.
    fn decode_tokens(
        &self,
        ids: Vec<usize>,
        limit: usize,
        cancel: &dyn Fn() -> bool,
        mode: Decode<'_>,
        mut stop: impl FnMut(&str) -> bool,
    ) -> Result<bool> {
        let mut lease = self.acquire(ids, cancel)?;
        let entry = lease.entry.as_mut().unwrap();
        let cache = &mut entry.cache;
        let require_confidence = mode == Decode::Offer;
        if entry.gated != require_confidence {
            // A confidence-approved sequence through EOS is also a greedy
            // conversion of these exact prompt IDs. An abstention, partial
            // offer or ordinary completion cannot take this shortcut.
            let reuse = matches!(mode, Decode::Conversion(_))
                && entry.decisions.last() == Some(&Some(self.tokenizer.eos));
            entry.gated = require_confidence;
            if !reuse {
                entry.decisions.clear();
                if entry.ranking.is_none() {
                    self.decoder.discard_tail(cache, entry.ids.len());
                }
            }
        }
        let replay = !require_confidence
            && (entry.ranked_greedy.len() >= limit
                || entry.ranked_greedy.last() == Some(&self.tokenizer.eos));
        if !replay && entry.ranking.take().is_some() {
            self.decoder.discard_tail(cache, entry.ids.len());
        }
        let mut scores = std::borrow::Cow::Borrowed(entry.logits.as_slice());
        let mut bytes = Vec::new();
        let mut generated = 0;
        let resumable = lease.revision.is_some();
        for step in 0..limit {
            // A fresh projection already checked cancellation at its end.
            // Polling twice before committing the decision could repeatedly
            // throw away an entire token at the same short deadline.
            let fresh = !replay && step > 0 && step == entry.decisions.len();
            if !fresh && cancel() {
                return Err("cancelled".into());
            }
            // Rebuild UTF-8 and reapply all output checks on every retry.
            // The model may use the same prompt for different contexts (V1).
            let decision = if replay {
                Some(entry.ranked_greedy[step])
            } else if let Some(&saved) = entry.decisions.get(step) {
                saved
            } else {
                let id = scores
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .ok_or("no tokens")?
                    .0;
                let accepted = !require_confidence || confident_probability(&scores, scores[id]);
                let decision = accepted.then_some(id);
                // Greedy conversion already computes the exact logits needed
                // for teacher forcing. Publish a score only after consuming EOS.
                if step == 0 {
                    entry.greedy_sums.clear();
                    entry.greedy_score = (mode != Decode::Completion
                        && lease.revision.is_some()
                        && entry.likelihoods.len() < MAX_RANKED_PATHS)
                        .then_some(0.0);
                }
                if !accepted || mode == Decode::Completion || step > MAX_RANKED_TOKENS {
                    entry.greedy_score = None;
                }
                if let Some(sum) = &mut entry.greedy_score {
                    let normalizer = if step == 0 {
                        *entry.partition.get_or_insert_with(|| logsumexp(&scores))
                    } else {
                        logsumexp(&scores)
                    };
                    *sum += scores[id] - normalizer;
                    if step < 24 && step == entry.greedy_sums.len() {
                        entry.greedy_sums.push(*sum);
                    }
                }
                entry.decisions.push(decision);
                decision
            };
            let Some(id) = decision else {
                return Ok(false);
            };
            if id == self.tokenizer.eos {
                // Offers never publish a ranking score. A subsequent conversion
                // must replay all UTF-8 fragments and reach EOS within its limit.
                if matches!(mode, Decode::Conversion(_))
                    && !replay
                    && step != 0
                    && bytes.is_empty()
                    && entry.likelihoods.len() < MAX_RANKED_PATHS
                {
                    if let Some(sum) = entry.greedy_score.filter(|v| v.is_finite()) {
                        let path = entry.decisions[..step].iter().flatten().copied().collect();
                        entry.likelihoods.insert(path, sum);
                    }
                }
                return Ok(bytes.is_empty());
            }
            let piece = &self.tokenizer.pieces[id];
            if self.tokenizer.fim.is_some_and(|m| m.contains(&id)) || piece.is_empty() {
                return Ok(false);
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
                    if stop(chunk) {
                        return Ok(false);
                    }
                    bytes.clear();
                }
                Err(error) if error.error_len().is_none() => {}
                Err(_) => return Err("invalid generated UTF-8".into()),
            }
            if !replay && step + 1 < limit && step + 1 >= entry.decisions.len() {
                if step == 0 && limit >= 3 {
                    if let (Decode::Conversion(candidates), Some(sum)) =
                        (mode, &mut entry.greedy_score)
                    {
                        let verified =
                            self.verify_continuation(candidates, id, limit - 1, cache, cancel)?;
                        if !verified.is_empty() {
                            // Replay through the normal UTF-8 and cancellation
                            // checks. Only reaching EOS publishes a likelihood.
                            for (next, value) in verified {
                                *sum += value;
                                entry.decisions.push(Some(next));
                                entry.greedy_sums.push(*sum);
                            }
                            continue;
                        }
                    }
                }
                scores = std::borrow::Cow::Owned(
                    self.decoder.checked_step(id, cache, resumable, cancel)?,
                );
            }
        }
        Ok(false)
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
        let shared = if cache.checkpoint && ids.len() <= tile {
            self.decoder.finish_shared_prefix(ids, cache, cancel)?
        } else {
            0
        };
        let mut chunks = ids[shared..].chunks(tile).peekable();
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
        self.convert_with_candidates(context, reading, limit, &[], cancel)
    }

    /// Verify a short dictionary continuation against the greedy decisions.
    /// Candidate text never bypasses model selection or output checks.
    pub fn convert_with_candidates(
        &self,
        context: &str,
        reading: &str,
        limit: usize,
        candidates: &[String],
        cancel: &dyn Fn() -> bool,
    ) -> Result<String> {
        let mut text = String::new();
        self.generate(
            &self.kana_prompt.build(context, reading)?,
            "",
            limit,
            cancel,
            Decode::Conversion(candidates),
            |chunk| {
                text.push_str(chunk);
                false
            },
        )?;
        Ok(text)
    }

    /// Offer a complete conversion only when each token including EOS
    /// has at least 95% probability. Never use a truncated conversion prompt.
    pub fn offer(&self, context: &str, reading: &str, cancel: &dyn Fn() -> bool) -> Option<String> {
        if cancel() || reading.len() > 4096 || reading.chars().any(invalid_kana_char) {
            return None;
        }
        let prompt = self.kana_prompt.build(context, reading).ok()?;
        let ids = self.tokenizer.encode(&prompt);
        if ids.is_empty() || ids.len() >= self.decoder.window || cancel() {
            return None;
        }
        let limit = 24.min(self.decoder.window - ids.len() + 1);
        let mut answer = String::new();
        let eos = self
            .decode_tokens(ids, limit, cancel, Decode::Offer, |chunk| {
                if chunk.chars().any(invalid_kana_char) || answer.len() + chunk.len() > 4096 {
                    return true;
                }
                answer.push_str(chunk);
                false
            })
            .ok()?;
        if !eos || cancel() || !valid_offer(context, &answer) {
            return None;
        }
        Some(answer)
    }

    /// Return a dictionary index only when one candidate uniquely starts
    /// with a token carrying at least 95% of the full vocabulary probability.
    /// This uses the same prompt lease as generation and performs no decoding.
    pub fn confident_candidate(
        &self,
        context: &str,
        reading: &str,
        candidates: &[String],
        cancel: &dyn Fn() -> bool,
    ) -> Option<usize> {
        if candidates.is_empty()
            || cancel()
            || reading.len() > 4096
            || reading.chars().any(char::is_control)
        {
            return None;
        }
        let prompt = self.kana_prompt.build(context, reading).ok()?;
        let ids = self.tokenizer.encode(&prompt);
        if ids.is_empty() || ids.len() >= self.decoder.window || cancel() {
            return None;
        }
        let mut first = Vec::new();
        for candidate in candidates {
            if cancel()
                || candidate.is_empty()
                || candidate.len() > 4096
                || candidate.chars().any(char::is_control)
            {
                return None;
            }
            let tokens = self.tokenizer.encode(candidate);
            let id = *tokens.first()?;
            let piece = self.tokenizer.pieces.get(id)?;
            if id == self.tokenizer.eos
                || piece.is_empty()
                || !candidate.as_bytes().starts_with(piece)
            {
                return None;
            }
            first.push(id);
        }
        // If every first token is shared, no vocabulary winner could
        // identify one spelling. Avoid both prefill and cache eviction.
        let mut sorted = first.clone();
        sorted.sort_unstable();
        if sorted.chunk_by(|a, b| a == b).all(|group| group.len() > 1) {
            return None;
        }
        let lease = self.acquire(ids, cancel).ok()?;
        let logits = &lease.entry.as_ref()?.logits;
        let winner = unique_confident_token(logits, &first)?;
        (!cancel()).then_some(winner)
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
        let ids = self
            .tokenizer
            .encode(&self.kana_prompt.build(context, reading)?);
        if ids.len() >= self.decoder.window {
            return Err("prompt too long".into());
        }
        let prompt_len = ids.len();
        let mut lease = self.acquire(ids, cancel)?;
        let entry = lease.entry.as_mut().unwrap();
        let cache = &mut entry.cache;
        let initial = &entry.logits;
        let partition = &mut entry.partition;
        // Score in caller order so equally likely spellings retain dictionary
        // priority. Bound temporary token storage independently of list length.
        let mut ranked: Vec<_> = candidates.iter().map(|item| (0.0, item)).collect();
        for group in ranked.chunks_mut(32) {
            let mut paths = Vec::with_capacity(group.len());
            for (index, (score, candidate)) in group.iter_mut().enumerate() {
                if cancel() {
                    return Err("cancelled".into());
                }
                if candidate.is_empty() || candidate.len() > 4096 {
                    return Err("invalid candidate".into());
                }
                let tokens = self.tokenizer.encode(candidate);
                if let Some(&saved) = entry.likelihoods.get(&tokens) {
                    *score = saved;
                    continue;
                }
                *score = initial[tokens[0]] - *partition.get_or_insert_with(|| logsumexp(initial));
                paths.push((tokens, index));
            }
            if paths.is_empty() {
                continue;
            }
            if !entry.gated
                && lease.revision.is_some()
                && entry.decisions.len() > entry.ranked_greedy.len()
            {
                entry.ranked_greedy.clear();
                entry
                    .ranked_greedy
                    .extend(entry.decisions.iter().take(24).flatten().copied());
            }
            if !entry.decisions.is_empty() && cache.interrupted() {
                self.decoder.discard_tail(cache, prompt_len);
            }
            // Sorted token paths sharing a prefix are contiguous. Visit each
            // prefix once, depth first. The parent KV remains valid until the
            // last sibling is visited, with no copies of the vocabulary logits.
            let can_certify_last = group.len() == candidates.len()
                && group.len() > 1
                && entry.greedy_score.is_some()
                && entry.ranked_greedy.last() == Some(&self.tokenizer.eos);
            if can_certify_last {
                // Only the last unfinished spelling can be proven last.
                // Visit the weakest first token last. Prompt logits stay
                // fixed across retries, even as completed siblings drop out.
                paths.sort_unstable_by(|a, b| {
                    initial[b.0[0]]
                        .total_cmp(&initial[a.0[0]])
                        .then_with(|| a.cmp(b))
                });
            } else {
                paths.sort_unstable();
            }
            let resumable = lease.revision.is_some()
                && entry.likelihoods.len() + paths.len() <= MAX_RANKED_PATHS
                && paths
                    .iter()
                    .all(|(path, _)| path.len() <= MAX_RANKED_TOKENS);
            let mut pending = Vec::new();
            if let Some(saved) = entry.ranking.take() {
                if saved
                    .rows
                    .iter()
                    .map(|r| &r.0)
                    .eq(paths.iter().map(|p| &p.0))
                {
                    // Rebuild the DFS stack in reverse visitation order. The
                    // caller can reorder equal spellings without changing scores.
                    let mut end = paths.len();
                    for rows in saved.rows.chunk_by(|a, b| a.1 == b.1).rev() {
                        let branch = &paths[end - rows.len()..end];
                        for ((_, index), (_, _, score)) in branch.iter().zip(rows) {
                            group[*index].0 = *score;
                        }
                        pending.push((rows[0].1, branch));
                        end -= rows.len();
                    }
                } else {
                    self.decoder.discard_tail(cache, prompt_len);
                }
            }
            if pending.is_empty() {
                let mut first = paths.as_slice();
                let mut depth = 0;
                // The first branch can reuse generated KV until its first
                // fork. At the fork we must project again, since only the
                // greedy token's cumulative probability was retained.
                if !entry.gated
                    && entry.greedy_score.is_some_and(f32::is_finite)
                    && entry.decisions.last() == Some(&Some(self.tokenizer.eos))
                    && entry.decisions[0] == Some(first[0].0[0])
                    && entry.greedy_sums.len() == entry.decisions.len()
                    && cache.len >= prompt_len + entry.decisions.len() - 1
                {
                    let count = first.partition_point(|(path, _)| path[0] == first[0].0[0]);
                    if count < first.len() {
                        pending.push((0, &first[count..]));
                        first = &first[..count];
                    }
                    while depth + 1 < entry.decisions.len()
                        && first.iter().all(|(path, _)| {
                            path.get(depth + 1).copied() == entry.decisions[depth + 1]
                        })
                    {
                        depth += 1;
                    }
                    for (_, index) in first {
                        group[*index].0 = entry.greedy_sums[depth];
                    }
                }
                pending.push((depth, first));
            }
            entry.decisions.clear();
            entry.greedy_sums.clear();
            while let Some((depth, paths)) = pending.pop() {
                // Completed spellings sort before their continuations.
                let start = paths.partition_point(|(path, _)| path.len() == depth);
                let paths = &paths[start..];
                let Some((first, _)) = paths.first() else {
                    continue;
                };
                // Each remaining log probability, including EOS, is nonpositive.
                // Once a single unfinished spelling is strictly last, its exact
                // score cannot affect this ordering. Beyond the first token,
                // keep its unfinished traversal so a retry can reuse the prefix.
                if (depth == 0 || resumable)
                    && pending.is_empty()
                    && paths.len() == 1
                    && can_certify_last
                    && prompt_len + first.len() <= self.decoder.window
                {
                    let index = paths[0].1;
                    let bound = group[index].0;
                    if bound.is_finite()
                        && group
                            .iter()
                            .enumerate()
                            .all(|(i, (score, _))| i == index || bound < *score)
                    {
                        if depth == 0 {
                            self.decoder.discard_tail(cache, prompt_len);
                        } else {
                            // A different set of completed alternatives may
                            // require the exact score. Do not publish the
                            // bound as a likelihood, even on success.
                            entry.ranking = Some(Ranking {
                                rows: vec![(first.clone(), depth, bound)],
                            });
                        }
                        break;
                    }
                }
                let token = first[depth];
                let count = paths.partition_point(|(path, _)| path[depth] == token);
                let (branch, siblings) = paths.split_at(count);
                cache.rewind(prompt_len + depth);
                // A lone spelling has no more forks. Leave the last
                // contender on the serial path so the strict last-place
                // proof can still stop it after any token.
                let steps = if branch.len() == 1
                    && first.len() > depth + 1
                    && (!pending.is_empty() || !siblings.is_empty())
                    && can_certify_last
                    && resumable
                    && prompt_len + first.len() <= self.decoder.window
                    && self.tokenizer.pieces.len() == 6000
                    && self.decoder.prepared_ranking()
                {
                    (first.len() - depth).min(8)
                } else {
                    1
                };
                let result = if steps == 1 {
                    self.decoder.checked_step(token, cache, resumable, cancel)
                } else {
                    self.decoder
                        .ranking_rows(&first[depth..depth + steps], cache, cancel)
                        .map(|mut rows| {
                            let last = rows.pop().unwrap();
                            // Commit only a complete projection and preserve
                            // the exact order of additions to the path score.
                            for (row, &next) in rows.iter().zip(&first[depth + 1..]) {
                                group[branch[0].1].0 += row[next] - logsumexp(row);
                            }
                            last
                        })
                };
                let logits = match result {
                    Ok(logits) => logits,
                    Err(error) => {
                        if resumable && error == "cancelled" {
                            // Completed paths already have EOS scores. Keep
                            // only unfinished branches, never vocabulary rows.
                            pending.push((depth, paths));
                            let mut rows = Vec::new();
                            for (d, branch) in pending.into_iter().rev() {
                                for (path, index) in branch {
                                    rows.push((path.clone(), d, group[*index].0));
                                }
                            }
                            entry.ranking = Some(Ranking { rows });
                        } else {
                            self.decoder.discard_tail(cache, prompt_len);
                        }
                        return Err(error);
                    }
                };
                let next_depth = depth + steps;
                let normalizer = logsumexp(&logits);
                for (path, idx) in branch {
                    let next = path.get(next_depth).copied().unwrap_or(self.tokenizer.eos);
                    group[*idx].0 += logits[next] - normalizer;
                    if !group[*idx].0.is_finite() {
                        return Err("invalid candidate likelihood".into());
                    }
                    if path.len() == next_depth
                        && lease.revision.is_some()
                        && path.len() <= MAX_RANKED_TOKENS
                        && entry.likelihoods.len() < MAX_RANKED_PATHS
                    {
                        entry.likelihoods.insert(path.clone(), group[*idx].0);
                    }
                }
                if !siblings.is_empty() {
                    pending.push((depth, siblings));
                }
                pending.push((next_depth, branch));
            }
        }
        if cancel() {
            return Err("cancelled".into());
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(ranked.into_iter().map(|(_, s)| s.clone()).collect())
    }
}

fn invalid_kana_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{ee00}'..='\u{ee08}' | '\u{2028}' | '\u{2029}')
}

fn valid_offer(context: &str, answer: &str) -> bool {
    let context = kana_context(context).trim();
    let answer = answer.trim();
    !answer.is_empty()
        && (context.is_empty() || (!context.ends_with(answer) && !answer.starts_with(context)))
}

fn unique_confident_token(logits: &[f32], first: &[usize]) -> Option<usize> {
    let (id, &best) = logits
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    if !best.is_finite() || first.iter().any(|&token| token >= logits.len()) {
        return None;
    }
    let mut matches = first.iter().enumerate().filter(|(_, token)| **token == id);
    let (index, _) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    confident_probability(logits, best).then_some(index)
}

fn confident_probability(logits: &[f32], best: f32) -> bool {
    // Subtract before exponentiation so large offsets cannot overflow.
    // Equal maxima necessarily receive at most half the probability each.
    let mut denominator = 0.0;
    for &value in logits {
        if !value.is_finite() {
            return false;
        }
        denominator += (f64::from(value) - f64::from(best)).exp();
    }
    denominator.recip() >= 0.95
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
fn kana_context(context: &str) -> &str {
    let start = context.char_indices().rev().nth(39).map_or(0, |(i, _)| i);
    &context[start..]
}

const KANA_START: &str = "\u{ee00}";

// Prompt layouts: https://github.com/azooKey/AzooKeyKanaKanjiConverter/blob/main/Docs/zenzai.md
// V1 (GGUF name "k2k-sota") and V2 share a vocabulary. Only V2 accepts
// committed context, after the reading. Avoid feeding context to unknown models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KanaPrompt {
    ReadingOnly,
    ZenzV2,
}
impl KanaPrompt {
    fn detect(architecture: Option<&str>, name: Option<&str>) -> Self {
        match (architecture, name) {
            (Some("gpt2"), Some("zenz-v2")) => Self::ZenzV2,
            _ => Self::ReadingOnly,
        }
    }

    fn build(self, context: &str, reading: &str) -> Result<String> {
        if reading.is_empty() || reading.len() > 4096 {
            return Err("invalid reading".into());
        }
        let mut s = String::new();
        s.push_str(KANA_START);
        for c in reading.chars() {
            s.push(if ('ぁ'..='ゖ').contains(&c) {
                char::from_u32(c as u32 + 0x60).unwrap()
            } else {
                c
            });
        }
        if self == Self::ZenzV2 && !context.is_empty() {
            s.push('\u{ee02}');
            s.push_str(kana_context(context));
        }
        s.push('\u{ee01}');
        Ok(s)
    }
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
        for (arch, name) in [
            (Some("gpt2"), Some("k2k-sota")),
            (Some("gpt2"), None),
            (Some("gpt2"), Some("zenz-v20")),
            (Some("qwen2"), Some("zenz-v2")),
        ] {
            let layout = KanaPrompt::detect(arch, name);
            assert_eq!(
                layout.build("駅の", "ほーむ").unwrap(),
                "\u{ee00}ホーム\u{ee01}"
            );
        }
        let v2 = KanaPrompt::detect(Some("gpt2"), Some("zenz-v2"));
        assert_eq!(
            v2.build("駅の", "ほーむ").unwrap(),
            "\u{ee00}ホーム\u{ee02}駅の\u{ee01}"
        );
        assert_eq!(v2.build("", "ぱ").unwrap(), "\u{ee00}パ\u{ee01}");
        let context = "文".repeat(40);
        assert_eq!(
            v2.build(&format!("古{context}"), "もじ").unwrap(),
            format!("\u{ee00}モジ\u{ee02}{context}\u{ee01}")
        );
    }
    #[test]
    fn kana_offer_rejects_controls_and_context_echoes() {
        for c in ['\0', '\n', '\u{ee02}', '\u{2028}', '\u{7f}'] {
            assert!(invalid_kana_char(c));
        }
        for answer in ["", "　", "駅の", "駅のホーム", "の"] {
            assert!(!valid_offer("駅の", answer));
        }
        let context = "駅".repeat(41);
        assert!(!valid_offer(&context, &"駅".repeat(40)));
        assert!(valid_offer("駅の", "ホーム"));
        assert!(valid_offer("", "駅"));
    }

    #[test]
    fn confidence_requires_unique_full_vocabulary_winner() {
        let choose = unique_confident_token;
        assert_eq!(choose(&[9997.0, 10000.0], &[0, 1]), Some(1));
        assert_eq!(choose(&[0.0, 2.94444], &[1, 0]), Some(0));
        assert_eq!(choose(&[0.0, 2.94443], &[1, 0]), None);
        // The third token is absent from the dictionary but still counts.
        assert_eq!(choose(&[0.0, 3.0, 0.0], &[0, 1]), None);
        assert_eq!(choose(&[0.0, 3.0, 3.0], &[0, 1]), None);
        assert_eq!(choose(&[0.0, 4.0], &[1, 0, 1]), None);
        assert_eq!(choose(&[0.0, 4.0], &[0]), None);
        assert_eq!(choose(&[0.0, 4.0], &[1, 2]), None);
        assert_eq!(choose(&[], &[0]), None);
        assert_eq!(choose(&[4.0], &[]), None);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(choose(&[4.0, bad], &[0, 1]), None);
        }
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
        // Independently encoded with the Python oracle in tests/reference.py.
        let expected_prompt: &[usize] = if name == "TSUGU_ZENZ_V1" {
            &[172, 120, 202, 677, 256, 399, 172, 120, 203]
        } else {
            &[
                172, 120, 202, 677, 256, 399, 172, 120, 204, 892, 240, 172, 120, 203,
            ]
        };
        let prompt = model.kana_prompt.build("駅の", "ほーむ").unwrap();
        assert_eq!(model.tokenizer.encode(&prompt), expected_prompt);
        assert_eq!(
            model.convert("駅の", "ほーむ", 24, &|| false).unwrap(),
            "ホーム"
        );
        let ids = model
            .tokenizer
            .encode(&model.kana_prompt.build("", "にほんご").unwrap());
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
        let candidates = ["二本語", "日本語"].map(str::to_owned);
        let choose = |items: &[String], stop| {
            scoped.confident_candidate("", "にほんご", items, &|| stop)
        };
        assert_eq!(choose(&candidates, true), None);
        // The models agree on the argmax but differ in confidence.
        let probability = (logits[304] - logsumexp(&logits)).exp();
        println!("First-token probability {probability:.6}");
        let expected_choice = if name == "TSUGU_ZENZ_V1" {
            Some(1)
        } else {
            None
        };
        assert_eq!((probability >= 0.95).then_some(1), expected_choice);
        assert_eq!(choose(&candidates, false), expected_choice);
        assert_eq!(scoped.offer("", "にほんご", &|| true), None);
        assert_eq!(scoped.offer("", "あ\n", &|| false), None);
        assert_eq!(scoped.offer("", &"あ".repeat(1200), &|| false), None);
        let offer = scoped.offer("", "にほんご", &|| false);
        println!("Kana offer {offer:?}");
        assert_eq!(offer.as_deref(), expected_choice.map(|_| "日本語"));
        // A greedy retry must neither inherit an abstention nor bypass
        // the confidence gate when switching back to kana offers.
        for limit in [1, 4, 2, 4] {
            let mut output = String::new();
            let ended = scoped
                .decode_tokens(ids.clone(), limit, &|| false, Decode::Completion, |chunk| {
                    output.push_str(chunk);
                    false
                })
                .unwrap();
            assert_eq!(ended, limit == 4);
            assert_eq!(output, "日本語".chars().take(limit).collect::<String>());
        }
        assert_eq!(scoped.offer("", "にほんご", &|| false), offer);
        if expected_choice.is_some() {
            assert_eq!(scoped.offer("日本語", "にほんご", &|| false), None);
            assert!(!scoped
                .decode_tokens(ids.clone(), 3, &|| false, Decode::Offer, |_| false)
                .unwrap());
        }
        assert_eq!(choose(&["日本語".into(), "日本".into()], false), None);
        assert_eq!(choose(&["二本語".into()], false), None);
        assert_eq!(choose(&[String::new()], false), None);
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
